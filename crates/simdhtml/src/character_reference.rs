//! Decodes HTML character references.
//!
//! Supports named character references and numeric character references,
//! including legacy references without a terminating semicolon.
//!
//! Unrecognized or malformed references are left unchanged.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use entities::ENTITIES;

/// Maximum number of bytes in an HTML named character reference,
/// excluding the leading `&`.
const MAX_NAMED_ENTITY_LEN: usize = 35;

fn entity_map() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        ENTITIES
            .iter()
            .map(|entity| (entity.entity, entity.characters))
            .collect()
    })
}

/// Decodes HTML character references in a string.
///
/// Supports both numeric references (`&#...;`, `&#x...;`) and named references
/// (`&amp;`, `&lt;`, etc.). References that cannot be decoded are left unchanged.
///
/// When `in_attribute` is `true`, applies the HTML attribute-context rule:
/// a named reference without a terminating `;` is not decoded if followed by
/// an ASCII alphanumeric character or `=`.
///
/// Returns a borrowed string if no references are decoded, avoiding allocation.
pub fn decode_character_references(input: &str, in_attribute: bool) -> Cow<'_, str> {
    if !input.as_bytes().contains(&b'&') {
        return Cow::Borrowed(input);
    }

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut last = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'&' {
            i += 1;
            continue;
        }

        let decoded: Option<(Entity, usize)> = if bytes.get(i + 1) == Some(&b'#') {
            decode_numeric_reference(&input[i..]).map(|(c, used)| (Entity::Char(c), used))
        } else {
            decode_named_reference(&input[i..], in_attribute)
                .map(|(s, used)| (Entity::Static(s), used))
        };

        if let Some((entity, used)) = decoded {
            out.push_str(&input[last..i]);
            match entity {
                Entity::Static(s) => out.push_str(s),
                Entity::Char(c) => out.push(c),
            }
            i += used;
            last = i;
        } else {
            i += 1;
        }
    }

    if last == 0 {
        return Cow::Borrowed(input);
    }
    out.push_str(&input[last..]);
    Cow::Owned(out)
}

enum Entity {
    Static(&'static str),
    Char(char),
}

/// Parses a named character reference at the beginning of `input`.
///
/// Matches the longest known entity name, including legacy names without
/// a terminating semicolon. In attribute context, a semicolon-less match
/// is rejected when followed by an ASCII alphanumeric character or `=`.
///
/// Returns the replacement string and the number of bytes consumed,
/// or `None` if no valid reference is found.
fn decode_named_reference(input: &str, in_attribute: bool) -> Option<(&'static str, usize)> {
    debug_assert!(input.starts_with('&'));
    let bytes = input.as_bytes();

    let mut max = 1usize;
    for &b in bytes.iter().skip(1).take(MAX_NAMED_ENTITY_LEN) {
        if b.is_ascii_alphanumeric() || b == b';' {
            max += 1;
        } else {
            break;
        }
    }

    // Longest match wins; `&amp;` is preferred over `&amp`.
    for len in (2..=max).rev() {
        let candidate = &input[..len];
        if let Some(&decoded) = entity_map().get(candidate) {
            let has_semicolon = candidate.ends_with(';');
            if in_attribute
                && !has_semicolon
                && bytes
                    .get(len)
                    .is_some_and(|&next| next.is_ascii_alphanumeric() || next == b'=')
            {
                return None;
            }
            return Some((decoded, len));
        }
    }

    None
}

/// Parses a numeric character reference at the beginning of `input`.
///
/// Accepts decimal (`&#123;`) and hexadecimal (`&#x7B;`) references.
/// The terminating semicolon is optional.
///
/// Returns the decoded character and the number of bytes consumed,
/// or `None` if no digits are present.
fn decode_numeric_reference(input: &str) -> Option<(char, usize)> {
    let bytes = input.as_bytes();
    debug_assert!(bytes.first() == Some(&b'&') && bytes.get(1) == Some(&b'#'));

    let mut i = 2usize;
    let hex = bytes.get(i).is_some_and(|&b| b == b'x' || b == b'X');
    if hex {
        i += 1;
    }

    let digits_start = i;
    let mut value = 0u32;
    while let Some(&b) = bytes.get(i) {
        let digit = match b {
            b'0'..=b'9' => u32::from(b - b'0'),
            b'a'..=b'f' if hex => u32::from(b - b'a') + 10,
            b'A'..=b'F' if hex => u32::from(b - b'A') + 10,
            _ => break,
        };
        value = value.saturating_mul(if hex { 16 } else { 10 });
        value = value.saturating_add(digit);
        i += 1;
    }

    if i == digits_start {
        return None;
    }
    if bytes.get(i) == Some(&b';') {
        i += 1;
    }

    Some((numeric_reference_to_char(value), i))
}

/// Converts a numeric character reference value to a Unicode character.
///
/// Applies the HTML-specific Windows-1252 remapping for values in
/// `0x80..=0x9F`. Null, surrogate, and out-of-range values are replaced
/// with U+FFFD.
fn numeric_reference_to_char(value: u32) -> char {
    const WINDOWS_1252: [u32; 32] = [
        0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160,
        0x2039, 0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022,
        0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
    ];

    let value = match value {
        0 => return '\u{FFFD}',
        0x80..=0x9F => WINDOWS_1252[(value - 0x80) as usize],
        _ => value,
    };

    char::from_u32(value).unwrap_or('\u{FFFD}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_named_and_numeric_references() {
        assert_eq!(decode_character_references("a &amp; b", false), "a & b");
        assert_eq!(decode_character_references("&lt;div&gt;", false), "<div>");
        assert_eq!(decode_character_references("&nbsp;", false), "\u{00A0}");
        assert_eq!(decode_character_references("&#65;&#x42;", false), "AB");

        // Longest matching named reference wins.
        assert_eq!(decode_character_references("&notin;", false), "\u{2209}");
        assert_eq!(decode_character_references("&notit;", false), "\u{00AC}it;");

        // Invalid references remain unchanged.
        assert_eq!(decode_character_references("&#;", false), "&#;");
        assert_eq!(decode_character_references("&;", false), "&;");
    }

    #[test]
    fn handles_legacy_references_without_semicolons() {
        assert_eq!(decode_character_references("&amp x", false), "& x");
        assert_eq!(decode_character_references("&amp x", true), "& x");
        assert_eq!(decode_character_references("&ampx", false), "&x");
        assert_eq!(decode_character_references("&ampx", true), "&ampx");
    }

    #[test]
    fn replaces_invalid_numeric_code_points() {
        assert_eq!(decode_character_references("&#0;", false), "\u{FFFD}");
        assert_eq!(decode_character_references("&#xD800;", false), "\u{FFFD}");
        assert_eq!(decode_character_references("&#x110000;", false), "\u{FFFD}");
        assert_eq!(decode_character_references("&#128;", false), "\u{20AC}");
        assert_eq!(decode_character_references("&#x1F600;", false), "\u{1F600}");
    }

    #[test]
    fn borrows_when_no_references_are_present() {
        assert!(matches!(
            decode_character_references("plain text", false),
            Cow::Borrowed(_)
        ));
    }
}
