# Data

Benchmark and conformance corpora. This directory is also the `simdhtml-data`
crate (`src/`).

| Path | Source |
|---|---|
| `commoncrawl/warc/*.warc.gz` | Common Crawl shards (CC-MAIN-2026-43 segment `1791170053823.21`) |
| `commoncrawl/html/<bucket>/` | HTML payloads prepared from those shards |
| `commoncrawl/manifest.json` | order, URL, host, size bucket and length of every prepared document |
| `swde/source` | SWDE submodule (`.7z` archives) |
| `swde/html` | SWDE pages, extracted from `swde/source` |
| `wpt` | WPT submodule (html5lib tree-construction `.dat` files) |

`commoncrawl/` and `swde/html/` are local and gitignored.

`cargo xtask data` downloads four shards spread across the segment, extracts
every accepted HTML payload (status 200, HTML media type, at most 4 MiB) into
`commoncrawl/html`, writes the manifest, then extracts the SWDE working set and
initializes the submodules. Benchmarks read the prepared files and never
decompress anything at run time; if `manifest.json` is missing they fail with
the command to run.

`cargo xtask data --clear` removes the downloaded and derived data.
