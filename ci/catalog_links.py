#!/usr/bin/env python3
"""Fails when a workplace archive that the catalog points at cannot be downloaded."""

import http.client
import json
import pathlib
import sys
import time
import urllib.error
import urllib.request


def fault(url, pauses=(2, 8)):
    """Why `url` cannot be downloaded. The network is asked again after each pause; an answer
    that says there is no such file is taken at once."""
    ask = urllib.request.Request(url, method="HEAD")
    for pause in (*pauses, None):
        try:
            with urllib.request.urlopen(ask, timeout=30):
                return None
        except (OSError, http.client.HTTPException) as error:
            lasting = isinstance(error, urllib.error.HTTPError) and 400 <= error.code < 500 and error.code != 429
            if lasting or pause is None:
                return str(error)
        time.sleep(pause)


def main():
    entries = json.loads(pathlib.Path("catalog/workplaces.json").read_text())["workplaces"]
    missing = [f"{e['url']}: {why}" for e in entries if (why := fault(e["url"]))]
    if missing:
        sys.exit("\n".join(missing))


if __name__ == "__main__":
    main()
