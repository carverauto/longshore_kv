#!/usr/bin/env python3
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0
"""Check that every Rust source file under crates/ stays within the line limit."""
import argparse
import pathlib
import sys


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--max-lines", type=int, default=400)
    args = parser.parse_args()

    root = pathlib.Path("crates")
    if not root.exists():
        return 0

    offenders = []
    for path in sorted(root.rglob("*.rs")):
        lines = len(path.read_text().splitlines())
        if lines > args.max_lines:
            offenders.append((lines, path))

    if offenders:
        for lines, path in offenders:
            print(f"{path}: {lines} lines (limit {args.max_lines})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
