use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::Result;

use crate::{bench_dir, exec, meta, root};

const ALL: [&str; 6] = [
    "markup",
    "parse",
    "classify",
    "select",
    "parse_compare",
    "extract",
];
const QUICK: [&str; 3] = ["markup", "parse", "select"];
const COMPARE: [&str; 3] = ["extract", "parse_compare", "python"];

pub fn run(
    quick: bool,
    compare: bool,
    repetitions: Option<usize>,
    docs: Option<usize>,
    targets: &[String],
) -> Result<()> {
    let root = root();
    fs::create_dir_all(bench_dir())?;
    meta::write(&bench_dir().join("env.json"))?;
    let names: Vec<&str> = if !targets.is_empty() {
        targets.iter().map(String::as_str).collect()
    } else if compare {
        COMPARE.to_vec()
    } else if quick {
        QUICK.to_vec()
    } else {
        ALL.to_vec()
    };

    for name in names {
        if name == "python" {
            python(&root, quick, repetitions, docs)?;
            continue;
        }
        let mut command = Command::new("cargo");
        command
            .args(["run", "--release", "-p", "simdhtml-bench", "--bin", name])
            .current_dir(&root);
        if matches!(name, "parse_compare" | "extract") {
            command.args(["--features", "external"]);
        }
        command.arg("--");
        if quick {
            command.arg("--quick");
        }
        if let Some(repetitions) = repetitions {
            command.args(["--repetitions", &repetitions.to_string()]);
        }
        if let Some(docs) = docs {
            command.args(["--docs", &docs.to_string()]);
        }
        exec(&mut command)?;
    }
    Ok(())
}

fn python(root: &Path, quick: bool, repetitions: Option<usize>, docs: Option<usize>) -> Result<()> {
    let mut command = Command::new("uv");
    command
        .args([
            "run",
            "--frozen",
            "--group",
            "bench",
            "python",
            "bench/python/compare.py",
        ])
        .current_dir(root);
    command.env("BENCH_DIR", crate::bench_dir());
    if quick {
        command.arg("--quick");
    }
    if let Some(repetitions) = repetitions {
        command.args(["--repetitions", &repetitions.to_string()]);
    }
    if let Some(docs) = docs {
        command.args(["--docs", &docs.to_string()]);
    }
    exec(&mut command)
}
