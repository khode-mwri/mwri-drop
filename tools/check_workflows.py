#!/usr/bin/env python3
"""Assert the CI workflows are shaped the way the docs claim.

This exists because of BUG-012: four pushes produced runs that never executed,
and nothing anywhere failed. A workflow that compiles nothing and a workflow
that never starts look identical in a status badge.

The check is deliberately structural rather than clever: the expected job names
must be present in the expected file, and both files must parse. If someone
moves a job and forgets the docs, this fails in the fast job instead of in a
nightly that nobody is watching.

Usage: python tools/check_workflows.py
"""

from __future__ import annotations

import pathlib
import sys

try:
    import yaml
except ImportError:  # pragma: no cover
    print("SKIP: PyYAML is not installed", file=sys.stderr)
    sys.exit(0)

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORKFLOWS = ROOT / ".github" / "workflows"

# What each workflow must contain. `ci` is the fast gate that runs on every
# push; `nightly` holds everything too slow to be picked up promptly.
EXPECTED = {
    "ci.yml": {
        "fmt",
        "clippy",
        "test",
        "musl",
        "android",
        "audit",
        "deny",
        "fault-injection",
        # The window is the product: every supported desktop must build it.
        "app",
    },
    "nightly.yml": {
        "linux-distros",
        "fuzz",
        "soak",
        "sanitizers",
        "miri",
        # Intel macOS lives here because its runner is scarce; a 38-minute
        # queue in the fast gate parks every push at "in progress".
        "macos-intel",
    },
}

# The fast gate must not contain any of these: they are what made the run take
# longer to start than to become obsolete.
FORBIDDEN_IN_CI = {"fuzz", "soak", "sanitizers", "miri", "linux-distros"}


def main() -> int:
    failures: list[str] = []

    for name, expected_jobs in EXPECTED.items():
        path = WORKFLOWS / name
        if not path.exists():
            failures.append(f"{name}: missing")
            continue

        try:
            doc = yaml.safe_load(path.read_text(encoding="utf-8"))
        except Exception as exc:  # noqa: BLE001 - any parse error is the point
            failures.append(f"{name}: invalid YAML: {exc}")
            continue

        if not isinstance(doc, dict) or "jobs" not in doc:
            failures.append(f"{name}: no jobs section")
            continue

        jobs = set(doc["jobs"].keys())
        missing = expected_jobs - jobs
        if missing:
            failures.append(f"{name}: missing jobs {sorted(missing)}")

        # Triggers: the fast gate must run on push, or it is not a gate.
        # PyYAML parses the bare key `on` as the boolean True.
        triggers = doc.get("on", doc.get(True, {}))
        if name == "ci.yml":
            if not isinstance(triggers, dict) or "push" not in triggers:
                failures.append("ci.yml: must trigger on push")
            forbidden = FORBIDDEN_IN_CI & jobs
            if forbidden:
                failures.append(
                    f"ci.yml: heavy jobs must live in nightly.yml, found {sorted(forbidden)}"
                )
            concurrency = doc.get("concurrency")
            if isinstance(concurrency, dict) and concurrency.get("cancel-in-progress"):
                # Allowed, but only because the heavy jobs are gone; keep the
                # intent visible so nobody re-adds a 10-minute job here.
                pass
        else:
            concurrency = doc.get("concurrency")
            if isinstance(concurrency, dict) and concurrency.get("cancel-in-progress"):
                failures.append(
                    "nightly.yml: must not cancel in progress; a nightly that "
                    "cancels itself verifies nothing"
                )

    if failures:
        print("workflow check FAILED:", file=sys.stderr)
        for f in failures:
            print(f"  - {f}", file=sys.stderr)
        return 1

    total = sum(len(v) for v in EXPECTED.values())
    print(f"workflow check ok: {total} jobs across {len(EXPECTED)} files")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
