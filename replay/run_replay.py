#!/usr/bin/env python3
"""Replay assertguard over 50 real merged PRs and grade the verdicts.

For each PR we locate the merge commit's parent (the PR head) and its
merge-base with main (the base), run assertguard's scan over that range,
and record what it flagged. A merged-and-shipped PR whose findings cannot
be confirmed as genuine test-weakening counts as a false positive.
"""
import json
import subprocess
import sys
from pathlib import Path

REPLAY = Path.home() / "Projects/assertguard/replay"
CLONES = {
    "l0ng-ai/openidea": Path.home() / "Projects/openidea-os",
    "margbug01/MyDouyin": Path.home() / "Projects/mydouyin-os",
    "DIYgod/pinky": Path("/tmp/ag-pinky"),
    "21stware/bowel": Path("/tmp/ag-bowel"),
}
AG = "/Users/apple/Projects/assertguard/target/release/assertguard"


def git(repo, *args):
    r = subprocess.run(["git", *args], cwd=repo, capture_output=True, text=True)
    return r.returncode, r.stdout.strip(), r.stderr.strip()


def main():
    prs = json.loads((REPLAY / "prs.json").read_text())
    results = []
    for pr in prs:
        repo_dir = CLONES[pr["repo"]]
        merge = pr["merge_sha"]
        # head = the merge's first parent (PR head); base = merge-base with that parent.
        code, head, err = git(repo_dir, "rev-parse", f"{merge}^1")
        if code != 0:
            subprocess.run(["git", "fetch", "upstream", merge, "--depth=1"], cwd=repo_dir, capture_output=True)
            code, head, err = git(repo_dir, "rev-parse", f"{merge}^1")
            if code != 0:
                results.append({**pr, "status": "skip-no-head", "findings": []})
                continue
        code, mb, _ = git(repo_dir, "merge-base", head, "upstream/main")
        if code != 0:
            # fall back to second parent's side or the recorded base
            mb = pr["base_sha"]
        r = subprocess.run(
            [AG, "--repo", str(repo_dir), "--base", mb, "--head", head, "--format", "json"],
            capture_output=True, text=True,
        )
        try:
            findings = json.loads(r.stdout) if r.stdout.strip() else []
        except json.JSONDecodeError:
            findings = []
            results.append({**pr, "status": "parse-error", "findings": [], "stderr": r.stderr[:200]})
            continue
        results.append({
            **pr, "status": "ok", "base": mb, "head": head,
            "exit": r.returncode, "findings": findings,
        })
        print(f"{pr['repo']}#{pr['number']}: {len(findings)} finding(s) [exit {r.returncode}]")

    (REPLAY / "results.json").write_text(json.dumps(results, indent=1))
    flagged = [r for r in results if r.get("findings")]
    print(f"\n=== {len(flagged)}/{len(results)} PRs flagged; details in replay/results.json")


if __name__ == "__main__":
    sys.exit(main())
