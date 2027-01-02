#!/usr/bin/env python3
"""Says which packs of checks a change needs, from the files it touches.

    packs.py <base>    the packs for the files changed since <base>, as a JSON list
    packs.py --check   fails when a file of the repository is in no rule

A pack is a target of the Makefile (`pack-<name>`). The pack `rules` runs for every change and
is not listed here. Nothing runs every pack because it is `main`, a tag or a release: a pack
runs when something it reads has changed.
"""

import json
import re
import subprocess
import sys
import tomllib

# (files, packs): every rule that matches counts. An empty list is a file no pack reads.
RULES = [
    (r"window/ui/", ["page"]),
    (r"docs/(design-system|roles|workplaces)\.md$", ["page"]),  # its tests read them
    (r"proto/", ["proto", "build", "page"]),  # the page's tests read its list of entries
    # The service and the engine ask it what is permitted, secret, private or a risk; a mistake
    # there compiles, and only their tests see it.
    (r"proto/src/", ["service", "engine"]),
    (r"proto/src/(desktop|paths|signer)\.rs$", ["helper"]),
    (r"PROTOCOL\.md$", []),  # compared with proto by `rules`
    (r"(agentcore|vendor)/", ["engine", "engine-linux"]),
    (r"agentcore/", ["service"]),  # its tests run the real engine
    (r"(appd|catalog|recipes|roles|skills|workplaces|plugins)/", ["service"]),
    (r"(workplaces|plugins)/", ["scripts"]),
    (r"helper/", ["helper"]),
    (r"helper/(bundle\.sh|dev-debug\.entitlements)$", ["service"]),  # its tests read them
    (r"window/bundle/", ["service", "window"]),
    (r"native/", ["window"]),
    (r"window/(?!ui/|bundle/)", ["window"]),
    (r"\.github/", ["window"]),  # a release job that only publishes is checked there
    (r"Cargo\.lock$", ["build"]),  # and the parts whose dependencies changed: `bumped`
    (r"(Cargo\.toml|clippy\.toml|rust-toolchain\.toml)$", ["build", "engine-linux"]),
    (r"\.nvmrc$", ["page"]),
    (r"evals/", ["engine"]),
    (r"(ci|docs)/", []),
    (r"(Makefile|deny\.toml|LICENSE|NOTICE|[A-Z-]+\.md|\.git(attributes|ignore))$", []),
]

# The packs of each crate, for a change of what it depends on.
CRATES = {
    "proto": ["proto"],
    "agentcore": ["engine", "engine-linux"],
    "appd": ["service"],
    "bate-helper": ["helper"],
    "native": ["window"],
}


def packs(files):
    """The packs these files need, in a fixed order, and the files no rule knows."""
    need, unknown = set(), []
    for file in files:
        found = [names for pattern, names in RULES if re.match(pattern, file)]
        if not found:
            unknown.append(file)
        need.update(name for names in found for name in names)
    return sorted(need), unknown


def closure(lock, crate):
    """Every package `crate` is built from, itself included, as the lock file pins it."""
    named = {}
    for package in tomllib.loads(lock)["package"]:
        named.setdefault(package["name"], []).append(package)
    seen, todo = {}, [crate]
    while todo:
        # "name", or "name version" and "name version (source)" where the name alone is not enough
        name, *version = todo.pop().split(" ")[:2]
        for package in named.get(name, []):
            key = (name, package["version"], package.get("source"))
            if version in ([], [package["version"]]) and key not in seen:
                seen[key] = package.get("checksum")
                todo += package.get("dependencies", [])
    return seen


def bumped(before, after):
    """The packs of the crates whose dependencies differ between two lock files."""
    return {
        name
        for crate, names in CRATES.items()
        if closure(before, crate) != closure(after, crate)
        for name in names
    }


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout


def names(out):
    return [name for name in out.split("\0") if name]


def main(arg):
    if arg == "--check":
        _, unknown = packs(names(git("ls-files", "-z")))
    else:
        files = names(git("diff", "--name-only", "--no-renames", "-z", arg, "HEAD"))
        need, unknown = packs(files)
        if "Cargo.lock" in files:
            lock = "Cargo.lock"
            need = sorted({*need, *bumped(git("show", f"{arg}:{lock}"), git("show", f"HEAD:{lock}"))})
        print(json.dumps(need))
    if unknown:
        sys.exit(f"ci/packs.py: no rule for {', '.join(unknown[:5])}: add one to RULES")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
