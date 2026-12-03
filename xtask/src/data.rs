//! Trigger corpus fetching; the implementation lives in `corpus`.

use anyhow::{Result, anyhow};

pub fn run(clear: bool) -> Result<()> {
    if clear {
        return step("clear", corpus::fetch::clear());
    }
    // Submodules first: the SWDE archives and the WPT data live there.
    step("submodules", corpus::fetch::submodules())?;
    step("warc", corpus::fetch::warc())?;
    step("swde", corpus::fetch::swde())?;
    step("prepare", corpus::fetch::prepare())
}

fn step(name: &str, result: Result<(), String>) -> Result<()> {
    result.map_err(|err| anyhow!("{name}: {err}"))
}
