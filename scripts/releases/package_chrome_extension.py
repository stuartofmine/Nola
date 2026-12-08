#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Package Nola's Chrome Native Browser Bridge extension for Chrome Web Store and sideloading."""

import argparse
import hashlib
import json
import sys
import zipfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
EXT_DIR = REPO_ROOT / "apps/web/native_browser/extension"
DEFAULT_OUT_DIR = REPO_ROOT / "build/releases/chrome-extension"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def collect_files(ext_dir: Path) -> list[Path]:
    files = []
    for p in sorted(ext_dir.rglob("*")):
        if not p.is_file():
            continue
        rel = p.relative_to(ext_dir)
        name = p.name
        if name == ".DS_Store" or name.endswith(".test.cjs") or name.endswith(".test.js"):
            continue
        if rel.parts[0].startswith("."):
            continue
        files.append(p)
    return files


def build_zip(ext_dir: Path, out_path: Path, strip_key: bool) -> dict:
    manifest_path = ext_dir / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    version = manifest["version"]
    for size, icon_rel in manifest.get("icons", {}).items():
        if not (ext_dir / icon_rel).is_file():
            raise SystemExit(f"Missing icon declared for size {size}: {icon_rel}")
    if strip_key:
        manifest.pop("key", None)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    files = collect_files(ext_dir)
    with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for p in files:
            arcname = p.relative_to(ext_dir).as_posix()
            if arcname == "manifest.json":
                zf.writestr("manifest.json", json.dumps(manifest, indent=2) + "\n")
            else:
                zf.write(p, arcname=arcname)

    return {
        "path": str(out_path),
        "version": version,
        "strip_key": strip_key,
        "size_bytes": out_path.stat().st_size,
        "sha256": sha256_file(out_path),
        "entries": [p.relative_to(ext_dir).as_posix() for p in files],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Package Nola Chrome extension.")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT_DIR)
    args = parser.parse_args()

    manifest = json.loads((EXT_DIR / "manifest.json").read_text(encoding="utf-8"))
    version = manifest["version"]

    cws = build_zip(
        EXT_DIR,
        args.out_dir / f"Nola-chrome-extension-{version}-cws.zip",
        strip_key=True,
    )
    unpacked = build_zip(
        EXT_DIR,
        args.out_dir / f"Nola-chrome-extension-{version}-unpacked.zip",
        strip_key=False,
    )
    print(json.dumps({"cws": cws, "unpacked": unpacked}, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
