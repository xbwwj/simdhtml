//! The [`Select`] trait and its implementations for the query roots.

use simdhtml::document::ROOT;

use crate::css::selector::compiled;
use crate::document::Document;
use crate::error::Result;
use crate::selection::{Node, Selection, select_records, xpath_within};
use crate::xpath::value::NodeRef;

/// Select nodes from a document, a node, or an existing selection.
///
/// `css` and `xpath` search the descendants of the current roots. The roots
/// themselves are not matched unless `:scope` is used. For a [`Selection`],
/// the roots are its element nodes; text and attribute results cannot contain
/// descendants, so querying them returns an empty selection.
///
/// The lifetime is the document's, not the borrow of `self`: results keep the
/// document alive through shared handles, so a selection may outlive the
/// handle it was created from.
pub trait Select<'a> {
    /// Compile and evaluate a CSS selector.
    fn css(&self, query: &str) -> Result<Selection<'a>>;

    /// Evaluate an XPath 1.0 expression.
    fn xpath(&self, expr: &str) -> Result<Selection<'a>>;
}

impl<'a> Select<'a> for Document<'a> {
    fn css(&self, query: &str) -> Result<Selection<'a>> {
        let parsed = compiled(query)?;
        let records = select_records(self, &[ROOT], &parsed)?;
        Ok(Selection::from_records(self.clone(), records))
    }

    fn xpath(&self, expr: &str) -> Result<Selection<'a>> {
        xpath_within(self.clone(), &[NodeRef::document()], expr)
    }
}

impl<'a> Select<'a> for Selection<'a> {
    fn css(&self, query: &str) -> Result<Selection<'a>> {
        let parsed = compiled(query)?;
        self.css_inner(&parsed)
    }

    fn xpath(&self, expr: &str) -> Result<Selection<'a>> {
        self.xpath_inner(expr)
    }
}

impl<'a> Select<'a> for Node<'a> {
    fn css(&self, query: &str) -> Result<Selection<'a>> {
        let parsed = compiled(query)?;
        let (roots, len) = self.query_roots();
        let records = select_records(self.document(), &roots[..len], &parsed)?;
        Ok(Selection::from_records(self.document().clone(), records))
    }

    fn xpath(&self, expr: &str) -> Result<Selection<'a>> {
        self.xpath_inner(expr)
    }
}
