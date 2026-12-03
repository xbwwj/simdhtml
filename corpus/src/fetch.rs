// Download and derive the corpus inputs.
//
// Fetching lives here because this crate owns the layout of `corpus/`;
// `cargo xtask data` decides when to run each step.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use warc::{RecordType, WarcHeader, WarcReader};

use crate::{http, paths, size_bucket};

const CRAWL: &str = "CC-MAIN-2026-43";
const SEGMENT: &str = "1791170053823.21";
// Four shards spread across the segment; the sizes pin the downloads so a
// truncated file is rejected instead of silently skewing the corpus.
const WARCS: [(&str, u64); 4] = [
    (
        "CC-MAIN-20261005105623-20261005135623-00000.warc.gz",
        923_804_210,
    ),
    (
        "CC-MAIN-20261005105623-20261005135623-00333.warc.gz",
        988_914_978,
    ),
    (
        "CC-MAIN-20261005105623-20261005135623-00666.warc.gz",
        960_448_887,
    ),
    (
        "CC-MAIN-20261005105623-20261005135623-00993.warc.gz",
        958_726_164,
    ),
];

const MAX_DOC_BYTES: usize = 4 * 1024 * 1024;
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

const SWDE_TMP: &str = "swde/.tmp";
const SWDE_LIST: &str = "swde/.tmp-list.txt";

#[derive(Serialize)]
struct Manifest {
    crawl: &'static str,
    segment: &'static str,
    max_doc_bytes: usize,
    warcs: Vec<WarcStat>,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
struct WarcStat {
    name: &'static str,
    docs: usize,
    bytes: u64,
}

#[derive(Clone, Serialize)]
struct Entry {
    id: String,
    bucket: &'static str,
    url: String,
    host: String,
    bytes: usize,
}

struct SwdeEntry {
    archive: PathBuf,
    path: String,
    size: usize,
}

/// Initializes the data submodules (SWDE sources and WPT).
pub fn submodules() -> Result<(), String> {
    if paths::swde_source_dir().is_dir() && paths::corpus_dir().join("wpt").is_dir() {
        println!("submodules: present");
        return Ok(());
    }
    exec(
        Command::new("git")
            .args([
                "submodule",
                "update",
                "--init",
                "--depth",
                "1",
                "corpus/swde/source",
                "corpus/wpt",
            ])
            .current_dir(paths::workspace_root()),
    )
}

/// Downloads the Common Crawl shards if any is missing or truncated.
pub fn warc() -> Result<(), String> {
    let dir = paths::warc_dir();
    fs::create_dir_all(&dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    for (name, size) in WARCS {
        let path = dir.join(name);
        if path.metadata().is_ok_and(|meta| meta.len() == size) {
            println!("warc: {}", path.display());
            continue;
        }
        let part = dir.join(format!("{name}.part"));
        println!("warc: downloading {name}");
        exec(Command::new("curl").args([
            "-fL",
            "-C",
            "-",
            "--retry",
            "6",
            "--retry-delay",
            "2",
            "-o",
            part.to_str().expect("utf-8 path"),
            &warc_url(name),
        ]))?;
        let got = part
            .metadata()
            .map_err(|err| format!("{}: {err}", part.display()))?
            .len();
        if got != size {
            return Err(format!(
                "warc size mismatch for {name}: expected {size}, got {got}"
            ));
        }
        fs::rename(&part, &path).map_err(|err| format!("rename {}: {err}", part.display()))?;
    }
    Ok(())
}

fn warc_url(name: &str) -> String {
    format!("https://data.commoncrawl.org/crawl-data/{CRAWL}/segments/{SEGMENT}/warc/{name}")
}

/// Extracts every accepted HTML payload of the shards into
/// `corpus/commoncrawl/html/<bucket>/<id>.html` plus a manifest.
pub fn prepare() -> Result<(), String> {
    let manifest_path = paths::cc_manifest();
    let html = paths::cc_html_dir();
    if manifest_path.is_file() && html.is_dir() {
        println!("html: {}", html.display());
        return Ok(());
    }

    let mut staged = html.clone();
    staged.set_extension("tmp");
    if staged.exists() {
        fs::remove_dir_all(&staged).map_err(|err| format!("remove {}: {err}", staged.display()))?;
    }
    for bucket in [
        "<8KiB",
        "8-32KiB",
        "32-128KiB",
        "128-512KiB",
        "512KiB-2MiB",
        ">2MiB",
    ] {
        let dir = staged.join(bucket);
        fs::create_dir_all(&dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    }

    // One thread per shard: the gzip decode is per-file, and parallel writes
    // turn a multi-minute prepare into roughly the cost of the largest shard.
    let results: Vec<(Vec<Entry>, u64)> = std::thread::scope(|scope| {
        let handles: Vec<_> = WARCS
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                let path = paths::warc_dir().join(name);
                let staged = &staged;
                scope.spawn(move || extract_warc(&path, staged, index))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("warc thread"))
            .collect::<Result<_, String>>()
            .expect("extract warc")
    });

    let mut entries = Vec::new();
    let mut stats = Vec::new();
    for (index, (name, _)) in WARCS.into_iter().enumerate() {
        let (docs, bytes) = &results[index];
        println!(
            "html: {name}: {} docs, {:.1} MiB",
            docs.len(),
            *bytes as f64 / 1048576.0
        );
        entries.extend(docs.iter().cloned());
        stats.push(WarcStat {
            name,
            docs: docs.len(),
            bytes: *bytes,
        });
    }

    if html.exists() {
        fs::remove_dir_all(&html).map_err(|err| format!("remove {}: {err}", html.display()))?;
    }
    fs::rename(&staged, &html).map_err(|err| format!("rename {}: {err}", staged.display()))?;

    let manifest = Manifest {
        crawl: CRAWL,
        segment: SEGMENT,
        max_doc_bytes: MAX_DOC_BYTES,
        warcs: stats,
        entries,
    };
    let text = serde_json::to_vec(&manifest).map_err(|err| format!("manifest: {err}"))?;
    let tmp = manifest_path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|err| format!("write {}: {err}", tmp.display()))?;
    fs::rename(&tmp, &manifest_path).map_err(|err| format!("rename {}: {err}", tmp.display()))?;
    println!(
        "manifest: {} documents, {:.1} GiB",
        manifest.entries.len(),
        manifest.entries.iter().map(|e| e.bytes as u64).sum::<u64>() as f64
            / (1024.0 * 1024.0 * 1024.0)
    );
    Ok(())
}

fn extract_warc(path: &Path, root: &Path, warc: usize) -> Result<(Vec<Entry>, u64), String> {
    let reader =
        WarcReader::from_path_gzip(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut entries = Vec::new();
    let mut bytes = 0u64;
    for record in reader.iter_records() {
        let record = record.map_err(|err| format!("{}: {err}", path.display()))?;
        if record.warc_type() != &RecordType::Response {
            continue;
        }
        let Ok(parsed) = http::parse(record.body()) else {
            continue;
        };
        if parsed.status != 200 || !http::is_html(&parsed) {
            continue;
        }
        let Ok(payload) = http::decode_payload(&parsed) else {
            continue;
        };
        if payload.is_empty() || payload.len() > MAX_DOC_BYTES {
            continue;
        }
        let url = record
            .header(WarcHeader::TargetURI)
            .map_or_else(String::new, |value| value.into_owned());
        let bucket = size_bucket(payload.len());
        let id = format!("{warc:02}-{:05}", entries.len());
        let file = root.join(bucket).join(format!("{id}.html"));
        fs::write(&file, payload).map_err(|err| format!("write {}: {err}", file.display()))?;
        entries.push(Entry {
            id,
            bucket,
            host: host_of(&url),
            url,
            bytes: payload.len(),
        });
        bytes += payload.len() as u64;
    }
    Ok((entries, bytes))
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    host.split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// Extracts every SWDE page into `corpus/swde/html/<vertical>/<site>/`.
pub fn swde() -> Result<(), String> {
    let html = paths::swde_html_dir();
    if html.is_dir() && count_htm(&html)? > 0 {
        println!("swde: {}", html.display());
        return Ok(());
    }
    let source = paths::swde_source_dir();
    if !source.is_dir() {
        return Err(format!(
            "{} missing; run `cargo xtask data` after initializing the submodule",
            source.display()
        ));
    }
    let archives = archives(&source)?;
    if archives.is_empty() {
        return Err(format!("no .7z archives under {}", source.display()));
    }
    let mut candidates = Vec::new();
    for archive in &archives {
        candidates.extend(list_archive(archive)?);
    }
    if candidates.is_empty() {
        return Err("no .htm files in SWDE archives".to_string());
    }
    let selected: Vec<SwdeEntry> = candidates
        .into_iter()
        .filter(|entry| entry.size > 0 && entry.size <= MAX_DOC_BYTES)
        .collect();

    let root = paths::corpus_dir();
    let tmp = root.join(SWDE_TMP);
    if tmp.exists() {
        fs::remove_dir_all(&tmp).map_err(|err| format!("remove {}: {err}", tmp.display()))?;
    }
    fs::create_dir_all(&tmp).map_err(|err| format!("create {}: {err}", tmp.display()))?;
    let mut by_archive: BTreeMap<PathBuf, Vec<&SwdeEntry>> = BTreeMap::new();
    for entry in &selected {
        by_archive
            .entry(entry.archive.clone())
            .or_default()
            .push(entry);
    }
    for (archive, entries) in &by_archive {
        extract(archive, entries, &root.join(SWDE_LIST), &tmp)?;
    }

    if html.exists() {
        fs::remove_dir_all(&html).map_err(|err| format!("remove {}: {err}", html.display()))?;
    }
    fs::create_dir_all(html.parent().expect("corpus/swde"))
        .map_err(|err| format!("create corpus/swde: {err}"))?;
    fs::rename(&tmp, &html).map_err(|err| format!("rename {}: {err}", tmp.display()))?;
    let _ = fs::remove_file(root.join(SWDE_LIST));
    println!(
        "swde: {} documents in {}",
        count_htm(&html)?,
        html.display()
    );
    Ok(())
}

/// Removes the downloaded and derived inputs.
pub fn clear() -> Result<(), String> {
    let root = paths::corpus_dir();
    for path in ["commoncrawl", "swde/html", SWDE_TMP, SWDE_LIST] {
        let path = root.join(path);
        if path.is_dir() {
            fs::remove_dir_all(&path).map_err(|err| format!("remove {}: {err}", path.display()))?;
        } else if path.exists() {
            fs::remove_file(&path).map_err(|err| format!("remove {}: {err}", path.display()))?;
        }
    }
    println!("removed downloaded and derived data");
    Ok(())
}

fn exec(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|err| format!("spawn {command:?}: {err}"))?;
    if !status.success() {
        return Err(format!("command failed: {status}"));
    }
    Ok(())
}

fn archives(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(|err| format!("read {}: {err}", dir.display()))? {
        let path = entry
            .map_err(|err| format!("read {}: {err}", dir.display()))?
            .path();
        if path.extension().is_some_and(|ext| ext == "7z") {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn list_archive(archive: &Path) -> Result<Vec<SwdeEntry>, String> {
    let output = Command::new("7z")
        .args(["l", "-slt"])
        .arg(archive)
        .output()
        .map_err(|err| format!("run 7z (install p7zip-full): {err}"))?;
    if !output.status.success() {
        return Err(format!("7z l failed for {}", archive.display()));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut in_entries = false;
    let mut current: Option<(String, usize)> = None;
    let mut out = Vec::new();
    for line in text.lines() {
        if line == "----------" {
            in_entries = true;
            continue;
        }
        if !in_entries {
            continue;
        }
        if let Some(path) = line.strip_prefix("Path = ") {
            if let Some((path, size)) = current.take() {
                push_entry(archive, path, size, &mut out);
            }
            current = Some((path.replace('\\', "/"), 0));
        } else if let Some(size) = line.strip_prefix("Size = ")
            && let Some((_, slot)) = current.as_mut()
        {
            *slot = size.parse().unwrap_or(0);
        }
    }
    if let Some((path, size)) = current {
        push_entry(archive, path, size, &mut out);
    }
    Ok(out)
}

fn push_entry(archive: &Path, path: String, size: usize, out: &mut Vec<SwdeEntry>) {
    if size == 0 || !path.ends_with(".htm") {
        return;
    }
    if !VERTICALS.iter().any(|v| path.starts_with(*v)) {
        return;
    }
    out.push(SwdeEntry {
        archive: archive.to_path_buf(),
        path,
        size,
    });
}

fn extract(archive: &Path, entries: &[&SwdeEntry], list: &Path, out: &Path) -> Result<(), String> {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&entry.path);
        text.push('\n');
    }
    fs::write(list, text).map_err(|err| format!("write {}: {err}", list.display()))?;
    let include = format!("-i@{}", list.display());
    let output = format!("-o{}", out.display());
    exec(
        Command::new("7z")
            .args(["x", "-y", &output])
            .arg(archive)
            .arg(include),
    )
}

fn count_htm(dir: &Path) -> Result<usize, String> {
    let mut count = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|err| format!("read {}: {err}", dir.display()))? {
            let path = entry
                .map_err(|err| format!("read {}: {err}", dir.display()))?
                .path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "htm") {
                count += 1;
            }
        }
    }
    Ok(count)
}
