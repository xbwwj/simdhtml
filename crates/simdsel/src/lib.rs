//! Fast CSS and XPath selection over HTML.
//!
//! ```
//! use simdsel::{Document, Select};
//!
//! let html = r#"<div class="item"><h2>First &amp; best</h2><a href="/one">one</a></div>"#;
//!
//! let doc = Document::from_text(html)?;
//! assert_eq!(doc.css(".item h2::text")?.get(), Some("First & best".into()));
//! assert_eq!(doc.css("a::attr(href)")?.get(), Some("/one".into()));
//! assert_eq!(doc.xpath("//div/@class")?.get(), Some("item".into()));
//! # Ok::<(), simdsel::Error>(())
//! ```
//!
//! # Selecting
//!
//! [`Document`] is the parsed document. [`Select::css`] and [`Select::xpath`]
//! return a [`Selection`], and selecting from a `Selection` searches inside its
//! element nodes. Results are in document order; the roots themselves are not
//! matched unless you use `:scope`.
//!
//! ```
//! use simdsel::{Document, Select};
//!
//! let html = r#"<ul><li><b>1</b></li><li><b>2</b></li></ul>"#;
//! let items = Document::from_text(html)?.css("li")?;
//!
//! assert_eq!(items.len(), 2);
//! assert_eq!(items.css("b::text")?.getall(), vec!["1", "2"]);
//! # Ok::<(), simdsel::Error>(())
//! ```
//!
//! Two pseudo-elements are part of the extraction language rather than standard
//! CSS: `::text` selects text content and `::attr(name)` selects an attribute
//! value.
//!
//! | Method | Result |
//! | --- | --- |
//! | [`get`](Selection::get) / [`getall`](Selection::getall) | first / all result strings |
//! | [`text`](Selection::text) / [`texts`](Selection::texts) | first / all text contents |
//! | [`attrib`](Selection::attrib) | attributes of the first element |
//! | [`len`](Selection::len) / [`is_empty`](Selection::is_empty) | number of results |
//! | [`split`](Selection::split) | one single-node selection per result |
//! | [`css_count`](Document::css_count) | count without materializing results |
//!
//! For an element, `get()` is the original source slice, not a re-serialization.
//! Text and attribute results are decoded.
//!
//! # Ownership
//!
//! [`Document`] borrows its input when the bytes are already available, and owns
//! it when they are consumed:
//!
//! | Constructor | Input | Charset |
//! | --- | --- | --- |
//! | [`from_bytes`](Document::from_bytes) | `&[u8]`, borrowed | sniffed |
//! | [`from_text`](Document::from_text) | `&str`, borrowed | UTF-8 |
//! | [`from_vec`](Document::from_vec) | `Vec<u8>`, owned | sniffed |
//! | [`from_string`](Document::from_string) | `String`, owned | UTF-8 |
//! | [`new`](Document::new) | an already parsed simdhtml `Document` | - |
//!
//! A `Document` is reference counted and therefore neither `Send` nor `Sync`:
//! parse and select on the thread that consumes the result. Cloning it is cheap
//! and shares the parse, query cache and drop state.
//!
//! # Compiled selectors
//!
//! [`Selector`] is a compiled CSS selector. Reuse it across documents or
//! queries; [`Select`] methods compile and cache their string argument.
//!
//! ```
//! use simdsel::{Document, Selector};
//!
//! let doc = Document::from_text("<p>a</p><p>b</p>")?;
//! let selector = Selector::parse("p")?;
//! assert_eq!(selector.select(&doc)?.len(), 2);
//! # Ok::<(), simdsel::Error>(())
//! ```
//!
//! # XPath
//!
//! [`Select::xpath`] returns the parsel-shaped result (elements, text and
//! scalars as strings). For typed values compile an [`XPath`] once and evaluate
//! it against [`Document::raw`]:
//!
//! ```
//! use simdsel::{Document, Value, XPath};
//!
//! let doc = Document::from_text("<p>x</p>")?;
//! let value = XPath::new("string(//p)")?.eval(doc.raw())?;
//!
//! assert!(matches!(value, Value::Str(text) if text == "x"));
//! # Ok::<(), simdsel::Error>(())
//! ```
//!
//! # Compatibility
//!
//! simdsel follows the HTML specification and CSS/XPath standards rather than
//! lxml's tree and serialization. The deliberate differences from parsel are
//! listed in [compatibility.md].
//!
//! [compatibility.md]: https://github.com/xbwwj/simdhtml/blob/main/crates/simdsel-py/docs/compatibility.md

mod access;
mod bitset;
mod css;
mod document;
mod mask;
mod record;
mod select;
mod selection;

pub mod error;
pub mod projection;
pub mod xpath;

pub use document::Document;
pub use error::{DropError, Error, Result};
pub use projection::{Count, Html, Projection, Texts};
pub use select::{Select, Selector};
pub use selection::{Node, Selection};
pub use xpath::XPath;
pub use xpath::value::{NodeRef, RefKind, Value};

pub use simdhtml::parse::{EncodingMode, ParseOptions, RepairMode};

pub mod prelude {
    pub use crate::projection::{Count, Html, Projection, Texts};
    pub use crate::{
        Document, Error, Node, NodeRef, RefKind, Result, Select, Selection, Selector, Value, XPath,
    };
}
