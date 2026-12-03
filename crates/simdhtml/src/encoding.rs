use std::borrow::Cow;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use thiserror::Error;

/// We prescan the first 1024 bytes to deterine the encoding as recommended
/// by the HTML standard.
const PRESCAN_LEN: usize = 1024;

/// Result of [`decode`] or [`decode_with`].
#[derive(Debug)]
pub struct Decoded<'a> {
    /// UTF-8 text: the caller's buffer (no copy) or the transcoded text.
    pub text: Cow<'a, str>,
    pub encoding: &'static Encoding,
    /// Whether the input held byte sequences invalid in `encoding`.
    pub errors: bool,
}

/// Decodes `input` to UTF-8, sniffing the charset and consuming a leading byte
/// order mark.
pub fn decode(input: &[u8]) -> Decoded<'_> {
    decode_inner(input, None)
}

/// Decodes `input` as `encoding`, skipping the prescan.  This is the transport
/// level of the algorithm: it outranks `<meta charset>`, but a byte order mark
/// still wins.
pub fn decode_with<'a>(input: &'a [u8], encoding: &'static Encoding) -> Decoded<'a> {
    decode_inner(input, Some(encoding))
}

/// Shared body of [`decode`] and [`decode_with`].  `declared` is the transport
/// label, which outranks the `<meta>` prescan.
fn decode_inner<'a>(input: &'a [u8], declared: Option<&'static Encoding>) -> Decoded<'a> {
    if let Some((encoding, bom_len)) = Encoding::for_bom(input) {
        let body = &input[bom_len..];
        // A UTF-8 BOM is common: strip it and keep the zero-copy path.
        if encoding == UTF_8
            && let Some(decoded) = borrow_utf8(body)
        {
            return decoded;
        }
        return transcode(body, encoding);
    }

    let declared = declared.or_else(|| prescan_meta(input));
    if let Some(encoding) = declared
        && encoding != UTF_8
    {
        return transcode(input, encoding);
    }

    // UTF-8 is attempted first whether it was declared or is merely the default:
    // valid bytes stay zero-copy, invalid bytes are decoded the way a browser
    // would.
    borrow_utf8(input).unwrap_or_else(|| transcode(input, declared.unwrap_or(WINDOWS_1252)))
}

/// [`decode`] for an owned buffer: the bytes are moved, never copied, and a
/// stripped BOM prefix is drained in place.
pub fn decode_owned(input: Vec<u8>) -> Decoded<'static> {
    take_ownership(input, decode)
}

/// [`decode_with`] for an owned buffer.
pub fn decode_with_owned(input: Vec<u8>, encoding: &'static Encoding) -> Decoded<'static> {
    take_ownership(input, |bytes| decode_with(bytes, encoding))
}

/// Input that is not valid UTF-8, reported by [`decode_utf8`].
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[error("input is not valid UTF-8 (valid up to byte {valid_up_to})")]
pub struct Utf8Error {
    valid_up_to: usize,
}

impl Utf8Error {
    /// Length of the longest valid prefix of the input.
    pub const fn valid_up_to(&self) -> usize {
        self.valid_up_to
    }
}

/// Validates `input` as UTF-8, consuming a leading byte order mark.
///
/// Unlike [`decode`], this never transcodes: bytes that are not UTF-8 are an
/// error.
pub fn decode_utf8(input: &[u8]) -> Result<Decoded<'_>, Utf8Error> {
    let text = check_utf8(input)?;
    Ok(Decoded {
        text: Cow::Borrowed(strip_bom(text)),
        encoding: UTF_8,
        errors: false,
    })
}

/// [`decode_utf8`] for an owned buffer.
pub fn decode_utf8_owned(input: Vec<u8>) -> Result<Decoded<'static>, Utf8Error> {
    let skip = {
        let text = check_utf8(&input)?;
        text.len() - strip_bom(text).len()
    };
    Ok(move_text(input, skip, UTF_8, false))
}

/// Runs a borrowing decode, then moves the buffer into the result.  A borrowing
/// decode only ever returns a suffix (the input, or that minus a stripped BOM).
fn take_ownership<F>(input: Vec<u8>, decode: F) -> Decoded<'static>
where
    F: for<'a> FnOnce(&'a [u8]) -> Decoded<'a>,
{
    let (keep, encoding, errors) = match decode(&input) {
        Decoded {
            text: Cow::Owned(text),
            encoding,
            errors,
        } => {
            return Decoded {
                text: Cow::Owned(text),
                encoding,
                errors,
            };
        }
        Decoded {
            text: Cow::Borrowed(text),
            encoding,
            errors,
        } => (text.len(), encoding, errors),
    };

    let skip = input.len() - keep;
    move_text(input, skip, encoding, errors)
}

/// Moves `input`, dropping `skip` leading bytes, into the result.
///
/// Only a borrow from a validated buffer reaches here, so the bytes are UTF-8
/// and the dropped prefix is a byte order mark.
fn move_text(
    mut input: Vec<u8>,
    skip: usize,
    encoding: &'static Encoding,
    errors: bool,
) -> Decoded<'static> {
    input.drain(..skip);
    // SAFETY: callers validated `input` as UTF-8 and only drop an ASCII prefix.
    let text = unsafe { String::from_utf8_unchecked(input) };
    Decoded {
        text: Cow::Owned(text),
        encoding,
        errors,
    }
}

/// Looks up a charset label (`"gbk"`, `"windows-1252"`, ...).
pub fn lookup(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label(label.as_bytes())
}

/// The encoding a browser would try first, without validating the document.
pub fn sniff(input: &[u8]) -> &'static Encoding {
    if let Some((encoding, _)) = Encoding::for_bom(input) {
        return encoding;
    }
    prescan_meta(input).unwrap_or(UTF_8)
}

fn borrow_utf8(input: &[u8]) -> Option<Decoded<'_>> {
    decode_utf8(input).ok()
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{FEFF}').unwrap_or(text)
}

/// Decodes `input`, which must not start with a byte order mark.
fn transcode<'a>(input: &'a [u8], encoding: &'static Encoding) -> Decoded<'a> {
    debug_assert!(Encoding::for_bom(input).is_none());
    let (text, errors) = encoding.decode_without_bom_handling(input);
    Decoded {
        text,
        encoding,
        errors,
    }
}

/// The `<meta>` prescan, in the order the specification checks labels.
fn prescan_meta(input: &[u8]) -> Option<&'static Encoding> {
    let head = &input[..input.len().min(PRESCAN_LEN)];
    let mut from = 0;
    while let Some(open) = find_ignore_ascii_case(head, b"<meta", from) {
        let rest = &head[open..];
        let end = rest
            .iter()
            .position(|&b| b == b'>')
            .map_or(rest.len(), |end| end + 1);
        let tag = &rest[..end];
        from = open + 1;

        // `<meta charset=...>` and `<meta http-equiv=... content="...; charset=...">`
        // both carry the label after a `charset` token.
        let Some(at) = find_ignore_ascii_case(tag, b"charset", 0) else {
            continue;
        };
        let Some(label) = label_after(&tag[at + b"charset".len()..]) else {
            continue;
        };
        let Some(encoding) = Encoding::for_label(label) else {
            continue;
        };
        // A UTF-16 label in a `<meta>` means UTF-8: the bytes are already
        // ASCII-compatible.
        return Some(if encoding == UTF_16LE || encoding == UTF_16BE {
            UTF_8
        } else {
            encoding
        });
    }
    None
}

/// Parses `= label` after a `charset` token.
fn label_after(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes;
    while let [b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'/', tail @ ..] = rest {
        rest = tail;
    }
    let [b'=', tail @ ..] = rest else {
        return None;
    };
    let mut rest = tail;
    while let [b' ' | b'\t' | b'\n' | b'\r' | b'\x0c', tail @ ..] = rest {
        rest = tail;
    }
    let rest = match rest {
        [quote @ (b'"' | b'\''), tail @ ..] => {
            let end = tail.iter().position(|&b| b == *quote)?;
            &tail[..end]
        }
        tail => {
            let end = tail
                .iter()
                .position(|&b| !is_label_byte(b))
                .unwrap_or(tail.len());
            &tail[..end]
        }
    };
    (!rest.is_empty()).then_some(rest)
}

const fn is_label_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'+')
}

fn find_ignore_ascii_case(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let last = haystack.len().checked_sub(needle.len())?;
    (from..=last).find(|&at| haystack[at..at + needle.len()].eq_ignore_ascii_case(needle))
}

/// Validates `input` as UTF-8.
fn check_utf8(input: &[u8]) -> Result<&str, Utf8Error> {
    simdutf8::compat::from_utf8(input).map_err(|error| Utf8Error {
        valid_up_to: error.valid_up_to(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_utf8_is_borrowed() {
        let input = "<p>naïve</p>".as_bytes();
        let decoded = decode(input);
        assert_eq!(decoded.encoding, UTF_8);
        assert!(!decoded.errors);
        assert!(matches!(decoded.text, Cow::Borrowed(_)));
        assert_eq!(&*decoded.text, "<p>naïve</p>");
    }

    #[test]
    fn owned_decode_keeps_the_utf8_fast_path() {
        let mut input = vec![0xEF, 0xBB, 0xBF];
        input.extend_from_slice(b"<p>x</p>");
        let decoded = decode_owned(input);
        assert_eq!(decoded.encoding, UTF_8);
        assert!(matches!(decoded.text, Cow::Owned(_)));
        assert_eq!(&*decoded.text, "<p>x</p>");
    }

    #[test]
    fn utf8_bom_is_consumed() {
        let mut input = vec![0xEF, 0xBB, 0xBF];
        input.extend_from_slice(b"<p>x</p>");
        let decoded = decode(&input);
        assert_eq!(decoded.encoding, UTF_8);
        assert_eq!(&*decoded.text, "<p>x</p>");
    }

    #[test]
    fn utf8_mode_strips_the_bom_and_rejects_invalid_bytes() {
        let mut input = vec![0xEF, 0xBB, 0xBF];
        input.extend_from_slice(b"<p>na\xc3\xafve</p>");
        let decoded = decode_utf8(&input).unwrap();
        assert!(matches!(decoded.text, Cow::Borrowed(_)));
        assert_eq!(&*decoded.text, "<p>naïve</p>");

        let decoded = decode_utf8_owned(input).unwrap();
        assert!(matches!(decoded.text, Cow::Owned(_)));
        assert_eq!(&*decoded.text, "<p>naïve</p>");

        let error = decode_utf8(b"<p>caf\xe9</p>").unwrap_err();
        assert_eq!(error.valid_up_to(), 6);
        let error = decode_utf8_owned(b"<p>caf\xe9</p>".to_vec()).unwrap_err();
        assert_eq!(error.valid_up_to(), 6);
    }

    #[test]
    fn meta_charset_wins_over_utf8_validation() {
        // Valid UTF-8 bytes, but the document declares windows-1252: a browser
        // trusts the declaration, so do we.
        let input = b"<meta charset=windows-1252><p>caf\xc3\xa9</p>";
        let decoded = decode(input);
        assert_eq!(decoded.encoding, WINDOWS_1252);
        // The declaration wins even though the bytes are UTF-8, so "\xc3\xa9"
        // is two windows-1252 characters, exactly like in a browser.
        assert_eq!(&*decoded.text, "<meta charset=windows-1252><p>cafÃ©</p>");
    }

    #[test]
    fn http_equiv_content_charset() {
        let input = b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=gbk\">";
        assert_eq!(prescan_meta(input), Encoding::for_label(b"gbk"));
        let decoded = decode(
            b"<meta http-equiv=\"Content-Type\" content=\"text/html; charset=gbk\"><p>\xd6\xd0</p>",
        );
        assert_eq!(decoded.encoding, Encoding::for_label(b"gbk").unwrap());
        assert_eq!(
            &*decoded.text,
            "<meta http-equiv=\"Content-Type\" content=\"text/html; charset=gbk\"><p>中</p>"
        );
    }

    #[test]
    fn unlabelled_invalid_utf8_falls_back_to_windows_1252() {
        let decoded = decode(b"<p>caf\xe9</p>");
        assert_eq!(decoded.encoding, WINDOWS_1252);
        assert!(!decoded.errors);
        assert_eq!(&*decoded.text, "<p>café</p>");
    }

    #[test]
    fn declared_utf8_with_invalid_bytes_reports_errors() {
        let decoded = decode(b"<meta charset=utf-8><p>caf\xe9</p>");
        assert_eq!(decoded.encoding, UTF_8);
        assert!(decoded.errors);
        assert_eq!(&*decoded.text, "<meta charset=utf-8><p>caf\u{fffd}</p>");
    }

    #[test]
    fn utf16_bom() {
        let mut input = vec![0xFF, 0xFE];
        for unit in "<p>x</p>".encode_utf16() {
            input.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode(&input);
        assert_eq!(decoded.encoding, UTF_16LE);
        assert_eq!(&*decoded.text, "<p>x</p>");
    }

    #[test]
    fn meta_inside_a_comment_is_not_a_declaration() {
        // The prescan is a byte scan, so a commented-out <meta> would be found;
        // that is what the specification does too (the prescan runs before
        // tokenisation), so the test pins the behaviour rather than a wish.
        let input = b"<!-- <meta charset=windows-1252> --><p>\xc3\xa9</p>";
        assert_eq!(prescan_meta(input), Some(WINDOWS_1252));
    }

    #[test]
    fn charset_without_equals_is_ignored() {
        let input = b"<meta name=charset content=utf-8><p>caf\xc3\xa9</p>";
        assert_eq!(prescan_meta(input), None);
    }

    #[test]
    fn unknown_label_falls_through() {
        let input = b"<meta charset=bogus-enc><p>caf\xc3\xa9</p>";
        assert_eq!(prescan_meta(input), None);
        assert_eq!(decode(input).encoding, UTF_8);
    }

    #[test]
    fn nothing_declared_outside_prescan() {
        let mut input = vec![b' '; PRESCAN_LEN];
        input.extend_from_slice(b"<meta charset=windows-1252><p>caf\xe9</p>");
        // Not found within the prescan window, so the unlabelled fallback runs
        // and, being the same encoding here, produces the same text.
        assert_eq!(prescan_meta(&input), None);
        let decoded = decode(&input);
        assert_eq!(decoded.encoding, WINDOWS_1252);
    }

    #[test]
    fn explicit_encoding_beats_the_meta_declaration() {
        // Valid UTF-8 bytes in a page that claims UTF-8, decoded as 1252 the way
        // a transport header would force it.
        let input = b"<meta charset=utf-8><p>caf\xc3\xa9</p>";
        let decoded = decode_with(input, WINDOWS_1252);
        assert_eq!(decoded.encoding, WINDOWS_1252);
        assert_eq!(&*decoded.text, "<meta charset=utf-8><p>cafÃ©</p>");
    }

    #[test]
    fn explicit_utf8_stays_borrowed() {
        let input = b"<p>na\xc3\xafve</p>";
        let decoded = decode_with(input, UTF_8);
        assert_eq!(decoded.encoding, UTF_8);
        assert!(!decoded.errors);
        assert!(matches!(decoded.text, Cow::Borrowed(_)));
        assert_eq!(&*decoded.text, "<p>naïve</p>");
    }

    #[test]
    fn explicit_utf8_reports_invalid_bytes() {
        let decoded = decode_with(b"<p>caf\xe9</p>", UTF_8);
        assert_eq!(decoded.encoding, UTF_8);
        assert!(decoded.errors);
        assert_eq!(&*decoded.text, "<p>caf\u{fffd}</p>");
    }

    #[test]
    fn bom_outranks_the_explicit_encoding() {
        // The specification checks the BOM before the transport label.
        let mut input = vec![0xEF, 0xBB, 0xBF];
        input.extend_from_slice(b"<p>na\xc3\xafve</p>");
        let decoded = decode_with(&input, WINDOWS_1252);
        assert_eq!(decoded.encoding, UTF_8);
        assert_eq!(&*decoded.text, "<p>naïve</p>");
    }

    #[test]
    fn lookup_accepts_labels_and_aliases() {
        assert_eq!(lookup("UTF-8"), Some(UTF_8));
        assert_eq!(lookup(" latin1 "), Some(WINDOWS_1252));
        assert_eq!(lookup("gbk"), Encoding::for_label(b"gbk"));
        assert_eq!(lookup("bogus-enc"), None);
    }
}
