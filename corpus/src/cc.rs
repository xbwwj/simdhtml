// The prepared Common Crawl working set: `cargo xtask data` extracts the HTML
// payloads of the downloaded WARC shards into corpus/commoncrawl/html and writes
// the manifest this module reads.

use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::sample::{SamplePolicy, hash, select};
use crate::{Corpus, Doc, paths, read_selector_sets};

#[derive(Deserialize)]
struct Manifest {
    warcs: Vec<Warc>,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Warc {
    name: String,
    docs: usize,
    bytes: u64,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    bucket: String,
    url: String,
    #[serde(default)]
    host: String,
    bytes: usize,
}

pub fn load(policy: &SamplePolicy) -> Result<Corpus, String> {
    let manifest_path = paths::cc_manifest();
    let text = fs::read_to_string(&manifest_path)
        .map_err(|err| format!("{}: {err}; run `cargo xtask data`", manifest_path.display()))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|err| format!("{}: {err}", manifest_path.display()))?;

    let root = paths::cc_html_dir();
    let sizes: Vec<usize> = manifest.entries.iter().map(|entry| entry.bytes).collect();
    let hashes: Vec<u64> = manifest
        .entries
        .iter()
        .map(|entry| hash(&entry.url))
        .collect();
    let selected = select(&hashes, &sizes, policy);

    let mut docs = Vec::with_capacity(selected.len());
    for index in selected {
        let entry = &manifest.entries[index];
        docs.push(Doc {
            id: entry.id.clone(),
            path: doc_path(&root, entry),
            bucket: entry.bucket.clone(),
            host: (!entry.host.is_empty()).then(|| entry.host.clone()),
            url: Some(entry.url.clone()),
            queries: Vec::new(),
            len: entry.bytes,
        });
    }
    ensure_not_empty(&docs, &root)?;

    let docs_total: usize = manifest.entries.len();
    let bytes_total: u64 = manifest.entries.iter().map(|e| e.bytes as u64).sum();
    let warcs = manifest
        .warcs
        .iter()
        .map(|warc| format!("{}:{}:{}", warc.name, warc.docs, warc.bytes))
        .collect::<Vec<_>>()
        .join(", ");
    let fingerprint = format!("cc: {docs_total} docs, {bytes_total} bytes; warcs {warcs}");
    Ok(Corpus {
        name: "commoncrawl".to_string(),
        docs,
        query_sets: read_selector_sets(&paths::selectors_dir().join("cc")),
        fingerprint,
    })
}

fn doc_path(root: &Path, entry: &Entry) -> std::path::PathBuf {
    root.join(&entry.bucket).join(format!("{}.html", entry.id))
}

fn ensure_not_empty(docs: &[Doc], root: &Path) -> Result<(), String> {
    if docs.is_empty() {
        return Err(format!(
            "no Common Crawl documents selected; check {}; run `cargo xtask data`",
            root.display()
        ));
    }
    if !docs[0].path.is_file() {
        return Err(format!(
            "{} missing; run `cargo xtask data`",
            docs[0].path.display()
        ));
    }
    Ok(())
}
