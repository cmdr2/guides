#!/usr/bin/env python3
"""Build every guide in this repo into ``build/<slug>/`` and write the landing page.

A guide is any top-level folder that contains a ``zensical.toml``. Each guide is
published at ``https://<user>.github.io/<repo>/<slug>/``, so the ``site_url`` in
its config has to match that path.

Usage:

    python scripts/build_site.py
    python -m http.server -d build 8000   # then open http://localhost:8000
"""

from __future__ import annotations

import html
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path
from string import Template

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "build"

LANDING = Template(
    """<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Guides</title>
<style>
  :root { color-scheme: light dark; }
  body {
    margin: 0;
    padding: 3rem 1.25rem;
    font: 16px/1.6 system-ui, -apple-system, "Segoe UI", sans-serif;
  }
  main { max-width: 46rem; margin: 0 auto; }
  h1 { font-size: 1.6rem; margin: 0 0 0.25rem; }
  a.guide {
    display: block;
    margin: 0 0 0.75rem;
    padding: 1rem 1.25rem;
    border: 1px solid color-mix(in srgb, currentColor 20%, transparent);
    border-radius: 0.6rem;
    color: inherit;
    text-decoration: none;
  }
  a.guide:hover, a.guide:focus-visible { border-color: currentColor; }
  .title { display: block; font-weight: 600; }
  .desc { display: block; font-size: 0.92em; opacity: 0.7; }
  footer { margin-top: 2rem; font-size: 0.85em; opacity: 0.6; }
</style>
</head>
<body>
<main>
<h1>Guides</h1>
$items
<footer>Source: <a href="https://github.com/$repo">$repo</a></footer>
</main>
</body>
</html>
"""
)

ITEM = Template(
    '<a class="guide" href="$slug/">'
    '<span class="title">$name</span>'
    '<span class="desc">$description</span>'
    "</a>"
)


def clear(path: Path) -> None:
    """Delete ``path`` if it exists, tolerating files another process holds open."""
    if path.is_dir() and not path.is_symlink():
        shutil.rmtree(path, ignore_errors=True)
    elif path.exists():
        path.unlink(missing_ok=True)


def find_guides() -> list[Path]:
    """Return the top-level folders that hold a Zensical project."""
    guides = sorted(path.parent for path in ROOT.glob("*/zensical.toml"))
    if not guides:
        sys.exit(f"No guides found: no */zensical.toml under {ROOT}")
    return guides


def read_meta(guide: Path) -> dict:
    with (guide / "zensical.toml").open("rb") as handle:
        return tomllib.load(handle).get("project", {})


def build_guide(guide: Path) -> dict:
    print(f"==> {guide.name}", flush=True)
    subprocess.run(
        [sys.executable, "-m", "zensical", "build", "--clean"],
        cwd=guide,
        check=True,
    )

    destination = OUT / guide.name
    clear(destination)
    shutil.copytree(guide / "site", destination, dirs_exist_ok=True)
    return read_meta(guide)


def write_landing_page(guides: list[tuple[Path, dict]]) -> None:
    items = "\n".join(
        ITEM.substitute(
            slug=guide.name,
            name=html.escape(meta.get("site_name", guide.name)),
            description=html.escape(meta.get("site_description", "")),
        )
        for guide, meta in guides
    )
    repo = os.environ.get("GITHUB_REPOSITORY", "cmdr2/guides")
    (OUT / "index.html").write_text(
        LANDING.substitute(items=items, repo=html.escape(repo)), encoding="utf-8"
    )


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for child in OUT.iterdir():
        clear(child)

    built = [(guide, build_guide(guide)) for guide in find_guides()]
    write_landing_page(built)

    print(f"\nBuilt {len(built)} guide(s) into {OUT}")
    for guide, _ in built:
        print(f"  /{guide.name}/")


if __name__ == "__main__":
    main()
