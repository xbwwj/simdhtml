use simdhtml::error::ParseError;
use thiserror::Error;

/// This type represents all possible errors that can occur when parsing or selecting HTML.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum Error {
    #[error("parse error: {0}")]
    Parse(#[from] ParseError),

    #[error(transparent)]
    Css(CssError),

    #[error(transparent)]
    XPath(XPathError),
}

/// Failed to parse a CSS selector.
#[derive(Clone, Debug, Eq, Error, PartialEq, Hash)]
pub enum CssError {
    #[error("selector error: {message} at byte {position}")]
    Selector { message: String, position: usize },
}

/// Failed to parse a XPath expression.
#[derive(Clone, Debug, Eq, Error, PartialEq, Hash)]
pub enum XPathError {
    #[error("xpath syntax error at byte {position}: {message}")]
    Syntax { position: usize, message: String },

    #[error("xpath unsupported: {0}")]
    Unsupported(&'static str),

    #[error("xpath evaluation error: {0}")]
    Eval(String),

    #[error("xpath expression exceeded the evaluation budget")]
    TooComplex,
}

/// Why a parsel-style `drop()` could not remove a node.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum DropError {
    #[error("trying to drop a pseudo-element")]
    PseudoElement,

    #[error("trying to drop root node")]
    Root,
}

pub type Result<T, E = Error> = ::core::result::Result<T, E>;
