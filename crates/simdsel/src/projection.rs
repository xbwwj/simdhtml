//! Materializes CSS selector matches into the requested result type.
//!
//! A projection determines how matched nodes and values are represented,
//! independently of selector evaluation.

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

/// Defines how [`Document::css_as`](crate::Document::css_as) materializes
/// the matches produced by a CSS selector.
///
/// Projections share selector evaluation but differ in how matches are
/// converted into results. This trait is sealed; the supported projections
/// are [`Count`], [`Html`] and [`Texts`].
pub trait Projection: sealed::Sealed {
    /// Result type produced by this projection.
    ///
    /// The lifetime allows results to borrow from the source document.
    type Output<'a>;

    /// Converts the selector's match mask into the projected result.
    ///
    /// The mask identifies matched nodes; implementations may resolve
    /// additional match records when the projection requires element,
    /// text-node or attribute-level results.
    #[doc(hidden)]
    fn finish<'a>(
        doc: &'a Document<'_>,
        selector: &SelectorList,
        mask: BitSet,
    ) -> Result<Self::Output<'a>>;
}

/// Projection that returns the number of matches.
///
/// Uses the match mask directly when possible, avoiding match-record
/// materialization. Selectors with a common pseudo-class require record
/// resolution to obtain the correct count.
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
            Ok(mask.count())
        }
    }
}

/// Projection that extracts the HTML representation of each match.
///
/// Returns one string per resolved match, using borrowed strings whenever
/// the extracted content can be represented without allocation.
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

/// Projection that extracts textual values from each match.
///
/// Element matches produce their text content, text-node matches produce
/// their text directly, and attribute matches produce their attribute value.
/// Returned strings borrow from the document whenever possible.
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
                MatchKind::Element => Cow::Owned(crate::dom::text_content(doc, record.node)),
                MatchKind::Text => doc.text(record.node),
                MatchKind::Attr => {
                    let attr = record.attr.expect("attr record");
                    crate::dom::attribute_value(doc, attr)
                }
            })
            .collect())
    }
}
