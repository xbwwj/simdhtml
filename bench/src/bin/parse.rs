//! Benchmark for the lazy parse.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin parse
//! cargo run --release -p simdhtml-bench --bin parse -- --quick
//! ```

use simdhtml::document::Document;
use simdhtml::parse::{ParseOptions, RepairMode};

use bench::utils::{Args, Engine, Report};
use corpus::Dataset;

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
        // The two modes build different trees, so their node counts are not
        // comparable and `--verify` is ignored here.
        let report = Report::run(group, &corpus, &args, &mut engines, false);
        report.print();
        report.write(&corpus);
    }
}
