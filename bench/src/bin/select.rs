//! Benchmark for select.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin select
//! cargo run --release -p simdhtml-bench --bin select -- --quick
//! ```

use simdsel::prelude::Document;

use bench::utils::{Args, Engine, Report};
use corpus::Dataset;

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
                let selector = Document::parse(bytes).expect("parse");
                t.lap();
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
        let report = Report::run(group, &corpus, &args, &mut engines, args.verify);
        report.print();
        report.write(&corpus);
    }
}
