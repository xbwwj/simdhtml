//! # simdsel
//!
//! Blazing fast HTML parsing, CSS and XPath querying, and data extraction.
//!
//! `simdsel` brings SIMD-powered parsing and query engines together in a
//! unified API for extracting data from HTML documents.
//!
//! - [`Document`](crate::document::Document) parses and queries HTML documents.
//! - [`Selection`](crate::selection::Selection) holds query results.
//! - [`Node`](crate::selection::Node) is a handle to one node.
//! - [`Select`](crate::select::Select) provides the CSS and XPath query methods
//!   shared by all three.
//!
//! The Python binding documentation is available at [Python documentation](https://xbwwj.github.io/simdhtml).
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
//! The [`Select`](crate::select::Select) trait provides `css` and `xpath`
//! methods on [`Document`](crate::document::Document),
//! [`Selection`](crate::selection::Selection), and
//! [`Node`](crate::selection::Node). Queries search descendants of the
//! receiver; use `:scope` to match the root itself. Results are returned as
//! a [`Selection`](crate::selection::Selection); CSS results are in document
//! order, and each XPath evaluation's node-set is in document order without
//! duplicates.
//!
//! Selections can be chained with further queries:
//!
//! ```rust
//! use simdsel::prelude::*;
//!
//! # fn main() -> Result<(), simdsel::error::Error> {
//! let document = Document::parse_str(r#"
//!     <div class="post" data-id="1"><h2>First</h2><a href="/1">read</a></div>
//!     <div class="post" data-id="2"><h2>Second</h2><a href="/2">read</a></div>
//! "#)?;
//!
//! let posts = document.css(".post")?;
//!
//! assert_eq!(posts.css("h2::text")?.getall(), ["First", "Second"]);
//! assert_eq!(posts.xpath(".//a/@href")?.getall(), ["/1", "/2"]);
//!
//! let first = posts.first().expect("two posts");
//! assert_eq!(first.attr("data-id").as_deref(), Some("1"));
//! assert_eq!(first.css("a::text")?.get(), Some("read".into()));
//! # Ok(())
//! # }
//! ```
//!
//! A [`Selection`](crate::selection::Selection) provides access to matched
//! nodes and their text, HTML, and attributes. CSS `::text` and
//! `::attr(name)` pseudo-elements select text and attribute values directly.
//!
//! Use [`css_as`](crate::document::Document::css_as) with
//! [`Texts`](crate::css::projection::Texts),
//! [`Html`](crate::css::projection::Html), or
//! [`Count`](crate::css::projection::Count) to extract results without
//! creating a `Selection`. Reuse compiled queries with
//! [`Selector`](crate::css::Selector), or evaluate XPath expressions with
//! [`XPath`](crate::xpath::XPath).
//!
//! Calling `xpath` on a multi-node `Selection` evaluates the expression once
//! per context node and concatenates the results, so overlapping contexts can
//! repeat nodes. A scalar result becomes one string item.
//!
//! ## Parsing configuration
//!
//! [`Document`](crate::document::Document) provides parsing methods for
//! borrowed and owned byte or UTF-8 input:
//!
//! | Input | Borrowed | Owned |
//! | --- | --- | --- |
//! | Bytes | `parse` | `parse_owned` |
//! | UTF-8 | `parse_str` | `parse_string` |
//!
//! Use [`ParseOptions`](crate::prelude::ParseOptions) to configure byte
//! decoding and tree construction. For UTF-8 input, the `_with` methods
//! accept a [`RepairMode`](crate::prelude::RepairMode) directly.
//!
//! [`EncodingMode`](crate::prelude::EncodingMode) controls how byte input
//! is decoded:
//!
//! - `Sniff` detects the encoding from a byte order mark or an HTML
//!   `<meta charset>` declaration.
//! - `Explicit` uses a caller-provided encoding, with a byte order mark
//!   taking precedence.
//! - `Utf8` requires valid UTF-8 and performs no transcoding.
//!
//! [`RepairMode`](crate::prelude::RepairMode) controls HTML tree
//! construction:
//!
//! - `None` (default) preserves the input structure without HTML
//!   tree-repair algorithms.
//! - `Spec` applies the HTML tree construction algorithm, including
//!   implied elements, foster parenting, and other browser-compatible
//!   repairs.
//!
//! See the parsing methods on [`Document`](crate::document::Document)
//! for details.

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
