use std::path::{Path, PathBuf};

pub(crate) fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

pub fn data_dir() -> PathBuf {
    workspace_root().join("data")
}

pub fn selectors_dir() -> PathBuf {
    workspace_root().join("bench/selectors")
}

/// Downloaded Common Crawl shards.
pub fn warc_dir() -> PathBuf {
    data_dir().join("commoncrawl/warc")
}

/// Documents prepared from the shards by `cargo xtask data`.
pub fn cc_html_dir() -> PathBuf {
    data_dir().join("commoncrawl/html")
}

pub fn cc_manifest() -> PathBuf {
    data_dir().join("commoncrawl/manifest.json")
}

pub fn swde_source_dir() -> PathBuf {
    data_dir().join("swde/source/swde/sourceCode/sourceCode")
}

pub fn swde_html_dir() -> PathBuf {
    data_dir().join("swde/html")
}

pub fn wpt_resources() -> Option<PathBuf> {
    let dir = data_dir().join("wpt/html/syntax/parsing/resources");
    dir.is_dir().then_some(dir)
}
