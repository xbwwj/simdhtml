/// How much of a prepared corpus a run consumes.
///
/// Selection is deterministic and uniform: documents are ranked by a hash of
/// their URL (or path), so a limit picks a random sample that is stable across
/// runs and independent of the order the files were prepared in.
#[derive(Clone, Copy, Debug)]
pub struct SamplePolicy {
    /// Maximum number of documents.
    pub limit: usize,
    /// Maximum number of document bytes.
    pub bytes: usize,
    /// Documents larger than this are not part of the corpus.
    pub max_doc_bytes: usize,
    /// Use every prepared document, ignoring `limit` and `bytes`.
    pub all: bool,
}

impl Default for SamplePolicy {
    fn default() -> Self {
        Self {
            limit: usize::MAX,
            bytes: usize::MAX,
            max_doc_bytes: 4 * 1024 * 1024,
            all: true,
        }
    }
}

impl SamplePolicy {
    pub fn active() -> Self {
        if cfg!(feature = "quick") {
            Self::quick()
        } else {
            Self::default()
        }
    }

    pub fn quick() -> Self {
        Self {
            limit: 10_000,
            bytes: usize::MAX,
            all: false,
            ..Self::default()
        }
    }

    pub fn with_limit(limit: usize) -> Self {
        Self {
            limit,
            all: false,
            ..Self::default()
        }
    }

    pub fn describe(&self) -> String {
        if self.all {
            "all prepared documents".to_string()
        } else {
            format!("up to {} documents", self.limit)
        }
    }
}

/// Deterministic uniform subset: rank by hash, then take up to `limit`
/// documents without exceeding `bytes`.
pub fn select(hashes: &[u64], sizes: &[usize], policy: &SamplePolicy) -> Vec<usize> {
    if policy.all {
        return (0..sizes.len()).collect();
    }
    let mut ranked: Vec<usize> = (0..sizes.len()).collect();
    ranked.sort_unstable_by_key(|&i| hashes[i]);
    let mut selected = Vec::with_capacity(ranked.len().min(policy.limit));
    let mut bytes = 0usize;
    for index in ranked {
        if selected.len() >= policy.limit {
            break;
        }
        let size = sizes[index];
        if bytes.saturating_add(size) > policy.bytes && !selected.is_empty() {
            break;
        }
        bytes += size;
        selected.push(index);
    }
    selected
}

pub fn hash(text: &str) -> u64 {
    let digest = sha1_smol::Sha1::from(text).digest().bytes();
    u64::from_le_bytes(digest[..8].try_into().expect("sha1 prefix"))
}
