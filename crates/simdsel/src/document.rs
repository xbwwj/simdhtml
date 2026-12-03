//! Document handles and shared state for CSS and XPath queries.
//!
//! A `Document` wraps a parsed `simdhtml` document and shares its query
//! cache and mutation state across cloned handles, nodes, and selections.

use std::cell::RefCell;
use std::rc::Rc;

use simdhtml::document::{Document as RawDocument, ROOT};
use simdhtml::parse::{ParseOptions, RepairMode};

use crate::bitset::BitSet;
use crate::css::cache::QueryCache;
use crate::css::projection::{Count, Projection};
use crate::css::select::project;
use crate::error::Result;
use crate::selection::{Node, Selection};
use crate::xpath::value::NodeRef;

/// Tracks logical subtree removals without modifying the parsed document.
///
/// The state is shared by all handles and selections derived from the same
/// document. Removed nodes retain their original preorder IDs and subtree
/// ranges; queries exclude them through a bitset instead of rebuilding the
/// document's node tables.
#[derive(Clone, Debug)]
pub(crate) struct MutationState {
    detached: Option<BitSet>,
    detached_roots: Vec<u32>,
    detached_root_mask: Option<BitSet>,
    node_count: usize,
    epoch: u64,
}

impl MutationState {
    fn new(n: usize) -> Self {
        Self {
            detached: None,
            detached_roots: Vec::new(),
            detached_root_mask: None,
            node_count: n,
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
        &self.detached_roots
    }

    pub(crate) fn root_mask(&self) -> Option<&BitSet> {
        self.detached_root_mask.as_ref()
    }

    pub(crate) fn mark_subtree(&mut self, root: u32, end: u32) {
        let detached = self
            .detached
            .get_or_insert_with(|| BitSet::new_empty(self.node_count));
        for index in root..end {
            detached.insert(index as usize);
        }
        self.detached_roots.push(root);
        self.detached_root_mask
            .get_or_insert_with(|| BitSet::new_empty(self.node_count))
            .insert(root as usize);
        self.epoch += 1;
    }
}

#[derive(Debug)]
struct DocumentInner<'a> {
    raw: RawDocument<'a>,
    query_cache: QueryCache,
    mutation: RefCell<MutationState>,
}

/// A handle to a parsed HTML document.
///
/// The document wraps a [`simdhtml`] document and maintains shared query
/// cache and mutation state. Cloning a `Document` creates another handle to
/// the same underlying document; it does not copy the parsed data.
///
/// CSS and XPath queries produce [`Selection`]s, while [`Node`] provides
/// access to individual nodes. All handles derived from a document share
/// its mutation state.
///
/// # Parsing
///
/// [`parse`](Self::parse) accepts raw HTML bytes and detects the character
/// encoding. [`parse_str`](Self::parse_str) accepts text that is already
/// UTF-8, which needs no detection and no validation.
///
/// The `_owned` methods take ownership of the input buffer and return a
/// document with a `'static` lifetime.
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
                query_cache: QueryCache::root(),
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
    /// The input is validated by `str`, so this skips the UTF-8 check the byte
    /// entry points need. A leading BOM is dropped and a `<meta charset>` is
    /// document data, not an encoding hint.
    pub fn parse_str(input: &'a str) -> Result<Self> {
        Self::parse_str_with(input, RepairMode::default())
    }

    /// Parses already decoded UTF-8 text with an explicit [`RepairMode`].
    pub fn parse_str_with(input: &'a str, repair: RepairMode) -> Result<Self> {
        Ok(Self::new(RawDocument::parse_str_with(input, repair)?))
    }

    /// Parses owned UTF-8 text; the returned document is `'static`.
    pub fn parse_string(input: String) -> Result<Document<'static>> {
        Self::parse_string_with(input, RepairMode::default())
    }

    /// Parses owned UTF-8 text with an explicit [`RepairMode`].
    pub fn parse_string_with(input: String, repair: RepairMode) -> Result<Document<'static>> {
        Ok(Document::new(RawDocument::parse_string_with(
            input, repair,
        )?))
    }

    /// The underlying simdhtml document.
    pub fn as_raw(&self) -> &RawDocument<'a> {
        &self.inner.raw
    }

    /// A handle to one node in this document.
    ///
    /// `node` must come from this document; a reference from another document
    /// or a forged id panics when the node is read.
    pub fn node(&self, node: NodeRef) -> Node<'a> {
        debug_assert!((node.node_id() as usize) < self.inner.raw.nodes.len());
        Node::new(self.clone(), node)
    }

    /// A handle to the document node.
    pub fn root(&self) -> Node<'a> {
        self.node(NodeRef::document())
    }

    /// Creates an empty selection associated with this document.
    ///
    /// The selection retains the document handle and can be used as the
    /// starting point for subsequent selection operations.
    pub fn empty_selection(&self) -> Selection<'a> {
        Selection::empty(self.clone())
    }

    /// Evaluates a CSS selector and converts its matches into the requested
    /// result type.
    pub fn css_as<'b, P: Projection>(&'b self, query: &str) -> Result<P::Output<'b>> {
        let parsed = crate::css::selector::compiled(query)?;
        project::<P>(self, &parsed, &[ROOT])
    }

    /// Returns the number of nodes matching a CSS selector.
    ///
    /// Avoids materializing selection records when the document has not been mutated.
    pub fn css_count(&self, query: &str) -> Result<usize> {
        if self.mutation().is_active() {
            return Ok(crate::select::Select::css(self, query)?.len());
        }
        self.css_as::<Count>(query)
    }

    /// A detached-aware cache for scans rooted at `roots`, or `None` when the
    /// shared document cache already has the right view.
    ///
    /// A scope inside a dropped subtree is queried as it was before the drop,
    /// so it uses the shared cache like an unmutated document does.
    pub(crate) fn mutation_cache(&self, roots: &[u32]) -> Option<QueryCache> {
        let mutation = self.mutation();
        if !mutation.is_active() || roots.iter().any(|&root| mutation.is_detached(root)) {
            return None;
        }
        Some(QueryCache::with_detached(
            mutation.detached_mask().expect("active mutation").clone(),
        ))
    }

    pub(crate) fn cache(&self) -> &QueryCache {
        &self.inner.query_cache
    }

    pub(crate) fn mutation(&self) -> std::cell::Ref<'_, MutationState> {
        self.inner.mutation.borrow()
    }

    pub(crate) fn mutation_mut(&self) -> std::cell::RefMut<'_, MutationState> {
        self.inner.mutation.borrow_mut()
    }
}

impl<'a> From<RawDocument<'a>> for Document<'a> {
    fn from(raw: RawDocument<'a>) -> Self {
        Self::new(raw)
    }
}
