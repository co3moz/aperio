#!/usr/bin/env python3
"""Fails when ci.yml's warm-cache build and release.yml's build diverge.

The Windows release build restores a cache that ci.yml's `warm-release-cache`
job populated on the default branch. A restored cache is only *usable* when the
compilation it holds matches: cargo unifies features per invocation, so
`cargo build -p a -p b --features a/x` and two separate builds produce
different fingerprints for every dependency `a` and `b` share, and the release
recompiles them with a warm cache sitting right there.

That is not hypothetical, it is how this file came to exist: the release build
was split in two (so the client stops linking OpenSSL it never calls) and the
warm job kept running the single old command for a whole release cycle.
"""
import re
import sys
from pathlib import Path

# The repository root, found rather than counted: this file has moved once
# already (root `scripts/` to `tools/scripts/`) and a hard-coded number of
# `.parent`s is a thing that breaks silently the next time it moves.
ROOT = next(
    p for p in Path(__file__).resolve().parents if (p / ".github" / "workflows").is_dir()
)
BUILD = re.compile(r"cargo build --release --locked[^\n\"]*")


def invocations(workflow: str) -> list[str]:
    """The release-build cargo commands of a workflow, target-independent.

    The target differs by design (the warm job pins Windows, the release job
    takes it from the matrix), so it is normalized away; everything else,
    package selection, feature flags and order, has to match.
    """
    text = (ROOT / ".github" / "workflows" / workflow).read_text()
    out = []
    for line in BUILD.findall(text):
        line = re.sub(r"--target \S+( matrix\.target \}\})?", "--target T", line)
        out.append(" ".join(line.split()))
    return out


def systems(workflow: str) -> list[str]:
    """The `target` / `container` pairs a workflow's release matrix names.

    A cache holds C objects linked against the libc of the system that built
    them, so a warm job on another image restores into the release what the
    release's own image was chosen to avoid.
    """
    text = (ROOT / ".github" / "workflows" / workflow).read_text()
    return re.findall(r"target: \S+-linux-\S+\n\s+container: \S+", text)


def main() -> int:
    if [s.split() for s in systems("ci.yml")] != [s.split() for s in systems("release.yml")]:
        print("The warm cache job and the release build use different Linux containers.")
        return 1
    warm = invocations("ci.yml")
    release = invocations("release.yml")
    if warm == release:
        print(f"ok: warm cache and release build run the same {len(warm)} invocation(s)")
        return 0
    print("The warm cache job and the release build have diverged.\n")
    print("ci.yml (warm-release-cache):")
    for c in warm or ["(none found)"]:
        print(f"  {c}")
    print("\nrelease.yml:")
    for c in release or ["(none found)"]:
        print(f"  {c}")
    print(
        "\nThey must match, including the split into separate invocations: cargo\n"
        "unifies features per invocation, so a different shape means the release\n"
        "recompiles every shared dependency instead of restoring it."
    )
    return 1


if __name__ == "__main__":
    sys.exit(main())
