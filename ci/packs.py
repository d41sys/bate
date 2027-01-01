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

# (files, packs): every rule that matches counts. An empty list is a file no pack reads.
RULES = [
    (r"window/ui/", ["page"]),
    (r"docs/(design-system|roles|workplaces)\.md$", ["page"]),  # its tests read them
    (r"proto/", ["proto", "build", "page"]),  # the page's tests read its list of entries
    (r"PROTOCOL\.md$", []),  # compared with proto by `rules`
    (r"(agentcore|vendor)/", ["engine", "engine-linux"]),
    (r"(appd|catalog|recipes|roles|skills|workplaces|plugins)/", ["service"]),
    (r"helper/", ["helper"]),
    (r"helper/(bundle\.sh|dev-debug\.entitlements)$", ["service"]),  # its tests read them
    (r"window/bundle/", ["service", "window"]),
    (r"native/", ["window"]),
    (r"window/(?!ui/|bundle/)", ["window"]),
    (r"\.github/", ["window"]),  # a release job that only publishes is checked there
    (r"(Cargo\.(toml|lock)|clippy\.toml|rust-toolchain\.toml)$", ["build", "engine-linux"]),
    (r"\.nvmrc$", ["page"]),
    (r"(ci|docs|evals)/", []),
    (r"(Makefile|deny\.toml|LICENSE|NOTICE|[A-Z-]+\.md|\.git(attributes|ignore))$", []),
]


def packs(files):
    """The packs these files need, in a fixed order, and the files no rule knows."""
    need, unknown = set(), []
    for file in files:
        found = [names for pattern, names in RULES if re.match(pattern, file)]
        if not found:
            unknown.append(file)
        need.update(name for names in found for name in names)
    return sorted(need), unknown


def git(*args):
    out = subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout
    return [name for name in out.split("\0") if name]


def main(arg):
    if arg == "--check":
        _, unknown = packs(git("ls-files", "-z"))
    else:
        need, unknown = packs(git("diff", "--name-only", "--no-renames", "-z", arg, "HEAD"))
        print(json.dumps(need))
    if unknown:
        sys.exit(f"ci/packs.py: no rule for {', '.join(unknown[:5])}: add one to RULES")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
