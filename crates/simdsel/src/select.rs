//! The [`Select`] trait and the compiled CSS [`Selector`].

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use simdhtml::document::ROOT;

use crate::Selection;
use crate::css::ast::SelectorList;
use crate::css::parser::parse_selector;
use crate::document::Document;
use crate::error::Result;
use crate::selection::select_records;
use crate::xpath::XPath;

/// Select nodes from a document or from an existing selection.
///
/// `css` and `xpath` search the descendants of the current roots. The roots
/// themselves are not matched unless `:scope` is used. For a [`Selection`],
/// the roots are its element nodes; text and attribute results cannot contain
/// descendants, so querying them returns an empty selection.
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
        let path = XPath::new(expr)?;
        let value = path.eval(self.raw())?;
        Ok(Selection::from_value(self.clone(), value))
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

/// A compiled CSS selector.
#[derive(Clone, Debug)]
pub struct Selector {
    list: Rc<SelectorList>,
}

impl Selector {
    /// Compiles a CSS selector.
    pub fn parse(query: &str) -> Result<Self> {
        Ok(Self {
            list: Rc::new(parse_selector(query)?),
        })
    }

    /// Selects descendants of the document root.
    pub fn select<'a>(&self, doc: &Document<'a>) -> Result<Selection<'a>> {
        let records = select_records(doc, &[ROOT], &self.list)?;
        Ok(Selection::from_records(doc.clone(), records))
    }

    /// Selects descendants of the selection's element nodes.
    pub fn select_within<'a>(&self, selection: &Selection<'a>) -> Result<Selection<'a>> {
        selection.css_inner(&self.list)
    }
}

/// Per-thread compiled-selector intern table. Parsing a selector costs ~11% of
/// a warm query, and a bounded cache keeps query-generating crawlers from
/// growing it without limit.
pub(crate) fn compiled(query: &str) -> Result<Rc<SelectorList>> {
    thread_local! {
        static CACHE: RefCell<HashMap<Box<str>, Rc<SelectorList>>> = RefCell::new(HashMap::new());
    }
    const MAX_ENTRIES: usize = 256;

    CACHE.with(|cache| {
        if let Some(parsed) = cache.borrow().get(query) {
            return Ok(Rc::clone(parsed));
        }
        let parsed = Rc::new(parse_selector(query)?);
        let mut cache = cache.borrow_mut();
        if cache.len() >= MAX_ENTRIES {
            cache.clear();
        }
        cache.insert(query.into(), Rc::clone(&parsed));
        Ok(parsed)
    })
}
