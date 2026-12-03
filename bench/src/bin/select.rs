//! Benchmark for select.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin select
//! cargo run --release -p simdhtml-bench --bin select -- --quick
//! ```

use simdhtml::document::Document;
use simdsel::prelude::Document as SelDocument;

use simdhtml_bench::utils::{Args, Engine, Report};
use simdhtml_data::Dataset;

fn main() {
    let args = Args::parse();
    for (dataset, group) in [
        (Dataset::CommonCrawl, "select/commoncrawl"),
        (Dataset::Swde, "select/swde"),
    ] {
        let corpus = args.load(dataset);
        let sets = corpus.workload_sets();
        let mut engines = [Engine {
            name: "simdsel",
            stages: &["parse", "select"],
            func: Box::new(move |doc, bytes, t| {
                let parsed = Document::parse(bytes).expect("parse");
                t.lap();
                let selector = SelDocument::new(parsed);
                let mut matches = 0usize;
                if doc.queries.is_empty() {
                    for (_, queries) in &sets {
                        for query in queries {
                            matches =
                                matches.wrapping_add(selector.css_count(query).expect("select"));
                        }
                    }
                } else {
                    for query in &doc.queries {
                        matches = matches.wrapping_add(selector.css_count(query).expect("select"));
                    }
                }
                t.lap();
                matches
            }),
        }];
        if !args.enabled("simdsel") {
            continue;
        }
        let report = Report::run(group, &corpus, &args, &mut engines, false);
        report.print();
        report.write(&corpus);
    }
}
