//! Node-sets and mask-based axes.
//!
//! A node-set is a sorted id list while it is small and a document-order mask
//! once it grows; attribute nodes are outside the preorder id space, so they
//! stay a sparse list. Every axis is a single pass over the tape — `subtree_end`
//! intervals for `descendant`, the parent column for `child`, the child links
//! for the sibling axes — so overlapping context nodes cost one scan instead of
//! one traversal each.
//!
//! PERF: the two representations exist because a mask costs O(nodes) to
//! allocate. Predicates evaluate relative paths once per candidate, and an
//! O(nodes) allocation per candidate dominates the query; a sorted list keeps
//! those paths proportional to the subtree they touch.

use simdhtml::document::node::NodeKind;
use simdhtml::document::{Document, NONE, ROOT};

use crate::bitset::BitSet;
use crate::dom::{attribute_name, attribute_range};
use crate::simd::{kind_mask, name_mask, tag_code_mask};

use super::ast::{Axis, BinOp, Expr, Func, NodeTest, Path, Step};
use super::eval::{name_eq, outside_root, text_continuation};
use super::value::{NodeRef, RefKind};

/// Above this many nodes a set becomes a mask.
const SMALL_MAX: usize = 256;

/// A node-set under evaluation, in document order.
#[derive(Clone)]
pub(super) struct Set {
    n: usize,
    nodes: Nodes,
    attrs: Vec<NodeRef>,
}

#[derive(Clone)]
enum Nodes {
    Small(Vec<u32>),
    Mask(BitSet),
}

impl Set {
    pub(super) fn new(n: usize) -> Self {
        Self {
            n,
            nodes: Nodes::Small(Vec::new()),
            attrs: Vec::new(),
        }
    }

    /// Wraps a mask, as a sorted list while it stays small.
    fn from_mask(n: usize, mask: BitSet) -> Self {
        if mask.count() > SMALL_MAX {
            return Self::without_attrs(n, mask);
        }
        let mut set = Self::new(n);
        mask.iter().for_each(|id| {
            set.insert_id(id as u32);
        });
        set
    }

    pub(super) fn single(n: usize, node: NodeRef) -> Self {
        let mut set = Self::new(n);
        set.insert(node);
        set
    }

    pub(super) fn from_nodes(n: usize, nodes: impl IntoIterator<Item = NodeRef>) -> Self {
        let mut set = Self::new(n);
        for node in nodes {
            set.insert(node);
        }
        set
    }

    pub(super) fn insert(&mut self, node: NodeRef) {
        if node.kind() == RefKind::Attribute {
            // PERF: duplicates are dropped when the set is read; checking every
            // insertion would be quadratic over an attribute axis.
            self.attrs.push(node);
        } else {
            self.insert_id(node.node_id());
        }
    }

    /// Inserts a preorder node; returns whether the set changed.
    pub(super) fn insert_id(&mut self, id: u32) -> bool {
        match &mut self.nodes {
            Nodes::Small(ids) => match ids.binary_search(&id) {
                Ok(_) => false,
                Err(at) => {
                    ids.insert(at, id);
                    if ids.len() > SMALL_MAX {
                        let mask = mask_of(ids, self.n);
                        self.nodes = Nodes::Mask(mask);
                    }
                    true
                }
            },
            Nodes::Mask(mask) => mask.insert(id as usize),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.node_len() + self.attrs.len()
    }

    fn node_len(&self) -> usize {
        match &self.nodes {
            Nodes::Small(ids) => ids.len(),
            Nodes::Mask(mask) => mask.count(),
        }
    }

    pub(super) fn contains_id(&self, id: u32) -> bool {
        match &self.nodes {
            Nodes::Small(ids) => ids.binary_search(&id).is_ok(),
            Nodes::Mask(mask) => mask.contains(id as usize),
        }
    }

    /// Keeps the elements in `mask`.
    ///
    /// Attribute nodes are dropped: the masks this is used with are built from
    /// element predicates, and an attribute's attribute axis is empty.
    pub(super) fn restrict(&mut self, mask: &BitSet) {
        match &mut self.nodes {
            Nodes::Small(ids) => ids.retain(|&id| mask.contains(id as usize)),
            Nodes::Mask(nodes) => {
                nodes.intersect(mask);
            }
        }
        self.attrs.clear();
    }

    /// Drops the nodes `keep` rejects.
    pub(super) fn retain(&mut self, doc: &Document<'_>, mut keep: impl FnMut(NodeRef) -> bool) {
        match &mut self.nodes {
            Nodes::Small(ids) => ids.retain(|&id| keep(ref_of(doc, id))),
            Nodes::Mask(mask) => {
                let dropped: Vec<u32> = mask
                    .iter()
                    .map(|id| id as u32)
                    .filter(|&id| !keep(ref_of(doc, id)))
                    .collect();
                for id in dropped {
                    mask.remove(id as usize);
                }
            }
        }
        self.attrs.retain(|node| keep(*node));
    }

    /// Visits the preorder ids in ascending order.
    pub(super) fn for_each_id(&self, mut f: impl FnMut(u32)) {
        match &self.nodes {
            Nodes::Small(ids) => ids.iter().copied().for_each(&mut f),
            Nodes::Mask(mask) => mask.iter().for_each(|id| f(id as u32)),
        }
    }

    /// The first node in document order, attributes included.
    pub(super) fn first(&self, doc: &Document<'_>) -> Option<NodeRef> {
        let node = match &self.nodes {
            Nodes::Small(ids) => ids.first().map(|&id| ref_of(doc, id)),
            Nodes::Mask(mask) => mask.iter().next().map(|id| ref_of(doc, id as u32)),
        };
        let attr = self
            .attrs
            .iter()
            .min_by_key(|node| node.order_key())
            .copied();
        match (node, attr) {
            (Some(node), Some(attr)) => Some(if attr.order_key() < node.order_key() {
                attr
            } else {
                node
            }),
            (node, attr) => node.or(attr),
        }
    }

    /// Visits the nodes in document order, attributes right after their element.
    pub(super) fn for_each_node(&self, doc: &Document<'_>, mut f: impl FnMut(NodeRef)) {
        let mut attrs = self.attrs.clone();
        attrs.sort_unstable_by_key(|node| node.order_key());
        attrs.dedup();
        let mut attrs = attrs.into_iter().peekable();
        self.for_each_id(|id| {
            while attrs.peek().is_some_and(|node| node.node_id() < id) {
                f(attrs.next().expect("peeked"));
            }
            f(ref_of(doc, id));
            while attrs.peek().is_some_and(|node| node.node_id() == id) {
                f(attrs.next().expect("peeked"));
            }
        });
        attrs.for_each(&mut f);
    }

    /// The set in document order, attributes right after their element.
    pub(super) fn to_vec(&self, doc: &Document<'_>) -> Vec<NodeRef> {
        let mut out = Vec::with_capacity(self.len());
        let mut attrs = self.attrs.clone();
        attrs.sort_unstable_by_key(|node| node.order_key());
        attrs.dedup();
        let mut attrs = attrs.into_iter().peekable();
        self.for_each_id(|id| {
            while attrs.peek().is_some_and(|node| node.node_id() < id) {
                out.push(attrs.next().expect("peeked"));
            }
            out.push(ref_of(doc, id));
            while attrs.peek().is_some_and(|node| node.node_id() == id) {
                out.push(attrs.next().expect("peeked"));
            }
        });
        out.extend(attrs);
        out
    }

    /// Merges `other` into `self`.
    fn union(&mut self, other: &Set) {
        if !matches!(self.nodes, Nodes::Mask(_)) && other.len() <= SMALL_MAX {
            other.for_each_id(|id| {
                self.insert_id(id);
            });
        } else {
            let mut mask = to_mask(self);
            mask.union(&to_mask(other));
            self.nodes = Nodes::Mask(mask);
        }
        self.attrs.extend_from_slice(&other.attrs);
    }

    fn without_attrs(n: usize, mask: BitSet) -> Self {
        Self {
            n,
            nodes: Nodes::Mask(mask),
            attrs: Vec::new(),
        }
    }

    /// The merged `[start, end)` intervals this set covers as ancestors.
    ///
    /// Nested intervals collapse, so a run of nested context nodes yields one
    /// span instead of one walk per node.
    fn spans(&self, doc: &Document<'_>, mut f: impl FnMut(u32, u32)) {
        let mut covered = 0u32;
        self.for_each_id(|id| {
            let start = (id + 1).max(covered);
            let end = doc.node(id).subtree_end();
            if start < end {
                f(start, end);
                covered = end;
            }
        });
    }
}

fn mask_of(ids: &[u32], n: usize) -> BitSet {
    let mut mask = BitSet::new_empty(n);
    for &id in ids {
        mask.insert(id as usize);
    }
    mask
}

fn to_mask(set: &Set) -> BitSet {
    let mut mask = BitSet::new_empty(set.n);
    set.for_each_id(|id| {
        mask.insert(id as usize);
    });
    mask
}

fn ref_of(doc: &Document<'_>, id: u32) -> NodeRef {
    match doc.node(id).kind() {
        NodeKind::Document => NodeRef::document(),
        NodeKind::Element => NodeRef::element(id),
        NodeKind::Text => NodeRef::text(id),
        NodeKind::Comment => NodeRef::comment(id),
    }
}

/// Mask-based axes over one document.
#[derive(Clone, Copy)]
pub(super) struct Axes<'d, 'a> {
    doc: &'d Document<'a>,
    n: usize,
}

impl<'d, 'a> Axes<'d, 'a> {
    pub(super) fn new(doc: &'d Document<'a>) -> Self {
        Self {
            doc,
            n: doc.nodes.len(),
        }
    }

    pub(super) fn set(&self) -> Set {
        Set::new(self.n)
    }

    /// Applies `step`'s axis and node test to `set`.
    pub(super) fn step(&self, step: &Step, axis: Axis, set: &Set) -> Set {
        // `//x` from `path()` arrives as `descendant::x`. Matching the node
        // test against the tape columns avoids materialising every node in
        // between, which is the difference between one pass and two.
        if axis == Axis::Descendant {
            match &step.test {
                NodeTest::Name(name) => return self.descendant_name(set, name),
                NodeTest::Any => {
                    return self.descendant_kind(set, NodeKind::Element, |_| true);
                }
                NodeTest::Text => {
                    return self.descendant_kind(set, NodeKind::Text, |id| {
                        !outside_root(self.doc, id) && !text_continuation(self.doc, id)
                    });
                }
                NodeTest::Comment => {
                    return self.descendant_kind(set, NodeKind::Comment, |id| {
                        !self.doc.node(id).is_doctype()
                    });
                }
                NodeTest::Node | NodeTest::ProcessingInstruction => {}
            }
        }
        let candidates = self.axis(axis, set);
        self.test(step, candidates)
    }

    pub(super) fn axis(&self, axis: Axis, set: &Set) -> Set {
        match axis {
            Axis::Self_ => set.clone(),
            Axis::Child => self.children(set),
            Axis::Descendant => self.descendants(set),
            Axis::DescendantOrSelf => {
                let mut out = self.descendants(set);
                out.union(set);
                out
            }
            Axis::Parent => self.parents(set),
            Axis::Ancestor => self.ancestors(set),
            Axis::Attribute => self.attributes(set),
            Axis::FollowingSibling => self.following_siblings(set),
            Axis::PrecedingSibling => self.preceding_siblings(set),
        }
    }

    pub(super) fn test(&self, step: &Step, candidates: Set) -> Set {
        let attribute_axis = step.axis == Axis::Attribute;
        match &step.test {
            NodeTest::Node => {
                let mut out = Set::new(self.n);
                candidates.for_each_id(|id| {
                    let keep = match self.doc.node(id).kind() {
                        NodeKind::Text => {
                            !outside_root(self.doc, id) && !text_continuation(self.doc, id)
                        }
                        _ => true,
                    };
                    if keep {
                        out.insert_id(id);
                    }
                });
                out.attrs = candidates.attrs;
                out
            }
            NodeTest::Comment => {
                let mut out = Set::new(self.n);
                let mut mask = to_mask(&candidates);
                mask.intersect(&self.kind_mask(NodeKind::Comment));
                for id in mask.iter() {
                    if !self.doc.node(id as u32).is_doctype() {
                        out.insert_id(id as u32);
                    }
                }
                out
            }
            // Every processing instruction becomes a bogus comment.
            NodeTest::ProcessingInstruction => {
                let mut out = Set::new(self.n);
                out.attrs = candidates.attrs;
                out
            }
            NodeTest::Text => {
                let mut out = Set::new(self.n);
                let mut mask = to_mask(&candidates);
                mask.intersect(&self.kind_mask(NodeKind::Text));
                for id in mask.iter() {
                    let id = id as u32;
                    if !outside_root(self.doc, id) && !text_continuation(self.doc, id) {
                        out.insert_id(id);
                    }
                }
                out
            }
            NodeTest::Any if attribute_axis => Set {
                attrs: attribute_test(self.doc, candidates.attrs, |_| true),
                ..Set::new(self.n)
            },
            NodeTest::Any => Set::without_attrs(self.n, self.elements(&candidates)),
            NodeTest::Name(name) if attribute_axis => Set {
                attrs: attribute_test(self.doc, candidates.attrs, |node| {
                    name_eq(
                        attribute_name(self.doc, node.attr_index().expect("attribute node")),
                        name,
                    )
                }),
                ..Set::new(self.n)
            },
            NodeTest::Name(name) if !self.sparse(&candidates) => {
                let mut mask = to_mask(&candidates);
                mask.intersect(&self.tags(name));
                Set::without_attrs(self.n, mask)
            }
            NodeTest::Name(name) => {
                let mut out = Set::new(self.n);
                candidates.for_each_id(|id| {
                    if self.doc.node(id).is_element()
                        && name_eq(NodeRef::element(id).name(self.doc).as_bytes(), name)
                    {
                        out.insert_id(id);
                    }
                });
                out
            }
        }
    }

    /// Elements of `set`, from the SIMD kind column when the set is dense.
    fn elements(&self, set: &Set) -> BitSet {
        if self.sparse(set) {
            let mut out = BitSet::new_empty(self.n);
            set.for_each_id(|id| {
                if self.doc.node(id).is_element() {
                    out.insert(id as usize);
                }
            });
            return out;
        }
        let mut mask = to_mask(set);
        mask.intersect(&self.kind_mask(NodeKind::Element));
        mask
    }

    fn kind_mask(&self, kind: NodeKind) -> BitSet {
        let mut mask = BitSet::new_empty(self.n);
        kind_mask(self.doc, kind, &mut mask);
        mask
    }

    /// Elements carrying attribute `name`, from the SIMD attribute-name column.
    fn attr_name_mask(&self, name: &str) -> BitSet {
        let mut mask = BitSet::new_empty(self.n);
        name_mask(
            self.doc,
            &self.doc.attrs.name_start,
            &self.doc.attrs.name_len,
            self.doc.attrs.len(),
            name,
            |attr| {
                let tag = self.doc.attrs.tag[attr] as usize;
                self.doc.tags.element[tag]
            },
            &mut mask,
        );
        // Cloned elements share their start tag's token, so the attribute table
        // does not know about them.
        for &(_, node) in self.doc.extra_tag_elements() {
            if crate::dom::find_attribute_bytes(self.doc, node, name.as_bytes()).is_some() {
                mask.insert(node as usize);
            }
        }
        mask
    }

    /// Recognises predicates that are plain attribute tests: `[@a]`,
    /// `[@a='v']` and `[@a!='v']`.
    ///
    /// They are element predicates, so applying one also rejects text, comment
    /// and attribute candidates, whose attribute axis is empty.
    pub(super) fn attribute_predicate<'e>(&self, expr: &'e Expr) -> Option<AttributePredicate<'e>> {
        match expr {
            Expr::Path(path) => Some(AttributePredicate::Presence(attribute_path(path)?)),
            Expr::Binary(op @ (BinOp::Eq | BinOp::Ne), left, right) => {
                let (path, literal) = match (&**left, &**right) {
                    (Expr::Path(path), Expr::Literal(text)) => (path, text),
                    (Expr::Literal(text), Expr::Path(path)) => (path, text),
                    _ => return None,
                };
                Some(AttributePredicate::Value {
                    name: attribute_path(path)?,
                    literal,
                    equal: *op == BinOp::Eq,
                })
            }
            Expr::Binary(BinOp::And, left, right) => {
                let mut parts = vec![
                    self.attribute_predicate(left)?,
                    self.attribute_predicate(right)?,
                ];
                // Flatten `a and b and c` so one mask narrowing covers all.
                let mut flat = Vec::with_capacity(parts.len());
                for part in parts.drain(..) {
                    match part {
                        AttributePredicate::And(inner) => flat.extend(inner),
                        other => flat.push(other),
                    }
                }
                Some(AttributePredicate::And(flat))
            }
            Expr::Binary(BinOp::Or, left, right) => Some(AttributePredicate::Or(vec![
                self.attribute_predicate(left)?,
                self.attribute_predicate(right)?,
            ])),
            Expr::Call(Func::Not, args) if args.len() == 1 => Some(AttributePredicate::Not(
                Box::new(self.attribute_predicate(&args[0])?),
            )),
            // An empty needle matches the empty string, so a missing attribute
            // would still pass; those shapes stay with the evaluator.
            Expr::Call(Func::Contains, args) if args.len() == 2 => {
                let needle = literal(&args[1])?;
                Some(AttributePredicate::Contains {
                    name: attribute_arg(&args[0])?,
                    needle: (!needle.is_empty()).then_some(needle)?,
                })
            }
            Expr::Call(Func::StartsWith, args) if args.len() == 2 => {
                let prefix = literal(&args[1])?;
                Some(AttributePredicate::StartsWith {
                    name: attribute_arg(&args[0])?,
                    prefix: (!prefix.is_empty()).then_some(prefix)?,
                })
            }
            _ => None,
        }
    }

    /// Whether `element` carries attribute `name`.
    pub(super) fn has_attribute(&self, element: u32, name: &str) -> bool {
        crate::dom::find_attribute(self.doc, element, name).is_some()
    }

    /// Elements carrying attribute `name`.
    pub(super) fn attr_name_presence(&self, name: &str) -> BitSet {
        self.attr_name_mask(name)
    }

    /// Whether `element` has an attribute `name` whose value is `literal`.
    pub(super) fn attribute_equals(&self, element: u32, name: &str, literal: &str) -> bool {
        self.attribute_value(element, name)
            .is_some_and(|value| value == literal)
    }

    /// The decoded value of `element`'s attribute `name`.
    pub(super) fn attribute_value(&self, element: u32, name: &str) -> Option<String> {
        let attr = crate::dom::find_attribute(self.doc, element, name)?;
        Some(crate::dom::attribute_value(self.doc, attr).into_owned())
    }

    /// `descendant::name`: the tag-code mask filtered by the set's spans.
    ///
    /// Both sides are ordered id streams, so this costs one tag-column scan plus
    /// one merge — no intermediate node-set.
    /// The set's spans, merged, plus how many ids they cover.
    fn spans_of(&self, set: &Set) -> (Vec<(u32, u32)>, u64) {
        let mut spans = Vec::new();
        let mut covered = 0u64;
        set.spans(self.doc, |start, end| {
            covered += u64::from(end - start);
            spans.push((start, end));
        });
        (spans, covered)
    }

    /// `descendant::kind` with the extra per-node condition `keep`.
    fn descendant_kind(&self, set: &Set, kind: NodeKind, mut keep: impl FnMut(u32) -> bool) -> Set {
        let (spans, covered) = self.spans_of(set);
        let mut out = Set::new(self.n);
        if covered * 4 < self.n as u64 {
            for &(start, end) in &spans {
                for id in start..end {
                    if self.doc.node(id).kind() == kind && keep(id) {
                        out.insert_id(id);
                    }
                }
            }
            return out;
        }
        let selected = self.within(&spans, &self.kind_mask(kind));
        selected.for_each_id(|id| {
            if keep(id) {
                out.insert_id(id);
            }
        });
        out
    }

    /// The ids of `selected` that fall inside `spans`.
    ///
    /// One range fill plus one word-wise intersection: setting the bits one at
    /// a time costs a branch per result node, which dominates `//*`-shaped
    /// queries.
    fn within(&self, spans: &[(u32, u32)], selected: &BitSet) -> Set {
        let mut mask = BitSet::new_empty(self.n);
        for &(start, end) in spans {
            mask.insert_range(start as usize..end as usize);
        }
        mask.intersect(selected);
        Set::from_mask(self.n, mask)
    }

    fn descendant_name(&self, set: &Set, name: &str) -> Set {
        let (spans, covered) = self.spans_of(set);
        let mut out = Set::new(self.n);
        // Per-id matching costs the span size, the tag-column scan costs the
        // whole document. Small spans are the per-candidate case inside a
        // predicate; wide spans are `//x` from the root, where the SIMD column
        // wins.
        if covered * 4 < self.n as u64 {
            let code = simdhtml::tag_code::code_of(name.as_bytes());
            for &(start, end) in &spans {
                for id in start..end {
                    let node = self.doc.node(id);
                    if !node.is_element() {
                        continue;
                    }
                    let tag = node.tag_token();
                    let hit = if code == 0 || tag == NONE {
                        name_eq(NodeRef::element(id).name(self.doc).as_bytes(), name)
                    } else {
                        self.doc.tags.code[tag as usize] == code
                    };
                    if hit {
                        out.insert_id(id);
                    }
                }
            }
            return out;
        }
        self.within(&spans, &self.tags(name))
    }

    /// `children(S)`.
    fn children(&self, set: &Set) -> Set {
        let mut out = Set::new(self.n);
        if self.sparse(set) {
            set.for_each_id(|id| {
                let mut child = self.doc.node(id).first_child();
                while child != NONE {
                    if !self.doc.node(child).is_doctype() {
                        out.insert_id(child);
                    }
                    child = self.doc.node(child).next_sibling();
                }
            });
            return out;
        }
        // Dense: one pass over the parent column beats one child-list walk per
        // context node.
        let mask = to_mask(set);
        for id in 1..self.n as u32 {
            let node = self.doc.node(id);
            if node.is_doctype() {
                continue;
            }
            let parent = node.parent();
            if (parent as usize) < self.n && mask.contains(parent as usize) {
                out.insert_id(id);
            }
        }
        out
    }

    fn descendants(&self, set: &Set) -> Set {
        let (spans, covered) = self.spans_of(set);
        if covered * 4 < self.n as u64 {
            let mut out = Set::new(self.n);
            for &(start, end) in &spans {
                for id in start..end {
                    if !self.doc.node(id).is_doctype() {
                        out.insert_id(id);
                    }
                }
            }
            return out;
        }
        // Wide spans: fill the ranges word-wise instead of setting one bit per
        // node, then drop the doctypes, which are document-level comments and
        // not part of the XPath data model.
        let mut mask = BitSet::new_empty(self.n);
        for &(start, end) in &spans {
            mask.insert_range(start as usize..end as usize);
        }
        let doctypes = self.doctype_mask();
        if !doctypes.is_empty() {
            mask.subtract(&doctypes);
        }
        Set::from_mask(self.n, mask)
    }

    /// Doctypes, which are not XPath nodes.
    fn doctype_mask(&self) -> BitSet {
        let mut mask = BitSet::new_empty(self.n);
        let mut child = self.doc.node(ROOT).first_child();
        while child != NONE {
            if self.doc.node(child).is_doctype() {
                mask.insert(child as usize);
            }
            child = self.doc.node(child).next_sibling();
        }
        mask
    }

    /// Whether walking the set's own spans beats a whole-document pass.
    fn sparse(&self, set: &Set) -> bool {
        matches!(set.nodes, Nodes::Small(_)) || set.node_len() * 32 < self.n
    }

    fn parents(&self, set: &Set) -> Set {
        let mut out = Set::new(self.n);
        set.for_each_id(|id| {
            let parent = self.doc.node(id).parent();
            if parent != NONE {
                out.insert_id(parent);
            }
        });
        for node in &set.attrs {
            out.insert_id(node.node_id());
        }
        out
    }

    /// `ancestor(S)`: walk up from every set bit, stopping at a node already in
    /// the result (its ancestors are there too).
    fn ancestors(&self, set: &Set) -> Set {
        let mut out = Set::new(self.n);
        set.for_each_id(|id| self.climb(&mut out, id));
        for node in &set.attrs {
            // An attribute's ancestors start at its owning element.
            if out.insert_id(node.node_id()) {
                self.climb(&mut out, node.node_id());
            }
        }
        out
    }

    fn climb(&self, out: &mut Set, mut id: u32) {
        loop {
            let parent = self.doc.node(id).parent();
            if parent == NONE || !out.insert_id(parent) {
                return;
            }
            id = parent;
        }
    }

    fn attributes(&self, set: &Set) -> Set {
        let mut out = Set::new(self.n);
        set.for_each_id(|id| {
            if !self.doc.node(id).is_element() {
                return;
            }
            for attr in attribute_range(self.doc, id) {
                out.insert(NodeRef::attribute(id, attr));
            }
        });
        out
    }

    fn following_siblings(&self, set: &Set) -> Set {
        let mut out = Set::new(self.n);
        if self.sparse(set) {
            set.for_each_id(|id| {
                let mut sibling = self.doc.node(id).next_sibling();
                while sibling != NONE {
                    out.insert_id(sibling);
                    sibling = self.doc.node(sibling).next_sibling();
                }
            });
            return out;
        }
        for parent in self.sibling_parents(set).iter() {
            let mut started = false;
            let mut child = self.doc.node(parent as u32).first_child();
            while child != NONE {
                if started {
                    out.insert_id(child);
                }
                started |= set.contains_id(child);
                child = self.doc.node(child).next_sibling();
            }
        }
        out
    }

    fn preceding_siblings(&self, set: &Set) -> Set {
        let mut out = Set::new(self.n);
        if self.sparse(set) {
            let mut siblings: Vec<u32> = Vec::new();
            set.for_each_id(|id| {
                siblings.clear();
                let parent = self.doc.node(id).parent();
                if parent == NONE {
                    return;
                }
                let mut child = self.doc.node(parent).first_child();
                while child != NONE && child != id {
                    siblings.push(child);
                    child = self.doc.node(child).next_sibling();
                }
                for &sibling in &siblings {
                    out.insert_id(sibling);
                }
            });
            return out;
        }
        let mut siblings: Vec<u32> = Vec::new();
        for parent in self.sibling_parents(set).iter() {
            siblings.clear();
            let mut last = None;
            let mut child = self.doc.node(parent as u32).first_child();
            while child != NONE {
                if set.contains_id(child) {
                    last = Some(siblings.len());
                }
                siblings.push(child);
                child = self.doc.node(child).next_sibling();
            }
            if let Some(end) = last {
                for &id in &siblings[..end] {
                    out.insert_id(id);
                }
            }
        }
        out
    }

    fn sibling_parents(&self, set: &Set) -> BitSet {
        let mut out = BitSet::new_empty(self.n);
        set.for_each_id(|id| {
            let parent = self.doc.node(id).parent();
            if parent != NONE {
                out.insert(parent as usize);
            }
        });
        out
    }

    /// Elements named `name`, from the tag-code column.
    fn tags(&self, name: &str) -> BitSet {
        let mut mask = BitSet::new_empty(self.n);
        let code = simdhtml::tag_code::code_of(name.as_bytes());
        if code == 0 {
            name_mask(
                self.doc,
                &self.doc.tags.name_start,
                &self.doc.tags.name_len,
                self.doc.tags.len(),
                name,
                |i| self.doc.tags.element[i],
                &mut mask,
            );
        } else {
            tag_code_mask(self.doc, code, &mut mask);
        }
        // Elements cloned from a start tag (adoption agency) share its token.
        for &(tag, node) in self.doc.extra_tag_elements() {
            let hit = if code == 0 {
                self.doc.tag_name_lower(tag).eq_ignore_ascii_case(name)
            } else {
                self.doc.tags.code[tag as usize] == code
            };
            if hit {
                mask.insert(node as usize);
            }
        }
        mask
    }
}

/// An attribute predicate compiled to a cheaper form than evaluation.
pub(super) enum AttributePredicate<'e> {
    /// `[@name]`
    Presence(&'e str),
    /// `[@name='v']` and `[@name!='v']`
    Value {
        name: &'e str,
        literal: &'e str,
        equal: bool,
    },
    /// `[contains(@name, 'v')]`
    Contains { name: &'e str, needle: &'e str },
    /// `[starts-with(@name, 'v')]`
    StartsWith { name: &'e str, prefix: &'e str },
    /// `[a and b ...]`
    And(Vec<AttributePredicate<'e>>),
    /// `[a or b]`
    Or(Vec<AttributePredicate<'e>>),
    /// `[not(a)]`
    Not(Box<AttributePredicate<'e>>),
}

impl AttributePredicate<'_> {
    /// A mask every match must be in, when the shape allows narrowing.
    ///
    /// `or` and `not` cannot be narrowed this way, so they only skip the
    /// expression evaluator, not the candidate scan.
    pub(super) fn presence_mask(&self, axes: &Axes<'_, '_>) -> Option<BitSet> {
        match self {
            Self::Presence(name)
            | Self::Value { name, .. }
            | Self::Contains { name, .. }
            | Self::StartsWith { name, .. } => Some(axes.attr_name_presence(name)),
            Self::And(parts) => {
                let mut mask: Option<BitSet> = None;
                for part in parts {
                    let Some(part) = part.presence_mask(axes) else {
                        continue;
                    };
                    match &mut mask {
                        Some(mask) => {
                            mask.intersect(&part);
                        }
                        None => mask = Some(part),
                    }
                }
                mask
            }
            Self::Or(_) | Self::Not(_) => None,
        }
    }

    /// Whether [`presence_mask`](Self::presence_mask) alone decides the
    /// predicate, so no per-candidate check is needed.
    pub(super) fn is_mask_complete(&self) -> bool {
        match self {
            Self::Presence(_) => true,
            Self::And(parts) => parts.iter().all(Self::is_mask_complete),
            Self::Value { .. } | Self::Contains { .. } | Self::StartsWith { .. } => false,
            Self::Or(_) | Self::Not(_) => false,
        }
    }

    /// Evaluates the predicate against one candidate element.
    pub(super) fn matches(&self, axes: &Axes<'_, '_>, element: u32) -> bool {
        match self {
            Self::Presence(name) => axes.has_attribute(element, name),
            Self::Value {
                name,
                literal,
                equal,
            } => {
                axes.has_attribute(element, name)
                    && axes.attribute_equals(element, name, literal) == *equal
            }
            Self::Contains { name, needle } => axes
                .attribute_value(element, name)
                .is_some_and(|value| value.contains(needle)),
            Self::StartsWith { name, prefix } => axes
                .attribute_value(element, name)
                .is_some_and(|value| value.starts_with(prefix)),
            Self::And(parts) => parts.iter().all(|part| part.matches(axes, element)),
            Self::Or(parts) => parts.iter().any(|part| part.matches(axes, element)),
            Self::Not(part) => !part.matches(axes, element),
        }
    }
}

/// The attribute name of a `@name` argument, if it is one.
fn attribute_arg(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Path(path) => attribute_path(path),
        _ => None,
    }
}

/// The string value of a literal argument.
fn literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Literal(text) => Some(text),
        _ => None,
    }
}

/// The attribute name of a bare `@name` path, if `path` is one.
fn attribute_path(path: &Path) -> Option<&str> {
    if path.base.is_some() || path.absolute || path.steps.len() != 1 {
        return None;
    }
    let step = &path.steps[0];
    if step.axis != Axis::Attribute || !step.predicates.is_empty() {
        return None;
    }
    match &step.test {
        NodeTest::Name(name) => Some(name),
        _ => None,
    }
}

/// Applies `keep` and drops repeated attribute names, which HTML resolves to
/// the first occurrence.
fn attribute_test(
    doc: &Document<'_>,
    mut attrs: Vec<NodeRef>,
    mut keep: impl FnMut(&NodeRef) -> bool,
) -> Vec<NodeRef> {
    attrs.sort_unstable_by_key(|node| (node.node_id(), node.attr_index()));
    let mut out: Vec<NodeRef> = Vec::with_capacity(attrs.len());
    let mut names: Vec<&str> = Vec::new();
    let mut element = None;
    for node in attrs {
        if element != Some(node.node_id()) {
            element = Some(node.node_id());
            names.clear();
        }
        if !keep(&node) {
            continue;
        }
        let name = std::str::from_utf8(attribute_name(
            doc,
            node.attr_index().expect("attribute node"),
        ))
        .expect("Document input is valid UTF-8");
        if names.iter().any(|other| other.eq_ignore_ascii_case(name)) {
            continue;
        }
        names.push(name);
        out.push(node);
    }
    out
}
