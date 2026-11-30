//! Corpus timing harness.
//!
//! One pass reads every document once and runs every engine on it; the pass is
//! repeated `--repetitions` times to average out machine noise. Documents are
//! parsed cold: there is no pre-parsed corpus and no per-document repetition.
//! Per-document timings are kept, so the report carries medians and tail
//! latencies, not just a whole-corpus aggregate.

use std::collections::BTreeMap;
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use serde_json::{Map, Value, json};
use simdhtml_data::{Corpus, CorpusInfo, Dataset, Doc, SamplePolicy};

pub const BOOTSTRAP_ROUNDS: usize = 200;

/// Command-line options shared by every bench binary.
pub struct Args {
    pub repetitions: usize,
    pub docs: Option<usize>,
    pub engines: Option<Vec<String>>,
    pub verify: bool,
}

impl Args {
    pub fn parse() -> Self {
        let mut args = Self {
            repetitions: 3,
            docs: None,
            engines: None,
            verify: false,
        };
        let mut iter = std::env::args().skip(1);
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                // `cargo bench` and `cargo run` add flags of their own.
                "--bench" | "--nocapture" | "--include-ignored" => {}
                "--quick" => {
                    args.repetitions = 1;
                    args.docs = Some(10_000);
                }
                "--verify" => args.verify = true,
                "--repetitions" => {
                    args.repetitions = iter
                        .next()
                        .and_then(|value| value.parse().ok())
                        .expect("--repetitions needs a number");
                    assert!(args.repetitions > 0, "--repetitions must be positive");
                }
                "--docs" => {
                    let value = iter.next().expect("--docs needs a number");
                    args.docs = Some(value.parse().expect("--docs needs a number"));
                }
                "--engines" => {
                    args.engines = Some(
                        iter.next()
                            .expect("--engines needs a list")
                            .split(',')
                            .map(str::to_owned)
                            .collect(),
                    );
                }
                other => panic!("unknown argument `{other}`"),
            }
        }
        args
    }

    pub fn policy(&self) -> SamplePolicy {
        match self.docs {
            Some(limit) => SamplePolicy::with_limit(limit),
            None => SamplePolicy::active(),
        }
    }

    pub fn load(&self, dataset: Dataset) -> Corpus {
        Corpus::load_with(dataset, &self.policy()).unwrap_or_else(|err| panic!("{err}"))
    }

    pub fn enabled(&self, engine: &str) -> bool {
        self.engines
            .as_ref()
            .is_none_or(|names| names.iter().any(|name| name == engine))
    }
}

/// Times the stages of one engine on one document.
pub struct Timer {
    last: Instant,
    laps: Vec<f64>,
}

impl Timer {
    fn new() -> Self {
        Self {
            last: Instant::now(),
            laps: Vec::with_capacity(4),
        }
    }

    fn reset(&mut self) {
        self.laps.clear();
        self.last = Instant::now();
    }

    /// End the current stage, in call order.
    pub fn lap(&mut self) {
        let now = Instant::now();
        self.laps
            .push(now.duration_since(self.last).as_secs_f64() * 1e6);
        self.last = now;
    }
}

type EngineFn<'a> = Box<dyn FnMut(&Doc, &[u8], &mut Timer) -> usize + 'a>;

pub struct Engine<'a> {
    pub name: &'a str,
    pub stages: &'a [&'a str],
    pub func: EngineFn<'a>,
}

pub struct EngineReport {
    name: String,
    stages: Vec<String>,
    /// `samples[stage][doc]`, microseconds.
    samples: Vec<Vec<f64>>,
    /// Seconds per pass.
    pass_seconds: Vec<f64>,
    /// Document count this engine ran on (may be a subset of the corpus).
    of_docs: usize,
}

pub struct Report {
    group: String,
    corpus: CorpusInfo,
    repetitions: usize,
    engines: Vec<EngineReport>,
    /// Site/host of each document, for the bootstrap.
    sites: Vec<String>,
}

impl Report {
    pub fn run(
        group: impl Into<String>,
        corpus: &Corpus,
        args: &Args,
        engines: &mut [Engine<'_>],
        verify: bool,
    ) -> Self {
        let mut timer = Timer::new();
        let doc_count = corpus.len();
        let mut reports: Vec<EngineReport> = engines
            .iter()
            .map(|engine| EngineReport {
                name: engine.name.to_string(),
                stages: engine.stages.iter().map(|name| name.to_string()).collect(),
                samples: vec![
                    Vec::with_capacity(doc_count * args.repetitions);
                    engine.stages.len()
                ],
                pass_seconds: Vec::with_capacity(args.repetitions),
                of_docs: doc_count,
            })
            .collect();
        let mut buf = Vec::new();

        for rep in 0..args.repetitions {
            let start = Instant::now();
            let mut pass_micros = vec![0.0f64; engines.len()];
            for index in 0..doc_count {
                corpus
                    .read_into(index, &mut buf)
                    .unwrap_or_else(|err| panic!("document {index}: {err}"));
                let doc = &corpus.docs[index];
                let mut counts = Vec::with_capacity(engines.len());
                for (slot, engine) in engines.iter_mut().enumerate() {
                    timer.reset();
                    let count = black_box((engine.func)(doc, &buf, &mut timer));
                    black_box(count);
                    let report = &mut reports[slot];
                    assert_eq!(
                        timer.laps.len(),
                        report.stages.len(),
                        "engine `{}` recorded {} stages, expected {}",
                        report.name,
                        timer.laps.len(),
                        report.stages.len()
                    );
                    for (stage, &lap) in timer.laps.iter().enumerate() {
                        report.samples[stage].push(lap);
                        pass_micros[slot] += lap;
                    }
                    counts.push(count);
                }
                if verify && let Some(expected) = counts.first().copied() {
                    for (slot, &count) in counts.iter().enumerate().skip(1) {
                        assert_eq!(
                            count, expected,
                            "engines disagree on {}: `{}` returned {count}, `{}` returned {expected}",
                            doc.id, engines[slot].name, engines[0].name
                        );
                    }
                }
            }
            for (report, micros) in reports.iter_mut().zip(pass_micros) {
                report.pass_seconds.push(micros / 1e6);
            }
            println!(
                "pass {}/{}: {:.2}s",
                rep + 1,
                args.repetitions,
                start.elapsed().as_secs_f64()
            );
        }

        Self {
            group: group.into(),
            corpus: corpus.info(),
            repetitions: args.repetitions,
            engines: reports,
            sites: corpus
                .docs
                .iter()
                .map(|doc| doc.site().to_string())
                .collect(),
        }
    }

    /// Split the already recorded samples by corpus bucket.
    pub fn buckets(&self, corpus: &Corpus) -> Vec<Self> {
        corpus
            .buckets()
            .into_iter()
            .map(|(bucket, docs)| Self {
                group: format!("{}/{bucket}", self.group),
                corpus: CorpusInfo {
                    name: self.corpus.name.clone(),
                    docs: docs.len(),
                    bytes: docs.iter().map(|&i| corpus.docs[i].len as u64).sum(),
                    fingerprint: self.corpus.fingerprint.clone(),
                },
                repetitions: self.repetitions,
                engines: self
                    .engines
                    .iter()
                    .map(|engine| EngineReport {
                        name: engine.name.clone(),
                        stages: engine.stages.clone(),
                        samples: engine
                            .samples
                            .iter()
                            .map(|stage| {
                                (0..self.repetitions)
                                    .flat_map(|rep| {
                                        let base = rep * engine.of_docs;
                                        docs.iter().map(move |&doc| stage[base + doc])
                                    })
                                    .collect()
                            })
                            .collect(),
                        pass_seconds: engine.pass_seconds.clone(),
                        of_docs: docs.len(),
                    })
                    .collect(),
                sites: docs.iter().map(|&doc| self.sites[doc].clone()).collect(),
            })
            .collect()
    }

    pub fn print(&self) {
        println!("\n{}", self.group);
        println!(
            "  {} docs, {:.1} GiB, {} repetitions, {}",
            self.corpus.docs,
            self.corpus.bytes as f64 / (1024.0 * 1024.0 * 1024.0),
            self.repetitions,
            self.corpus.fingerprint
        );
        println!(
            "  {:<22} {:>9} {:>10} {:>10} {:>10} {:>10}  stages µs",
            "engine", "docs/s", "mean µs", "p50 µs", "p90 µs", "p99 µs"
        );
        let mut rows: Vec<(String, f64, Stats, Option<Vec<f64>>)> = self
            .engines
            .iter()
            .map(|engine| {
                let stats = stats(&totals(engine));
                let stages = (engine.stages.len() > 1)
                    .then(|| engine.samples.iter().map(|stage| mean(stage)).collect());
                (engine.name.clone(), stats.doc_per_s, stats, stages)
            })
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (name, doc_per_s, stats, stages) in rows {
            let stages = stages.map_or_else(String::new, |means| {
                let parts: Vec<String> = self
                    .engines
                    .iter()
                    .find(|engine| engine.name == name)
                    .map(|engine| {
                        engine
                            .stages
                            .iter()
                            .zip(&means)
                            .map(|(stage, us)| format!("{stage} {us:.0}"))
                            .collect()
                    })
                    .unwrap_or_default();
                parts.join("  ")
            });
            println!(
                "  {:<22} {:>9.2} {:>10.1} {:>10.1} {:>10.1} {:>10.1}  {}",
                name, doc_per_s, stats.mean, stats.median, stats.p90, stats.p99, stages
            );
        }
    }

    /// The main report plus one report per size bucket.
    pub fn write(&self, corpus: &Corpus) -> PathBuf {
        let dir = bench_dir();
        fs::create_dir_all(&dir).expect("bench directory");
        let path = self.write_one(&dir);
        for bucket in self.buckets(corpus) {
            bucket.write_one(&dir);
        }
        println!("\nwrote {}", path.display());
        path
    }

    fn write_one(&self, dir: &std::path::Path) -> PathBuf {
        let path = dir.join(format!("{}.json", slug(&self.group)));
        let mut engines = Map::new();
        for engine in &self.engines {
            let doc_totals: Vec<f64> = (0..engine.of_docs)
                .map(|doc| {
                    let mut sum = 0.0;
                    for rep in 0..self.repetitions {
                        let index = rep * engine.of_docs + doc;
                        sum += engine.samples.iter().map(|stage| stage[index]).sum::<f64>();
                    }
                    sum / self.repetitions as f64
                })
                .collect();
            let total = stats(&doc_totals);
            let ci95 = bootstrap(&self.sites, &doc_totals);
            let stages: Vec<Value> = engine
                .stages
                .iter()
                .zip(&engine.samples)
                .map(|(name, samples)| {
                    let stats = stats(&mean_per_doc(samples, engine.of_docs, self.repetitions));
                    json!({
                        "name": name,
                        "mean_us": stats.mean,
                        "median_us": stats.median,
                        "p90_us": stats.p90,
                        "p99_us": stats.p99,
                        "max_us": stats.max,
                        "doc_per_s": stats.doc_per_s,
                    })
                })
                .collect();
            engines.insert(
                engine.name.clone(),
                json!({
                    "docs": engine.of_docs,
                    "of_docs": self.corpus.docs,
                    "doc_per_s": total.doc_per_s,
                    "ci95": [ci95.0, ci95.1],
                    "mean_us": total.mean,
                    "median_us": total.median,
                    "p90_us": total.p90,
                    "p99_us": total.p99,
                    "pass_s": engine.pass_seconds,
                    "stages": stages,
                }),
            );
        }
        let value = json!({
            "group": self.group,
            "corpus": {
                "name": self.corpus.name,
                "docs": self.corpus.docs,
                "bytes": self.corpus.bytes,
                "fingerprint": self.corpus.fingerprint,
            },
            "repetitions": self.repetitions,
            "engines": engines,
        });
        fs::write(&path, serde_json::to_vec_pretty(&value).expect("json")).expect("write report");
        path
    }
}

pub fn bench_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("BENCH_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir).join("bench");
    }
    simdhtml_data::data_dir()
        .parent()
        .expect("workspace root")
        .join("target/bench")
}

fn slug(group: &str) -> String {
    group.replace('/', "_")
}

fn totals(engine: &EngineReport) -> Vec<f64> {
    let n = engine.samples.first().map_or(0, Vec::len);
    (0..n)
        .map(|doc| engine.samples.iter().map(|stage| stage[doc]).sum())
        .collect()
}

fn mean_per_doc(samples: &[f64], docs: usize, repetitions: usize) -> Vec<f64> {
    (0..docs)
        .map(|doc| {
            (0..repetitions)
                .map(|rep| samples[rep * docs + doc])
                .sum::<f64>()
                / repetitions as f64
        })
        .collect()
}

fn mean(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        0.0
    } else {
        samples.iter().sum::<f64>() / samples.len() as f64
    }
}

struct Stats {
    mean: f64,
    median: f64,
    p90: f64,
    p99: f64,
    max: f64,
    doc_per_s: f64,
}

fn stats(samples: &[f64]) -> Stats {
    if samples.is_empty() {
        return Stats {
            mean: 0.0,
            median: 0.0,
            p90: 0.0,
            p99: 0.0,
            max: 0.0,
            doc_per_s: 0.0,
        };
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() as f64 * q) as usize).min(sorted.len() - 1)];
    let mean = mean(samples);
    Stats {
        mean,
        median: at(0.5),
        p90: at(0.9),
        p99: at(0.99),
        max: sorted[sorted.len() - 1],
        doc_per_s: 1e6 / mean,
    }
}

/// Site-clustered bootstrap of documents per second.
fn bootstrap(sites: &[String], samples: &[f64]) -> (f64, f64) {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (doc, site) in sites.iter().enumerate() {
        groups.entry(site).or_default().push(doc);
    }
    let clusters: Vec<&Vec<usize>> = groups.values().collect();
    if clusters.is_empty() {
        return (0.0, 0.0);
    }
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut rates = Vec::with_capacity(BOOTSTRAP_ROUNDS);
    for _ in 0..BOOTSTRAP_ROUNDS {
        let mut docs = 0usize;
        let mut micros = 0.0;
        for _ in 0..clusters.len() {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let cluster = clusters[(state >> 33) as usize % clusters.len()];
            docs += cluster.len();
            micros += cluster.iter().map(|&doc| samples[doc]).sum::<f64>();
        }
        rates.push(docs as f64 * 1e6 / micros);
    }
    rates.sort_by(f64::total_cmp);
    (
        rates[BOOTSTRAP_ROUNDS / 40],
        rates[BOOTSTRAP_ROUNDS * 39 / 40],
    )
}
