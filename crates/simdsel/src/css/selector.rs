//! Compiled CSS selectors and the per-thread compile cache.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::str::FromStr;

use simdhtml::document::ROOT;

use crate::document::Document;
use crate::error::Result;
use crate::selection::{Selection, select_records};

use super::ast::SelectorList;
use super::parser::parse_selector;

/// A compiled CSS selector.
///
/// Compiling once pays off when the same selector runs against many documents.
/// [`Select::css`](crate::prelude::Select::css) instead reuses a small
/// per-thread cache of compiled query strings.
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

impl FromStr for Selector {
    type Err = crate::error::Error;

    fn from_str(query: &str) -> Result<Self> {
        Self::parse(query)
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
