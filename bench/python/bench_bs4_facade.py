"""Quick comparison: bs4 vs simdsel.bs4 vs parsel vs simdsel.parsel.

Usage:
    .venv/bin/python bench/python/bench_bs4_facade.py [--file PATH] [--rounds N]
"""

from __future__ import annotations

import argparse
import gc
import statistics
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_FILE = ROOT / "data/commoncrawl/html/32-128KiB/02-11781.html"
QUERIES = ["a[href]", "img[src]", "p", "h1", "div.content", "table", "ul li", "a[href^='/']", "p:first-child", "h2 + p"]


def bs4_parse_select(html: str):
    from bs4 import BeautifulSoup

    soup = BeautifulSoup(html, "lxml")
    return [soup.select(q) for q in QUERIES], soup


def simd_bs4_parse_select(html: str):
    from simdsel.bs4 import BeautifulSoup

    soup = BeautifulSoup(html, mode="spec")
    return [soup.select(q) for q in QUERIES], soup


def bs4_parse_select_drop(html: str):
    from bs4 import BeautifulSoup

    soup = BeautifulSoup(html, "lxml")
    for q in QUERIES:
        soup.select(q)
    for tag in soup.find_all("p"):
        tag.decompose()
    return str(soup)


def simd_bs4_parse_select_drop(html: str):
    from simdsel.bs4 import BeautifulSoup

    soup = BeautifulSoup(html, mode="spec")
    for q in QUERIES:
        soup.select(q)
    for tag in soup.find_all("p"):
        tag.decompose()
    return str(soup)


def bs4_mutate(html: str):
    from bs4 import BeautifulSoup

    soup = BeautifulSoup(html, "lxml")
    for index, tag in enumerate(soup.select("div")[:200]):
        tag["data-i"] = str(index)
        child = soup.new_tag("span")
        child.string = "x"
        tag.append(child)
    for tag in soup.find_all("p"):
        tag.decompose()
    return str(soup)


def simd_bs4_mutate(html: str):
    from simdsel.bs4 import BeautifulSoup

    soup = BeautifulSoup(html, mode="spec")
    for index, tag in enumerate(soup.select("div")[:200]):
        tag["data-i"] = str(index)
        child = soup.new_tag("span")
        child.string = "x"
        tag.append(child)
    for tag in soup.find_all("p"):
        tag.decompose()
    return str(soup)


def parsel_parse_select_drop(html: str):
    from parsel import Selector

    sel = Selector(text=html)
    for q in QUERIES:
        sel.css(q)
    sel.css("p").drop()
    return sel.get()


def simd_parsel_parse_select_drop(html: str):
    from simdsel.parsel import Selector

    sel = Selector(text=html)
    for q in QUERIES:
        sel.css(q)
    sel.css("p").drop()
    return sel.get()


def bench(name, fn, html, rounds):
    samples = []
    for _ in range(rounds):
        gc.collect()
        gc.disable()
        start = time.perf_counter()
        fn(html)
        elapsed = time.perf_counter() - start
        gc.enable()
        samples.append(elapsed)
    return name, statistics.median(samples), min(samples)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--file", type=Path, default=DEFAULT_FILE)
    parser.add_argument("--rounds", type=int, default=5)
    args = parser.parse_args()
    html = args.file.read_text(errors="replace")
    print(f"file={args.file} bytes={len(html.encode())}")

    cases = [
        ("bs4 parse+select", bs4_parse_select),
        ("simdsel.bs4 parse+select", simd_bs4_parse_select),
        ("bs4 parse+select+drop+str", bs4_parse_select_drop),
        ("simdsel.bs4 parse+select+drop+str", simd_bs4_parse_select_drop),
        ("bs4 parse+select+mutate+str", bs4_mutate),
        ("simdsel.bs4 parse+select+mutate+str", simd_bs4_mutate),
        ("parsel parse+select+drop+get", parsel_parse_select_drop),
        ("simdsel.parsel parse+select+drop+get", simd_parsel_parse_select_drop),
    ]
    results = {}
    for name, fn in cases:
        # warm up imports and selector compilation
        fn(html)
        results[name] = bench(name, fn, html, args.rounds)
    pairs = [
        ("bs4 parse+select", "simdsel.bs4 parse+select"),
        ("bs4 parse+select+drop+str", "simdsel.bs4 parse+select+drop+str"),
        ("bs4 parse+select+mutate+str", "simdsel.bs4 parse+select+mutate+str"),
        ("parsel parse+select+drop+get", "simdsel.parsel parse+select+drop+get"),
    ]
    ratios = {}
    for base, fast in pairs:
        ratios[base] = results[base][1] / results[fast][1]
    for name, median, best in results.values():
        suffix = ""
        for base, fast in pairs:
            if name == fast:
                suffix = f"  x{ratios[base]:5.1f} vs {base}"
        print(f"{name:42s} median={median*1000:8.2f} ms  best={best*1000:8.2f} ms{suffix}")


if __name__ == "__main__":
    main()
