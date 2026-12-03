//! Microbench for the scan stage.
//!
//! ```sh
//! cargo run --release -p simdhtml-bench --bin markup
//! ```

use simdhtml::scanner::scan;

use bench::utils::{Args, Engine, Report};
use corpus::Dataset;

fn main() {
    let args = Args::parse();
    for (dataset, group) in [
        (Dataset::CommonCrawl, "markup/commoncrawl"),
        (Dataset::Swde, "markup/swde"),
    ] {
        let corpus = args.load(dataset);
        let mut engines = [Engine {
            name: "scan",
            stages: &["scan"],
            func: Box::new(|_, bytes, t| {
                let index = scan(bytes).expect("scan");
                t.lap();
                index.tag_open.len()
            }),
        }];
        if !args.enabled("scan") {
            continue;
        }
        let report = Report::run(group, &corpus, &args, &mut engines, args.verify);
        report.print();
        report.write(&corpus);
    }
}
