use std::cell::{Cell, OnceCell};

use simdhtml::document::node::NodeKind;
use simdhtml::document::{Document, NONE, ROOT};

use crate::bitset::BitSet;
use crate::error::Result;
use crate::record::{MatchKind, MatchRecord};
use crate::simd::{name_mask, tag_code_mask};

use super::ast::{
    AttrOp, AttrPred, Combinator, ComplexSelector, CompoundSelector, PseudoClass, PseudoElement,
    RelativeSelector, SelectorList,
};
use super::cache::{ChildIndex, QueryCache};

#[derive(Clone, Copy)]
enum OfType {
    First,
    Last,
    Nth(i32, i32),
    NthLast(i32, i32),
}

impl OfType {
    fn keep(self, at: u32, total: u32) -> bool {
        match self {
            Self::First => at == 1,
            Self::Last => at == total,
            Self::Nth(a, b) => nth(at, a, b),
            Self::NthLast(a, b) => nth_i64(total as i64 - at as i64 + 1, a, b),
        }
    }
}

/// One sibling-position pseudo, evaluated against `(index, total)`.
#[derive(Clone, Copy, Debug)]
enum Position {
    FirstChild,
    LastChild,
    OnlyChild,
    Nth(i32, i32),
    NthLast(i32, i32),
}

impl Position {
    fn keep(self, at: u32, total: u32) -> bool {
        match self {
            Self::FirstChild => at == 1,
            Self::LastChild => at == total,
            Self::OnlyChild => total == 1,
            Self::Nth(a, b) => nth(at, a, b),
            Self::NthLast(a, b) => nth_i64(total as i64 - at as i64 + 1, a, b),
        }
    }
}

/// Evaluation context borrowing a document and its progressive cache.
pub(crate) struct Eval<'a> {
    doc: &'a Document<'a>,
    n: usize,
    cache: &'a QueryCache,
    scope: OnceCell<BitSet>,
    scope_detached: Cell<bool>,
    root_element: Option<u32>,
}

impl<'a> Eval<'a> {
    pub(crate) fn new(doc: &'a Document<'_>, cache: &'a QueryCache) -> Self {
        let n = doc.nodes.len();

        let mut root_element = None;
        let mut child = doc.node(ROOT).first_child();
        while child != NONE {
            let node = doc.node(child);
            if node.is_element() {
                root_element = Some(child);
                break;
            }
            child = node.next_sibling();
        }

        Self {
            doc,
            n,
            cache,
            scope: OnceCell::new(),
            scope_detached: Cell::new(false),
            root_element,
        }
    }

    fn child_index(&self) -> &ChildIndex {
        self.cache.child_index(self.doc, self.n)
    }

    #[inline]
    fn detached(&self) -> Option<&BitSet> {
        self.cache.detached()
    }

    #[inline]
    fn is_detached(&self, id: u32) -> bool {
        self.detached()
            .is_some_and(|detached| detached.contains(id as usize))
    }

    /// Remove dropped nodes unless the query is scoped inside a dropped subtree.
    fn live_filter(&self, mask: &mut BitSet) {
        if self.scope_detached.get() {
            return;
        }
        if let Some(detached) = self.detached() {
            mask.subtract(detached);
        }
    }

    fn text_content(&self, id: u32) -> String {
        let node = self.doc.node(id);
        if node.is_text() {
            return self.doc.text(id).into_owned();
        }
        let root_detached = self.is_detached(id);
        let mut out = String::new();
        for child in id..node.subtree_end() {
            if !root_detached && self.is_detached(child) {
                continue;
            }
            if self.doc.node(child).is_text() {
                out.push_str(&self.doc.text(child));
            }
        }
        out
    }

    /// Computes the selector mask and applies an optional root-subtree
    /// restriction.  The document root needs no restriction mask.
    fn scope_mask(&self) -> &BitSet {
        self.scope.get_or_init(|| {
            let mut mask = BitSet::new_empty(self.n);
            if let Some(root) = self.root_element {
                mask.insert(root as usize);
            }
            mask
        })
    }

    fn set_scope(&self, roots: Option<&[u32]>) {
        self.scope_detached
            .set(roots.is_some_and(|roots| roots.iter().any(|&root| self.is_detached(root))));
        let mut mask = BitSet::new_empty(self.n);
        match roots {
            None => {
                if let Some(root) = self.root_element {
                    mask.insert(root as usize);
                }
            }
            Some(roots) => {
                for &root in roots {
                    let node = self.doc.node(root);
                    if node.is_element() {
                        mask.insert(root as usize);
                    } else if node.kind() == NodeKind::Document
                        && let Some(root_element) = self.root_element
                    {
                        mask.insert(root_element as usize);
                    }
                }
            }
        }
        let _ = self.scope.set(mask);
    }

    pub(super) fn mask_for(
        &self,
        selector: &SelectorList,
        roots: Option<&[u32]>,
    ) -> Result<BitSet> {
        self.set_scope(roots);
        let mut mask = self.selector_mask(selector)?;
        self.live_filter(&mut mask);
        if let Some(roots) = roots
            && !(roots.len() == 1 && roots[0] == ROOT)
        {
            let include_scope =
                selector_has_scope(selector) || selector_starts_with_implied_universal(selector);
            let mut allowed = BitSet::new_empty(self.n);
            for &root in roots {
                let node = self.doc.node(root);
                if node.kind() == NodeKind::Document {
                    for id in 1..self.n as u32 {
                        allowed.insert(id as usize);
                    }
                } else if node.is_element() {
                    // Chained selectors search descendants, not the root itself.
                    if include_scope {
                        allowed.insert(root as usize);
                    }
                    let end = node.subtree_end().min(self.n as u32);
                    for id in root + 1..end {
                        allowed.insert(id as usize);
                    }
                } else if node.parent() != NONE {
                    let parent = self.doc.node(node.parent());
                    if parent.is_element() {
                        let end = parent.subtree_end().min(self.n as u32);
                        for id in node.parent() + 1..end {
                            allowed.insert(id as usize);
                        }
                    }
                }
            }
            mask.intersect(&allowed);
        }
        Ok(mask)
    }

    /// Counts the records a mask would produce.
    ///
    /// A pseudo-element expands each matched element into text or attribute
    /// records, so the count is no longer the mask's population count.
    pub(crate) fn count_for(&self, scope: &SelectorList, mask: &BitSet) -> usize {
        if common_pseudo(scope).is_some() {
            self.records_for(scope, mask).len()
        } else {
            mask.count()
        }
    }

    /// Turns an element mask into records, applying a trailing pseudo-element.
    pub(crate) fn records_for(&self, scope: &SelectorList, mask: &BitSet) -> Vec<MatchRecord> {
        let mut out = Vec::new();
        for id in mask.iter().map(|i| i as u32) {
            out.push(element_record(self.doc, id));
        }

        // Pseudo-elements are a projection of the element result set.  Keep
        // the element records for plain selectors and expand only when the
        // selector text asked for one.
        if let Some(pseudo) = common_pseudo(scope) {
            let mut projected = Vec::new();
            for record in out {
                self.project(record, &pseudo, &mut projected);
            }
            // Projection walks elements, so nested elements group their text
            // children together.  Results are a node set: document order, i.e.
            // ascending preorder id (`::attr` keeps the element id and is
            // already sorted).
            projected.sort_unstable_by_key(|record| record.node);
            projected
        } else {
            out
        }
    }

    pub(super) fn select(
        &self,
        selector: &SelectorList,
        roots: Option<&[u32]>,
    ) -> Result<Vec<MatchRecord>> {
        let mask = self.mask_for(selector, roots)?;
        Ok(self.records_for(selector, &mask))
    }

    fn selector_mask(&self, selector: &SelectorList) -> Result<BitSet> {
        let mut out = BitSet::new_empty(self.n);
        for complex in &selector.complexes {
            let mask = self.complex_mask(complex)?;
            out.union(&mask);
        }
        Ok(out)
    }

    /// Evaluates a complex selector left-to-right: the final bitset equals the
    /// rightmost compound's matches, without per-element ancestor walks.
    fn complex_mask(&self, complex: &ComplexSelector) -> Result<BitSet> {
        // No combinator: the compound mask is the answer.
        if complex.combinators.is_empty() {
            return self.compound_mask(&complex.compounds[0]);
        }
        let mut current: Vec<u32> = self
            .compound_mask(&complex.compounds[0])?
            .iter()
            .map(|i| i as u32)
            .collect();
        for (i, combinator) in complex.combinators.iter().enumerate() {
            // A pseudo-element with no compound of its own (`A ::text`) hangs
            // off an implied `*`; after a descendant combinator that implied
            // universal is `descendant-or-self`, so A's own text/attributes are
            // included, as in parsel/cssselect.
            let include_self = *combinator == Combinator::Descendant
                && complex.compounds[i + 1].implicit_universal;
            let windows = self.relation_windows(&current, *combinator, include_self);
            current = self.compound_points_in_windows(&complex.compounds[i + 1], &windows)?;
        }
        let mut mask = BitSet::new_empty(self.n);
        for id in current {
            mask.insert(id as usize);
        }
        Ok(mask)
    }

    /// Expands a node set into preorder windows for the next combinator, straight
    /// from `subtree_end` and the child links (no global bitmaps).
    fn relation_windows(
        &self,
        set: &[u32],
        combinator: Combinator,
        include_self: bool,
    ) -> Vec<(u32, u32)> {
        let mut windows = Vec::new();
        match combinator {
            Combinator::Descendant => {
                for &id in set {
                    let end = self.doc.node(id).subtree_end().min(self.n as u32);
                    let start = if include_self { id } else { id + 1 };
                    if start < end {
                        windows.push((start, end));
                    }
                }
            }
            Combinator::Child => {
                for &id in set {
                    let mut child = self.doc.node(id).first_child();
                    while child != NONE {
                        if !self.is_detached(child) {
                            windows.push((child, child + 1));
                        }
                        child = self.doc.node(child).next_sibling();
                    }
                }
            }
            Combinator::Adjacent => {
                for &id in set {
                    let mut next = self.doc.node(id).next_sibling();
                    while next != NONE
                        && (self.is_detached(next) || !self.doc.node(next).is_element())
                    {
                        next = self.doc.node(next).next_sibling();
                    }
                    if next != NONE {
                        windows.push((next, next + 1));
                    }
                }
            }
            Combinator::GeneralSibling => {
                for &id in set {
                    let mut next = self.doc.node(id).next_sibling();
                    while next != NONE {
                        if !self.is_detached(next) {
                            windows.push((next, next + 1));
                        }
                        next = self.doc.node(next).next_sibling();
                    }
                }
            }
        }
        windows
    }

    fn compound_points_in_windows(
        &self,
        compound: &CompoundSelector,
        windows: &[(u32, u32)],
    ) -> Result<Vec<u32>> {
        let candidates = compound
            .tag
            .as_ref()
            .map(|tag| self.tag_mask(tag))
            .or_else(|| self.attr_candidates(compound));
        let skip_tag = compound.tag.is_some();
        let mut points = Vec::new();
        for &(start, end) in windows {
            for id in start..end {
                let dropped = self.is_detached(id);
                let outside = candidates
                    .as_ref()
                    .is_some_and(|c| !c.contains(id as usize));
                if dropped || outside {
                    continue;
                }
                let node = self.doc.node(id);
                if node.is_element() && self.matches_static(id, compound, skip_tag) {
                    points.push(id);
                }
            }
        }
        points.sort_unstable();
        points.dedup();
        if !compound.pseudos_classes.is_empty() {
            let mut mask = BitSet::new_empty(self.n);
            for &id in &points {
                mask.insert(id as usize);
            }
            for pseudo in &compound.pseudos_classes {
                self.apply_pseudo(&mut mask, pseudo, compound.tag.as_deref())?;
            }
            points = mask.iter().map(|i| i as u32).collect();
        }
        Ok(points)
    }

    fn tag_mask(&self, name: &str) -> BitSet {
        if let Some(mask) = self.cache.get_tag_mask(name) {
            return mask;
        }
        let mut mask = BitSet::new_empty(self.n);
        let code = simdhtml::tag_code::code_of(name.as_bytes());
        if code == 0 {
            // No dedicated code: fall back to folding and comparing name spans.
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
        self.add_cloned_tags(name, code, &mut mask);
        self.cache.put_tag_mask(name.to_string(), mask.clone());
        mask
    }

    /// Elements cloned from an existing start tag (the adoption agency) share
    /// that token, so token-keyed masks miss them.
    fn add_cloned_tags(&self, name: &str, code: u8, mask: &mut BitSet) {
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
    }

    /// Elements carrying an attribute key: the query-side attribute index, so a
    /// `[data-x]` selector does not re-cut every start tag per candidate.
    fn attr_mask(&self, name: &str) -> BitSet {
        if let Some(mask) = self.cache.get_attr_mask(name) {
            return mask;
        }
        let mut mask = BitSet::new_empty(self.n);
        name_mask(
            self.doc,
            &self.doc.attrs.name_start,
            &self.doc.attrs.name_len,
            self.doc.attrs.name_start.len(),
            name,
            |a| {
                let tag = self.doc.attrs.tag[a] as usize;
                self.doc.tags.element[tag]
            },
            &mut mask,
        );
        for &(_, node) in self.doc.extra_tag_elements() {
            if crate::dom::find_attribute_bytes(self.doc, node, name.as_bytes()).is_some() {
                mask.insert(node as usize);
            }
        }
        self.cache.put_attr_mask(name.to_string(), mask.clone());
        mask
    }

    /// Attribute-key candidate superset for a compound, or `None`.  `class` is
    /// included: the SIMD key mask (~2 us on a 140 KiB page) beats testing every
    /// candidate (~10 ns each) once 45% of elements carry the key.
    fn attr_candidates(&self, compound: &CompoundSelector) -> Option<BitSet> {
        if compound.tag.is_some() {
            return None;
        }
        let mut keys: Vec<&str> = Vec::new();
        if compound.id.is_some() {
            keys.push("id");
        }
        if !compound.classes.is_empty() {
            keys.push("class");
        }
        for pred in &compound.attributes {
            // `[a!=v]` also matches elements without `a`, so the key mask is not
            // a superset of its matches.
            if pred.op == AttrOp::NotEquals && pred.value.as_deref().is_some_and(|v| !v.is_empty())
            {
                continue;
            }
            keys.push(pred.name.as_str());
        }
        if keys.is_empty() {
            return None;
        }
        keys.sort_unstable();
        keys.dedup();
        let mut candidates: Option<BitSet> = None;
        for key in keys {
            let attr = self.attr_mask(key);
            match &mut candidates {
                Some(current) => {
                    current.intersect(&attr);
                    if current.is_empty() {
                        break;
                    }
                }
                None => candidates = Some(attr),
            }
        }
        candidates
    }

    /// Evaluates one compound into a bitset: type selectors use the lazy tag
    /// index, attribute keys the query-side index, pseudos filter afterwards.
    fn compound_mask(&self, compound: &CompoundSelector) -> Result<BitSet> {
        if compound.pseudos_classes.is_empty()
            && let Some(mask) = self.cache.get_compound(compound)
        {
            return Ok(mask);
        }
        let mut mask = BitSet::new_empty(self.n);

        if let Some(tag) = &compound.tag {
            for id in self.tag_mask(tag).iter().map(|i| i as u32) {
                if !self.is_detached(id) && self.matches_static(id, compound, true) {
                    mask.insert(id as usize);
                }
            }
        } else if let Some(candidates) = self.attr_candidates(compound) {
            for id in candidates.iter().map(|i| i as u32) {
                if !self.is_detached(id) && self.matches_static(id, compound, false) {
                    mask.insert(id as usize);
                }
            }
        } else {
            for id in 0..self.n {
                let id = id as u32;
                if self.is_detached(id) || !self.doc.node(id).is_element() {
                    continue;
                }
                if self.matches_static(id, compound, false) {
                    mask.insert(id as usize);
                }
            }
        }

        for pseudo in &compound.pseudos_classes {
            self.apply_pseudo(&mut mask, pseudo, compound.tag.as_deref())?;
        }
        self.live_filter(&mut mask);
        if compound.pseudos_classes.is_empty() {
            self.cache.put_compound(compound.clone(), mask.clone());
        }
        Ok(mask)
    }

    fn matches_static(&self, id: u32, compound: &CompoundSelector, skip_tag: bool) -> bool {
        let node = self.doc.node(id);
        if !skip_tag
            && let Some(tag) = &compound.tag
            && !self
                .doc
                .tag_name(node.tag_token())
                .eq_ignore_ascii_case(tag)
        {
            return false;
        }

        if let Some(id_value) = &compound.id {
            let Some(attr) = crate::dom::find_attribute(self.doc, id, "id") else {
                return false;
            };
            let raw = crate::dom::attribute_value_raw(self.doc, attr);
            if raw.contains(&b'&') {
                if crate::dom::attribute_value(self.doc, attr).as_ref() != id_value.as_str() {
                    return false;
                }
            } else if raw != id_value.as_bytes() {
                return false;
            }
        }

        if !compound.classes.is_empty() {
            let Some(attr) = crate::dom::find_attribute(self.doc, id, "class") else {
                return false;
            };
            let raw = crate::dom::attribute_value_raw(self.doc, attr);
            if raw.contains(&b'&') {
                // Rare: a class value with character references.
                let value = crate::dom::attribute_value(self.doc, attr);
                for class in &compound.classes {
                    if !value.split_ascii_whitespace().any(|c| c == class) {
                        return false;
                    }
                }
            } else {
                for class in &compound.classes {
                    if !raw
                        .split(|byte: &u8| byte.is_ascii_whitespace())
                        .any(|c| c == class.as_bytes())
                    {
                        return false;
                    }
                }
            }
        }

        for pred in &compound.attributes {
            if !matches_attr(self.doc, id, pred) {
                return false;
            }
        }
        true
    }

    /// Case-insensitive tag-name test against source spelling.
    fn is_tag(&self, id: u32, name: &[u8]) -> bool {
        let tag = self.doc.node(id).tag_token();
        if tag == NONE {
            return false;
        }
        let actual = self.doc.tag_name(tag);
        actual.len() == name.len() && actual.as_bytes().eq_ignore_ascii_case(name)
    }

    fn has_attr(&self, id: u32, name: &str) -> bool {
        crate::dom::find_attribute(self.doc, id, name).is_some()
    }

    /// `:link`: `a`, `area` or `link` carrying an `href`.
    fn is_link(&self, id: u32) -> bool {
        self.has_attr(id, "href")
            && (self.is_tag(id, b"a") || self.is_tag(id, b"area") || self.is_tag(id, b"link"))
    }

    /// `:checked`: a checked `input`, or a selected `option`.
    fn is_checked(&self, id: u32) -> bool {
        (self.is_tag(id, b"input") && self.has_attr(id, "checked"))
            || (self.is_tag(id, b"option") && self.has_attr(id, "selected"))
    }

    /// Elements an HTML `disabled` attribute applies to.
    fn is_disableable(&self, id: u32) -> bool {
        self.is_tag(id, b"button")
            || self.is_tag(id, b"fieldset")
            || self.is_tag(id, b"input")
            || self.is_tag(id, b"optgroup")
            || self.is_tag(id, b"option")
            || self.is_tag(id, b"select")
            || self.is_tag(id, b"textarea")
    }

    /// `:disabled`: the `disabled` attribute, or an ancestor `fieldset` with
    /// one (the "first legend child" exception is not modelled).
    fn is_disabled(&self, id: u32) -> bool {
        if !self.is_disableable(id) {
            return false;
        }
        if self.has_attr(id, "disabled") {
            return true;
        }
        if self.is_tag(id, b"option")
            && let parent = self.doc.node(id).parent()
            && parent != NONE
            && self.is_tag(parent, b"optgroup")
            && self.has_attr(parent, "disabled")
        {
            return true;
        }
        let mut current = self.doc.node(id).parent();
        while current != NONE {
            let node = self.doc.node(current);
            if !node.is_element() {
                break;
            }
            if self.is_tag(current, b"fieldset") && self.has_attr(current, "disabled") {
                return true;
            }
            current = node.parent();
        }
        false
    }

    /// `:lang(x)`: the nearest ancestor-or-self `lang` is `x` or `x-*`.
    fn lang_matches(&self, id: u32, value: &str) -> bool {
        let mut current = id;
        while current != NONE {
            let node = self.doc.node(current);
            if node.is_element()
                && let Some(attr) = crate::dom::find_attribute(self.doc, current, "lang")
            {
                let actual = crate::dom::attribute_value(self.doc, attr);
                let actual = actual.trim().to_ascii_lowercase();
                return actual == value
                    || (actual.len() > value.len()
                        && actual.starts_with(value)
                        && actual.as_bytes()[value.len()] == b'-');
            }
            current = node.parent();
        }
        false
    }

    fn apply_pseudo(
        &self,
        mask: &mut BitSet,
        pseudo: &PseudoClass,
        tag: Option<&str>,
    ) -> Result<()> {
        match pseudo {
            PseudoClass::FirstChild => self.filter_position(mask, Position::FirstChild),
            PseudoClass::LastChild => self.filter_position(mask, Position::LastChild),
            PseudoClass::OnlyChild => self.filter_position(mask, Position::OnlyChild),
            PseudoClass::NthChild(a, b) => self.filter_position(mask, Position::Nth(*a, *b)),
            PseudoClass::NthLastChild(a, b) => {
                self.filter_position(mask, Position::NthLast(*a, *b))
            }
            PseudoClass::FirstOfType => self.filter_of_type(mask, tag, OfType::First),
            PseudoClass::LastOfType => self.filter_of_type(mask, tag, OfType::Last),
            PseudoClass::NthOfType(a, b) => self.filter_of_type(mask, tag, OfType::Nth(*a, *b)),
            PseudoClass::NthLastOfType(a, b) => {
                self.filter_of_type(mask, tag, OfType::NthLast(*a, *b))
            }
            PseudoClass::Not(list) => {
                let nested = self.complex_list_mask(list)?;
                mask.subtract(&nested);
            }
            PseudoClass::Is(list) => {
                let nested = self.complex_list_mask(list)?;
                mask.intersect(&nested);
            }
            PseudoClass::Has(relatives) => {
                let mut matches = BitSet::new_empty(self.n);
                for relative in relatives {
                    let nested = self.relative_mask(relative)?;
                    matches.union(&nested);
                }
                mask.intersect(&matches);
            }
            PseudoClass::Root => {
                self.filter(mask, |id| Some(id) == self.root_element);
            }
            PseudoClass::Empty => self.filter(mask, |id| {
                let mut child = self.doc.node(id).first_child();
                while child != NONE {
                    if !self.is_detached(child) {
                        return false;
                    }
                    child = self.doc.node(child).next_sibling();
                }
                true
            }),
            PseudoClass::Scope => {
                let scope = self.scope_mask().clone();
                mask.intersect(&scope);
            }
            PseudoClass::Contains(text) => {
                self.filter(mask, |id| self.text_content(id).contains(text));
            }
            PseudoClass::OnlyOfType => {
                self.filter_of_type(mask, tag, OfType::First);
                self.filter_of_type(mask, tag, OfType::Last);
            }
            PseudoClass::Link => self.filter(mask, |id| self.is_link(id)),
            PseudoClass::Checked => self.filter(mask, |id| self.is_checked(id)),
            PseudoClass::Disabled => self.filter(mask, |id| self.is_disabled(id)),
            PseudoClass::Enabled => {
                self.filter(mask, |id| self.is_disableable(id) && !self.is_disabled(id))
            }
            PseudoClass::Lang(value) => self.filter(mask, |id| self.lang_matches(id, value)),
            PseudoClass::Never => {
                mask.clear();
            }
        }
        Ok(())
    }

    fn complex_list_mask(&self, list: &[ComplexSelector]) -> Result<BitSet> {
        let mut out = BitSet::new_empty(self.n);
        for complex in list {
            out.union(&self.complex_mask(complex)?);
        }
        Ok(out)
    }

    fn relative_mask(&self, relative: &RelativeSelector) -> Result<BitSet> {
        let nested = self.complex_mask(&relative.complex)?;
        Ok(match relative.relation {
            Combinator::Descendant => self.ancestors(&nested),
            Combinator::Child => self.parents(&nested),
            Combinator::Adjacent => self.prev_element_sibling(&nested),
            Combinator::GeneralSibling => self.earlier_element_siblings(&nested),
        })
    }

    /// Candidate count below which the per-candidate sibling walk is tried
    /// before building the child index.
    const SPARSE_CANDIDATES: usize = 64;

    /// Position of `id` among its parent's element children, charging the walk
    /// against `budget`; `None` means the walk did not fit.
    fn sibling_position_within(
        &self,
        id: u32,
        of_type: bool,
        budget: &mut usize,
    ) -> Option<(u32, u32)> {
        let node = self.doc.node(id);
        let parent = node.parent();
        if parent == id || parent as usize >= self.n {
            return Some((0, 0));
        }
        let want = of_type.then(|| {
            let tag = node.tag_token();
            (self.doc.tags.code[tag as usize], self.doc.tag_name(tag))
        });
        let (mut at, mut total) = (0u32, 0u32);
        let mut child = self.doc.node(parent).first_child();
        while child != NONE {
            if *budget == 0 {
                return None;
            }
            *budget -= 1;
            let child_node = self.doc.node(child);
            let hit = !self.is_detached(child)
                && child_node.is_element()
                && match &want {
                    None => true,
                    Some((code, name)) => {
                        let tag = child_node.tag_token();
                        if *code == 0 {
                            self.doc.tag_name(tag).eq_ignore_ascii_case(name)
                        } else {
                            self.doc.tags.code[tag as usize] == *code
                        }
                    }
                };
            if hit {
                total += 1;
                if child == id {
                    at = total;
                }
            }
            child = child_node.next_sibling();
        }
        Some((at, total))
    }

    /// Tries the per-candidate sibling walk; `false` when the step budget (one
    /// document pass) runs out and the caller must build the child index.  The
    /// budget is required: a page that is one huge list makes this
    /// O(candidates * siblings).
    fn filter_sparse(
        &self,
        mask: &mut BitSet,
        of_type: bool,
        keep: impl Fn(u32, u32) -> bool,
    ) -> bool {
        if mask.count() > Self::SPARSE_CANDIDATES {
            return false;
        }
        let mut budget = self.n;
        let mut plan: Vec<(u32, u32, u32)> = Vec::with_capacity(mask.count());
        for id in mask.iter().map(|i| i as u32) {
            match self.sibling_position_within(id, of_type, &mut budget) {
                Some((at, total)) => plan.push((id, at, total)),
                None => return false,
            }
        }
        for (id, at, total) in plan {
            if !keep(at, total) {
                mask.remove(id as usize);
            }
        }
        true
    }

    /// Filters `mask` by a sibling-position pseudo.
    fn filter_position(&self, mask: &mut BitSet, position: Position) {
        if self.filter_sparse(mask, false, |at, total| position.keep(at, total)) {
            return;
        }
        let index = self.child_index();
        let filter = |id: u32| {
            let at = index.element_index[id as usize];
            let total = index.element_child_count[self.doc.node(id).parent() as usize];
            position.keep(at, total)
        };
        self.filter(mask, filter);
    }

    fn filter_of_type(&self, mask: &mut BitSet, tag: Option<&str>, mode: OfType) {
        if tag.is_some() && self.filter_sparse(mask, true, |at, total| mode.keep(at, total)) {
            return;
        }
        if tag.is_none() {
            let ids: Vec<u32> = mask.iter().map(|i| i as u32).collect();
            for id in ids {
                let (index, total) = self.type_index_by_name(id);
                let keep = match mode {
                    OfType::First => index == 1,
                    OfType::Last => index == total,
                    OfType::Nth(a, b) => nth(index, a, b),
                    OfType::NthLast(a, b) => nth_i64(total as i64 - index as i64 + 1, a, b),
                };
                if !keep {
                    mask.remove(id as usize);
                }
            }
            return;
        }
        let index = self.child_index();
        let type_mask = tag.map(|name| self.tag_mask(name));
        for parent in 0..self.n {
            let start = index.child_start[parent] as usize;
            let end = index.child_start[parent + 1] as usize;
            let total = if matches!(mode, OfType::Last | OfType::NthLast(..)) {
                index.children[start..end]
                    .iter()
                    .filter(|&&child| {
                        self.doc.node(child).is_element()
                            && type_mask
                                .as_ref()
                                .is_none_or(|m| m.contains(child as usize))
                    })
                    .count() as u32
            } else {
                0
            };
            let mut count = 0u32;
            for &child in &index.children[start..end] {
                if !self.doc.node(child).is_element() {
                    continue;
                }
                if !type_mask
                    .as_ref()
                    .is_some_and(|m| m.contains(child as usize))
                {
                    continue;
                }
                count += 1;
                if !mask.contains(child as usize) {
                    continue;
                }
                let keep = match mode {
                    OfType::First => count == 1,
                    OfType::Last => count == total,
                    OfType::Nth(a, b) => nth(count, a, b),
                    OfType::NthLast(a, b) => nth_i64(total as i64 - count as i64 + 1, a, b),
                };
                if !keep {
                    mask.remove(child as usize);
                }
            }
        }
    }

    fn type_index_by_name(&self, id: u32) -> (u32, u32) {
        let node = self.doc.node(id);
        let name = self.doc.tag_name(node.tag_token());
        let mut index = 0u32;
        let mut total = 0u32;
        let mut child = self.doc.node(node.parent()).first_child();
        while child != NONE {
            let child_node = self.doc.node(child);
            if child_node.is_element()
                && self
                    .doc
                    .tag_name(child_node.tag_token())
                    .eq_ignore_ascii_case(name)
            {
                total += 1;
                if child <= id {
                    index += 1;
                }
            }
            child = child_node.next_sibling();
        }
        (index, total)
    }

    fn filter(&self, mask: &mut BitSet, mut predicate: impl FnMut(u32) -> bool) {
        let ids: Vec<u32> = mask.iter().map(|i| i as u32).collect();
        for id in ids {
            if !predicate(id) {
                mask.remove(id as usize);
            }
        }
    }

    /// `ancestors(S)` with preorder prefix counts over `subtree_end`.
    fn ancestors(&self, set: &BitSet) -> BitSet {
        let mut prefix = vec![0u32; self.n + 1];
        for id in 0..self.n {
            prefix[id + 1] = prefix[id] + u32::from(set.contains(id));
        }

        let mut out = BitSet::new_empty(self.n);
        for id in 0..self.n {
            let node = self.doc.node(id as u32);
            if !node.is_element() {
                continue;
            }
            let end = (node.subtree_end() as usize).min(self.n);
            if prefix[end] > prefix[id + 1] {
                out.insert(id);
            }
        }
        out
    }

    /// `parents(S)` as a scatter over the set bits.
    fn parents(&self, set: &BitSet) -> BitSet {
        let mut out = BitSet::new_empty(self.n);
        for id in set.iter().map(|i| i as u32) {
            let parent = self.doc.node(id).parent();
            if parent != NONE {
                out.insert(parent as usize);
            }
        }
        out
    }

    /// `prev_element_sibling(S)` as one pass over the child index.
    fn prev_element_sibling(&self, set: &BitSet) -> BitSet {
        let index = self.child_index();
        let mut out = BitSet::new_empty(self.n);
        for parent in 0..self.n {
            let start = index.child_start[parent] as usize;
            let end = index.child_start[parent + 1] as usize;
            let mut prev = NONE;
            for &child in &index.children[start..end] {
                if !self.doc.node(child).is_element() {
                    continue;
                }
                if set.contains(child as usize) && prev != NONE {
                    out.insert(prev as usize);
                }
                prev = child;
            }
        }
        out
    }

    /// `earlier_element_siblings(S)` as a reverse segmented OR per parent.
    fn earlier_element_siblings(&self, set: &BitSet) -> BitSet {
        let index = self.child_index();
        let mut out = BitSet::new_empty(self.n);
        for parent in 0..self.n {
            let start = index.child_start[parent] as usize;
            let end = index.child_start[parent + 1] as usize;
            let mut seen = false;
            for &child in index.children[start..end].iter().rev() {
                if !self.doc.node(child).is_element() {
                    continue;
                }
                if seen {
                    out.insert(child as usize);
                }
                if set.contains(child as usize) {
                    seen = true;
                }
            }
        }
        out
    }

    /// Projects matched elements to their direct text children or attributes.
    fn project(&self, record: MatchRecord, pseudo: &PseudoElement, out: &mut Vec<MatchRecord>) {
        match pseudo {
            PseudoElement::Text => {
                let mut child = self.doc.node(record.node).first_child();
                while child != NONE {
                    if !self.is_detached(child) && self.doc.node(child).is_text() {
                        out.push(MatchRecord {
                            node: child,
                            kind: MatchKind::Text,
                            span: self.doc.node(child).span(),
                            outer_end: self.doc.node(child).outer_end(),
                            attr: None,
                        });
                    }
                    child = self.doc.node(child).next_sibling();
                }
            }
            PseudoElement::Attr(name) => {
                if let Some(attr) = crate::dom::find_attribute(self.doc, record.node, name) {
                    let start = self.doc.attrs.value_start[attr as usize];
                    let span = start..start + self.doc.attrs.value_len[attr as usize];
                    out.push(MatchRecord {
                        node: record.node,
                        kind: MatchKind::Attr,
                        span: span.clone(),
                        outer_end: span.end,
                        attr: Some(attr),
                    });
                }
            }
        }
    }
}

/// Whether the selector starts with the implied universal of a bare
/// pseudo-element (`::text`), which must match the scope root itself.
fn selector_starts_with_implied_universal(selector: &SelectorList) -> bool {
    selector
        .complexes
        .iter()
        .any(|complex| complex.compounds[0].implicit_universal)
}

fn selector_has_scope(selector: &SelectorList) -> bool {
    let complexes = |list: &[ComplexSelector]| list.iter().any(complex_has_scope);
    selector.complexes.iter().any(|complex| {
        complex.compounds.iter().any(|compound| {
            compound.pseudos_classes.iter().any(|pseudo| match pseudo {
                PseudoClass::Scope => true,
                PseudoClass::Not(list) | PseudoClass::Is(list) => complexes(list),
                PseudoClass::Has(rels) => rels.iter().any(|r| complex_has_scope(&r.complex)),
                _ => false,
            })
        })
    })
}

fn complex_has_scope(complex: &ComplexSelector) -> bool {
    complex.compounds.iter().any(|compound| {
        compound.pseudos_classes.iter().any(|pseudo| match pseudo {
            PseudoClass::Scope => true,
            PseudoClass::Not(list) | PseudoClass::Is(list) => list.iter().any(complex_has_scope),
            PseudoClass::Has(rels) => rels.iter().any(|r| complex_has_scope(&r.complex)),
            _ => false,
        })
    })
}

fn element_record(doc: &Document<'_>, id: u32) -> MatchRecord {
    let node = doc.node(id);
    MatchRecord {
        node: id,
        kind: MatchKind::Element,
        span: node.span(),
        outer_end: node.outer_end(),
        attr: None,
    }
}

pub(crate) fn common_pseudo(selector: &SelectorList) -> Option<PseudoElement> {
    let first = selector.complexes.first()?.pseudo_element.clone();
    if selector
        .complexes
        .iter()
        .all(|complex| complex.pseudo_element == first)
    {
        first
    } else {
        None
    }
}

#[inline]
fn matches_attr(doc: &Document<'_>, node: u32, pred: &AttrPred) -> bool {
    let Some(attr) = crate::dom::find_attribute(doc, node, &pred.name) else {
        // `[a!=v]` is cssselect's `not(@a) or @a != v`: a missing attribute
        // matches unless the expected value is empty.
        return pred.op == AttrOp::NotEquals
            && pred.value.as_deref().is_some_and(|v| !v.is_empty());
    };
    // Presence needs no value, and a value without references needs no decoding,
    // so neither goes through `find_attr_value` (the hot path here).
    if pred.op == AttrOp::Exists {
        return true;
    }
    let raw = crate::dom::attribute_value_raw(doc, attr);
    if !raw.contains(&b'&') {
        let value = std::str::from_utf8(raw).expect("Document input is valid UTF-8");
        return matches_attr_value(value, pred);
    }
    let value = crate::dom::attribute_value(doc, attr);
    matches_attr_value(value.as_ref(), pred)
}

fn matches_attr_value(value: &str, pred: &AttrPred) -> bool {
    let expected = pred.value.as_deref().unwrap_or("");
    let case_insensitive = pred.case_insensitive;

    match pred.op {
        AttrOp::Exists => true,
        AttrOp::NotEquals => !eq(value, expected, case_insensitive),
        AttrOp::Equals => eq(value, expected, case_insensitive),
        AttrOp::Includes => value
            .split_ascii_whitespace()
            .any(|part| eq(part, expected, case_insensitive)),
        AttrOp::DashMatch => {
            eq(value, expected, case_insensitive)
                || (value.len() > expected.len()
                    && value.as_bytes().get(expected.len()) == Some(&b'-')
                    && value
                        .get(..expected.len())
                        .is_some_and(|prefix| eq(prefix, expected, case_insensitive)))
        }
        AttrOp::Prefix => value
            .get(..expected.len())
            .is_some_and(|prefix| eq(prefix, expected, case_insensitive)),
        AttrOp::Suffix => value
            .get(value.len().saturating_sub(expected.len())..)
            .is_some_and(|suffix| eq(suffix, expected, case_insensitive)),
        AttrOp::Substring => {
            if case_insensitive {
                value
                    .to_ascii_lowercase()
                    .contains(&expected.to_ascii_lowercase())
            } else {
                value.contains(expected)
            }
        }
    }
}

fn eq(left: &str, right: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn nth(index: u32, a: i32, b: i32) -> bool {
    nth_i64(i64::from(index), a, b)
}

fn nth_i64(index: i64, a: i32, b: i32) -> bool {
    let diff = index - i64::from(b);
    if a == 0 {
        diff == 0
    } else {
        diff % i64::from(a) == 0 && diff / i64::from(a) >= 0
    }
}
