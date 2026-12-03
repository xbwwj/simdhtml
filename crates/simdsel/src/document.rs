//! The parsed HTML document and its shared query state.

use std::cell::RefCell;
use std::rc::Rc;

use simdhtml::document::Document as RawDocument;
use simdhtml::parse::{EncodingMode, ParseOptions};

use crate::bitset::BitSet;
use crate::css::cache::QueryCache;
use crate::css::select::select_as_within_cache;
use crate::error::Result;
use crate::projection::{Count, Projection};
use crate::selection::{Node, Selection};
use crate::xpath::value::NodeRef;

/// Deletion-only mutation state shared by every selection derived from one
/// document.
///
/// `detached` marks nodes that are no longer reachable from the document root.
/// A dropped subtree keeps its preorder ids and `subtree_end`, so queries can
/// filter it with one bitset and no tape rebuild.
#[derive(Clone, Debug)]
pub(crate) struct MutationState {
    detached: Option<BitSet>,
    roots: Vec<u32>,
    root_mask: Option<BitSet>,
    len: usize,
    epoch: u64,
}

impl MutationState {
    fn new(n: usize) -> Self {
        Self {
            detached: None,
            roots: Vec::new(),
            root_mask: None,
            len: n,
            epoch: 0,
        }
    }

    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.epoch != 0
    }

    #[inline]
    pub(crate) fn is_detached(&self, node: u32) -> bool {
        self.detached
            .as_ref()
            .is_some_and(|detached| detached.contains(node as usize))
    }

    pub(crate) fn detached_mask(&self) -> Option<&BitSet> {
        self.detached.as_ref()
    }

    pub(crate) fn roots(&self) -> &[u32] {
        &self.roots
    }

    pub(crate) fn root_mask(&self) -> Option<&BitSet> {
        self.root_mask.as_ref()
    }

    pub(crate) fn mark_subtree(&mut self, root: u32, end: u32) {
        let detached = self
            .detached
            .get_or_insert_with(|| BitSet::new_empty(self.len));
        for index in root..end {
            detached.insert(index as usize);
        }
        self.roots.push(root);
        self.root_mask
            .get_or_insert_with(|| BitSet::new_empty(self.len))
            .insert(root as usize);
        self.epoch += 1;
    }
}

#[derive(Debug)]
struct DocumentInner<'a> {
    raw: RawDocument<'a>,
    cache: QueryCache,
    mutation: RefCell<MutationState>,
}

/// A parsed HTML document plus the shared query cache and deletion state.
///
/// Cloning a `Document` is cheap and shares the parse. Queries are run with
/// [`Select`](crate::Select); [`Selection`] and [`Node`] are views rooted in the
/// document.
///
/// Input is either raw bytes ([`parse`](Document::parse), charset sniffed) or
/// already decoded UTF-8 text ([`parse_text`](Document::parse_text), no
/// sniffing). The `_owned` variants take the buffer over and yield a `'static`
/// document.
#[derive(Clone, Debug)]
pub struct Document<'a> {
    inner: Rc<DocumentInner<'a>>,
}

impl<'a> Document<'a> {
    /// Wraps an already parsed simdhtml document.
    pub fn new(raw: RawDocument<'a>) -> Self {
        let len = raw.nodes.len();
        Self {
            inner: Rc::new(DocumentInner {
                raw,
                cache: QueryCache::root(),
                mutation: RefCell::new(MutationState::new(len)),
            }),
        }
    }

    /// Parses HTML bytes, sniffing the charset from a BOM or `<meta charset>`.
    pub fn parse(input: &'a [u8]) -> Result<Self> {
        Ok(Self::new(RawDocument::parse(input)?))
    }

    /// Parses HTML bytes with explicit options.
    pub fn parse_with(input: &'a [u8], options: ParseOptions) -> Result<Self> {
        Ok(Self::new(RawDocument::parse_with(input, options)?))
    }

    /// Parses an owned buffer; the returned document is `'static`.
    pub fn parse_owned(input: Vec<u8>) -> Result<Document<'static>> {
        Ok(Document::new(RawDocument::parse_owned(input)?))
    }

    /// Parses an owned buffer with explicit options.
    pub fn parse_owned_with(input: Vec<u8>, options: ParseOptions) -> Result<Document<'static>> {
        Ok(Document::new(RawDocument::parse_owned_with(
            input, options,
        )?))
    }

    /// Parses already decoded UTF-8 text.
    ///
    /// A `<meta charset>` in the text is document data, not an encoding hint.
    pub fn parse_text(text: &'a str) -> Result<Self> {
        Self::parse_text_with(text, ParseOptions::default())
    }

    /// Parses already decoded UTF-8 text with explicit options.
    ///
    /// [`ParseOptions::encoding`] is ignored; the input is already UTF-8.
    pub fn parse_text_with(text: &'a str, options: ParseOptions) -> Result<Self> {
        Self::parse_with(text.as_bytes(), as_utf8(options))
    }

    /// Parses owned UTF-8 text; the returned document is `'static`.
    pub fn parse_text_owned(text: String) -> Result<Document<'static>> {
        Document::parse_text_owned_with(text, ParseOptions::default())
    }

    /// Parses owned UTF-8 text with explicit options.
    ///
    /// [`ParseOptions::encoding`] is ignored; the input is already UTF-8.
    pub fn parse_text_owned_with(text: String, options: ParseOptions) -> Result<Document<'static>> {
        Document::parse_owned_with(text.into_bytes(), as_utf8(options))
    }

    /// The underlying simdhtml document.
    pub fn raw(&self) -> &RawDocument<'a> {
        &self.inner.raw
    }

    /// The node id of the document root.
    pub fn root_id(&self) -> u32 {
        simdhtml::document::ROOT
    }

    /// A handle to one node in this document.
    pub fn node(&self, node: NodeRef) -> Node<'a> {
        Node::new(self.clone(), node)
    }

    /// A handle to the document node.
    pub fn root(&self) -> Node<'a> {
        self.node(NodeRef::document())
    }

    /// An empty selection sharing this document.
    pub fn empty_selection(&self) -> Selection<'a> {
        Selection::empty(self.clone())
    }

    /// Evaluate a CSS selector and project the result.
    pub fn css_as<'b, P: Projection>(&'b self, query: &str) -> Result<P::Output<'b>> {
        let parsed = crate::select::compiled(query)?;
        let roots = [simdhtml::document::ROOT];
        let mutation = self.mutation();
        if mutation.is_active() {
            let scope_detached = mutation.is_detached(roots[0]);
            let cache = if scope_detached {
                QueryCache::root()
            } else {
                QueryCache::with_detached(
                    mutation.detached_mask().expect("active mutation").clone(),
                )
            };
            return select_as_within_cache::<P>(self.raw(), &parsed, &roots, &cache);
        }
        drop(mutation);
        select_as_within_cache::<P>(self.raw(), &parsed, &roots, self.cache())
    }

    /// Count CSS matches without materializing records.
    pub fn css_count(&self, query: &str) -> Result<usize> {
        if self.mutation().is_active() {
            return Ok(crate::select::Select::css(self, query)?.len());
        }
        self.css_as::<Count>(query)
    }

    pub(crate) fn cache(&self) -> &QueryCache {
        &self.inner.cache
    }

    pub(crate) fn mutation(&self) -> std::cell::Ref<'_, MutationState> {
        self.inner.mutation.borrow()
    }

    pub(crate) fn mutation_mut(&self) -> std::cell::RefMut<'_, MutationState> {
        self.inner.mutation.borrow_mut()
    }
}

fn as_utf8(options: ParseOptions) -> ParseOptions {
    ParseOptions {
        encoding: EncodingMode::Utf8,
        ..options
    }
}

impl<'a> From<RawDocument<'a>> for Document<'a> {
    fn from(raw: RawDocument<'a>) -> Self {
        Self::new(raw)
    }
}
