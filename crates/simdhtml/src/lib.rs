//! simdhtml is a fast HTML parser powered by SIMD.
//!
//! This crate is not user-facing. For a parsel like facade, see [`simdsel`][sel].
//!
//! [sel]: https://docs.rs/simdsel/latest/simdsel

pub mod character_reference;
pub mod document;
pub mod encoding;
pub mod error;
pub mod parse;
pub mod scanner;
pub mod simd;
pub mod tag_code;
pub mod token_data;
pub mod tokenizer;
mod tree_builder;
