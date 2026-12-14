"""Fail unless every commit is authored and committed solely by the project owner."""

import subprocess
import sys

OWNER = ("pajarori", "pajarori@yahoo.com")
FORBIDDEN = ("co-authored-by", "generated with", "devin", "signed-off-by")


def main() -> int:
    rev = sys.argv[1] if len(sys.argv) > 1 else "HEAD"
    log = subprocess.check_output(
        ["git", "log", "--format=%H%x00%an%x00%ae%x00%cn%x00%ce%x00%B%x01", rev], text=True
    )
    bad = []
    for entry in filter(str.strip, log.split("\x01")):
        sha, an, ae, cn, ce, body = entry.strip("\n").split("\x00", 5)
        if (an, ae) != OWNER or (cn, ce) != OWNER:
            bad.append(f"{sha[:10]} author={an} <{ae}> committer={cn} <{ce}>")
        hits = [w for w in FORBIDDEN if w in body.lower()]
        if hits:
            bad.append(f"{sha[:10]} message contains {', '.join(hits)}")
    for line in bad:
        print(line, file=sys.stderr)
    if bad:
        return 1
    print("All commits authored and committed solely by pajarori <pajarori@yahoo.com>.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
