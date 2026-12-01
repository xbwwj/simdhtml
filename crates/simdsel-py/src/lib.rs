//! PyO3 binding for simdsel: a parsel-shaped `Selector`.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use encoding_rs::Encoding;
use pyo3::create_exception;
use pyo3::exceptions::{
    PyAttributeError, PyException, PyIndexError, PyNotImplementedError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::types::{
    PyAny, PyAnyMethods, PyByteArray, PyBytes, PyDict, PyList, PySlice, PySliceMethods,
};
use simdhtml::character_reference::decode_character_references;
use simdhtml::parse::{EncodingMode, ParseOptions, RepairMode};
use simdsel::DropError;
use simdsel::mutable::{CommentKind, MutKind, NodeKey, Tree, TreeError};
use simdsel::prelude::{Document, Error, Selector};

create_exception!(_simdsel, CannotRemoveElementWithoutRoot, PyException);
create_exception!(
    _simdsel,
    CannotDropElementWithoutParent,
    CannotRemoveElementWithoutRoot
);

/// parsel's default XPath namespace map (EXSLT), reported by `.namespaces`.
const DEFAULT_NAMESPACES: [(&str, &str); 2] = [
    ("re", "http://exslt.org/regular-expressions"),
    ("set", "http://exslt.org/sets"),
];

/// One result item.
#[derive(Clone)]
enum Item {
    /// An element (from `css()` or an XPath node-set).
    Element(Selector<'static>),
    /// A string: an XPath text node, attribute value, or scalar result.
    Text(String),
}

/// Low-level, bs4-oriented node handle.
///
/// `Node` is the Rust side of the `simdsel.bs4` facade.  It holds a stable key
/// into a shared mutable logical tree; the tree rebuilds a preorder snapshot
/// when a query is run, so CSS semantics stay shared with `simdsel.parsel`.
#[pyclass(name = "Node", module = "simdsel._simdsel", unsendable)]
#[derive(Clone)]
pub struct PyNode {
    tree: Rc<RefCell<Tree>>,
    key: NodeKey,
}

impl PyNode {
    fn new(tree: Rc<RefCell<Tree>>, key: NodeKey) -> Self {
        Self { tree, key }
    }

    fn child(&self, key: Option<NodeKey>) -> Option<PyNode> {
        key.map(|key| PyNode::new(Rc::clone(&self.tree), key))
    }

    fn require_same_tree(&self, other: &PyNode) -> PyResult<()> {
        if Rc::ptr_eq(&self.tree, &other.tree) {
            Ok(())
        } else {
            Err(PyValueError::new_err(
                "cannot mix nodes from different documents",
            ))
        }
    }
}

#[pymethods]
impl PyNode {
    /// Parses `text` into a mutable node tree.
    #[staticmethod]
    #[pyo3(signature = (text, mode=None))]
    fn parse(text: &str, mode: Option<&str>) -> PyResult<Self> {
        let repair = repair_mode(mode)?;
        let doc = Document::parse_owned_with(
            text.as_bytes().to_vec(),
            ParseOptions {
                repair,
                encoding: EncodingMode::Utf8,
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let tree = Rc::new(RefCell::new(Tree::from_document(doc)));
        Ok(Self::new(tree, 0))
    }

    /// One of `"document"`, `"element"`, `"text"`, `"comment"`.
    #[getter]
    fn kind(&self) -> &'static str {
        let tree = self.tree.borrow();
        match tree.kind(self.key) {
            MutKind::Document => "document",
            MutKind::Element => "element",
            MutKind::Text => "text",
            MutKind::Comment => match tree.comment_kind(self.key) {
                CommentKind::Comment => "comment",
                CommentKind::Cdata => "cdata",
                CommentKind::ProcessingInstruction => "processing-instruction",
                CommentKind::Declaration => "declaration",
                CommentKind::Doctype => "doctype",
            },
        }
    }

    /// Lowercased element name, or `None` for text/comment nodes.
    #[getter]
    fn name(&self) -> Option<String> {
        self.tree.borrow().name(self.key).map(ToString::to_string)
    }

    /// Attributes as ordered `(name, value)` pairs.
    #[getter]
    fn attrs(&self) -> Vec<(String, String)> {
        self.tree.borrow().attrs(self.key).to_vec()
    }

    /// Subtree text content; comment-like nodes return their own string.
    #[getter]
    fn text(&self) -> String {
        let tree = self.tree.borrow();
        match tree.kind(self.key) {
            MutKind::Text | MutKind::Comment => tree.text(self.key).to_string(),
            _ => tree.text_content(self.key),
        }
    }

    /// Serialized HTML.
    #[getter]
    fn html(&self) -> String {
        self.tree.borrow().serialize(self.key)
    }

    /// Stable node key within the shared document.
    #[getter]
    fn node_id(&self) -> u32 {
        self.key
    }

    #[getter]
    fn is_detached(&self) -> bool {
        self.tree.borrow().is_detached(self.key)
    }

    #[getter]
    fn parent(&self) -> Option<PyNode> {
        self.child(self.tree.borrow().parent(self.key))
    }

    #[getter]
    fn first_child(&self) -> Option<PyNode> {
        self.child(self.tree.borrow().first_child(self.key))
    }

    #[getter]
    fn next_sibling(&self) -> Option<PyNode> {
        self.child(self.tree.borrow().next_sibling(self.key))
    }

    #[getter]
    fn prev_sibling(&self) -> Option<PyNode> {
        self.child(self.tree.borrow().prev_sibling(self.key))
    }

    /// Direct children in document order.
    fn children(&self) -> Vec<PyNode> {
        self.tree
            .borrow()
            .children(self.key)
            .into_iter()
            .map(|key| PyNode::new(Rc::clone(&self.tree), key))
            .collect()
    }

    /// CSS selection inside this node (descendants, not self).
    fn select(&self, query: &str) -> PyResult<Vec<PyNode>> {
        let keys = self
            .tree
            .borrow_mut()
            .query_keys(self.key, query)
            .map_err(to_py_err)?;
        Ok(keys
            .into_iter()
            .map(|key| PyNode::new(Rc::clone(&self.tree), key))
            .collect())
    }

    fn select_one(&self, query: &str) -> PyResult<Option<PyNode>> {
        Ok(self.select(query)?.into_iter().next())
    }

    /// Removes this node and its subtree from the document.
    fn decompose(&self) -> PyResult<()> {
        self.tree.borrow_mut().decompose(self.key).map_err(tree_err)
    }

    /// Removes this node from the document and returns it.
    fn extract(&self) -> PyResult<PyNode> {
        self.tree.borrow_mut().detach(self.key).map_err(tree_err)?;
        Ok(self.clone())
    }

    fn set_attr(&self, name: &str, value: &str) -> PyResult<()> {
        self.tree
            .borrow_mut()
            .set_attr(self.key, name, value)
            .map_err(tree_err)
    }

    fn del_attr(&self, name: &str) -> PyResult<()> {
        self.tree
            .borrow_mut()
            .del_attr(self.key, name)
            .map_err(tree_err)
    }

    fn set_name(&self, name: &str) -> PyResult<()> {
        self.tree
            .borrow_mut()
            .set_name(self.key, name)
            .map_err(tree_err)
    }

    fn set_text(&self, text: &str) -> PyResult<()> {
        self.tree
            .borrow_mut()
            .set_text(self.key, text)
            .map_err(tree_err)
    }

    fn set_string(&self, text: &str) -> PyResult<()> {
        self.tree
            .borrow_mut()
            .set_string(self.key, text)
            .map_err(tree_err)
    }

    fn clear(&self) {
        self.tree.borrow_mut().clear(self.key);
    }

    /// Creates a detached element in the same tree.
    fn new_element(&self, name: &str) -> PyNode {
        let key = self.tree.borrow_mut().new_element(name);
        PyNode::new(Rc::clone(&self.tree), key)
    }

    /// Creates a detached text node in the same tree.
    fn new_text(&self, text: &str) -> PyNode {
        let key = self.tree.borrow_mut().new_text(text);
        PyNode::new(Rc::clone(&self.tree), key)
    }

    /// Clones this node (and, by default, its subtree) as a detached node.
    #[pyo3(signature = (deep=true))]
    fn clone_node(&self, deep: bool) -> PyNode {
        let key = self.tree.borrow_mut().clone_node(self.key, deep);
        PyNode::new(Rc::clone(&self.tree), key)
    }

    /// Creates a detached comment-like node in the same tree.
    fn new_comment(&self, text: &str, kind: &str) -> PyResult<PyNode> {
        let kind = match kind {
            "comment" => CommentKind::Comment,
            "cdata" => CommentKind::Cdata,
            "processing-instruction" => CommentKind::ProcessingInstruction,
            "declaration" => CommentKind::Declaration,
            "doctype" => CommentKind::Doctype,
            other => {
                return Err(PyValueError::new_err(format!(
                    "unknown comment kind {other:?}"
                )));
            }
        };
        let key = self.tree.borrow_mut().new_comment(text, kind);
        Ok(PyNode::new(Rc::clone(&self.tree), key))
    }

    fn append(&self, child: &PyNode) -> PyResult<()> {
        self.require_same_tree(child)?;
        self.tree
            .borrow_mut()
            .append(self.key, child.key)
            .map_err(tree_err)
    }

    fn insert_before(&self, child: &PyNode) -> PyResult<()> {
        self.require_same_tree(child)?;
        self.tree
            .borrow_mut()
            .insert_before(self.key, child.key)
            .map_err(tree_err)
    }

    fn insert_after(&self, child: &PyNode) -> PyResult<()> {
        self.require_same_tree(child)?;
        self.tree
            .borrow_mut()
            .insert_after(self.key, child.key)
            .map_err(tree_err)
    }

    fn replace_with(&self, child: &PyNode) -> PyResult<()> {
        self.require_same_tree(child)?;
        self.tree
            .borrow_mut()
            .insert_before(self.key, child.key)
            .map_err(tree_err)?;
        self.tree.borrow_mut().decompose(self.key).map_err(tree_err)
    }
}

/// A parsel-shaped selector over one HTML document or one result.
///
/// Create a document selector with ``Selector(text=...)`` or
/// ``Selector(body=...)``, then chain :meth:`css` and :meth:`xpath`:
///
/// ```python
/// >>> from simdsel.parsel import Selector
/// >>> sel = Selector(text="<p>hi</p>")
/// >>> sel.css("p::text").get()
/// 'hi'
/// ```
///
/// Queries return a :class:`SelectorList`; :meth:`get` / :meth:`getall` turn
/// it into strings. Documents are immutable and shared by chained selectors.
///
/// Args:
///     text (str): Already decoded HTML.
///     type (str): ``"html"`` (default) or ``"text"``.
///     body (bytes): HTML bytes; the charset is sniffed unless ``encoding``
///         is given.
///     encoding (str): Charset label for ``body=`` or ``text=``.
///     namespaces (dict): XPath prefix map (stored, not resolved).
///     root: Not supported; an lxml node cannot be shared.
///     base_url (str): Stored as metadata and reported by :attr:`base_url`.
///     _expr (str): The query that produced this selector, for ``repr``.
///     huge_tree (bool): Accepted for parsel compatibility; ignored.
///     mode (str): ``"none"`` (default, fast flat parse) or ``"spec"``
///         (HTML-spec tree construction).
///
/// Raises:
///     ValueError: If no input is given, or ``type`` / ``mode`` / ``encoding``
///         is invalid.
///     NotImplementedError: For ``type="xml"`` / ``"json"`` or ``root=``.
#[pyclass(name = "Selector", module = "simdsel._simdsel", unsendable)]
#[derive(Clone)]
pub struct PySelector {
    item: Item,
    base_url: Option<String>,
    /// `_expr` from parsel, shown by `repr`.
    expr: Option<String>,
    namespaces: Rc<Vec<(String, String)>>,
    /// `"html"` or `"text"` (parsel's `Selector.type`).
    type_name: &'static str,
}

/// A parsel-shaped list of selectors.
///
/// :meth:`Selector.css` and :meth:`Selector.xpath` apply the query to every
/// item and flatten the results. The list is mutable and supports indexing,
/// slicing, iteration, ``len()`` and ``+``.
///
/// ```python
/// >>> sel = Selector(text="<b>a</b><b>b</b>")
/// >>> [item.get() for item in sel.css("b")]
/// ['<b>a</b>', '<b>b</b>']
/// ```
#[pyclass(
    name = "SelectorList",
    module = "simdsel._simdsel",
    sequence,
    unsendable
)]
pub struct PySelectorList {
    items: Vec<PySelector>,
}

fn default_namespaces() -> Rc<Vec<(String, String)>> {
    Rc::new(
        DEFAULT_NAMESPACES
            .iter()
            .map(|(prefix, uri)| ((*prefix).to_string(), (*uri).to_string()))
            .collect(),
    )
}

impl PySelector {
    /// A `::text` / `::attr()` result is a string in parsel, not an element:
    /// `.attrib` raises and chained queries are empty.
    fn wrap(&self, selector: Selector<'static>, expr: Option<String>) -> Self {
        let item = if selector.is_text() {
            Item::Text(selector.get().map(Cow::into_owned).unwrap_or_default())
        } else {
            Item::Element(selector)
        };
        Self {
            item,
            base_url: self.base_url.clone(),
            expr,
            namespaces: Rc::clone(&self.namespaces),
            type_name: "html",
        }
    }

    fn spread(&self, selector: Selector<'static>, expr: Option<String>) -> Vec<Self> {
        selector
            .split()
            .into_iter()
            .map(|part| self.wrap(part, expr.clone()))
            .collect()
    }

    fn value(&self) -> Option<String> {
        match &self.item {
            Item::Element(selector) => selector.get().map(Cow::into_owned),
            Item::Text(value) => Some(value.clone()),
        }
    }

    fn text_value(&self) -> Option<String> {
        match &self.item {
            Item::Element(selector) => selector.text().map(Cow::into_owned),
            Item::Text(value) => Some(value.clone()),
        }
    }

    fn attrib_map(&self) -> PyResult<HashMap<String, String>> {
        match &self.item {
            Item::Element(selector) => {
                Ok(selector.attrib().unwrap_or_default().into_iter().collect())
            }
            // parsel reaches through to the lxml node, so a string result is an
            // `AttributeError` rather than an empty dict.
            Item::Text(_) => Err(PyAttributeError::new_err(
                "'str' object has no attribute 'attrib'",
            )),
        }
    }

    fn repr_string(&self) -> String {
        let data = shorten(&self.value().unwrap_or_default(), 40);
        format!(
            "<Selector query={} data={}>",
            self.expr
                .as_deref()
                .map_or_else(|| "None".to_string(), py_repr),
            py_repr(&data)
        )
    }

    /// Builds the selector list for a chained query, per parsel: one item per
    /// matched node (the list level flattens across items).
    fn query_items(&self, query: &str) -> PyResult<Vec<PySelector>> {
        match &self.item {
            Item::Element(selector) => {
                let selected = selector.css(query).map_err(to_py_err)?;
                Ok(self.spread(selected, self.expr.clone()))
            }
            // parsel re-parses a string selector's text as an HTML document;
            // for anything structural that is empty.
            Item::Text(_) => Ok(Vec::new()),
        }
    }

    /// Runs `query` from every context node and returns the flattened items.
    fn xpath_items(&self, query: &str) -> PyResult<Vec<PySelector>> {
        match &self.item {
            Item::Element(selector) => {
                let selected = selector
                    .xpath(query)
                    .map_err(|error| xpath_err(error, query))?;
                Ok(self.spread(selected, Some(query.to_string())))
            }
            Item::Text(_) => Ok(Vec::new()),
        }
    }
}

impl PySelectorList {
    fn collect(items: Vec<PySelector>) -> Self {
        Self { items }
    }
}

#[pymethods]
impl PySelector {
    #[new]
    #[allow(clippy::too_many_arguments)] // mirrors parsel's constructor
    #[pyo3(signature = (text=None, r#type=None, body=None, encoding=None, namespaces=None, root=None, base_url=None, _expr=None, huge_tree=None, mode=None))]
    fn new(
        py: Python<'_>,
        text: Option<&str>,
        r#type: Option<&str>,
        body: Option<&Bound<'_, PyAny>>,
        encoding: Option<String>,
        namespaces: Option<&Bound<'_, PyAny>>,
        root: Option<&Bound<'_, PyAny>>,
        base_url: Option<String>,
        _expr: Option<String>,
        huge_tree: Option<bool>,
        mode: Option<&str>,
    ) -> PyResult<Self> {
        let _ = (py, huge_tree);
        if root.is_some_and(|root| !root.is_none()) {
            return Err(PyNotImplementedError::new_err(
                "simdsel is not lxml: root= (an lxml node) is not supported",
            ));
        }
        let type_name = match r#type {
            None | Some("html") => "html",
            Some("text") => "text",
            Some("xml") | Some("json") => {
                return Err(PyNotImplementedError::new_err(format!(
                    "simdsel only parses HTML: type={:?} is not supported",
                    r#type.unwrap_or_default()
                )));
            }
            Some(other) => return Err(PyValueError::new_err(format!("Invalid type: {other}"))),
        };

        let namespace_map = merge_namespaces(namespaces)?;

        // `type="text"` keeps the string as the selector's value, like parsel.
        if type_name == "text" {
            let text = text.filter(|text| !text.is_empty()).ok_or_else(|| {
                PyValueError::new_err("Selector needs text, body, or root arguments")
            })?;
            let selector = Self {
                item: Item::Text(text.to_string()),
                base_url,
                expr: _expr,
                namespaces: namespace_map,
                type_name: "text",
            };
            return Ok(selector);
        }

        let encoding = explicit_encoding(encoding.as_deref())?;
        let repair = repair_mode(mode)?;
        let (bytes, options) = match (text, body) {
            // `text` is already Unicode.  Like parsel, an explicit `encoding=`
            // round-trips it through that encoding before parsing (characters
            // the encoding cannot represent end up as character references
            // instead of being lost), and an absent one leaves the bytes as the
            // UTF-8 they are: `<meta charset>` in already decoded text is
            // document data, not a hint that should re-read it as legacy bytes.
            (Some(text), _) => match encoding {
                Some(encoding) => (
                    encoding.encode(text).0.into_owned(),
                    ParseOptions {
                        repair,
                        encoding: EncodingMode::Explicit(encoding),
                    },
                ),
                None => (
                    text.as_bytes().to_vec(),
                    ParseOptions {
                        repair,
                        encoding: EncodingMode::Utf8,
                    },
                ),
            },
            // `body=` is bytes off the wire, so the charset comes from `encoding=`
            // or, absent that, from the spec's sniffing algorithm (the
            // documented deviation from parsel's hard-coded utf-8).
            (None, Some(body)) => {
                let body = body_bytes(body)?;
                if body.is_empty() {
                    return Err(PyValueError::new_err(
                        "Selector needs text, body, or root arguments",
                    ));
                }
                (
                    body,
                    match encoding {
                        Some(encoding) => ParseOptions {
                            repair,
                            encoding: EncodingMode::Explicit(encoding),
                        },
                        None => ParseOptions {
                            repair,
                            ..Default::default()
                        },
                    },
                )
            }
            (None, None) => {
                return Err(PyValueError::new_err(
                    "Selector needs text, body, or root arguments",
                ));
            }
        };

        let selector = Selector::from_vec_with(bytes, options)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            item: Item::Element(selector),
            base_url,
            expr: _expr,
            namespaces: namespace_map,
            type_name: "html",
        })
    }

    /// Parses a list of byte buffers into document selectors.
    ///
    /// Args:
    ///     bodies (Iterable[bytes]): HTML byte buffers.
    ///
    /// Returns:
    ///     list[Selector]
    #[staticmethod]
    fn parse_many(bodies: Vec<Vec<u8>>) -> PyResult<Vec<PySelector>> {
        bodies
            .into_iter()
            .map(|body| {
                let selector = Selector::from_vec_with(body, ParseOptions::default())
                    .map_err(|error| PyValueError::new_err(error.to_string()))?;
                Ok(Self {
                    item: Item::Element(selector),
                    base_url: None,
                    expr: None,
                    namespaces: default_namespaces(),
                    type_name: "html",
                })
            })
            .collect()
    }

    /// The stored base URL, if any. simdsel never fetches anything.
    #[getter]
    fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    /// parsel's ``Selector.type``: ``"html"`` or ``"text"``.
    #[getter]
    fn r#type(&self) -> &'static str {
        self.type_name
    }

    /// Not supported: simdsel has no lxml node.
    ///
    /// Raises:
    ///     NotImplementedError: Always.
    #[getter]
    fn root(&self) -> PyResult<()> {
        Err(PyNotImplementedError::new_err(
            "simdsel is not lxml: there is no .root node",
        ))
    }

    /// Namespace prefixes reported to ``xpath()`` (parsel's EXSLT defaults).
    #[getter]
    fn namespaces(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let dict = PyDict::new(py);
        for (prefix, uri) in self.namespaces.iter() {
            dict.set_item(prefix, uri)?;
        }
        Ok(dict.into_any().unbind())
    }

    /// The class returned by :meth:`css` and :meth:`xpath`.
    #[getter]
    fn selectorlist_cls(&self, py: Python<'_>) -> Py<PyAny> {
        py.get_type::<PySelectorList>().into_any().unbind()
    }

    /// Compiles and evaluates a CSS selector inside the current items.
    ///
    /// The current item itself is not matched; use ``:scope`` to include it.
    /// ``::text`` and ``::attr(name)`` select text and attribute values.
    ///
    /// Args:
    ///     query (str): A CSS selector.
    ///
    /// Returns:
    ///     SelectorList: One selector per match, in document order.
    ///
    /// Raises:
    ///     ValueError: If ``query`` does not parse.
    fn css(&self, query: &str) -> PyResult<PySelectorList> {
        Ok(PySelectorList::collect(self.query_items(query)?))
    }

    /// Evaluates an XPath 1.0 expression.
    ///
    /// Node-sets become element or text selectors; scalars become string
    /// selectors. Namespace prefixes are accepted but not resolved (the DOM
    /// stores local names), and variables are not supported.
    ///
    /// Args:
    ///     query (str): An XPath 1.0 expression.
    ///     namespaces (dict): Accepted for parsel compatibility.
    ///     **kwargs: XPath variables; passing any raises.
    ///
    /// Returns:
    ///     SelectorList: One selector per node or scalar.
    ///
    /// Raises:
    ///     ValueError: If ``query`` does not parse or evaluate.
    ///     NotImplementedError: If variables are passed.
    #[pyo3(signature = (query, namespaces=None, **kwargs))]
    fn xpath(
        &self,
        query: &str,
        namespaces: Option<&Bound<'_, PyAny>>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PySelectorList> {
        if namespaces.is_some_and(|map| !map.is_none()) {
            // Prefixes cannot change the result: selectors match local names.
        }
        if let Some(kwargs) = kwargs
            && !kwargs.is_empty()
        {
            return Err(PyNotImplementedError::new_err(
                "XPath variables ($name) are not supported",
            ));
        }
        Ok(PySelectorList::collect(self.xpath_items(query)?))
    }

    /// The serialized value of the first item.
    ///
    /// For an element this is the original source slice, not a
    /// re-serialization. Returns ``None`` when there is no first item.
    ///
    /// Returns:
    ///     str | None
    fn get(&self) -> Option<String> {
        self.value()
    }

    /// The serialized values of all items.
    ///
    /// Returns:
    ///     list[str]: One value per item (a one-element list for a Selector).
    fn getall(&self) -> Vec<String> {
        self.value().into_iter().collect()
    }

    /// Alias for :meth:`get`.
    fn extract(&self) -> Option<String> {
        self.get()
    }

    /// Alias for :meth:`get`.
    fn extract_first(&self) -> Option<String> {
        self.get()
    }

    /// The text content of the first item.
    ///
    /// Elements return their subtree text; text items return themselves.
    ///
    /// Returns:
    ///     str | None
    #[getter]
    fn text(&self) -> Option<String> {
        self.text_value()
    }

    /// The attributes of the first element item.
    ///
    /// Returns:
    ///     dict[str, str]
    ///
    /// Raises:
    ///     AttributeError: If the first item is a string.
    #[getter]
    fn attrib(&self) -> PyResult<HashMap<String, String>> {
        self.attrib_map()
    }

    /// Applies a Python ``re`` pattern to :meth:`get` and returns all matches.
    ///
    /// The pattern language is CPython's ``re``. A named group ``extract``
    /// takes precedence; otherwise ``findall`` is flattened.
    ///
    /// Args:
    ///     pattern (str | re.Pattern): A pattern or a compiled pattern.
    ///     replace_entities (bool): Decode character references except
    ///         ``&amp;`` and ``&lt;``.
    ///
    /// Returns:
    ///     list[str]
    #[pyo3(signature = (pattern, replace_entities=true))]
    fn re(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, PyAny>,
        replace_entities: bool,
    ) -> PyResult<Vec<String>> {
        let Some(value) = self.value() else {
            return Ok(Vec::new());
        };
        extract_regex(py, pattern, &value, replace_entities)
    }

    /// Returns the first match of :meth:`re`, or ``default``.
    ///
    /// Args:
    ///     pattern (str | re.Pattern): A pattern or a compiled pattern.
    ///     default (str): Value returned when there is no match.
    ///     replace_entities (bool): As in :meth:`re`.
    ///
    /// Returns:
    ///     str | None
    #[pyo3(signature = (pattern, default=None, replace_entities=true))]
    fn re_first(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, PyAny>,
        default: Option<String>,
        replace_entities: bool,
    ) -> PyResult<Option<String>> {
        let Some(value) = self.value() else {
            return Ok(default);
        };
        let mut matches = extract_regex(py, pattern, &value, replace_entities)?;
        Ok((!matches.is_empty())
            .then(|| matches.swap_remove(0))
            .or(default))
    }

    /// Removes the matched element and its subtree from the document.
    ///
    /// Raises:
    ///     CannotRemoveElementWithoutRoot: If the item is a string / pseudo-element.
    ///     CannotDropElementWithoutParent: If the item is the root element or
    ///         has already been dropped.
    fn drop(&self) -> PyResult<()> {
        match &self.item {
            Item::Text(_) => Err(CannotRemoveElementWithoutRoot::new_err(
                "The node you're trying to drop has no root, are you trying to drop a pseudo-element?",
            )),
            Item::Element(selector) => selector.drop().map_err(drop_err),
        }
    }

    fn __bool__(&self) -> bool {
        self.value().is_some_and(|value| !value.is_empty())
    }

    fn __str__(&self) -> String {
        self.get().unwrap_or_default()
    }

    fn __repr__(&self) -> String {
        self.repr_string()
    }
}

#[pymethods]
impl PySelectorList {
    /// Number of items.
    fn __len__(&self) -> usize {
        self.items.len()
    }

    /// Integer index or Python slice access.
    fn __getitem__(&self, py: Python<'_>, index: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        if let Ok(index) = index.extract::<isize>() {
            let len = self.items.len() as isize;
            let index = if index < 0 { len + index } else { index };
            if index < 0 || index >= len {
                return Err(PyIndexError::new_err("SelectorList index out of range"));
            }
            return Ok(Py::new(py, self.items[index as usize].clone())?.into_any());
        }
        if let Ok(slice) = index.cast::<PySlice>() {
            let indices = slice.indices(self.items.len() as isize)?;
            let mut items = Vec::with_capacity(indices.slicelength);
            for k in 0..indices.slicelength {
                let idx = indices.start + k as isize * indices.step;
                items.push(self.items[idx as usize].clone());
            }
            return Ok(Py::new(py, PySelectorList::collect(items))?.into_any());
        }
        Err(PyTypeError::new_err(
            "SelectorList index must be int or slice",
        ))
    }

    fn __iter__(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let list = PyList::new(
            py,
            self.items
                .iter()
                .map(|item| Py::new(py, item.clone()))
                .collect::<PyResult<Vec<_>>>()?,
        )?;
        Ok(list.as_any().try_iter()?.into_any().unbind())
    }

    /// `list + list` returns a plain list of selectors, as in parsel.
    fn __add__(&self, py: Python<'_>, other: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let mut items: Vec<Py<PySelector>> = self
            .items
            .iter()
            .map(|item| Py::new(py, item.clone()))
            .collect::<PyResult<_>>()?;
        let other = other.try_iter()?;
        for item in other {
            let selector: Py<PySelector> = item?.extract()?;
            items.push(selector);
        }
        Ok(PyList::new(py, items)?.into_any().unbind())
    }

    /// Appends a selector to the list.
    fn append(&mut self, item: PyRef<'_, PySelector>) {
        self.items.push(item.clone());
    }

    /// Appends every item of ``other`` to the list.
    fn extend(&mut self, other: &Bound<'_, PyAny>) -> PyResult<()> {
        for item in other.try_iter()? {
            self.items
                .push(item?.extract::<PyRef<'_, PySelector>>()?.clone());
        }
        Ok(())
    }

    /// Inserts a selector at ``index``.
    fn insert(&mut self, index: isize, item: PyRef<'_, PySelector>) {
        let len = self.items.len() as isize;
        let index = index.clamp(0, len) as usize;
        self.items.insert(index, item.clone());
    }

    /// Removes and returns the selector at ``index`` (default: last).
    #[pyo3(signature = (index=-1))]
    fn pop(&mut self, index: isize) -> PyResult<PySelector> {
        let len = self.items.len() as isize;
        let index = if index < 0 { len + index } else { index };
        if index < 0 || index >= len {
            return Err(PyIndexError::new_err("pop index out of range"));
        }
        Ok(self.items.remove(index as usize))
    }

    /// Removes every item.
    fn clear(&mut self) {
        self.items.clear();
    }

    /// Applies a CSS selector to every item and flattens the result.
    ///
    /// Args:
    ///     query (str): A CSS selector.
    ///
    /// Returns:
    ///     SelectorList
    ///
    /// Raises:
    ///     ValueError: If ``query`` does not parse.
    fn css(&self, query: &str) -> PyResult<PySelectorList> {
        let mut items = Vec::new();
        for item in &self.items {
            items.append(&mut item.query_items(query)?);
        }
        Ok(PySelectorList::collect(items))
    }

    /// Evaluates an XPath expression on every item and flattens the result.
    ///
    /// Args:
    ///     query (str): An XPath 1.0 expression.
    ///     namespaces (dict): Accepted for parsel compatibility.
    ///     **kwargs: XPath variables; passing any raises.
    ///
    /// Returns:
    ///     SelectorList
    ///
    /// Raises:
    ///     ValueError: If ``query`` does not parse or evaluate.
    ///     NotImplementedError: If variables are passed.
    #[pyo3(signature = (query, namespaces=None, **kwargs))]
    fn xpath(
        &self,
        query: &str,
        namespaces: Option<&Bound<'_, PyAny>>,
        kwargs: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<PySelectorList> {
        let _ = namespaces;
        if let Some(kwargs) = kwargs
            && !kwargs.is_empty()
        {
            return Err(PyNotImplementedError::new_err(
                "XPath variables ($name) are not supported",
            ));
        }
        let mut items = Vec::new();
        for item in &self.items {
            items.append(&mut item.xpath_items(query)?);
        }
        Ok(PySelectorList::collect(items))
    }

    /// The first item's value, or ``default`` when the list is empty.
    ///
    /// Args:
    ///     default (str): Value returned for an empty list.
    ///
    /// Returns:
    ///     str | None
    #[pyo3(signature = (default=None))]
    fn get(&self, default: Option<String>) -> Option<String> {
        match self.items.first() {
            Some(item) => item.get(),
            None => default,
        }
    }

    /// All items' values.
    ///
    /// Returns:
    ///     list[str]
    fn getall(&self) -> Vec<String> {
        self.items.iter().filter_map(|item| item.get()).collect()
    }

    /// Alias for :meth:`getall`.
    fn extract(&self) -> Vec<String> {
        self.getall()
    }

    /// Alias for :meth:`get`.
    #[pyo3(signature = (default=None))]
    fn extract_first(&self, default: Option<String>) -> Option<String> {
        self.get(default)
    }

    /// The text content of every item.
    ///
    /// Returns:
    ///     list[str]
    #[getter]
    fn text(&self) -> Vec<String> {
        self.items.iter().filter_map(|item| item.text()).collect()
    }

    /// The attributes of the first item.
    ///
    /// Returns:
    ///     dict[str, str]
    ///
    /// Raises:
    ///     AttributeError: If the first item is a string.
    #[getter]
    fn attrib(&self) -> PyResult<HashMap<String, String>> {
        match self.items.first() {
            Some(item) => item.attrib_map(),
            None => Ok(HashMap::new()),
        }
    }

    /// Applies a regex to every item's value and flattens the matches.
    ///
    /// Args:
    ///     pattern (str | re.Pattern): A pattern or a compiled pattern.
    ///     replace_entities (bool): Decode character references except
    ///         ``&amp;`` and ``&lt;``.
    ///
    /// Returns:
    ///     list[str]
    #[pyo3(signature = (pattern, replace_entities=true))]
    fn re(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, PyAny>,
        replace_entities: bool,
    ) -> PyResult<Vec<String>> {
        let mut out = Vec::new();
        for item in &self.items {
            if let Some(value) = item.value() {
                out.extend(extract_regex(py, pattern, &value, replace_entities)?);
            }
        }
        Ok(out)
    }

    /// The first match across items, or ``default``.
    ///
    /// Args:
    ///     pattern (str | re.Pattern): A pattern or a compiled pattern.
    ///     default (str): Value returned when there is no match.
    ///     replace_entities (bool): As in :meth:`re`.
    ///
    /// Returns:
    ///     str | None
    #[pyo3(signature = (pattern, default=None, replace_entities=true))]
    fn re_first(
        &self,
        py: Python<'_>,
        pattern: &Bound<'_, PyAny>,
        default: Option<String>,
        replace_entities: bool,
    ) -> PyResult<Option<String>> {
        for item in &self.items {
            if let Some(value) = item.value() {
                let mut matches = extract_regex(py, pattern, &value, replace_entities)?;
                if !matches.is_empty() {
                    return Ok(Some(matches.swap_remove(0)));
                }
            }
        }
        Ok(default)
    }

    /// Removes every matched element and its subtree from the document.
    ///
    /// Raises:
    ///     CannotRemoveElementWithoutRoot: If an item is a string / pseudo-element.
    ///     CannotDropElementWithoutParent: If an item is the root element or
    ///         has already been dropped.
    fn drop(&self) -> PyResult<()> {
        for item in &self.items {
            item.drop()?;
        }
        Ok(())
    }

    fn __bool__(&self) -> bool {
        !self.items.is_empty()
    }

    fn __repr__(&self) -> String {
        let items: Vec<String> = self.items.iter().map(PySelector::repr_string).collect();
        format!("[{}]", items.join(", "))
    }
}

/// `repr(str)` with Python's quote choice: single quotes unless the text has
/// a single quote and no double quote.
fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch == quote => {
                out.push('\\');
                out.push(ch);
            }
            ch => out.push(ch),
        }
    }
    out.push(quote);
    out
}

/// parsel's `shorten(text, width)` for `repr`.
fn shorten(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// The `type=` / positional `body` conversions.
fn body_bytes(body: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(bytes) = body.cast::<PyBytes>() {
        return Ok(bytes.as_bytes().to_vec());
    }
    if let Ok(bytes) = body.cast::<PyByteArray>() {
        // SAFETY: the bytes are copied before the bytearray can be mutated.
        return Ok(unsafe { bytes.as_bytes() }.to_vec());
    }
    if let Ok(bytes) = body.extract::<Vec<u8>>() {
        // memoryview and other buffers.
        return Ok(bytes);
    }
    Err(PyTypeError::new_err(format!(
        "body argument should be of type bytes or bytearray, got {}",
        body.get_type()
            .name()
            .map(|name| name.to_string())
            .unwrap_or_default()
    )))
}

/// `namespaces=` (defaults + the caller's map).
fn merge_namespaces(map: Option<&Bound<'_, PyAny>>) -> PyResult<Rc<Vec<(String, String)>>> {
    let mut out: Vec<(String, String)> = DEFAULT_NAMESPACES
        .iter()
        .map(|(prefix, uri)| ((*prefix).to_string(), (*uri).to_string()))
        .collect();
    if let Some(map) = map
        && !map.is_none()
    {
        for (key, value) in map.cast::<PyDict>()?.iter() {
            out.push((key.extract()?, value.extract()?));
        }
    }
    Ok(Rc::new(out))
}

/// The `encoding=` keyword: a charset label such as `"utf-8"` or `"gbk"`.
///
/// `None` (or an empty label) means "let the parser sniff", which is what
/// parsel does when no encoding is passed.
fn explicit_encoding(label: Option<&str>) -> PyResult<Option<&'static Encoding>> {
    let Some(label) = label.map(str::trim).filter(|label| !label.is_empty()) else {
        return Ok(None);
    };
    simdhtml::encoding::lookup(label)
        .map(Some)
        .ok_or_else(|| PyValueError::new_err(format!("unknown encoding {label:?}")))
}

/// The `mode=` keyword: which tree-construction mode to parse with.
///
/// `none` is the default (no repair; the tree is the flat start/end-tag
/// result) and `spec` is full WHATWG compatibility.
fn repair_mode(mode: Option<&str>) -> PyResult<RepairMode> {
    Ok(match mode.unwrap_or("none").to_ascii_lowercase().as_str() {
        "none" | "" => RepairMode::None,
        "spec" => RepairMode::Spec,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown parse mode {other:?}: expected \"none\" or \"spec\""
            )));
        }
    })
}

/// parsel's `utils.extract_regex`, on CPython's `re`.
///
/// The policy is parsel's, verbatim:
///
/// * a `str` pattern is compiled with `re.UNICODE`; a compiled pattern keeps
///   its own flags (so `re.compile(p, re.I)` means what it means in Python);
/// * a named group `extract` wins and is taken from the **first** match
///   (`search`, not `finditer`);
/// * otherwise `findall` is used and its tuples are flattened;
/// * `replace_entities` decodes references in each extracted string except
///   `&amp;` / `&lt;` (w3lib's `keep` list), *after* matching.
fn extract_regex(
    py: Python<'_>,
    pattern: &Bound<'_, PyAny>,
    text: &str,
    replace_entities: bool,
) -> PyResult<Vec<String>> {
    let module = py.import("re")?;
    let regex = if pattern.extract::<String>().is_ok() {
        module.call_method1("compile", (pattern, module.getattr("UNICODE")?))?
    } else {
        pattern.clone()
    };

    let mut out = Vec::new();
    // `groupindex` is a mappingproxy, not a dict.
    let extract_named = regex.getattr("groupindex")?.contains("extract")?;
    if extract_named {
        let found = regex.call_method1("search", (text,))?;
        if !found.is_none() {
            let value = found.call_method1("group", ("extract",))?;
            if !value.is_none() {
                out.push(value.extract::<String>()?);
            }
        }
    } else {
        let matches = regex.call_method1("findall", (text,))?;
        flatten_strings(&matches, &mut out)?;
    }

    if replace_entities {
        for item in out.iter_mut() {
            let decoded = keep_lt_amp_entities(item);
            *item = decoded;
        }
    }
    Ok(out)
}

/// `parsel.utils.flatten` over `re.findall` output (strings and tuples of
/// strings; strings are leaves even though they are iterable).
fn flatten_strings(value: &Bound<'_, PyAny>, out: &mut Vec<String>) -> PyResult<()> {
    if let Ok(text) = value.extract::<String>() {
        out.push(text);
        return Ok(());
    }
    for item in value.try_iter()? {
        flatten_strings(&item?, out)?;
    }
    Ok(())
}

/// w3lib's `replace_entities(..., keep=["lt", "amp"])`: decode every character
/// reference except `&lt;` and `&amp;`, which stay literal.
fn keep_lt_amp_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some(offset) = text[pos..].find('&') {
        let start = pos + offset;
        out.push_str(&text[pos..start]);
        // Character references are short; `;` terminates this one.  A `&`
        // without a `;` nearby is literal text.
        let end = bytes[start + 1..]
            .iter()
            .position(|&byte| byte == b';')
            .filter(|&distance| distance <= 32)
            .map(|distance| start + 1 + distance);
        let Some(end) = end else {
            out.push('&');
            pos = start + 1;
            continue;
        };
        let name = &text[start + 1..end];
        if name.eq_ignore_ascii_case("amp") || name.eq_ignore_ascii_case("lt") {
            out.push_str(&text[start..=end]);
        } else {
            out.push_str(&decode_character_references(&text[start..=end], false));
        }
        pos = end + 1;
    }
    out.push_str(&text[pos..]);
    out
}

fn tree_err(error: TreeError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

fn drop_err(error: DropError) -> PyErr {
    match error {
        DropError::PseudoElement => CannotRemoveElementWithoutRoot::new_err(error.to_string()),
        DropError::Root => CannotDropElementWithoutParent::new_err(error.to_string()),
    }
}

fn to_py_err(error: Error) -> PyErr {
    PyValueError::new_err(error.to_string())
}

fn xpath_err(error: Error, query: &str) -> PyErr {
    PyValueError::new_err(format!("XPath error: {error} in {query}"))
}

/// Python extension module `simdsel._simdsel`.
#[pymodule]
fn _simdsel(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyNode>()?;
    m.add_class::<PySelector>()?;
    m.add_class::<PySelectorList>()?;
    m.add(
        "CannotRemoveElementWithoutRoot",
        m.py().get_type::<CannotRemoveElementWithoutRoot>(),
    )?;
    m.add(
        "CannotDropElementWithoutParent",
        m.py().get_type::<CannotDropElementWithoutParent>(),
    )?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
