use std::borrow::Cow;

use simdhtml::document::Document as RawDocument;

use crate::bitset::BitSet;
use crate::document::Document;
use crate::error::Result;
use crate::record::{MatchKind, MatchRecord};

use super::ast::SelectorList;
use super::cache::QueryCache;
use super::eval::Eval;
use super::projection::Projection;

/// Selects all elements matching `selector`, in document order.
#[cfg(test)]
pub fn select(doc: &RawDocument<'_>, selector: &SelectorList) -> Result<Vec<MatchRecord>> {
    let cache = QueryCache::root();
    let ctx = Eval::new(doc, &cache);
    ctx.select(selector, None)
}

/// Selects within `roots` using a chain-local cache.
pub fn select_within_cache(
    doc: &RawDocument<'_>,
    selector: &SelectorList,
    roots: &[u32],
    cache: &QueryCache,
) -> Result<Vec<MatchRecord>> {
    Eval::new(doc, cache).select(selector, Some(roots))
}

/// Evaluates a projection within `roots` using the document's query cache.
pub(crate) fn project<'a, P: Projection>(
    doc: &'a Document<'_>,
    selector: &SelectorList,
    roots: &[u32],
) -> Result<P::Output<'a>> {
    if roots.is_empty() {
        let empty = BitSet::new_empty(doc.as_raw().nodes.len());
        return P::finish(doc.as_raw(), selector, empty);
    }
    let detached = doc.mutation_cache(roots);
    let cache = detached.as_ref().unwrap_or_else(|| doc.cache());
    select_as_within_cache::<P>(doc.as_raw(), selector, roots, cache)
}

/// Evaluates a projection within `roots` using a chain-local cache.
pub fn select_as_within_cache<'a, P: Projection>(
    doc: &'a RawDocument<'_>,
    selector: &SelectorList,
    roots: &[u32],
    cache: &QueryCache,
) -> Result<P::Output<'a>> {
    let ctx = Eval::new(doc, cache);
    let mask = ctx.mask_for(selector, Some(roots))?;
    P::finish(doc, selector, mask)
}

/// Extracts the text/HTML represented by a match record.
pub fn extract<'a>(doc: &'a RawDocument<'_>, record: &MatchRecord) -> Cow<'a, str> {
    match record.kind {
        MatchKind::Element => {
            let bytes = crate::dom::outer_html(doc, record.node);
            Cow::Borrowed(std::str::from_utf8(bytes).expect("Document input is valid UTF-8"))
        }
        MatchKind::Text => doc.text(record.node),
        MatchKind::Attr => {
            let attr = record.attr.expect("attr record has an attribute index");
            crate::dom::attribute_value(doc, attr)
        }
    }
}
