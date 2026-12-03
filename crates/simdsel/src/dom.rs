//! DOM access helpers for selector evaluation.
//!
//! Provides access to element attributes, text content, and source HTML,
//! including HTML-specific decoding and normalization where required.

use std::borrow::Cow;
use std::ops::Range;

use simdhtml::character_reference::decode_character_references;
use simdhtml::document::text::replace_nulls;
use simdhtml::document::{Document as RawDocument, NONE};

/// Returns the raw attribute name as it appears in the source HTML.
///
/// The returned bytes are neither case-normalized nor interned.
pub(crate) fn attribute_name<'a>(doc: &'a RawDocument<'_>, attr: u32) -> &'a [u8] {
    let start = doc.attrs.name_start[attr as usize] as usize;
    let end = start + doc.attrs.name_len[attr as usize] as usize;
    &doc.input[start..end]
}

/// Returns the attribute value as stored in the source HTML.
///
/// Character references are not decoded and null bytes are not replaced.
/// Use [`attribute_value`] when HTML-decoded text is required.
#[inline]
pub(crate) fn attribute_value_raw<'a>(doc: &'a RawDocument<'_>, attr: u32) -> &'a [u8] {
    let start = doc.attrs.value_start[attr as usize] as usize;
    let end = start + doc.attrs.value_len[attr as usize] as usize;
    &doc.input[start..end]
}

/// Returns the attribute value with HTML character references decoded
/// and null characters replaced with the Unicode replacement character.
///
/// Returns a borrowed string when no transformation is needed.
pub(crate) fn attribute_value<'a>(doc: &'a RawDocument<'_>, attr: u32) -> Cow<'a, str> {
    let start = doc.attrs.value_start[attr as usize] as usize;
    let end = start + doc.attrs.value_len[attr as usize] as usize;
    decode_attribute_span(doc, start..end)
}

/// Decodes and normalizes an attribute value within the given source span.
fn decode_attribute_span<'a>(doc: &'a RawDocument<'_>, span: Range<usize>) -> Cow<'a, str> {
    let raw = std::str::from_utf8(&doc.input[span]).expect("Document input is valid UTF-8");
    replace_nulls(decode_character_references(raw, true))
}

/// Returns the range of attribute indices belonging to a node.
///
/// Returns an empty range for nodes without an associated tag token.
pub(crate) fn attribute_range(doc: &RawDocument<'_>, node: u32) -> Range<u32> {
    let tag = doc.node(node).tag_token();
    if tag == NONE {
        return 0..0;
    }
    doc.tags.token(tag).attr_range.clone()
}

/// Compares two ASCII strings case-insensitively.
///
/// Uses a word-sized comparison for short names and the standard slice
/// comparison for longer names. The bitwise case folding is valid because
/// attribute names are compared against lowercase ASCII selector names.
#[inline]
fn ascii_name_eq(candidate: &[u8], name: &[u8]) -> bool {
    if candidate.len() != name.len() {
        return false;
    }
    if candidate.len() <= 8 {
        let mut a = [0u8; 8];
        let mut b = [0u8; 8];
        a[..candidate.len()].copy_from_slice(candidate);
        b[..name.len()].copy_from_slice(name);
        (u64::from_le_bytes(a) | 0x2020_2020_2020_2020)
            == (u64::from_le_bytes(b) | 0x2020_2020_2020_2020)
    } else {
        candidate.eq_ignore_ascii_case(name)
    }
}

/// Finds the first attribute with the given name.
///
/// Attribute names are compared using ASCII case-insensitive matching.
/// If duplicate attributes exist, returns the first one.
#[inline]
pub(crate) fn find_attribute(doc: &RawDocument<'_>, node: u32, name: &str) -> Option<u32> {
    find_attribute_bytes(doc, node, name.as_bytes())
}

/// Finds the first attribute whose name matches the given bytes,
/// using ASCII case-insensitive comparison.
#[inline]
pub(crate) fn find_attribute_bytes(doc: &RawDocument<'_>, node: u32, name: &[u8]) -> Option<u32> {
    let range = attribute_range(doc, node);
    let mut attr = range.start;
    while attr < range.end {
        if ascii_name_eq(attribute_name(doc, attr), name) {
            return Some(attr);
        }
        attr += 1;
    }
    None
}

/// Returns the concatenated text content of a node and its descendants.
///
/// Text nodes return their own text. Other nodes return the text of all
/// descendant text nodes in document order.
pub(crate) fn text_content(doc: &RawDocument<'_>, node: u32) -> String {
    let n = doc.node(node);
    if n.is_text() {
        return doc.text(node).into_owned();
    }
    let mut out = String::new();
    for child in node..n.subtree_end() {
        if doc.node(child).is_text() {
            out.push_str(&doc.text(child));
        }
    }
    out
}

/// Returns the original source bytes spanning a node's outer HTML.
///
/// The returned slice references the original document input without
/// serialization or reformatting.
pub(crate) fn outer_html<'a>(doc: &'a RawDocument<'_>, node: u32) -> &'a [u8] {
    let n = doc.node(node);
    let span = n.span();
    &doc.input[span.start as usize..n.outer_end() as usize]
}
