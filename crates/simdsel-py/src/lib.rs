//! Low-level PyO3 bindings for simdsel.
//!
//! Only [`PyNode`] is exported: parse entry points, CSS/XPath selection,
//! navigation and value access. The parsel-shaped `Selector` / `SelectorList`
//! facade lives in Python (`simdsel/parsel.py`), where it can subclass `list`
//! and implement parsel's policy without leaking into Rust.
//!
//! `drop()` returns a status instead of raising so that Python owns the
//! exception surface (`CannotRemoveElementWithoutRoot` and friends).

use encoding_rs::Encoding;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use simdhtml::document::node::NodeKind;
use simdhtml::parse::{EncodingMode, ParseOptions, RepairMode};
use simdsel::document::Document;
use simdsel::error::DropError;
use simdsel::select::Select;
use simdsel::selection::{Node, Selection};
use simdsel::xpath::value::RefKind;

#[derive(Clone)]
enum Item {
    /// A node in a parsed document (element, text, comment or the document).
    Node(Node<'static>),
    /// An XPath scalar or a `type="text"` value.
    Text(String),
}

/// A parsed document node, a query result node, or an extracted string.
///
/// This is the only primitive the Python facade needs: every `Selector` wraps
/// one `Node`, and `css()` / `xpath()` return more of them. A `Node` keeps its
/// document alive, and all handles derived from one parse share the document,
/// query cache and drop state.
#[pyclass(name = "Node", module = "simdsel._simdsel", unsendable)]
#[derive(Clone)]
pub struct PyNode {
    item: Item,
}

impl PyNode {
    fn from_selection(selection: &Selection<'static>) -> Self {
        let item = match selection.first() {
            Some(node) => match node.kind() {
                RefKind::Element | RefKind::Document | RefKind::Comment => Item::Node(node),
                // parsel models text and attribute results as strings.
                RefKind::Text | RefKind::Attribute => Item::Text(node.text().into_owned()),
            },
            None => Item::Text(
                selection
                    .get()
                    .map(|value| value.into_owned())
                    .unwrap_or_default(),
            ),
        };
        Self { item }
    }

    fn spread(selection: Selection<'static>) -> Vec<Self> {
        selection.split().iter().map(Self::from_selection).collect()
    }

    fn value(&self) -> String {
        match &self.item {
            Item::Node(node) => node.html(),
            Item::Text(value) => value.clone(),
        }
    }
}

#[pymethods]
impl PyNode {
    /// Parses HTML bytes into a document node.
    ///
    /// Args:
    ///     body (bytes): HTML bytes.
    ///     mode (str): ``"none"`` (default) or ``"spec"``.
    ///     encoding (str): A charset label. When omitted, the charset is
    ///         sniffed from a BOM or ``<meta charset>``.
    ///
    /// Returns:
    ///     Node: The document node.
    #[staticmethod]
    #[pyo3(signature = (body, mode=None, encoding=None))]
    fn parse(body: &[u8], mode: Option<&str>, encoding: Option<&str>) -> PyResult<Self> {
        let encoding = match explicit_encoding(encoding)? {
            Some(encoding) => EncodingMode::Explicit(encoding),
            None => EncodingMode::Sniff,
        };
        let doc = Document::parse_owned_with(
            body.to_vec(),
            ParseOptions::new(encoding, repair_mode(mode)?),
        )
        .map_err(parse_err)?;
        Ok(Self {
            item: Item::Node(doc.root()),
        })
    }

    /// Parses already decoded text into a document node.
    ///
    /// Args:
    ///     text (str): HTML text, taken as UTF-8 unless ``encoding`` is given.
    ///     mode (str): ``"none"`` (default) or ``"spec"``.
    ///     encoding (str): Encoding used to round-trip ``text`` before parsing.
    ///
    /// Returns:
    ///     Node: The document node.
    #[staticmethod]
    #[pyo3(signature = (text, mode=None, encoding=None))]
    fn parse_text(text: &str, mode: Option<&str>, encoding: Option<&str>) -> PyResult<Self> {
        let repair = repair_mode(mode)?;
        let doc = match explicit_encoding(encoding)? {
            // parsel lets an explicit encoding re-interpret already decoded
            // text, so round-trip through that charset.
            Some(encoding) => Document::parse_owned_with(
                encoding.encode(text).0.into_owned(),
                ParseOptions::new(EncodingMode::Explicit(encoding), repair),
            ),
            None => Document::parse_string_with(text.to_owned(), repair),
        }
        .map_err(parse_err)?;
        Ok(Self {
            item: Item::Node(doc.root()),
        })
    }

    /// Creates a scalar string node (parsel's ``type="text"``).
    #[staticmethod]
    fn scalar(value: String) -> Self {
        Self {
            item: Item::Text(value),
        }
    }

    /// One of ``"document"``, ``"element"``, ``"text"`` or ``"comment"``.
    #[getter]
    fn kind(&self) -> &'static str {
        match &self.item {
            Item::Text(_) => "text",
            Item::Node(node) => {
                let raw = node.document().as_raw();
                match raw.node(node.node_id()).kind() {
                    NodeKind::Document => "document",
                    NodeKind::Element => "element",
                    NodeKind::Text => "text",
                    NodeKind::Comment => "comment",
                }
            }
        }
    }

    /// Whether this is an element node.
    #[getter]
    fn is_element(&self) -> bool {
        matches!(&self.item, Item::Node(node) if node.kind() == RefKind::Element)
    }

    /// Lowercased element name, or ``None`` for other node kinds.
    #[getter]
    fn name(&self) -> Option<String> {
        match &self.item {
            Item::Node(node) => node.name().map(|name| name.into_owned()),
            Item::Text(_) => None,
        }
    }

    /// Attributes as ordered ``(name, value)`` pairs.
    #[getter]
    fn attrs(&self) -> Vec<(String, String)> {
        match &self.item {
            Item::Node(node) if node.kind() == RefKind::Element => node.attrs(),
            _ => Vec::new(),
        }
    }

    /// Text content: a text/scalar value, or an element's subtree text.
    #[getter]
    fn text(&self) -> String {
        match &self.item {
            Item::Node(node) => node.text().into_owned(),
            Item::Text(value) => value.clone(),
        }
    }

    /// Source HTML for elements and documents; the string for scalars.
    #[getter]
    fn html(&self) -> String {
        self.value()
    }

    #[getter]
    fn node_id(&self) -> Option<u32> {
        match &self.item {
            Item::Node(node) => Some(node.node_id()),
            Item::Text(_) => None,
        }
    }

    #[getter]
    fn is_detached(&self) -> bool {
        match &self.item {
            Item::Node(node) => node.is_detached(),
            Item::Text(_) => false,
        }
    }

    #[getter]
    fn parent(&self) -> Option<Self> {
        match &self.item {
            Item::Node(node) => node.parent().map(|node| Self {
                item: Item::Node(node),
            }),
            Item::Text(_) => None,
        }
    }

    #[getter]
    fn first_child(&self) -> Option<Self> {
        match &self.item {
            Item::Node(node) => node.first_child().map(|node| Self {
                item: Item::Node(node),
            }),
            Item::Text(_) => None,
        }
    }

    #[getter]
    fn next_sibling(&self) -> Option<Self> {
        match &self.item {
            Item::Node(node) => node.next_sibling().map(|node| Self {
                item: Item::Node(node),
            }),
            Item::Text(_) => None,
        }
    }

    /// Direct children in document order.
    fn children(&self) -> Vec<Self> {
        match &self.item {
            Item::Node(node) => node
                .children()
                .into_iter()
                .map(|node| Self {
                    item: Item::Node(node),
                })
                .collect(),
            Item::Text(_) => Vec::new(),
        }
    }

    /// CSS selection inside this node's descendants (not the node itself).
    fn css(&self, query: &str) -> PyResult<Vec<Self>> {
        match &self.item {
            Item::Node(node) => {
                let selected = node
                    .css(query)
                    .map_err(|error| PyValueError::new_err(error.to_string()))?;
                Ok(Self::spread(selected))
            }
            Item::Text(_) => Ok(Vec::new()),
        }
    }

    /// The first CSS match, if any.
    fn css_one(&self, query: &str) -> PyResult<Option<Self>> {
        Ok(self.css(query)?.into_iter().next())
    }

    /// XPath 1.0 selection inside this node's descendants (not the node itself).
    fn xpath(&self, query: &str) -> PyResult<Vec<Self>> {
        match &self.item {
            Item::Node(node) => {
                let selected = node.xpath(query).map_err(|error| {
                    PyValueError::new_err(format!("XPath error: {error} in {query}"))
                })?;
                Ok(Self::spread(selected))
            }
            Item::Text(_) => Ok(Vec::new()),
        }
    }

    /// Removes this node and its subtree from the document.
    ///
    /// Returns:
    ///     str | None: ``None`` on success, ``"pseudo"`` for a string /
    ///     pseudo-element, or ``"root"`` for the root or an already dropped
    ///     node.
    fn drop(&self) -> Option<&'static str> {
        match &self.item {
            Item::Text(_) => Some("pseudo"),
            Item::Node(node) => match node.drop() {
                Ok(()) => None,
                Err(DropError::PseudoElement) => Some("pseudo"),
                Err(DropError::Root) => Some("root"),
            },
        }
    }
}

fn parse_err(error: simdsel::error::Error) -> PyErr {
    PyValueError::new_err(error.to_string())
}

/// The `encoding=` keyword: a charset label such as `"utf-8"` or `"gbk"`.
///
/// `None` (or an empty label) means "let the parser decide".
fn explicit_encoding(label: Option<&str>) -> PyResult<Option<&'static Encoding>> {
    let Some(label) = label.map(str::trim).filter(|label| !label.is_empty()) else {
        return Ok(None);
    };
    simdhtml::encoding::lookup(label)
        .map(Some)
        .ok_or_else(|| PyValueError::new_err(format!("unknown encoding {label:?}")))
}

/// The `mode=` keyword: which tree-construction mode to parse with.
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

/// Python extension module `simdsel._simdsel`.
#[pymodule]
fn _simdsel(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyNode>()?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
