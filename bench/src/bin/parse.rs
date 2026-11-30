//! Parse throughput on the prepared corpora.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin parse
//! cargo run --release -p simdhtml-bench --bin parse -- --quick
//! ```
//!
//! `RepairMode::None` is the default and the headline number; `Spec` is
//! measured on the same documents. Every document is parsed once per pass and
//! reported in documents per second.

use simdhtml::document::Document;
use simdhtml::parse::{ParseOptions, RepairMode};
use simdhtml_bench::Dataset;
use simdhtml_bench::harness::{Args, Engine, Report};

fn main() {
    let args = Args::parse();
    for (dataset, group) in [
        (Dataset::CommonCrawl, "parse/commoncrawl"),
        (Dataset::Swde, "parse/swde"),
    ] {
        let corpus = args.load(dataset);
        let mut engines = Vec::new();
        for (mode, name) in [
            (RepairMode::None, "simdsel"),
            (RepairMode::Spec, "simdsel-spec"),
        ] {
            if !args.enabled(name) {
                continue;
            }
            engines.push(Engine {
                name,
                stages: &["parse"],
                func: Box::new(move |_, bytes, t| {
                    let doc = Document::parse_with(
                        bytes,
                        ParseOptions {
                            repair: mode,
                            ..Default::default()
                        },
                    )
                    .expect("parse");
                    t.lap();
                    doc.nodes.len()
                }),
            });
        }
        if engines.is_empty() {
            continue;
        }
        let report = Report::run(group, &corpus, &args, &mut engines, false);
        report.print();
        report.write(&corpus);
    }
}
