//! Shared benchmark support: corpus loading, the timing harness and the
//! checked-in selector sets.
//!
//! Inputs are the corpora prepared by `cargo xtask data`; nothing is
//! decompressed at benchmark time.

pub use simdhtml_data as corpus;
pub use simdhtml_data::paths as env;

pub use corpus::{Corpus, Dataset, Doc, QuerySet, SamplePolicy};
pub use harness::{Args, Engine, Report, Timer, bench_dir};

pub mod harness;
