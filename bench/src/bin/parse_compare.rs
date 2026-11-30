//! Parse-only comparison against html5ever + rcdom.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin parse_compare --features external
//! ```
//!
//! html5ever takes a `Tendril`, so it is charged a copy of the input per
//! document; simdhtml parses the prepared bytes in place. That is inherent to
//! the two APIs, not a harness choice.

use html5ever_039::driver::parse_document;
use html5ever_039::tendril::TendrilSink;
use markup5ever_rcdom::RcDom;
use simdhtml::document::Document;
use simdhtml::parse::{ParseOptions, RepairMode};
use simdhtml_bench::Dataset;
use simdhtml_bench::harness::{Args, Engine, Report};

fn main() {
    let args = Args::parse();
    for (dataset, group) in [
        (Dataset::CommonCrawl, "parse_compare/commoncrawl"),
        (Dataset::Swde, "parse_compare/swde"),
    ] {
        let corpus = args.load(dataset);
        let mut engines = Vec::new();
        for (name, repair) in [
            ("simdsel", RepairMode::None),
            ("simdsel-spec", RepairMode::Spec),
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
                            repair,
                            ..Default::default()
                        },
                    )
                    .expect("parse");
                    t.lap();
                    doc.nodes.len()
                }),
            });
        }
        if args.enabled("html5ever") {
            engines.push(Engine {
                name: "html5ever",
                stages: &["parse"],
                func: Box::new(|_, bytes, t| {
                    let html = match std::str::from_utf8(bytes) {
                        Ok(html) => html.to_owned(),
                        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
                    };
                    let dom = parse_document(RcDom::default(), Default::default()).one(html);
                    t.lap();
                    dom.document.children.borrow().len()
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
