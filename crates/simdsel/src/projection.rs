//! Result projections for CSS selectors.
//!
//! A projection turns a selector's match mask into a value without going through
//! a generic result set.  [`Count`] answers a query without materializing
//! records, [`Html`] returns the same strings as
//! [`getall`](crate::Selector::getall), and [`Texts`] returns text contents.
//!
//! ```
//! use simdsel::{Count, Selector, Texts};
//!
//! let sel = Selector::from_text("<p>a</p><p>b</p>")?;
//!
//! assert_eq!(sel.css_as::<Count>("p")?, 2);
//! assert_eq!(sel.css_as::<Texts>("p::text")?, vec!["a", "b"]);
//! # Ok::<(), simdsel::Error>(())
//! ```
//!
//! Borrowed outputs point into the document input, so they live as long as the
//! selector they were requested from.

use std::borrow::Cow;

use simdhtml::document::Document;

use crate::bitset::BitSet;
use crate::css::ast::SelectorList;
use crate::css::cache::QueryCache;
use crate::css::eval::{Eval, common_pseudo};
use crate::css::select::extract;
use crate::error::Result;
use crate::record::MatchKind;

mod sealed {
    pub trait Sealed {}
}

/// How [`Selector::css_as`](crate::Selector::css_as) materializes matches.
///
/// This trait is sealed: [`Count`], [`Html`] and [`Texts`] are the projections
/// a query can be evaluated as.
pub trait Projection: sealed::Sealed {
    /// Materialized result type.
    type Output<'a>;

    /// Projects an already-computed match mask.
    #[doc(hidden)]
    fn finish<'a>(
        doc: &'a Document<'_>,
        selector: &SelectorList,
        mask: BitSet,
    ) -> Result<Self::Output<'a>>;
}

/// Count-only projection: no records allocated.
pub struct Count;

impl sealed::Sealed for Count {}

impl Projection for Count {
    type Output<'a> = usize;

    fn finish<'a>(
        doc: &'a Document<'_>,
        selector: &SelectorList,
        mask: BitSet,
    ) -> Result<Self::Output<'a>> {
        if common_pseudo(selector).is_some() {
            let cache = QueryCache::root();
            Ok(Eval::new(doc, &cache).records_for(selector, &mask).len())
        } else {
            Ok(mask.count_ones() as usize)
        }
    }
}

/// `getall()`-style string projection.
pub struct Html;

impl sealed::Sealed for Html {}

impl Projection for Html {
    type Output<'a> = Vec<Cow<'a, str>>;

    fn finish<'a>(
        doc: &'a Document<'_>,
        selector: &SelectorList,
        mask: BitSet,
    ) -> Result<Self::Output<'a>> {
        let cache = QueryCache::root();
        Ok(Eval::new(doc, &cache)
            .records_for(selector, &mask)
            .into_iter()
            .map(|record| extract(doc, &record))
            .collect())
    }
}

/// Projection to text content / text nodes / attribute values.
pub struct Texts;

impl sealed::Sealed for Texts {}

impl Projection for Texts {
    type Output<'a> = Vec<Cow<'a, str>>;

    fn finish<'a>(
        doc: &'a Document<'_>,
        selector: &SelectorList,
        mask: BitSet,
    ) -> Result<Self::Output<'a>> {
        let cache = QueryCache::root();
        Ok(Eval::new(doc, &cache)
            .records_for(selector, &mask)
            .into_iter()
            .map(|record| match record.kind {
                MatchKind::Element => Cow::Owned(crate::access::text_content(doc, record.node)),
                MatchKind::Text => doc.text(record.node),
                MatchKind::Attr => {
                    let span = record.attr.as_ref().expect("attr record");
                    crate::access::attr_value_span(doc, span)
                }
            })
            .collect())
    }
}
