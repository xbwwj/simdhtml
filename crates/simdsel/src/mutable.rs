//! Mutable logical tree for the bs4 facade.
//!
//! The tape is immutable; this module keeps a logical tree of owned nodes and
//! rebuilds a preorder `Document` snapshot on demand.  Queries then run through
//! the normal CSS evaluator, so selector semantics are shared with parsel.

use std::borrow::Cow;
use std::fmt;
use std::rc::Rc;

use rustc_hash::FxHashMap;
use simdhtml::character_reference::decode_character_references;
use simdhtml::document::Document;
use simdhtml::document::attr::AttrTable;
use simdhtml::document::id::{NodeId, TagId};
use simdhtml::document::namespace::Namespace;
use simdhtml::document::node::NodeKind;
use simdhtml::document::tag::TagTable;
use simdhtml::document::tape::{NodeSpec, NodeTape};
use simdhtml::tag_code::code_of;
use simdhtml::tokenizer::{AttrQuote, TagKind, TagToken};

use crate::css::cache::QueryCache;
use crate::css::parser::parse_selector;
use crate::css::select::select_within_cache;
use crate::record::{MatchKind, MatchRecord};

/// Stable node identity inside a [`Tree`]; never reused.
pub type NodeKey = u32;

/// A mutable node kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutKind {
    Document,
    Element,
    Text,
    Comment,
}

/// Comment-like node subtype.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommentKind {
    Comment,
    Cdata,
    ProcessingInstruction,
    Declaration,
    Doctype,
}

/// A mutation error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TreeError {
    /// Inserting a node into its own subtree.
    Cycle,
    /// The operation needs an element.
    NotElement,
    /// The operation needs a text/comment node.
    NotText,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cycle => f.write_str("cannot insert a node into its own subtree"),
            Self::NotElement => f.write_str("operation requires an element node"),
            Self::NotText => f.write_str("operation requires a text or comment node"),
        }
    }
}

impl std::error::Error for TreeError {}

#[derive(Clone, Debug)]
struct MutNode {
    kind: MutKind,
    parent: Option<NodeKey>,
    first_child: Option<NodeKey>,
    last_child: Option<NodeKey>,
    prev: Option<NodeKey>,
    next: Option<NodeKey>,
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    comment: CommentKind,
    ns: Namespace,
    destroyed: bool,
    detached: bool,
}

impl MutNode {
    fn new(kind: MutKind) -> Self {
        Self {
            kind,
            parent: None,
            first_child: None,
            last_child: None,
            prev: None,
            next: None,
            name: String::new(),
            attrs: Vec::new(),
            text: String::new(),
            comment: CommentKind::Comment,
            ns: Namespace::HTML,
            destroyed: false,
            detached: false,
        }
    }
}

struct Snapshot {
    doc: Document<'static>,
    keys: Vec<NodeKey>,
    ids: FxHashMap<NodeKey, NodeId>,
    cache: QueryCache,
}

/// A mutable HTML tree with stable node keys.
pub struct Tree {
    nodes: Vec<MutNode>,
    root: NodeKey,
    epoch: u64,
    snapshots: FxHashMap<NodeKey, Rc<Snapshot>>,
}

impl Tree {
    /// Materializes a parsed document into a mutable logical tree.
    pub fn from_document(doc: Document<'static>) -> Self {
        let n = doc.nodes.len();
        let mut nodes: Vec<MutNode> = Vec::with_capacity(n);
        for raw in 0..n {
            let id = NodeId::new(raw as u32);
            let node = doc.node(id);
            let kind = match node.kind() {
                NodeKind::Document => MutKind::Document,
                NodeKind::Element => MutKind::Element,
                NodeKind::Text => MutKind::Text,
                NodeKind::Comment => MutKind::Comment,
            };
            let mut item = MutNode::new(kind);
            item.parent = (node.parent() != NodeId::NONE).then_some(node.parent().get());
            item.first_child =
                (node.first_child() != NodeId::NONE).then_some(node.first_child().get());
            item.next = (node.next_sibling() != NodeId::NONE).then_some(node.next_sibling().get());
            item.ns = doc.nodes.namespace_of(id);
            if kind == MutKind::Element {
                let tag = node.tag_token();
                item.name = doc.tag_name_lower(tag).into_owned();
                for attr in doc.tags.token(tag).attr_range.clone() {
                    let start = doc.attrs.value_start[attr as usize] as usize;
                    let len = doc.attrs.value_len[attr as usize] as usize;
                    let raw = std::str::from_utf8(&doc.input[start..start + len])
                        .expect("Document input is valid UTF-8");
                    item.attrs.push((
                        doc.attr_name(attr).into_owned(),
                        decode_character_references(raw, true).into_owned(),
                    ));
                }
            } else if kind == MutKind::Text {
                item.text = doc.text(id).into_owned();
            } else if kind == MutKind::Comment {
                let (comment, text) = classify_comment(&doc, id);
                item.comment = comment;
                item.text = text;
            }
            nodes.push(item);
        }
        // Fill `prev` and `last_child` from the original links in two passes.
        let mut prev = vec![None; n];
        for (index, node) in nodes.iter().enumerate() {
            if let Some(next) = node.next {
                prev[next as usize] = Some(index as u32);
            }
        }
        for (index, node) in nodes.iter_mut().enumerate() {
            node.prev = prev[index];
        }
        let mut last_child = vec![None; n];
        for (index, node) in nodes.iter().enumerate() {
            if node.next.is_none()
                && let Some(parent) = node.parent
            {
                last_child[parent as usize] = Some(index as u32);
            }
        }
        for (index, node) in nodes.iter_mut().enumerate() {
            if node.first_child.is_some() {
                node.last_child = last_child[index];
            }
        }
        Self {
            nodes,
            root: 0,
            epoch: 0,
            snapshots: FxHashMap::default(),
        }
    }

    pub fn root(&self) -> NodeKey {
        self.root
    }

    #[inline]
    pub fn kind(&self, key: NodeKey) -> MutKind {
        self.nodes[key as usize].kind
    }

    #[inline]
    pub fn is_destroyed(&self, key: NodeKey) -> bool {
        self.nodes[key as usize].destroyed
    }

    #[inline]
    pub fn is_detached(&self, key: NodeKey) -> bool {
        self.nodes[key as usize].detached
    }

    pub fn name(&self, key: NodeKey) -> Option<&str> {
        let node = &self.nodes[key as usize];
        (node.kind == MutKind::Element).then_some(node.name.as_str())
    }

    pub fn attrs(&self, key: NodeKey) -> &[(String, String)] {
        &self.nodes[key as usize].attrs
    }

    pub fn text(&self, key: NodeKey) -> &str {
        &self.nodes[key as usize].text
    }

    pub fn comment_kind(&self, key: NodeKey) -> CommentKind {
        self.nodes[key as usize].comment
    }

    pub fn parent(&self, key: NodeKey) -> Option<NodeKey> {
        let node = &self.nodes[key as usize];
        if node.detached { None } else { node.parent }
    }

    pub fn first_child(&self, key: NodeKey) -> Option<NodeKey> {
        self.nodes[key as usize].first_child
    }

    pub fn next_sibling(&self, key: NodeKey) -> Option<NodeKey> {
        let node = &self.nodes[key as usize];
        if node.detached { None } else { node.next }
    }

    pub fn prev_sibling(&self, key: NodeKey) -> Option<NodeKey> {
        let node = &self.nodes[key as usize];
        if node.detached { None } else { node.prev }
    }

    pub fn children(&self, key: NodeKey) -> Vec<NodeKey> {
        let mut out = Vec::new();
        let mut child = self.nodes[key as usize].first_child;
        while let Some(current) = child {
            out.push(current);
            child = self.nodes[current as usize].next;
        }
        out
    }

    pub fn text_content(&self, key: NodeKey) -> String {
        let mut out = String::new();
        self.collect_text(key, &mut out);
        out
    }

    fn collect_text(&self, key: NodeKey, out: &mut String) {
        let node = &self.nodes[key as usize];
        if node.destroyed {
            return;
        }
        if node.kind == MutKind::Text {
            out.push_str(&node.text);
            return;
        }
        let mut child = node.first_child;
        while let Some(current) = child {
            self.collect_text(current, out);
            child = self.nodes[current as usize].next;
        }
    }

    pub fn serialize(&self, key: NodeKey) -> String {
        let mut out = String::new();
        self.write_node(key, &mut out);
        out
    }

    fn write_node(&self, key: NodeKey, out: &mut String) {
        let node = &self.nodes[key as usize];
        if node.destroyed {
            return;
        }
        match node.kind {
            MutKind::Document => {
                let mut child = node.first_child;
                while let Some(current) = child {
                    self.write_node(current, out);
                    child = self.nodes[current as usize].next;
                }
            }
            MutKind::Text => {
                if self
                    .parent(key)
                    .is_some_and(|parent| self.nodes[parent as usize].kind == MutKind::Element)
                    && self
                        .parent(key)
                        .map(|parent| self.nodes[parent as usize].name.as_str())
                        .is_some_and(|name| matches!(name, "script" | "style"))
                {
                    out.push_str(&node.text);
                } else {
                    escape_text(&node.text, out);
                }
            }
            MutKind::Comment => match node.comment {
                CommentKind::Comment => {
                    out.push_str("<!--");
                    out.push_str(&node.text);
                    out.push_str("-->");
                }
                CommentKind::Cdata => {
                    out.push_str("<![CDATA[");
                    out.push_str(&node.text);
                    out.push_str("]]>");
                }
                CommentKind::ProcessingInstruction => {
                    out.push_str("<?");
                    out.push_str(&node.text);
                    out.push('>');
                }
                CommentKind::Declaration => {
                    out.push_str("<!");
                    out.push_str(&node.text);
                    out.push('>');
                }
                CommentKind::Doctype => {
                    out.push_str("<!DOCTYPE ");
                    out.push_str(&node.text);
                    out.push('>');
                }
            },
            MutKind::Element => {
                out.push('<');
                out.push_str(&node.name);
                let mut attrs: Vec<&(String, String)> = node.attrs.iter().collect();
                attrs.sort_by(|a, b| a.0.cmp(&b.0));
                for (name, value) in attrs {
                    out.push(' ');
                    out.push_str(name);
                    out.push_str("=\"");
                    escape_attr(value, out);
                    out.push('"');
                }
                if is_void(&node.name) {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    let mut child = node.first_child;
                    while let Some(current) = child {
                        self.write_node(current, out);
                        child = self.nodes[current as usize].next;
                    }
                    out.push_str("</");
                    out.push_str(&node.name);
                    out.push('>');
                }
            }
        }
    }

    pub fn set_attr(&mut self, key: NodeKey, name: &str, value: &str) -> Result<(), TreeError> {
        let node = &mut self.nodes[key as usize];
        if node.kind != MutKind::Element {
            return Err(TreeError::NotElement);
        }
        let name = name.to_ascii_lowercase();
        if let Some(pair) = node
            .attrs
            .iter_mut()
            .find(|(candidate, _)| *candidate == name)
        {
            pair.1 = value.to_string();
        } else {
            node.attrs.push((name, value.to_string()));
        }
        self.touch();
        Ok(())
    }

    pub fn del_attr(&mut self, key: NodeKey, name: &str) -> Result<(), TreeError> {
        let node = &mut self.nodes[key as usize];
        if node.kind != MutKind::Element {
            return Err(TreeError::NotElement);
        }
        let name = name.to_ascii_lowercase();
        node.attrs.retain(|(candidate, _)| *candidate != name);
        self.touch();
        Ok(())
    }

    pub fn set_name(&mut self, key: NodeKey, name: &str) -> Result<(), TreeError> {
        let node = &mut self.nodes[key as usize];
        if node.kind != MutKind::Element {
            return Err(TreeError::NotElement);
        }
        node.name = name.to_ascii_lowercase();
        self.touch();
        Ok(())
    }

    pub fn set_text(&mut self, key: NodeKey, text: &str) -> Result<(), TreeError> {
        let node = &mut self.nodes[key as usize];
        if node.kind != MutKind::Text && node.kind != MutKind::Comment {
            return Err(TreeError::NotText);
        }
        node.text = text.to_string();
        self.touch();
        Ok(())
    }

    pub fn new_element(&mut self, name: &str) -> NodeKey {
        let mut node = MutNode::new(MutKind::Element);
        node.name = name.to_ascii_lowercase();
        let key = self.nodes.len() as NodeKey;
        self.nodes.push(node);
        self.touch();
        key
    }

    pub fn new_text(&mut self, text: &str) -> NodeKey {
        let mut node = MutNode::new(MutKind::Text);
        node.text = text.to_string();
        let key = self.nodes.len() as NodeKey;
        self.nodes.push(node);
        self.touch();
        key
    }

    pub fn clone_node(&mut self, key: NodeKey, deep: bool) -> NodeKey {
        let source = &self.nodes[key as usize];
        let mut node = MutNode::new(source.kind);
        node.name = source.name.clone();
        node.attrs = source.attrs.clone();
        node.text = source.text.clone();
        node.comment = source.comment;
        node.ns = source.ns;
        let new_key = self.nodes.len() as NodeKey;
        self.nodes.push(node);
        if deep {
            let children = self.children(key);
            for child in children {
                let cloned = self.clone_node(child, true);
                let _ = self.append(new_key, cloned);
            }
        }
        self.touch();
        new_key
    }

    pub fn new_comment(&mut self, text: &str, kind: CommentKind) -> NodeKey {
        let mut node = MutNode::new(MutKind::Comment);
        node.text = text.to_string();
        node.comment = kind;
        let key = self.nodes.len() as NodeKey;
        self.nodes.push(node);
        self.touch();
        key
    }

    pub fn append(&mut self, parent: NodeKey, child: NodeKey) -> Result<(), TreeError> {
        self.insert_at(parent, None, child)
    }

    pub fn insert_before(&mut self, sibling: NodeKey, child: NodeKey) -> Result<(), TreeError> {
        let parent = self.nodes[sibling as usize]
            .parent
            .ok_or(TreeError::NotElement)?;
        self.insert_at(parent, Some(sibling), child)
    }

    pub fn insert_after(&mut self, sibling: NodeKey, child: NodeKey) -> Result<(), TreeError> {
        let parent = self.nodes[sibling as usize]
            .parent
            .ok_or(TreeError::NotElement)?;
        let next = self.nodes[sibling as usize].next;
        self.insert_at(parent, next, child)
    }

    fn insert_at(
        &mut self,
        parent: NodeKey,
        before: Option<NodeKey>,
        child: NodeKey,
    ) -> Result<(), TreeError> {
        if self.nodes[parent as usize].kind != MutKind::Element
            && self.nodes[parent as usize].kind != MutKind::Document
        {
            return Err(TreeError::NotElement);
        }
        if parent == child || self.is_ancestor(child, parent) {
            return Err(TreeError::Cycle);
        }
        self.unlink(child);
        self.nodes[child as usize].detached = false;
        self.nodes[child as usize].destroyed = false;
        let prev = match before {
            Some(next) => self.nodes[next as usize].prev,
            None => self.nodes[parent as usize].last_child,
        };
        let next = before;
        self.nodes[child as usize].parent = Some(parent);
        self.nodes[child as usize].prev = prev;
        self.nodes[child as usize].next = next;
        if let Some(prev) = prev {
            self.nodes[prev as usize].next = Some(child);
        } else {
            self.nodes[parent as usize].first_child = Some(child);
        }
        if let Some(next) = next {
            self.nodes[next as usize].prev = Some(child);
        } else {
            self.nodes[parent as usize].last_child = Some(child);
        }
        self.touch();
        Ok(())
    }

    fn is_ancestor(&self, ancestor: NodeKey, mut node: NodeKey) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.nodes[node as usize].parent {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn unlink(&mut self, key: NodeKey) {
        let (parent, prev, next) = {
            let node = &self.nodes[key as usize];
            (node.parent, node.prev, node.next)
        };
        if let Some(prev) = prev {
            self.nodes[prev as usize].next = next;
        } else if let Some(parent) = parent {
            self.nodes[parent as usize].first_child = next;
        }
        if let Some(next) = next {
            self.nodes[next as usize].prev = prev;
        } else if let Some(parent) = parent {
            self.nodes[parent as usize].last_child = prev;
        }
        let node = &mut self.nodes[key as usize];
        node.parent = None;
        node.prev = None;
        node.next = None;
        node.detached = true;
    }

    pub fn detach(&mut self, key: NodeKey) -> Result<(), TreeError> {
        if self.nodes[key as usize].parent.is_none() {
            return Err(TreeError::NotElement);
        }
        self.unlink(key);
        self.touch();
        Ok(())
    }

    pub fn decompose(&mut self, key: NodeKey) -> Result<(), TreeError> {
        if key == self.root {
            return Err(TreeError::NotElement);
        }
        if self.nodes[key as usize].parent.is_some() {
            self.unlink(key);
        }
        self.nodes[key as usize].destroyed = true;
        self.nodes[key as usize].detached = true;
        self.touch();
        Ok(())
    }

    pub fn clear(&mut self, key: NodeKey) {
        let mut child = self.nodes[key as usize].first_child;
        while let Some(current) = child {
            let next = self.nodes[current as usize].next;
            self.nodes[current as usize].destroyed = true;
            self.nodes[current as usize].parent = None;
            self.nodes[current as usize].prev = None;
            self.nodes[current as usize].next = None;
            child = next;
        }
        self.nodes[key as usize].first_child = None;
        self.nodes[key as usize].last_child = None;
        self.touch();
    }

    pub fn set_string(&mut self, key: NodeKey, text: &str) -> Result<(), TreeError> {
        if self.nodes[key as usize].kind != MutKind::Element {
            return Err(TreeError::NotElement);
        }
        self.clear(key);
        let text = self.new_text(text);
        self.append(key, text)?;
        Ok(())
    }

    pub fn query(&mut self, root: NodeKey, query: &str) -> crate::error::Result<Vec<MatchRecord>> {
        if self.nodes[root as usize].destroyed {
            return Ok(Vec::new());
        }
        let parsed = parse_selector(query)?;
        let snapshot = self.snapshot(root);
        let roots = if root == self.root {
            vec![NodeId::ROOT]
        } else {
            vec![snapshot.ids[&root]]
        };
        select_within_cache(&snapshot.doc, &parsed, &roots, &snapshot.cache)
    }

    pub fn query_keys(&mut self, root: NodeKey, query: &str) -> crate::error::Result<Vec<NodeKey>> {
        let snapshot = self.snapshot(root);
        let records = self.query(root, query)?;
        Ok(records
            .into_iter()
            .filter(|record| record.kind != MatchKind::Attr)
            .map(|record| snapshot.keys[record.node.index()])
            .collect())
    }

    fn snapshot(&mut self, root: NodeKey) -> Rc<Snapshot> {
        if let Some(snapshot) = self.snapshots.get(&root) {
            return Rc::clone(snapshot);
        }
        let snapshot = Rc::new(self.build_snapshot(root));
        self.snapshots.insert(root, Rc::clone(&snapshot));
        snapshot
    }

    fn build_snapshot(&self, root: NodeKey) -> Snapshot {
        let mut input = Vec::new();
        let mut tape = NodeTape::default();
        let mut tags = TagTable::default();
        let mut attrs = AttrTable::default();
        let mut keys = Vec::new();
        let mut ids = FxHashMap::default();

        let doc_id = tape.push_spec(NodeSpec {
            kind: NodeKind::Document,
            ns: Namespace::HTML,
            parent: NodeId::NONE,
            span: 0..0,
            tag_token: TagId::NONE,
            outer_end: 0,
            raw_text: false,
            doctype: false,
        });
        keys.push(self.root);
        ids.insert(self.root, doc_id);

        let children = if root == self.root {
            self.children(root)
        } else {
            vec![root]
        };
        let mut first = NodeId::NONE;
        let mut last = NodeId::NONE;
        for child in children {
            if self.nodes[child as usize].destroyed {
                continue;
            }
            let id = self.emit(
                child, doc_id, &mut input, &mut tape, &mut tags, &mut attrs, &mut keys, &mut ids,
            );
            if first == NodeId::NONE {
                first = id;
            } else {
                tape.set_next_sibling(last, id);
            }
            last = id;
        }
        tape.set_first_child(doc_id, first);
        tape.set_subtree_end(doc_id, NodeId::new(tape.len() as u32));
        tape.set_outer_end(doc_id, input.len() as u32);

        tags.source_count = tags.tokens.len() as u32;
        tags.implied_names = Vec::new();
        tags.name_override = vec![0; tags.tokens.len()];
        attrs.name_override = vec![0; attrs.tag.len()];
        let doc = Document::from_parts(Cow::Owned(input), tape, tags, attrs);
        Snapshot {
            doc,
            keys,
            ids,
            cache: QueryCache::root(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &self,
        key: NodeKey,
        parent: NodeId,
        input: &mut Vec<u8>,
        tape: &mut NodeTape,
        tags: &mut TagTable,
        attrs: &mut AttrTable,
        keys: &mut Vec<NodeKey>,
        ids: &mut FxHashMap<NodeKey, NodeId>,
    ) -> NodeId {
        let node = &self.nodes[key as usize];
        if node.destroyed {
            return NodeId::NONE;
        }
        match node.kind {
            MutKind::Element => {
                let tag_id = TagId::new(tags.tokens.len() as u32);
                let name_start = input.len() as u32;
                input.extend_from_slice(node.name.as_bytes());
                let name_len = node.name.len().min(u16::MAX as usize) as u16;
                let attr_start = attrs.tag.len() as u32;
                for (name, value) in &node.attrs {
                    let name_start = input.len() as u32;
                    input.extend_from_slice(name.as_bytes());
                    let name_len = name.len().min(u16::MAX as usize) as u16;
                    let value_start = input.len() as u32;
                    append_escaped_attr(value, input);
                    let value_len = input.len() as u32 - value_start;
                    attrs.tag.push(tag_id);
                    attrs.name_start.push(name_start);
                    attrs.name_len.push(name_len);
                    attrs.value_start.push(value_start);
                    attrs.value_len.push(value_len);
                    attrs.quote.push(AttrQuote::DoubleQuoted);
                }
                let attr_end = attrs.tag.len() as u32;
                tags.tokens.push(TagToken {
                    span: name_start..(name_start + name_len as u32),
                    kind: TagKind::Start,
                    attr_range: attr_start..attr_end,
                    self_closing: false,
                });
                tags.element.push(NodeId::NONE);
                tags.name_start.push(name_start);
                tags.name_len.push(name_len);
                tags.code.push(code_of(node.name.as_bytes()));
                let id = tape.push_spec(NodeSpec {
                    kind: NodeKind::Element,
                    ns: node.ns,
                    parent,
                    span: 0..0,
                    tag_token: tag_id,
                    outer_end: 0,
                    raw_text: false,
                    doctype: false,
                });
                tags.element[tag_id.index()] = id;
                keys.push(key);
                ids.insert(key, id);
                let mut child = node.first_child;
                let mut first = NodeId::NONE;
                let mut last = NodeId::NONE;
                while let Some(current) = child {
                    let child_id = self.emit(current, id, input, tape, tags, attrs, keys, ids);
                    if child_id != NodeId::NONE {
                        if first == NodeId::NONE {
                            first = child_id;
                        } else {
                            tape.set_next_sibling(last, child_id);
                        }
                        last = child_id;
                    }
                    child = self.nodes[current as usize].next;
                }
                tape.set_first_child(id, first);
                tape.set_subtree_end(id, NodeId::new(tape.len() as u32));
                id
            }
            MutKind::Text | MutKind::Comment => {
                let start = input.len() as u32;
                input.extend_from_slice(node.text.as_bytes());
                let end = input.len() as u32;
                let kind = if node.kind == MutKind::Text {
                    NodeKind::Text
                } else {
                    NodeKind::Comment
                };
                let id = tape.push_spec(NodeSpec {
                    kind,
                    ns: Namespace::HTML,
                    parent,
                    span: start..end,
                    tag_token: TagId::NONE,
                    outer_end: end,
                    raw_text: true,
                    doctype: false,
                });
                keys.push(key);
                ids.insert(key, id);
                id
            }
            MutKind::Document => NodeId::NONE,
        }
    }

    fn touch(&mut self) {
        self.epoch += 1;
        self.snapshots.clear();
    }
}

fn classify_comment(doc: &Document<'_>, id: NodeId) -> (CommentKind, String) {
    let node = doc.node(id);
    let span = node.span();
    let raw = &doc.input[span.start as usize..span.end as usize];
    let text = |start: usize, end: usize| {
        std::str::from_utf8(&raw[start.min(raw.len())..end.min(raw.len())])
            .unwrap_or_default()
            .to_string()
    };
    if node.is_doctype()
        || raw
            .get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"<!doctype"))
    {
        let mut body = text(9, raw.len());
        body = body.trim_start().to_string();
        if body.ends_with('>') {
            body.pop();
        }
        return (CommentKind::Doctype, body.trim_end().to_string());
    }
    if raw.starts_with(b"<!--") {
        let end = if raw.ends_with(b"-->") {
            raw.len() - 3
        } else {
            raw.len()
        };
        return (CommentKind::Comment, text(4, end));
    }
    if raw.starts_with(b"<![CDATA[") {
        let end = if raw.ends_with(b"]]>") {
            raw.len() - 3
        } else {
            raw.len()
        };
        return (CommentKind::Cdata, text(9, end));
    }
    if raw.starts_with(b"[CDATA[") {
        let end = if raw.ends_with(b"]]") {
            raw.len() - 2
        } else {
            raw.len()
        };
        return (CommentKind::Cdata, text(7, end));
    }
    if raw.starts_with(b"<?") {
        let end = if raw.ends_with(b">") {
            raw.len() - 1
        } else {
            raw.len()
        };
        return (CommentKind::ProcessingInstruction, text(2, end));
    }
    if raw.starts_with(b"<!") {
        let end = if raw.ends_with(b">") {
            raw.len() - 1
        } else {
            raw.len()
        };
        return (CommentKind::Comment, text(2, end));
    }
    (CommentKind::Comment, doc.text(id).into_owned())
}

fn append_escaped_attr(value: &str, out: &mut Vec<u8>) {
    for byte in value.bytes() {
        if byte == b'&' {
            out.extend_from_slice(b"&amp;");
        } else {
            out.push(byte);
        }
    }
}

fn escape_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            ch => out.push(ch),
        }
    }
}

fn escape_attr(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            ch => out.push(ch),
        }
    }
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}
