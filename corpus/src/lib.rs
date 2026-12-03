//! Benchmark and test corpora.
//!
//! `cargo xtask data` prepares both datasets on disk: Common Crawl documents
//! are extracted from the downloaded WARC shards into `corpus/commoncrawl/html`,
//! SWDE keeps one file per page under `corpus/swde/html`. Loading a corpus only
//! reads the manifest and directory listing; document bytes are read on demand
//! with [`Corpus::read_into`] so a 15 GiB corpus never has to be resident.

mod cc;
pub mod fetch;
mod http;
pub mod paths;
mod sample;
mod swde;

pub use paths::{
    cc_html_dir, cc_manifest, corpus_dir, selectors_dir, swde_html_dir, swde_source_dir, warc_dir,
    wpt_resources,
};
pub use sample::{SamplePolicy, hash, select};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dataset {
    CommonCrawl,
    Swde,
}

impl Dataset {
    pub const ALL: [Dataset; 2] = [Self::CommonCrawl, Self::Swde];

    pub fn name(self) -> &'static str {
        match self {
            Self::CommonCrawl => "cc",
            Self::Swde => "swde",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CommonCrawl => "commoncrawl",
            Self::Swde => "swde",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "cc" | "commoncrawl" => Some(Self::CommonCrawl),
            "swde" => Some(Self::Swde),
            _ => None,
        }
    }
}

/// One document: metadata plus the path of its prepared bytes.
#[derive(Clone, Debug)]
pub struct Doc {
    pub id: String,
    pub path: PathBuf,
    pub bucket: String,
    pub host: Option<String>,
    pub url: Option<String>,
    pub queries: Vec<String>,
    pub len: usize,
}

impl Doc {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn site(&self) -> &str {
        self.host.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Clone, Debug)]
pub struct QuerySet {
    pub name: String,
    pub queries: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Corpus {
    pub name: String,
    pub docs: Vec<Doc>,
    pub query_sets: Vec<QuerySet>,
    /// Identifies the prepared inputs (shards, document and byte counts).
    pub fingerprint: String,
}

impl Corpus {
    pub fn load(dataset: Dataset) -> Result<Self, String> {
        Self::load_with(dataset, &SamplePolicy::default())
    }

    pub fn load_with(dataset: Dataset, policy: &SamplePolicy) -> Result<Self, String> {
        match dataset {
            Dataset::CommonCrawl => cc::load(policy),
            Dataset::Swde => swde::load(policy),
        }
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn total_bytes(&self) -> u64 {
        self.docs.iter().map(|doc| doc.len as u64).sum()
    }

    pub fn mib(&self) -> f64 {
        self.total_bytes() as f64 / (1024.0 * 1024.0)
    }

    /// Bytes of document `index`, replacing the contents of `buf`.
    pub fn read_into(&self, index: usize, buf: &mut Vec<u8>) -> Result<(), String> {
        use std::io::Read;

        let doc = &self.docs[index];
        let mut file = std::fs::File::open(&doc.path)
            .map_err(|err| format!("{}: {err}", doc.path.display()))?;
        buf.clear();
        buf.reserve(doc.len);
        file.read_to_end(buf)
            .map_err(|err| format!("{}: {err}", doc.path.display()))?;
        Ok(())
    }

    pub fn read(&self, index: usize) -> Result<Vec<u8>, String> {
        let mut buf = Vec::new();
        self.read_into(index, &mut buf)?;
        Ok(buf)
    }

    pub fn buckets(&self) -> BTreeMap<String, Vec<usize>> {
        let mut out: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, doc) in self.docs.iter().enumerate() {
            out.entry(doc.bucket.clone()).or_default().push(i);
        }
        out
    }

    pub fn workload_sets(&self) -> Vec<(String, Vec<String>)> {
        self.query_sets
            .iter()
            .map(|set| (set.name.clone(), set.queries.clone()))
            .collect()
    }

    pub fn info(&self) -> CorpusInfo {
        CorpusInfo {
            name: self.name.clone(),
            docs: self.docs.len(),
            bytes: self.total_bytes(),
            fingerprint: self.fingerprint.clone(),
        }
    }
}

/// What a benchmark reports about its input.
#[derive(Clone, Debug)]
pub struct CorpusInfo {
    pub name: String,
    pub docs: usize,
    pub bytes: u64,
    pub fingerprint: String,
}

pub fn read_selector_sets(dir: &Path) -> Vec<QuerySet> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "sel"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|path| {
            let queries = parse_selectors(&std::fs::read_to_string(&path).ok()?);
            let name = path.file_stem()?.to_string_lossy().into_owned();
            (!queries.is_empty()).then_some(QuerySet { name, queries })
        })
        .collect()
}

pub fn parse_selectors(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

pub fn size_bucket(bytes: usize) -> &'static str {
    match bytes {
        0..=8191 => "<8KiB",
        8192..=32767 => "8-32KiB",
        32768..=131071 => "32-128KiB",
        131072..=524287 => "128-512KiB",
        524288..=2097151 => "512KiB-2MiB",
        _ => ">2MiB",
    }
}
