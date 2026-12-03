//! Compiled XPath 1.0 expressions and values.

pub(crate) mod ast;
pub(crate) mod eval;
pub(crate) mod parser;
pub(crate) mod set;
pub mod value;

use value::{NodeRef, Value};

use simdhtml::document::Document;

use crate::error::{Error, XPathError};

/// A compiled XPath 1.0 expression.
///
/// Compilation validates syntax and the supported subset; evaluation can still
/// fail on e.g. an unknown function arity.
#[derive(Clone, Debug)]
pub struct XPath {
    expr: ast::Expr,
}

impl XPath {
    /// Compiles `expr`.
    pub fn new(expr: &str) -> Result<Self, Error> {
        Ok(Self {
            expr: parser::parse(expr).map_err(Error::XPath)?,
        })
    }

    /// Evaluates the expression against `doc`.
    ///
    /// Evaluation sees the raw document, including nodes dropped through
    /// [`Selection::drop`](crate::selection::Selection::drop). Use
    /// [`Select::xpath`](crate::prelude::Select::xpath) for the mutation-aware
    /// view.
    pub fn eval(&self, doc: &Document<'_>) -> Result<Value, Error> {
        eval::evaluate(doc, &self.expr).map_err(Error::XPath)
    }

    /// Number of nodes the expression selects.
    ///
    /// Unlike [`eval`](Self::eval) this does not build the result list, so it is
    /// the cheap way to test for a match.
    ///
    /// # Errors
    ///
    /// Fails when the expression does not evaluate to a node-set.
    pub fn count(&self, doc: &Document<'_>) -> Result<usize, Error> {
        eval::evaluate_nodes(doc, &self.expr)
            .map(|set| set.len())
            .map_err(Error::XPath)
    }

    /// First node the expression selects, in document order.
    ///
    /// # Errors
    ///
    /// Fails when the expression does not evaluate to a node-set.
    pub fn first(&self, doc: &Document<'_>) -> Result<Option<NodeRef>, Error> {
        eval::evaluate_nodes(doc, &self.expr)
            .map(|set| set.first(doc))
            .map_err(Error::XPath)
    }

    /// Evaluates the expression with `node` as the context node.
    ///
    /// Relative paths (`./p`, `.//a`), `.`, and `string()`/`number()`/… with no
    /// argument resolve against `node` instead of the document node.
    pub fn eval_at(&self, doc: &Document<'_>, node: NodeRef) -> Result<Value, Error> {
        eval::evaluate_at(doc, &self.expr, node).map_err(Error::XPath)
    }
}
