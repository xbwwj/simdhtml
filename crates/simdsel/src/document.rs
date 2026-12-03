//! Document handles and shared state for CSS and XPath queries.
//!
//! A `Document` wraps a parsed `simdhtml` document and shares its query
//! cache and mutation state across cloned handles, nodes, and selections.

use std::cell::RefCell;
use std::rc::Rc;

use simdhtml::document::Document as RawDocument;
use simdhtml::parse::{EncodingMode, ParseOptions};

use crate::bitset::BitSet;
use crate::css::cache::QueryCache;
use crate::css::projection::{Count, Projection};
use crate::css::select::select_as_within_cache;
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
/// [`parse`](Self::parse) accepts raw HTML bytes and performs character
/// encoding detection. [`parse_text`](Self::parse_text) accepts text that
/// has already been decoded as UTF-8.
///
/// The owned parsing methods take ownership of the input buffer and return
/// a document with a `'static` lifetime.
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
    pub fn as_raw(&self) -> &RawDocument<'a> {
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
            return select_as_within_cache::<P>(self.as_raw(), &parsed, &roots, &cache);
        }
        drop(mutation);
        select_as_within_cache::<P>(self.as_raw(), &parsed, &roots, self.cache())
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
