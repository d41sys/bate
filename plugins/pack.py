#!/usr/bin/env python3
"""Packages official plugins under `plugins/` into deterministic `.mcpb` ZIP bundles
and writes SHA-256 checksums."""

import hashlib
import json
import os
import sys
import zipfile


def pack_plugin(plugin_dir: str, out_dir: str) -> dict:
    manifest_path = os.path.join(plugin_dir, "manifest.json")
    with open(manifest_path, "r", encoding="utf-8") as f:
        manifest = json.load(f)
    pid = manifest["id"]
    ver = manifest["version"]
    out_path = os.path.join(out_dir, f"{pid}-{ver}.mcpb")
    with zipfile.ZipFile(out_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for root, dirs, files in os.walk(plugin_dir):
            dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d != "__pycache__")
            for fn in sorted(files):
                if fn.startswith(".") or fn.endswith(".pyc"):
                    continue
                full = os.path.join(root, fn)
                arc = os.path.relpath(full, plugin_dir)
                zi = zipfile.ZipInfo(arc, date_time=(2026, 1, 1, 0, 0, 0))
                zi.external_attr = (os.stat(full).st_mode & 0xFFFF) << 16
                with open(full, "rb") as src:
                    zf.writestr(zi, src.read(), compress_type=zipfile.ZIP_DEFLATED)
    with open(out_path, "rb") as f:
        sha256 = hashlib.sha256(f.read()).hexdigest()
    return {
        "id": pid,
        "name": manifest["name"],
        "version": ver,
        "description": manifest.get("description", ""),
        "scope": manifest.get("scope", "bot"),
        "bundle": os.path.basename(out_path),
        "sha256": sha256,
        "needs": manifest.get("needs", {}),
    }


def main():
    repo_plugins = os.path.dirname(os.path.abspath(__file__))
    out_dir = sys.argv[1] if len(sys.argv) > 1 else os.path.join(repo_plugins, "dist")
    os.makedirs(out_dir, exist_ok=True)
    entries = []
    for name in sorted(os.listdir(repo_plugins)):
        pdir = os.path.join(repo_plugins, name)
        if os.path.isdir(pdir) and os.path.isfile(os.path.join(pdir, "manifest.json")):
            entries.append(pack_plugin(pdir, out_dir))
    print(json.dumps({"plugins": entries}, indent=2))


if __name__ == "__main__":
    main()
