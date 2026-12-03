//! # simdsel
//!
//! Fast HTML querying and data extraction with CSS selectors and XPath 1.0.
//!
//! `simdsel` parses HTML documents, queries their contents, and extracts
//! structured data. It combines a SIMD-accelerated HTML parser with CSS and
//! XPath query engines.
//!
//! - [`Document`](crate::document::Document) parses and queries HTML documents.
//! - [`Selection`](crate::selection::Selection) holds query results.
//! - [`Node`](crate::selection::Node) is a handle to one node.
//! - [`Select`](crate::prelude::Select) provides the CSS and XPath query methods
//!   shared by all three.
//! - [`Selector`](crate::prelude::Selector) compiles a CSS selector for reuse.
//!
//! ## Getting started
//!
//! Parse a document, query its contents, and extract values:
//!
//! ```rust
//! use simdsel::prelude::{Document, Select};
//!
//! # fn main() -> Result<(), simdsel::error::Error> {
//! let html = r#"
//!     <article class="post">
//!         <h2>Rust &amp; HTML</h2>
//!         <a href="/posts/1">Read more</a>
//!     </article>
//! "#;
//!
//! let document = Document::parse_str(html)?;
//!
//! let title = document.css(".post h2::text")?;
//! let link = document.css(".post a::attr(href)")?;
//!
//! assert_eq!(title.get().as_deref(), Some("Rust & HTML"));
//! assert_eq!(link.get().as_deref(), Some("/posts/1"));
//! # Ok(())
//! # }
//! ```
//!
//! ## Querying documents
//!
//! CSS selectors and XPath expressions operate on the same document. Use CSS
//! for familiar element selection and XPath for expression-based navigation
//! and extraction.
//!
//! See [`css`] and [`xpath`] for the supported syntax and query APIs.
//!
//! ## Parsing configuration
//!
//! Byte input is configurable through [`ParseOptions`](crate::prelude::ParseOptions):
//!
//! - [`EncodingMode`](crate::prelude::EncodingMode) controls input decoding, and
//! - [`RepairMode`](crate::prelude::RepairMode) controls tree construction.
//!
//! Text that is already UTF-8 takes only a [`RepairMode`](crate::prelude::RepairMode),
//! since it needs neither decoding nor validation.
//!
//! See [`Document`](crate::document::Document#parsing) for the parsing methods.

mod bitset;
mod dom;
mod record;
pub mod select;
mod simd;

pub mod css;
pub mod document;
pub mod error;
pub mod selection;
pub mod xpath;

pub mod prelude {
    pub use simdhtml::parse::{EncodingMode, ParseOptions, RepairMode};

    pub use crate::css::Selector;
    pub use crate::css::projection::{Count, Html, Projection, Texts};
    pub use crate::document::Document;
    pub use crate::error::{DropError, Error, Result};
    pub use crate::select::Select;
    pub use crate::selection::{Node, Selection};
    pub use crate::xpath::XPath;
    pub use crate::xpath::value::{NodeRef, RefKind, Value};
}
