"""Python-side engine comparison.

Reads the corpus prepared by `cargo xtask data` and writes the same JSON schema
as the Rust harness, so `cargo xtask plot` can merge both sides.

One pass reads every document once and runs all engines on it; the pass is
repeated `--repetitions` times. There is no pre-parsed document. Documents are
timed cold with `perf_counter`; reading and decoding the file is excluded from
the timing.

    uv run --group bench python bench/python/compare.py
    uv run --group bench python bench/python/compare.py --quick
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "data"

VERTICALS = [
    "auto",
    "book",
    "camera",
    "job",
    "movie",
    "nbaplayer",
    "restaurant",
    "university",
]

BOOTSTRAP_ROUNDS = 200
MAX_DOC_BYTES = 4 * 1024 * 1024
ENGINES = ["parsel", "selectolax", "bs4"]


def size_bucket(size: int) -> str:
    if size <= 8191:
        return "<8KiB"
    if size <= 32767:
        return "8-32KiB"
    if size <= 131071:
        return "32-128KiB"
    if size <= 524287:
        return "128-512KiB"
    if size <= 2097151:
        return "512KiB-2MiB"
    return ">2MiB"


def rank(text: str) -> int:
    """Same ranking as `simdhtml_data::hash`, so both sides sample alike."""
    return int.from_bytes(hashlib.sha1(text.encode()).digest()[:8], "little")


def select(entries: list[Entry], limit: int | None) -> list[int]:
    if limit is None or limit >= len(entries):
        return list(range(len(entries)))
    return sorted(range(len(entries)), key=lambda i: entries[i].hash)[:limit]


def read_selectors(directory: Path) -> list[str]:
    queries: list[str] = []
    if not directory.is_dir():
        return queries
    for path in sorted(directory.glob("*.sel")):
        for line in path.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith("#"):
                queries.append(line)
    return queries


class Entry:
    __slots__ = ("path", "bucket", "site", "size", "queries", "hash")

    def __init__(self, path, bucket, site, size, queries, key):
        self.path = path
        self.bucket = bucket
        self.site = site
        self.size = size
        self.queries = queries
        self.hash = rank(key)


def commoncrawl() -> tuple[list[Entry], str]:
    manifest_path = DATA / "commoncrawl" / "manifest.json"
    if not manifest_path.is_file():
        sys.exit(f"{manifest_path} missing; run `cargo xtask data`")
    manifest = json.loads(manifest_path.read_text())
    queries = read_selectors(ROOT / "bench" / "selectors" / "cc")
    html = DATA / "commoncrawl" / "html"
    entries = [
        Entry(
            html / entry["bucket"] / f'{entry["id"]}.html',
            entry["bucket"],
            entry.get("host") or entry["id"],
            entry["bytes"],
            queries,
            entry["url"],
        )
        for entry in manifest["entries"]
    ]
    fingerprint = "cc: {} docs, {} bytes, {} warcs".format(
        len(entries),
        sum(entry.size for entry in entries),
        len(manifest["warcs"]),
    )
    return entries, fingerprint


def swde() -> tuple[list[Entry], str]:
    root = DATA / "swde" / "html"
    if not root.is_dir():
        sys.exit(f"{root} missing; run `cargo xtask data`")
    selector_dir = ROOT / "bench" / "selectors" / "swde"
    cache: dict[str, list[str]] = {}
    entries: list[Entry] = []
    for vertical in VERTICALS:
        for site_dir in sorted((root / vertical).glob("*")):
            if not site_dir.is_dir():
                continue
            queries = cache.setdefault(
                site_dir.name, read_selectors(selector_dir / f"{site_dir.name}.sel")
            )
            for page in sorted(site_dir.glob("*.htm")):
                size = page.stat().st_size
                if not size or size > MAX_DOC_BYTES:
                    continue
                entries.append(
                    Entry(
                        page,
                        vertical,
                        site_dir.name,
                        size,
                        queries,
                        str(page.relative_to(root)),
                    )
                )
    fingerprint = "swde: {} docs, {} bytes".format(
        len(entries), sum(entry.size for entry in entries)
    )
    return entries, fingerprint


def parse(engine: str, html: str):
    if engine == "parsel":
        from parsel import Selector

        return Selector(text=html)
    if engine == "selectolax":
        from selectolax.lexbor import LexborHTMLParser

        return LexborHTMLParser(html)
    from bs4 import BeautifulSoup

    return BeautifulSoup(html, "lxml")


def count(engine: str, tree, queries: list[str]) -> int:
    matches = 0
    if engine == "bs4":
        for query in queries:
            matches += len(tree.select(query))
    else:
        for query in queries:
            matches += len(tree.css(query))
    return matches


def stats(samples: list[float]) -> dict:
    if not samples:
        return {
            "mean_us": 0.0,
            "median_us": 0.0,
            "p90_us": 0.0,
            "p99_us": 0.0,
            "max_us": 0.0,
            "doc_per_s": 0.0,
        }
    ordered = sorted(samples)

    def at(q: float) -> float:
        return ordered[min(int(len(ordered) * q), len(ordered) - 1)]

    mean = sum(samples) / len(samples)
    return {
        "mean_us": mean,
        "median_us": at(0.5),
        "p90_us": at(0.9),
        "p99_us": at(0.99),
        "max_us": ordered[-1],
        "doc_per_s": 1e6 / mean,
    }


def bootstrap(sites: list[str], samples: list[float]) -> list[float]:
    clusters: dict[str, list[int]] = {}
    for index, site in enumerate(sites):
        clusters.setdefault(site, []).append(index)
    groups = list(clusters.values())
    if not groups:
        return [0.0, 0.0]
    state = 0x9E3779B97F4A7C15
    rates = []
    for _ in range(BOOTSTRAP_ROUNDS):
        docs = 0
        micros = 0.0
        for _ in range(len(groups)):
            state = (state * 6364136223846793005 + 1442695040888963407) & 0xFFFFFFFFFFFFFFFF
            cluster = groups[(state >> 33) % len(groups)]
            docs += len(cluster)
            micros += sum(samples[index] for index in cluster)
        rates.append(docs * 1e6 / micros)
    rates.sort()
    return [rates[BOOTSTRAP_ROUNDS // 40], rates[BOOTSTRAP_ROUNDS * 39 // 40]]


class EngineRun:
    def __init__(self, name: str):
        self.name = name
        # Per document, a list of (parse_us, select_us) per pass.
        self.samples: dict[int, list[tuple[float, float]]] = {}
        self.pass_s: list[float] = []

    def add(self, doc: int, parse_us: float, select_us: float) -> None:
        self.samples.setdefault(doc, []).append((parse_us, select_us))

    @property
    def docs(self) -> list[int]:
        return sorted(self.samples)

    def stage(self, doc: int, field: int) -> list[float]:
        return [entry[field] for entry in self.samples[doc]]


def run(
    engines: list[str],
    entries: list[Entry],
    docs: list[int],
    repetitions: int,
    engine_docs,
):
    runs = {engine: EngineRun(engine) for engine in engines}
    for pass_index in range(repetitions):
        start = time.perf_counter()
        pass_us = {engine: 0.0 for engine in engines}
        for index in docs:
            needed = [engine for engine in engines if index in engine_docs[engine]]
            if not needed:
                continue
            entry = entries[index]
            html = entry.path.read_bytes().decode("utf-8", "replace")
            for engine in needed:
                t0 = time.perf_counter()
                tree = parse(engine, html)
                t1 = time.perf_counter()
                count(engine, tree, entry.queries)
                t2 = time.perf_counter()
                parse_us = (t1 - t0) * 1e6
                select_us = (t2 - t1) * 1e6
                runs[engine].add(index, parse_us, select_us)
                pass_us[engine] += parse_us + select_us
        for engine in engines:
            runs[engine].pass_s.append(pass_us[engine] / 1e6)
        print(
            f"pass {pass_index + 1}/{repetitions}: {time.perf_counter() - start:.1f}s",
            flush=True,
        )
    return runs


def engine_json(run: EngineRun, of_docs: int, entries: list[Entry], docs: list[int]) -> dict:
    totals = [
        parse + select for doc in docs for parse, select in run.samples[doc]
    ]
    per_doc = [
        sum(parse + select for parse, select in run.samples[doc]) / len(run.samples[doc])
        for doc in docs
    ]
    parse_samples = [value for doc in docs for value in run.stage(doc, 0)]
    select_samples = [value for doc in docs for value in run.stage(doc, 1)]
    total = stats(totals)
    return {
        "docs": len(docs),
        "of_docs": of_docs,
        "doc_per_s": total["doc_per_s"],
        "ci95": bootstrap([entries[doc].site for doc in docs], per_doc),
        **{key: value for key, value in total.items() if key != "doc_per_s"},
        "pass_s": run.pass_s,
        "stages": [
            {"name": "parse", **stats(parse_samples)},
            {"name": "select", **stats(select_samples)},
        ],
    }


def write_group(group: str, entries: list[Entry], docs: list[int], runs) -> None:
    engines = {}
    for run in runs:
        subset = [doc for doc in docs if doc in run.samples]
        if subset:
            engines[f"python-{run.name}"] = engine_json(run, len(docs), entries, subset)
    value = {
        "group": group,
        "corpus": {
            "docs": len(docs),
            "bytes": sum(entries[doc].size for doc in docs),
        },
        "repetitions": max(len(run.pass_s) for run in runs),
        "engines": engines,
    }
    out = Path(os.environ.get("BENCH_DIR") or ROOT / "target" / "bench")
    out.mkdir(parents=True, exist_ok=True)
    path = out / (group.replace("/", "_") + ".json")
    path.write_text(json.dumps(value, indent=2))
    print(f"wrote {path}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--quick", action="store_true", help="10k documents, one pass")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--docs", type=int, default=None)
    parser.add_argument("--bs4-docs", type=int, default=10_000)
    parser.add_argument("--engines", default=",".join(ENGINES))
    args = parser.parse_args()

    if args.quick:
        args.repetitions = 1
        if args.docs is None:
            args.docs = 10_000
    engines = [name for name in args.engines.split(",") if name]
    if "bs4" in engines:
        # Corpus pages with an XML prolog are parsed as HTML on purpose.
        import warnings

        from bs4 import XMLParsedAsHTMLWarning

        warnings.filterwarnings("ignore", category=XMLParsedAsHTMLWarning)

    for group, loader, buckets in [
        ("python/commoncrawl", commoncrawl, True),
        ("python/swde", swde, False),
    ]:
        entries, fingerprint = loader()
        selected = select(entries, args.docs)
        print(f"{group}: {len(selected)} docs, {fingerprint}", flush=True)
        # bs4 is far slower than the rest; sample it uniformly.
        bs4_docs = set(select(entries, min(args.bs4_docs, len(selected))))
        engine_docs = {
            engine: set(selected)
            if engine != "bs4"
            else {index for index in selected if index in bs4_docs}
            for engine in engines
        }
        runs = run(engines, entries, selected, args.repetitions, engine_docs)
        for result in runs.values():
            total = stats(
                [
                    sum(parse + select for parse, select in result.samples[doc])
                    for doc in result.docs
                ]
            )
            print(
                f"  {result.name:<12} {total['doc_per_s']:9.2f} docs/s "
                f"{total['mean_us']:9.1f} µs/doc n={len(result.docs)}",
                flush=True,
            )
        write_group(group, entries, selected, runs.values())
        if buckets:
            for bucket in sorted({entries[doc].bucket for doc in selected}):
                subset = [doc for doc in selected if entries[doc].bucket == bucket]
                if subset:
                    write_group(f"{group}/{bucket}", entries, subset, runs.values())


if __name__ == "__main__":
    main()
