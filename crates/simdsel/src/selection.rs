//! Result sets and node handles.

use std::borrow::Cow;

use simdhtml::document::node::NodeKind;
use simdhtml::document::{Document as RawDocument, NONE, ROOT};

use crate::css::ast::SelectorList;
use crate::css::projection::{Count, Projection};
use crate::css::select::{project, select_within_cache};
use crate::document::Document;
use crate::dom;
use crate::error::{DropError, Result};
use crate::record::{MatchKind, MatchRecord};
use crate::xpath::XPath;
use crate::xpath::value::{NodeRef, RefKind, Value};

/// One item in a [`Selection`].
#[derive(Clone, Debug)]
enum Item {
    Node(NodeRef),
    Text(String),
}

/// An ordered result set over one [`Document`].
///
/// Items follow document order. A `Selection` also serves as the query scope
/// for subsequent queries; see [`Select`](crate::prelude::Select) for the
/// scoping rules.
#[derive(Clone, Debug)]
pub struct Selection<'a> {
    doc: Document<'a>,
    items: Vec<Item>,
}

impl<'a> Selection<'a> {
    pub(crate) fn empty(doc: Document<'a>) -> Self {
        Self {
            doc,
            items: Vec::new(),
        }
    }

    pub(crate) fn from_records(doc: Document<'a>, records: Vec<MatchRecord>) -> Self {
        let items = records
            .into_iter()
            .map(|record| {
                Item::Node(match record.kind {
                    MatchKind::Element => NodeRef::element(record.node),
                    MatchKind::Text => NodeRef::text(record.node),
                    MatchKind::Attr => {
                        NodeRef::attribute(record.node, record.attr.expect("attr record"))
                    }
                })
            })
            .collect();
        Self { doc, items }
    }

    fn one(doc: Document<'a>, node: NodeRef) -> Self {
        Self {
            doc,
            items: vec![Item::Node(node)],
        }
    }

    /// The owning document.
    pub fn document(&self) -> &Document<'a> {
        &self.doc
    }

    /// The underlying simdhtml document.
    pub fn raw(&self) -> &RawDocument<'a> {
        self.doc.as_raw()
    }

    /// The result nodes, in document order.
    pub fn nodes(&self) -> impl Iterator<Item = NodeRef> + '_ {
        self.items.iter().filter_map(|item| match item {
            Item::Node(node) => Some(*node),
            Item::Text(_) => None,
        })
    }

    /// Iterate over the node items as handles.
    pub fn iter(&self) -> impl Iterator<Item = Node<'a>> + '_ {
        self.nodes().map(|node| Node::new(self.doc.clone(), node))
    }

    /// First node item, as a handle.
    pub fn first(&self) -> Option<Node<'a>> {
        self.nodes()
            .next()
            .map(|node| Node::new(self.doc.clone(), node))
    }

    /// Whether every item is a string (an XPath scalar or a text/attribute
    /// node), rather than an element.
    pub fn is_text(&self) -> bool {
        !self.items.is_empty()
            && self.items.iter().all(|item| match item {
                Item::Text(_) => true,
                Item::Node(node) => node.kind() != RefKind::Element,
            })
    }

    /// Number of items.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the selection is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// First item's serialized value.
    ///
    /// Elements return their original source slice; text and attribute nodes
    /// return their decoded string value; XPath scalars return their formatted
    /// value.
    pub fn get(&self) -> Option<Cow<'_, str>> {
        self.items.first().map(|item| self.item_value(item))
    }

    /// All items' serialized values.
    pub fn getall(&self) -> Vec<Cow<'_, str>> {
        self.items
            .iter()
            .map(|item| self.item_value(item))
            .collect()
    }

    /// First item's text content.
    pub fn text(&self) -> Option<Cow<'_, str>> {
        self.items.first().map(|item| self.item_text(item))
    }

    /// All items' text contents.
    pub fn texts(&self) -> Vec<Cow<'_, str>> {
        self.items.iter().map(|item| self.item_text(item)).collect()
    }

    /// Attributes of the first element item.
    pub fn attrib(&self) -> Option<Vec<(String, String)>> {
        match self.items.first()? {
            Item::Node(node) if node.kind() == RefKind::Element => {
                Some(node_attrib(self.raw(), node.node_id()))
            }
            _ => None,
        }
    }

    /// The node id of the first item, or `None` for a scalar string.
    pub fn node_id(&self) -> Option<u32> {
        match self.items.first()? {
            Item::Node(node) => Some(node.node_id()),
            Item::Text(_) => None,
        }
    }

    /// Whether `node` has been dropped from the document.
    pub fn is_detached(&self, node: u32) -> bool {
        self.doc.mutation().is_detached(node)
    }

    /// Split into one single-item selection per item.
    pub fn split(&self) -> Vec<Self> {
        self.items
            .iter()
            .map(|item| Self {
                doc: self.doc.clone(),
                items: vec![item.clone()],
            })
            .collect()
    }

    /// A one-node selection sharing this document.
    ///
    /// `node` must come from this document; a foreign reference or a forged id
    /// panics when the node is read.
    pub fn at(&self, node: NodeRef) -> Self {
        debug_assert!((node.node_id() as usize) < self.raw().nodes.len());
        Self::one(self.doc.clone(), node)
    }

    /// One single-node selection.
    ///
    /// The node keeps its document, so the selection is always internally
    /// consistent.
    pub fn from_node(node: Node<'a>) -> Self {
        Self::one(node.document().clone(), node.node_ref())
    }

    /// Remove every element item and its subtree from the document.
    pub fn drop(&self) -> Result<(), DropError> {
        for item in &self.items {
            let node = match item {
                Item::Text(_) => return Err(DropError::PseudoElement),
                Item::Node(node) => *node,
            };
            match node.kind() {
                RefKind::Element => {}
                RefKind::Document => return Err(DropError::Root),
                RefKind::Text | RefKind::Comment | RefKind::Attribute => {
                    return Err(DropError::PseudoElement);
                }
            }
            let raw = self.raw().node(node.node_id());
            if node.node_id() == ROOT || raw.parent() == ROOT {
                return Err(DropError::Root);
            }
            let mut mutation = self.doc.mutation_mut();
            if mutation
                .root_mask()
                .is_some_and(|roots| roots.contains(node.node_id() as usize))
            {
                return Err(DropError::Root);
            }
            mutation.mark_subtree(node.node_id(), raw.subtree_end());
        }
        Ok(())
    }

    /// Evaluate a CSS selector and project the result.
    pub fn css_as<'b, P: Projection>(&'b self, query: &str) -> Result<P::Output<'b>> {
        let parsed = crate::css::selector::compiled(query)?;
        project::<P>(&self.doc, &parsed, &self.roots())
    }

    /// Count CSS matches without materializing records.
    pub fn css_count(&self, query: &str) -> Result<usize> {
        if self.doc.mutation().is_active() {
            return Ok(<Self as crate::select::Select>::css(self, query)?.len());
        }
        self.css_as::<Count>(query)
    }

    pub(crate) fn roots(&self) -> Vec<u32> {
        let mut roots = Vec::new();
        for item in &self.items {
            if let Item::Node(node) = item {
                match node.kind() {
                    RefKind::Document => roots.push(ROOT),
                    RefKind::Element => roots.push(node.node_id()),
                    RefKind::Text | RefKind::Comment | RefKind::Attribute => {}
                }
            }
        }
        roots
    }

    pub(crate) fn css_inner(&self, parsed: &SelectorList) -> Result<Self> {
        let roots = self.roots();
        if roots.is_empty() {
            return Ok(Self::empty(self.doc.clone()));
        }
        let records = select_records(&self.doc, &roots, parsed)?;
        Ok(Self::from_records(self.doc.clone(), records))
    }

    pub(crate) fn xpath_inner(&self, expr: &str) -> Result<Self> {
        let contexts: Vec<NodeRef> = self
            .nodes()
            .filter(|node| matches!(node.kind(), RefKind::Element | RefKind::Document))
            .collect();
        xpath_within(self.doc.clone(), &contexts, expr)
    }

    fn item_value<'s>(&'s self, item: &'s Item) -> Cow<'s, str> {
        match item {
            Item::Node(node) => node_value(self.raw(), *node),
            Item::Text(text) => Cow::Borrowed(text),
        }
    }

    fn item_text<'s>(&'s self, item: &'s Item) -> Cow<'s, str> {
        match item {
            Item::Node(node) => node_text(&self.doc, *node),
            Item::Text(text) => Cow::Borrowed(text),
        }
    }
}

/// A handle to one node in a [`Document`].
///
/// Query the node's descendants with [`Select`](crate::prelude::Select), which
/// also covers selections and the document itself.
#[derive(Clone, Debug)]
pub struct Node<'a> {
    doc: Document<'a>,
    node: NodeRef,
}

impl<'a> Node<'a> {
    pub(crate) fn new(doc: Document<'a>, node: NodeRef) -> Self {
        Self { doc, node }
    }

    /// The owning document.
    pub fn document(&self) -> &Document<'a> {
        &self.doc
    }

    /// The node reference.
    pub fn node_ref(&self) -> NodeRef {
        self.node
    }

    /// The node's preorder id within the document.
    ///
    /// Ids stay stable when nodes are dropped and
    /// [`is_detached`](Self::is_detached) reports whether this one has been.
    pub fn node_id(&self) -> u32 {
        self.node.node_id()
    }

    /// What kind of node this is.
    pub fn kind(&self) -> RefKind {
        self.node.kind()
    }

    /// The lowercased element name, or `None` for non-elements.
    pub fn name(&self) -> Option<Cow<'_, str>> {
        (self.node.kind() == RefKind::Element).then(|| {
            self.doc
                .as_raw()
                .tag_name_lower(self.doc.as_raw().node(self.node.node_id()).tag_token())
        })
    }

    /// Attributes as ordered `(name, value)` pairs.
    pub fn attrs(&self) -> Vec<(String, String)> {
        if self.node.kind() == RefKind::Element {
            node_attrib(self.doc.as_raw(), self.node.node_id())
        } else {
            Vec::new()
        }
    }

    /// The first attribute named `name`.
    pub fn attr(&self, name: &str) -> Option<Cow<'_, str>> {
        if self.node.kind() != RefKind::Element {
            return None;
        }
        let attr = dom::find_attribute(self.doc.as_raw(), self.node.node_id(), name)?;
        Some(dom::attribute_value(self.doc.as_raw(), attr))
    }

    /// The node's own text: text nodes and attributes return their value;
    /// elements return their subtree text.
    pub fn text(&self) -> Cow<'_, str> {
        node_text(&self.doc, self.node)
    }

    /// Whether this node has been dropped from the document.
    pub fn is_detached(&self) -> bool {
        self.doc.mutation().is_detached(self.node.node_id())
    }

    /// Source HTML, with dropped subtrees excised.
    pub fn html(&self) -> String {
        node_html(&self.doc, self.node)
    }

    /// The parent node, unless this node or an ancestor has been dropped.
    pub fn parent(&self) -> Option<Node<'a>> {
        if self.doc.mutation().is_detached(self.node.node_id()) {
            return None;
        }
        let parent = self.doc.as_raw().node(self.node.node_id()).parent();
        (parent != NONE && parent != ROOT)
            .then(|| Node::new(self.doc.clone(), NodeRef::element(parent)))
    }

    /// First child node.
    pub fn first_child(&self) -> Option<Node<'a>> {
        let child = self.doc.as_raw().node(self.node.node_id()).first_child();
        (child != NONE).then(|| Node::new(self.doc.clone(), node_ref_of(self.doc.as_raw(), child)))
    }

    /// Next sibling node.
    pub fn next_sibling(&self) -> Option<Node<'a>> {
        if self.doc.mutation().is_detached(self.node.node_id()) {
            return None;
        }
        let next = self.doc.as_raw().node(self.node.node_id()).next_sibling();
        (next != NONE).then(|| Node::new(self.doc.clone(), node_ref_of(self.doc.as_raw(), next)))
    }

    /// Direct children in document order.
    pub fn children(&self) -> Vec<Node<'a>> {
        let raw = self.doc.as_raw();
        let mut out = Vec::new();
        let mut child = raw.node(self.node.node_id()).first_child();
        while child != NONE {
            out.push(Node::new(self.doc.clone(), node_ref_of(raw, child)));
            child = raw.node(child).next_sibling();
        }
        out
    }

    /// This node as a one-node selection.
    pub fn selection(&self) -> Selection<'a> {
        Selection::one(self.doc.clone(), self.node)
    }

    /// Evaluate a CSS selector inside this node and project the result.
    pub fn css_as<'b, P: Projection>(&'b self, query: &str) -> Result<P::Output<'b>> {
        let parsed = crate::css::selector::compiled(query)?;
        let (roots, len) = self.query_roots();
        project::<P>(&self.doc, &parsed, &roots[..len])
    }

    /// Count CSS matches inside this node without materializing records.
    pub fn css_count(&self, query: &str) -> Result<usize> {
        if self.doc.mutation().is_active() {
            return Ok(<Self as crate::select::Select>::css(self, query)?.len());
        }
        self.css_as::<Count>(query)
    }

    /// Remove this node and its subtree from the document.
    pub fn drop(&self) -> Result<(), DropError> {
        self.selection().drop()
    }

    /// Roots for queries scoped to this node: itself for an element, the
    /// document root for the document node, none for nodes without descendants.
    pub(crate) fn query_roots(&self) -> ([u32; 1], usize) {
        match self.node.kind() {
            RefKind::Document => ([ROOT], 1),
            RefKind::Element => ([self.node.node_id()], 1),
            _ => ([0], 0),
        }
    }

    pub(crate) fn xpath_inner(&self, expr: &str) -> Result<Selection<'a>> {
        match self.node.kind() {
            RefKind::Element | RefKind::Document => {
                xpath_within(self.doc.clone(), &[self.node], expr)
            }
            _ => Ok(Selection::empty(self.doc.clone())),
        }
    }
}

/// Evaluates `expr` at each context node and collects the items.
///
/// Nodes dropped from the document are skipped, unless the context itself is
/// dropped: a query inside a dropped subtree still sees that subtree.
pub(crate) fn xpath_within<'a>(
    doc: Document<'a>,
    contexts: &[NodeRef],
    expr: &str,
) -> Result<Selection<'a>> {
    let path = XPath::new(expr)?;
    let raw = doc.as_raw();
    let mutation = doc.mutation();
    let detached = if mutation.is_active()
        && !contexts
            .iter()
            .any(|context| mutation.is_detached(context.node_id()))
    {
        mutation.detached_mask()
    } else {
        None
    };

    let mut items = Vec::new();
    for &context in contexts {
        match path.eval_at(raw, context)? {
            Value::Nodes(nodes) => {
                for node in nodes {
                    if node.kind() == RefKind::Document {
                        continue;
                    }
                    if detached.is_some_and(|set| set.contains(node.node_id() as usize)) {
                        continue;
                    }
                    items.push(Item::Node(node));
                }
            }
            Value::Str(text) => items.push(Item::Text(text)),
            Value::Number(number) => items.push(Item::Text(format_number(number))),
            Value::Bool(value) => items.push(Item::Text(if value { "1" } else { "0" }.to_string())),
        }
    }
    drop(mutation);
    Ok(Selection { doc, items })
}

fn node_ref_of(raw: &RawDocument<'_>, id: u32) -> NodeRef {
    match raw.node(id).kind() {
        NodeKind::Element => NodeRef::element(id),
        NodeKind::Text => NodeRef::text(id),
        NodeKind::Comment => NodeRef::comment(id),
        NodeKind::Document => NodeRef::document(),
    }
}

fn node_value<'a>(raw: &'a RawDocument<'_>, node: NodeRef) -> Cow<'a, str> {
    match node.kind() {
        RefKind::Element => Cow::Borrowed(
            std::str::from_utf8(dom::outer_html(raw, node.node_id()))
                .expect("Document input is valid UTF-8"),
        ),
        RefKind::Text | RefKind::Attribute | RefKind::Document => node.string_value(raw),
        RefKind::Comment => Cow::Borrowed(
            std::str::from_utf8(dom::outer_html(raw, node.node_id()))
                .expect("Document input is valid UTF-8"),
        ),
    }
}

fn node_text<'a>(doc: &'a Document<'_>, node: NodeRef) -> Cow<'a, str> {
    match node.kind() {
        RefKind::Element => Cow::Owned(text_content(doc, node.node_id())),
        RefKind::Text | RefKind::Attribute | RefKind::Document | RefKind::Comment => {
            node.string_value(doc.as_raw())
        }
    }
}

fn text_content(doc: &Document<'_>, node: u32) -> String {
    let raw = doc.as_raw();
    let mutation = doc.mutation();
    if !mutation.is_active() {
        return dom::text_content(raw, node);
    }
    let current = raw.node(node);
    if current.is_text() {
        return raw.text(node).into_owned();
    }
    let root_detached = mutation.is_detached(node);
    let mut out = String::new();
    for child in node..current.subtree_end() {
        if !root_detached && mutation.is_detached(child) {
            continue;
        }
        if raw.node(child).is_text() {
            out.push_str(&raw.text(child));
        }
    }
    out
}

fn node_html(doc: &Document<'_>, node: NodeRef) -> String {
    if node.kind() == RefKind::Comment {
        let raw = doc.as_raw();
        let current = raw.node(node.node_id());
        let span = current.span();
        return std::str::from_utf8(&raw.input[span.start as usize..current.outer_end() as usize])
            .expect("Document input is valid UTF-8")
            .to_owned();
    }
    if node.kind() != RefKind::Element && node.kind() != RefKind::Document {
        return node.string_value(doc.as_raw()).into_owned();
    }
    let raw = doc.as_raw();
    let (start, end, subtree_end) = if node.kind() == RefKind::Document {
        (0, raw.input.len() as u32, raw.nodes.len() as u32)
    } else {
        let current = raw.node(node.node_id());
        (
            current.span().start,
            current.outer_end(),
            current.subtree_end(),
        )
    };
    if start >= end || end as usize > raw.input.len() {
        return String::new();
    }
    let mutation = doc.mutation();
    let mut ranges: Vec<std::ops::Range<usize>> = mutation
        .roots()
        .iter()
        .filter(|&&root| root != node.node_id() && root > node.node_id() && root < subtree_end)
        .map(|&root| {
            let dropped = raw.node(root);
            dropped.span().start as usize..dropped.outer_end() as usize
        })
        .filter(|range| range.start >= start as usize && range.end <= end as usize)
        .collect();
    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
            continue;
        }
        merged.push(range);
    }
    let mut out = Vec::with_capacity((end - start) as usize);
    let mut cursor = start as usize;
    for range in merged {
        if range.start > cursor {
            out.extend_from_slice(&raw.input[cursor..range.start]);
        }
        cursor = cursor.max(range.end);
    }
    out.extend_from_slice(&raw.input[cursor..end as usize]);
    String::from_utf8(out).expect("Document input is valid UTF-8")
}

fn node_attrib(raw: &RawDocument<'_>, id: u32) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for attr in dom::attribute_range(raw, id) {
        let name = dom::attribute_name(raw, attr);
        if seen
            .iter()
            .any(|s| s.eq_ignore_ascii_case(std::str::from_utf8(name).unwrap_or("")))
        {
            continue;
        }
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        seen.push(name.clone());
        out.push((name, dom::attribute_value(raw, attr).into_owned()));
    }
    out
}

pub(crate) fn select_records(
    doc: &Document<'_>,
    roots: &[u32],
    parsed: &SelectorList,
) -> Result<Vec<MatchRecord>> {
    let detached = doc.mutation_cache(roots);
    let cache = detached.as_ref().unwrap_or_else(|| doc.cache());
    let mut records = select_within_cache(doc.as_raw(), parsed, roots, cache)?;
    if let Some(detached) = cache.detached() {
        records.retain(|record| !detached.contains(record.node as usize));
    }
    Ok(records)
}

/// Python's `repr(float)`, which is what parsel stringifies XPath numbers with.
pub(crate) fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    format!("{value:?}")
}
