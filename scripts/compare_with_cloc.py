#!/usr/bin/env python3
"""Compare rcloc's per-file counts with the original cloc.

Usage: compare_with_cloc.py DIR [--ignore-langs L1,L2] [--rcloc PATH] [--cloc PATH]

Runs both tools with --by-file --csv on DIR and reports files whose
language or blank/comment/code counts differ.  Exits non-zero on any
difference outside the ignored languages (useful when the installed cloc is
older than the language definitions rcloc ships with).
"""
import argparse
import collections
import csv
import io
import subprocess
import sys


def run(cmd):
    out = subprocess.run(cmd, capture_output=True, text=True, errors="replace").stdout
    rows = {}
    for r in csv.reader(io.StringIO(out)):
        if len(r) >= 5 and r[0] not in ("language", "SUM") and r[1]:
            try:
                rows[r[1]] = (r[0], int(r[2]), int(r[3]), int(r[4]))
            except ValueError:
                pass
    return rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dir")
    ap.add_argument("--ignore-langs", default="")
    ap.add_argument("--rcloc", default="target/release/rcloc")
    ap.add_argument("--cloc", default="cloc")
    a = ap.parse_args()
    ignore = set(x for x in a.ignore_langs.split(",") if x)

    c = run([a.cloc, "--by-file", "--csv", "--quiet", a.dir])
    r = run([a.rcloc, "--no-vcs", "--by-file", "--csv", "--quiet", a.dir])
    keep = lambda rows: {f: v for f, v in rows.items() if v[0] not in ignore}
    c, r = keep(c), keep(r)
    common = set(c) & set(r)
    diff = sorted(f for f in common if c[f] != r[f])
    only_c, only_r = sorted(set(c) - set(r)), sorted(set(r) - set(c))
    print(f"cloc: {len(c)} files, rcloc: {len(r)} files, identical: {len(common) - len(diff)}, "
          f"different: {len(diff)}, only cloc: {len(only_c)}, only rcloc: {len(only_r)}")
    if diff:
        print("differences by language:", collections.Counter(c[f][0] for f in diff).most_common())
    for f in diff[:20]:
        print(f"  {f}\n    cloc  {c[f]}\n    rcloc {r[f]}")
    for f in only_c[:10]:
        print("  only cloc: ", f, c[f])
    for f in only_r[:10]:
        print("  only rcloc:", f, r[f])
    sys.exit(1 if diff or only_c or only_r else 0)


if __name__ == "__main__":
    main()
