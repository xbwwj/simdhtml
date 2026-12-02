//! The parsel-shaped [`Selector`].

use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use simdhtml::document::Document;
use simdhtml::document::id::NodeId;
use simdhtml::document::node::NodeKind;
use simdhtml::parse::{EncodingMode, ParseOptions};

use crate::bitset::BitSet;
use crate::css::ast::SelectorList;
use crate::css::cache::QueryCache;
use crate::css::eval::root_element;
use crate::css::parser::parse_selector;
use crate::css::select::{extract, select_as_within_cache, select_within_cache};
use crate::error::{DropError, Result};
use crate::projection::{Count, Projection};
use crate::record::{MatchKind, MatchRecord};
use crate::xpath::XPath;
use crate::xpath::value::{NodeRef, RefKind, Value};

/// One result of a selector chain: an element/text/attribute match or a
/// scalar XPath string.
#[derive(Clone, Debug)]
enum Item {
    Record(MatchRecord),
    Text(String),
}

/// Deletion-only mutation state shared by every selector derived from one parse.
///
/// `detached` marks nodes that are no longer reachable from the document root.
/// A dropped subtree keeps its preorder ids and `subtree_end`, so queries can
/// filter it with one bitset and no tape rebuild.
#[derive(Clone, Debug)]
pub(crate) struct MutationState {
    detached: Option<BitSet>,
    roots: Vec<NodeId>,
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
    fn is_active(&self) -> bool {
        self.epoch != 0
    }

    #[inline]
    fn is_detached(&self, node: NodeId) -> bool {
        self.detached
            .as_ref()
            .is_some_and(|detached| detached.get(node))
    }

    fn mark_subtree(&mut self, root: NodeId, end: NodeId) {
        let detached = self.detached.get_or_insert_with(|| BitSet::new(self.len));
        for index in root.index()..end.index() {
            detached.set(NodeId::new(index as u32));
        }
        self.roots.push(root);
        self.root_mask
            .get_or_insert_with(|| BitSet::new(self.len))
            .set(root);
        self.epoch += 1;
    }
}

/// An owned document or a result set, like parsel's `Selector`/`SelectorList`.
///
/// ```
/// use simdsel::Selector;
///
/// let sel = Selector::from_text(r#"<div class=item><b>hi</b></div>"#)?;
/// assert_eq!(sel.css(".item b::text")?.get(), Some("hi".into()));
/// assert_eq!(sel.xpath("//b/text()")?.get(), Some("hi".into()));
/// # Ok::<(), simdsel::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Selector<'a> {
    doc: Rc<Document<'a>>,
    roots: Vec<NodeId>,
    items: Vec<Item>,
    /// Derived query data (masks, child index) shared by every query from this
    /// selector.  A function of the document, not of `roots`, so it stays valid
    /// as queries narrow; built on demand.
    cache: Rc<QueryCache>,
    /// Deletion-only mutation state, shared by every selector from this parse.
    mutation: Rc<RefCell<MutationState>>,
}

impl<'a> Selector<'a> {
    /// Wraps an already parsed document and selects its root element.
    ///
    /// ```
    /// use simdsel::{Document, Selector};
    ///
    /// let doc = Document::parse(b"<p>hi</p>")?;
    /// let sel = Selector::new(doc);
    /// assert_eq!(sel.css("p::text")?.get(), Some("hi".into()));
    /// # Ok::<(), simdsel::Error>(())
    /// ```
    pub fn new(doc: Document<'a>) -> Self {
        let root = Item::Record(document_record(&doc));
        let mutation = Rc::new(RefCell::new(MutationState::new(doc.nodes.len())));
        Self {
            doc: Rc::new(doc),
            roots: vec![NodeId::ROOT],
            items: vec![root],
            cache: Rc::new(QueryCache::root()),
            mutation,
        }
    }

    /// Parses `input` as bytes (parsel's `body=`) and selects from its root.
    /// The charset is sniffed from a BOM or `<meta charset>`.
    pub fn from_bytes(input: &'a [u8]) -> Result<Self> {
        Ok(Self::new(Document::parse(input)?))
    }

    /// [`Self::from_bytes`] with explicit [`ParseOptions`].
    pub fn from_bytes_with(input: &'a [u8], options: ParseOptions) -> Result<Self> {
        Ok(Self::new(Document::parse_with(input, options)?))
    }

    /// Parses already decoded `text` (parsel's `text=`) and selects from its
    /// root. No BOM or `<meta charset>` sniffing: a `&str` is already text.
    pub fn from_text(text: &'a str) -> Result<Self> {
        Self::from_bytes_with(
            text.as_bytes(),
            ParseOptions {
                encoding: EncodingMode::Utf8,
                ..Default::default()
            },
        )
    }

    /// Splits a result set into one single-result selector per item; the
    /// derived selectors share the document and the query cache.
    ///
    /// ```
    /// use simdsel::Selector;
    ///
    /// let sel = Selector::from_text("<b>a</b><b>b</b>")?;
    /// let items = sel.css("b")?.split();
    /// let texts = items.iter().filter_map(|b| b.text()).collect::<Vec<_>>();
    /// assert_eq!(texts, vec!["a", "b"]);
    /// # Ok::<(), simdsel::Error>(())
    /// ```
    pub fn split(&self) -> Vec<Self> {
        self.items
            .iter()
            .map(|item| Self {
                doc: Rc::clone(&self.doc),
                roots: match item {
                    Item::Record(record) => vec![record.node],
                    Item::Text(_) => Vec::new(),
                },
                items: vec![item.clone()],
                cache: Rc::clone(&self.cache),
                mutation: Rc::clone(&self.mutation),
            })
            .collect()
    }

    /// The document this selector owns.
    pub fn doc(&self) -> &Document<'a> {
        &self.doc
    }

    /// Current search roots.
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    /// Whether every result is a string: an XPath scalar or `::text`/`::attr`
    /// output rather than an element.
    pub fn is_text(&self) -> bool {
        !self.items.is_empty()
            && self.items.iter().all(|item| match item {
                Item::Text(_) => true,
                Item::Record(record) => record.kind != MatchKind::Element,
            })
    }

    /// Number of results.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the selection is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Per-thread compiled-selector intern table: `css*` takes selector text on
    /// every call, and parsing it costs ~11% of a warm query.  Bounded, so a
    /// query-generating crawler clears it instead of growing it.
    fn compiled(query: &str) -> Result<Rc<SelectorList>> {
        use std::cell::RefCell;
        use std::collections::HashMap;

        thread_local! {
            static CACHE: RefCell<HashMap<Box<str>, Rc<SelectorList>>> = RefCell::new(HashMap::new());
        }
        // A few hundred selectors bound the memory.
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

    /// Compiles and evaluates a CSS selector inside the current results.
    ///
    /// The current results are not part of the search (use `:scope` to include
    /// them). `::text` and `::attr(name)` select text and attribute values.
    pub fn css(&self, query: &str) -> Result<Self> {
        let parsed = Self::compiled(query)?;
        let mutation = self.mutation.borrow();
        let active = mutation.is_active();
        let scope_detached = self.roots.iter().any(|&root| mutation.is_detached(root));
        let cache = if active && !scope_detached {
            Rc::new(QueryCache::with_detached(
                mutation
                    .detached
                    .clone()
                    .expect("active mutation has a detached mask"),
            ))
        } else if active {
            Rc::new(QueryCache::root())
        } else {
            Rc::clone(&self.cache)
        };
        let mut records = select_within_cache(&self.doc, &parsed, &self.roots, &cache)?;
        if active && !scope_detached {
            records.retain(|record| !mutation.is_detached(record.node));
        }
        drop(mutation);
        let roots = records.iter().map(|record| record.node).collect::<Vec<_>>();
        Ok(Self {
            doc: Rc::clone(&self.doc),
            roots,
            items: records.into_iter().map(Item::Record).collect(),
            cache,
            mutation: Rc::clone(&self.mutation),
        })
    }

    /// Evaluates an XPath 1.0 expression at every element result, flattening the
    /// node-sets into parsel-shaped items: elements stay elements, text and
    /// attribute nodes become strings, scalars become one string.
    ///
    /// Text results cannot be queried further, as in parsel.
    pub fn xpath(&self, expr: &str) -> Result<Self> {
        let path = XPath::new(expr)?;
        let mutation = self.mutation.borrow();
        let active = mutation.is_active();
        let scope_detached = self.roots.iter().any(|&root| mutation.is_detached(root));
        let cache = if active && !scope_detached {
            Rc::new(QueryCache::with_detached(
                mutation
                    .detached
                    .clone()
                    .expect("active mutation has a detached mask"),
            ))
        } else if active {
            Rc::new(QueryCache::root())
        } else {
            Rc::clone(&self.cache)
        };
        let mut items = Vec::new();
        let mut roots = Vec::new();
        for item in &self.items {
            let Item::Record(record) = item else {
                continue;
            };
            if record.kind != MatchKind::Element {
                continue;
            }
            let context = NodeRef::element(record.node);
            match path.eval_at(&self.doc, context)? {
                Value::Nodes(nodes) => {
                    for node in nodes {
                        if active && !scope_detached && mutation.is_detached(node.node_id()) {
                            continue;
                        }
                        match node.kind() {
                            RefKind::Element => {
                                let record = element_record(&self.doc, node.node_id());
                                roots.push(record.node);
                                items.push(Item::Record(record));
                            }
                            RefKind::Text | RefKind::Attribute => {
                                items.push(Item::Text(node.string_value(&self.doc).into_owned()))
                            }
                            // parsel never sees the document node (lxml has none).
                            RefKind::Document => {}
                        }
                    }
                }
                Value::Str(text) => items.push(Item::Text(text)),
                Value::Number(number) => items.push(Item::Text(format_number(number))),
                Value::Bool(value) => {
                    items.push(Item::Text(if value { "1" } else { "0" }.to_string()));
                }
            }
        }
        drop(mutation);
        Ok(Self {
            doc: Rc::clone(&self.doc),
            roots,
            items,
            cache,
            mutation: Rc::clone(&self.mutation),
        })
    }

    /// Evaluates CSS and projects the result: `Count` avoids materializing
    /// records, `Texts` borrows from the document input.
    pub fn css_as<'b, P: Projection>(&'b self, query: &str) -> Result<P::Output<'b>> {
        let parsed = Self::compiled(query)?;
        let mutation = self.mutation.borrow();
        if mutation.is_active() {
            let scope_detached = self.roots.iter().any(|&root| mutation.is_detached(root));
            let cache = if scope_detached {
                QueryCache::root()
            } else {
                QueryCache::with_detached(
                    mutation
                        .detached
                        .clone()
                        .expect("active mutation has a detached mask"),
                )
            };
            return select_as_within_cache::<P>(&self.doc, &parsed, &self.roots, &cache);
        }
        drop(mutation);
        select_as_within_cache::<P>(&self.doc, &parsed, &self.roots, &self.cache)
    }

    /// Counts CSS matches without materializing records.
    pub fn css_count(&self, query: &str) -> Result<usize> {
        if self.mutation.borrow().is_active() {
            return Ok(self.css(query)?.len());
        }
        self.css_as::<Count>(query)
    }

    /// First result's extracted string.  Element results are the original source
    /// slice, not a re-serialization; text and attribute results are decoded.
    pub fn get(&self) -> Option<Cow<'_, str>> {
        self.items.first().map(|item| self.item_value(item))
    }

    /// All result strings.
    pub fn getall(&self) -> Vec<Cow<'_, str>> {
        self.items
            .iter()
            .map(|item| self.item_value(item))
            .collect()
    }

    /// First result's text content.
    pub fn text(&self) -> Option<Cow<'_, str>> {
        match self.items.first()? {
            Item::Record(record) => self.record_text(record),
            Item::Text(text) => Some(Cow::Borrowed(text)),
        }
    }

    /// All result text contents.
    pub fn texts(&self) -> Vec<Cow<'_, str>> {
        self.items
            .iter()
            .filter_map(|item| match item {
                Item::Record(record) => self.record_text(record),
                Item::Text(text) => Some(Cow::Borrowed(text.as_str())),
            })
            .collect()
    }

    /// Attributes of the first element result.
    pub fn attrib(&self) -> Option<Vec<(String, String)>> {
        match self.items.first()? {
            Item::Record(record) => record_attrib(&self.doc, record),
            Item::Text(_) => None,
        }
    }

    fn item_value<'s>(&'s self, item: &'s Item) -> Cow<'s, str> {
        match item {
            Item::Record(record) => self.extract_record(record),
            Item::Text(text) => Cow::Borrowed(text),
        }
    }

    /// The node id of a single-node selector.  `None` for scalars and empty
    /// result sets.
    pub fn node_id(&self) -> Option<NodeId> {
        match self.items.first()? {
            Item::Record(record) => Some(record.node),
            Item::Text(_) => None,
        }
    }

    /// Whether `node` has been dropped from the document.
    pub fn is_detached(&self, node: NodeId) -> bool {
        self.mutation.borrow().is_detached(node)
    }

    /// A selector rooted at one node, sharing the document and mutation state.
    pub fn at(&self, node: NodeId) -> Self {
        let record = match self.doc.node(node).kind() {
            NodeKind::Element => element_record(&self.doc, node),
            NodeKind::Document => MatchRecord {
                node,
                kind: MatchKind::Element,
                span: 0..self.doc.input.len() as u32,
                outer_end: self.doc.input.len() as u32,
                attr: None,
            },
            NodeKind::Text | NodeKind::Comment => MatchRecord {
                node,
                kind: MatchKind::Text,
                span: self.doc.node(node).span(),
                outer_end: self.doc.node(node).outer_end(),
                attr: None,
            },
        };
        let mutation = self.mutation.borrow();
        let cache = if mutation.is_active() && !mutation.is_detached(node) {
            Rc::new(QueryCache::with_detached(
                mutation
                    .detached
                    .clone()
                    .expect("active mutation has a detached mask"),
            ))
        } else if mutation.is_active() {
            Rc::new(QueryCache::root())
        } else {
            Rc::clone(&self.cache)
        };
        drop(mutation);
        Self {
            doc: Rc::clone(&self.doc),
            roots: vec![node],
            items: vec![Item::Record(record)],
            cache,
            mutation: Rc::clone(&self.mutation),
        }
    }

    /// Removes every element result and its subtree from the document, like
    /// parsel's `Selector.drop` / `SelectorList.drop`.
    pub fn drop(&self) -> Result<(), DropError> {
        for item in &self.items {
            let record = match item {
                Item::Text(_) => return Err(DropError::PseudoElement),
                Item::Record(record) => record,
            };
            if record.kind != MatchKind::Element {
                return Err(DropError::PseudoElement);
            }
            let node = self.doc.node(record.node);
            if record.node == NodeId::ROOT || node.parent() == NodeId::ROOT {
                return Err(DropError::Root);
            }
            let mut mutation = self.mutation.borrow_mut();
            if mutation
                .root_mask
                .as_ref()
                .is_some_and(|roots| roots.get(record.node))
            {
                return Err(DropError::Root);
            }
            mutation.mark_subtree(record.node, node.subtree_end());
        }
        Ok(())
    }

    fn extract_record<'s>(&'s self, record: &MatchRecord) -> Cow<'s, str> {
        if record.kind == MatchKind::Element && self.mutation.borrow().is_active() {
            return Cow::Owned(self.serialize_node(record.node));
        }
        extract(&self.doc, record)
    }

    fn record_text<'s>(&'s self, record: &MatchRecord) -> Option<Cow<'s, str>> {
        match record.kind {
            MatchKind::Element => Some(Cow::Owned(self.text_content(record.node))),
            MatchKind::Text => Some(self.doc.text(record.node)),
            MatchKind::Attr => None,
        }
    }

    fn text_content(&self, node: NodeId) -> String {
        let mutation = self.mutation.borrow();
        if !mutation.is_active() {
            return crate::access::text_content(&self.doc, node);
        }
        let current = self.doc.node(node);
        if current.is_text() {
            return self.doc.text(node).into_owned();
        }
        let root_detached = mutation.is_detached(node);
        let mut out = String::new();
        for index in node.get()..current.subtree_end().get() {
            let child = NodeId::new(index);
            if !root_detached && mutation.is_detached(child) {
                continue;
            }
            if self.doc.node(child).is_text() {
                out.push_str(&self.doc.text(child));
            }
        }
        out
    }

    /// Source bytes of `node`, with every dropped descendant span excised.
    fn serialize_node(&self, node: NodeId) -> String {
        let current = self.doc.node(node);
        if !current.is_element() {
            return self.doc.text(node).into_owned();
        }
        let start = current.span().start as usize;
        let end = current.outer_end() as usize;
        if start >= end || end > self.doc.input.len() {
            return String::new();
        }
        let mutation = self.mutation.borrow();
        let mut ranges: Vec<Range<usize>> = mutation
            .roots
            .iter()
            .filter(|&&root| {
                root != node
                    && root.index() > node.index()
                    && root.index() < current.subtree_end().index()
            })
            .map(|&root| {
                let dropped = self.doc.node(root);
                dropped.span().start as usize..dropped.outer_end() as usize
            })
            .filter(|range| range.start >= start && range.end <= end && range.start < range.end)
            .collect();
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && range.start <= last.end
            {
                last.end = last.end.max(range.end);
                continue;
            }
            merged.push(range);
        }
        let mut out = Vec::with_capacity(end - start);
        let mut cursor = start;
        for range in merged {
            if range.start > cursor {
                out.extend_from_slice(&self.doc.input[cursor..range.start]);
            }
            cursor = cursor.max(range.end);
        }
        if cursor < end {
            out.extend_from_slice(&self.doc.input[cursor..end]);
        }
        String::from_utf8(out).expect("Document input is valid UTF-8")
    }
}

impl Selector<'static> {
    /// Parses an owned buffer and selects from its root: the bytes move into the
    /// document and the selector carries no lifetime.
    ///
    /// ```
    /// use simdsel::Selector;
    ///
    /// let body = b"<p>hi</p>".to_vec();
    /// let sel = Selector::from_vec(body)?;
    /// assert_eq!(sel.css("p::text")?.get(), Some("hi".into()));
    /// # Ok::<(), simdsel::Error>(())
    /// ```
    pub fn from_vec(input: Vec<u8>) -> Result<Self> {
        Ok(Self::new(Document::parse_owned(input)?))
    }

    /// [`Self::from_vec`] with explicit [`ParseOptions`].
    pub fn from_vec_with(input: Vec<u8>, options: ParseOptions) -> Result<Self> {
        Ok(Self::new(Document::parse_owned_with(input, options)?))
    }

    /// [`Selector::from_text`] for an owned string: it neither borrows nor
    /// copies, and no charset sniffing runs.
    pub fn from_string(text: String) -> Result<Self> {
        Self::from_vec_with(
            text.into_bytes(),
            ParseOptions {
                encoding: EncodingMode::Utf8,
                ..Default::default()
            },
        )
    }
}

impl<'a> From<Document<'a>> for Selector<'a> {
    fn from(doc: Document<'a>) -> Self {
        Self::new(doc)
    }
}

/// One match record for an element node.
fn element_record(doc: &Document<'_>, id: NodeId) -> MatchRecord {
    let node = doc.node(id);
    MatchRecord {
        node: id,
        kind: MatchKind::Element,
        span: node.span(),
        outer_end: node.outer_end(),
        attr: None,
    }
}

/// The record a document selector starts with: the root element, or the
/// document node when the parse produced no element.
fn document_record(doc: &Document<'_>) -> MatchRecord {
    match root_element(doc) {
        Some(id) => element_record(doc, id),
        None => MatchRecord {
            node: NodeId::ROOT,
            kind: MatchKind::Element,
            span: 0..0,
            outer_end: 0,
            attr: None,
        },
    }
}

/// Python's `repr(float)`, which is what parsel stringifies XPath numbers with.
fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    format!("{value:?}")
}

/// Attributes of one element match record, deduplicated first-wins.  `None` for
/// text and attribute records.  Names are lowercased like parsel/lxml: HTML
/// attribute names are case-insensitive.
pub(crate) fn record_attrib(
    doc: &Document<'_>,
    record: &MatchRecord,
) -> Option<Vec<(String, String)>> {
    if record.kind != MatchKind::Element {
        return None;
    }
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for attr in crate::access::attr_range(doc, record.node) {
        let name = crate::access::attr_name(doc, attr);
        if seen
            .iter()
            .any(|s| s.eq_ignore_ascii_case(std::str::from_utf8(name).unwrap_or("")))
        {
            continue;
        }
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        seen.push(name.clone());
        out.push((name, crate::access::attr_value(doc, attr).into_owned()));
    }
    Some(out)
}
