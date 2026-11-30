//! SIMD primitive throughput over the prepared document bytes.
//!
//! ```text
//! cargo run --release -p simdhtml-bench --bin classify
//! ```
//!
//! Output is documents per second; the kernel cost is proportional to document
//! bytes, so the two are interchangeable for a fixed corpus.

use simdhtml::simd::fallback::{classify as classify_scalar, prefix_xor as prefix_xor_scalar};
use simdhtml::simd::{classify, instruction_sets, prefix_xor};
use simdhtml_bench::Dataset;
use simdhtml_bench::harness::{Args, Engine, Report};

fn classify_count(bytes: &[u8], dispatcher: bool) -> usize {
    let mut sum = 0u64;
    for block in bytes.as_chunks::<64>().0 {
        let masks = if dispatcher {
            classify(block)
        } else {
            classify_scalar(block)
        };
        sum = sum
            .wrapping_add(masks.lt.count_ones() as u64)
            .wrapping_add(masks.gt.count_ones() as u64)
            .wrapping_add(masks.dq.count_ones() as u64);
    }
    sum as usize
}

fn prefix_sum(bytes: &[u8], dispatcher: bool) -> usize {
    let mut sum = 0u64;
    for word in bytes.as_chunks::<8>().0 {
        let word = u64::from_le_bytes(*word);
        sum = sum.wrapping_add(if dispatcher {
            prefix_xor(word)
        } else {
            prefix_xor_scalar(word)
        });
    }
    sum as usize
}

fn main() {
    let args = Args::parse();
    println!("features: {:#?}", instruction_sets());
    for (dataset, group) in [
        (Dataset::CommonCrawl, "classify/commoncrawl"),
        (Dataset::Swde, "classify/swde"),
    ] {
        let corpus = args.load(dataset);
        let mut engines = Vec::new();
        for (name, dispatcher) in [("classify", true), ("classify-scalar", false)] {
            if args.enabled(name) {
                engines.push(Engine {
                    name,
                    stages: &["classify"],
                    func: Box::new(move |_, bytes, t| {
                        let count = classify_count(bytes, dispatcher);
                        t.lap();
                        count
                    }),
                });
            }
        }
        for (name, dispatcher) in [("prefix-xor", true), ("prefix-xor-scalar", false)] {
            if args.enabled(name) {
                engines.push(Engine {
                    name,
                    stages: &["prefix-xor"],
                    func: Box::new(move |_, bytes, t| {
                        let count = prefix_sum(bytes, dispatcher);
                        t.lap();
                        count
                    }),
                });
            }
        }
        if engines.is_empty() {
            continue;
        }
        let report = Report::run(group, &corpus, &args, &mut engines, false);
        report.print();
        report.write(&corpus);
    }
}
