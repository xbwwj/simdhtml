//! Extraction throughput: parse plus the checked-in selector sets.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin extract --features external
//! cargo run --release -p simdhtml-bench --bin extract --features external -- --quick
//! ```
//!
//! Engines: simdsel in both repair modes, scraper (html5ever + servo
//! selectors) and dom_query (html5ever + its own selector engine). Common
//! Crawl uses `bench/selectors/cc`, SWDE the per-site selectors carried by the
//! corpus. Every document is parsed fresh in every pass; selectors are
//! compiled once, the way a crawl loop caches them.

use std::collections::HashMap;

use simdhtml::document::Document;
use simdhtml::parse::{ParseOptions, RepairMode};
use simdhtml_bench::harness::{Args, Engine, Report};
use simdhtml_bench::{Dataset, Doc};
use simdsel::Document as SelDocument;

fn queries_for<'a>(doc: &'a Doc, sets: &'a [(String, Vec<String>)]) -> Vec<&'a str> {
    if doc.queries.is_empty() {
        sets.iter()
            .flat_map(|(_, queries)| queries.iter().map(String::as_str))
            .collect()
    } else {
        doc.queries.iter().map(String::as_str).collect()
    }
}

fn all_queries(corpus: &simdhtml_bench::Corpus) -> Vec<String> {
    let mut queries: Vec<String> = corpus
        .query_sets
        .iter()
        .flat_map(|set| set.queries.iter().cloned())
        .collect();
    for doc in &corpus.docs {
        queries.extend(doc.queries.iter().cloned());
    }
    queries.sort();
    queries.dedup();
    queries
}

fn main() {
    let args = Args::parse();
    for (dataset, group) in [
        (Dataset::CommonCrawl, "extract/commoncrawl"),
        (Dataset::Swde, "extract/swde"),
    ] {
        let corpus = args.load(dataset);
        let sets = corpus.workload_sets();
        let queries = all_queries(&corpus);
        let mut engines = Vec::new();

        for (name, repair) in [
            ("simdsel", RepairMode::None),
            ("simdsel-spec", RepairMode::Spec),
        ] {
            if !args.enabled(name) {
                continue;
            }
            let sets = sets.clone();
            engines.push(Engine {
                name,
                stages: &["parse", "select"],
                func: Box::new(move |doc, bytes, t| {
                    let parsed = Document::parse_with(
                        bytes,
                        ParseOptions {
                            repair,
                            ..Default::default()
                        },
                    )
                    .expect("parse");
                    t.lap();
                    let selector = SelDocument::new(parsed);
                    let mut matches = 0usize;
                    for query in queries_for(doc, &sets) {
                        matches = matches.wrapping_add(selector.css_count(query).expect("select"));
                    }
                    t.lap();
                    matches
                }),
            });
        }

        if args.enabled("scraper") {
            let compiled: HashMap<String, scraper::Selector> = queries
                .iter()
                .map(|query| {
                    (
                        query.clone(),
                        scraper::Selector::parse(query).expect("scraper selector"),
                    )
                })
                .collect();
            let sets = sets.clone();
            engines.push(Engine {
                name: "scraper",
                stages: &["parse", "select"],
                func: Box::new(move |doc, bytes, t| {
                    let html = String::from_utf8_lossy(bytes);
                    let document = scraper::Html::parse_document(&html);
                    t.lap();
                    let mut matches = 0usize;
                    for query in queries_for(doc, &sets) {
                        matches += document.select(&compiled[query]).count();
                    }
                    t.lap();
                    matches
                }),
            });
        }

        if args.enabled("dom_query") {
            let compiled: HashMap<String, dom_query::Matcher> = queries
                .iter()
                .map(|query| {
                    (
                        query.clone(),
                        dom_query::Matcher::new(query).expect("dom_query selector"),
                    )
                })
                .collect();
            let sets = sets.clone();
            engines.push(Engine {
                name: "dom_query",
                stages: &["parse", "select"],
                func: Box::new(move |doc, bytes, t| {
                    let html = String::from_utf8_lossy(bytes);
                    let document = dom_query::Document::from(&*html);
                    t.lap();
                    let mut matches = 0usize;
                    for query in queries_for(doc, &sets) {
                        matches += document.select_matcher(&compiled[query]).length();
                    }
                    t.lap();
                    matches
                }),
            });
        }

        if engines.is_empty() {
            continue;
        }
        let report = Report::run(group, &corpus, &args, &mut engines, args.verify);
        report.print();
        report.write(&corpus);
    }
}
