// SWDE is read from the working set written by `cargo xtask data`. The
// directory path carries the vertical and site; there is no manifest.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::sample::{SamplePolicy, hash, select};
use crate::{Corpus, Doc, parse_selectors, paths};

const VERTICALS: [&str; 8] = [
    "auto",
    "book",
    "camera",
    "job",
    "movie",
    "nbaplayer",
    "restaurant",
    "university",
];

struct Entry {
    size: usize,
    path: PathBuf,
    vertical: &'static str,
    site: String,
}

pub fn load(policy: &SamplePolicy) -> Result<Corpus, String> {
    let root = paths::swde_html_dir();
    if !root.is_dir() {
        return Err(format!(
            "{} missing; run `cargo xtask data`",
            root.display()
        ));
    }
    let entries = read_tree(&root, policy.max_doc_bytes)?;
    if entries.is_empty() {
        return Err(format!(
            "{} has no documents; run `cargo xtask data`",
            root.display()
        ));
    }
    let sizes: Vec<usize> = entries.iter().map(|entry| entry.size).collect();
    let hashes: Vec<u64> = entries
        .iter()
        .map(|entry| hash(&entry.path.to_string_lossy()))
        .collect();
    let selected = select(&hashes, &sizes, policy);

    let selectors = paths::selectors_dir();
    let mut cache: HashMap<String, Vec<String>> = HashMap::new();
    let mut docs = Vec::with_capacity(selected.len());
    for index in selected {
        let entry = &entries[index];
        docs.push(Doc {
            id: entry.path.to_string_lossy().into_owned(),
            path: root.join(&entry.path),
            bucket: entry.vertical.to_string(),
            host: Some(entry.site.clone()),
            url: None,
            queries: doc_selectors(&mut cache, &selectors, &entry.site),
            len: entry.size,
        });
    }

    let docs_total = entries.len();
    let bytes_total: u64 = entries.iter().map(|entry| entry.size as u64).sum();
    Ok(Corpus {
        name: "swde".to_string(),
        docs,
        query_sets: Vec::new(),
        fingerprint: format!("swde: {docs_total} docs, {bytes_total} bytes"),
    })
}

fn read_tree(root: &Path, max_doc_bytes: usize) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for vertical in VERTICALS {
        let dir = root.join(vertical);
        let Ok(sites) = std::fs::read_dir(&dir) else {
            continue;
        };
        for site in sites.flatten() {
            let site_path = site.path();
            if !site_path.is_dir() {
                continue;
            }
            let site_name = site.file_name().to_string_lossy().into_owned();
            let Ok(files) = std::fs::read_dir(&site_path) else {
                continue;
            };
            for file in files.flatten() {
                let path = file.path();
                if path.extension().is_none_or(|ext| ext != "htm") {
                    continue;
                }
                let Ok(meta) = file.metadata() else {
                    continue;
                };
                let size = meta.len() as usize;
                if size == 0 || size > max_doc_bytes {
                    continue;
                }
                out.push(Entry {
                    size,
                    path: path.strip_prefix(root).expect("under root").to_path_buf(),
                    vertical,
                    site: site_name.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn doc_selectors(
    cache: &mut HashMap<String, Vec<String>>,
    selectors: &Path,
    site: &str,
) -> Vec<String> {
    if let Some(queries) = cache.get(site) {
        return queries.clone();
    }
    let path = selectors.join("swde").join(format!("{site}.sel"));
    let queries = std::fs::read_to_string(path)
        .map(|text| parse_selectors(&text))
        .unwrap_or_default();
    cache.insert(site.to_string(), queries.clone());
    queries
}
