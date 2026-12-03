//! Fast CSS and XPath selection over HTML.
//!
//! ```
//! use simdsel::prelude::{Document, Select};
//!
//! let html = r#"<div class="item"><h2>First &amp; best</h2><a href="/one">one</a></div>"#;
//!
//! let doc = Document::parse_text(html)?;
//! assert_eq!(doc.css(".item h2::text")?.get(), Some("First & best".into()));
//! assert_eq!(doc.css("a::attr(href)")?.get(), Some("/one".into()));
//! assert_eq!(doc.xpath("//div/@class")?.get(), Some("item".into()));
//! # Ok::<(), simdsel::error::Error>(())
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
//! use simdsel::prelude::{Document, Select};
//!
//! let html = r#"<ul><li><b>1</b></li><li><b>2</b></li></ul>"#;
//! let items = Document::parse_text(html)?.css("li")?;
//!
//! assert_eq!(items.len(), 2);
//! assert_eq!(items.css("b::text")?.getall(), vec!["1", "2"]);
//! # Ok::<(), simdsel::error::Error>(())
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
mod record;
mod select;
mod simd;

pub mod document;
pub mod error;
pub mod projection;
pub mod selection;
pub mod xpath;

pub mod prelude {
    pub use simdhtml::parse::{EncodingMode, ParseOptions, RepairMode};

    pub use crate::document::Document;
    pub use crate::error::{DropError, Error, Result};
    pub use crate::projection::{Count, Html, Projection, Texts};
    pub use crate::select::{Select, Selector};
    pub use crate::selection::{Node, Selection};
    pub use crate::xpath::XPath;
    pub use crate::xpath::value::{NodeRef, RefKind, Value};
}
