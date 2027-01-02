#!/usr/bin/env python3
"""Fails when a workplace archive that the catalog points at cannot be downloaded."""

import json
import pathlib
import sys
import urllib.error
import urllib.request


def fault(url):
    try:
        ask = urllib.request.Request(url, method="HEAD")
        with urllib.request.urlopen(ask, timeout=30):
            return None
    except (urllib.error.URLError, TimeoutError) as error:
        return str(error)


entries = json.loads(pathlib.Path("catalog/workplaces.json").read_text())["workplaces"]
missing = [f"{e['url']}: {why}" for e in entries if (why := fault(e["url"]))]
if missing:
    sys.exit("\n".join(missing))
