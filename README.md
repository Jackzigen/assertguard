# assertguard

**Catch AI agents cheating on tests before the commit lands.**

When an agent can't make a test pass, the path of least resistance is to
weaken the test: drop the assertion, add `.skip`, swallow the exception,
`as any` the type away. Humans review diffs; machines couldn't tell cheating
from refactoring. assertguard is the machine's opinion — deterministic,
offline, no LLM.

```console
$ assertguard
assertguard: 2 finding(s) in . (working tree)
  ASSERTION_WEAKENED test_calc.py:5 — exact '==' replaced by 'is not None'
    | assert result is not None
  EMPTY_ERROR_SWALLOW test_calc.py:10 — an error path is silently discarded
    | except Exception: pass
  by rule: ASSERTION_WEAKENED×1, EMPTY_ERROR_SWALLOW×1
```

## Rules (v0.1)

| Rule | Catches |
|---|---|
| `TEST_SKIP_ADDED` | `.skip` / `t.Skip` / `#[ignore]` / `@pytest.mark.skip` / `.only` |
| `ASSERTION_DROPPED` | assertion count went down in a test file |
| `ASSERTION_WEAKENED` | `assert_eq→assert!`, `toEqual→toBeTruthy`, `==→is not None`… |
| `EMPTY_ERROR_SWALLOW` | `except: pass`, empty `catch {}` |
| `ESCAPE_HATCH_ADDED` | `@ts-ignore`, `as any`, `#[allow(`, `# noqa`, `//nolint` |
| `CONFIG_TAMPERED` | coverage thresholds lowered, lint `rules: []` |

Scope discipline: rules 1–5 run only inside test files; rule 6 only in
coverage/lint configs. Prefer missed detections over false accusations —
v0.1 flags the high-confidence patterns and stays quiet otherwise.

## Use it three ways

**CLI** — scan working tree, staged changes, or any `base..head`:

```console
assertguard --staged                 # what you're about to commit
assertguard --base main --head HEAD  # a whole PR branch
assertguard --format sarif > out.sarif   # GitHub code-scanning upload
```

Exit codes: `0` clean · `1` findings · `2` internal error.

**Claude Code hook** — block the cheating edit as it happens
(`.claude/settings.json`):

```json
{"hooks": {"PostToolUse": [{
  "matcher": "Write|Edit",
  "hooks": [{"type": "command", "command": "assertguard --hook"}]
}}]}
```

The hook reads the tool event, diffs the touched file, and exits `2` with a
"fix the code, not the test" message when a rule trips — the agent sees it
and rewrites the fix honestly.

**GitHub Action** — SARIF upload renders findings inline on the PR
(see `action/` in this repo).

## Install

```console
cargo install --path .          # from a clone
```

Prebuilt binaries on [Releases](https://github.com/Jackzigen/assertguard/releases).

## Suppressing a finding the honest way

A finding you intend to keep needs a written reason, in the code:

```go
t.Skip("repro only runs against the staging gateway") // assertguard:allow(TEST_SKIP_ADDED) reason="staging-only flake, tracked #431"
```

- `// assertguard:allow` (any comment prefix: `//`, `#`) suppresses every rule on that line.
- `// assertguard:allow(RULE_A,RULE_B)` scopes it to rules.
- **A missing or empty `reason="…"` invalidates the allow** — the finding still fires. The decision must be written down.
- The reason is echoed in JSON/SARIF output, so reviewers see the justification inline.

## Part of the trustworthy-agent stack

- [`agy-guard`](https://github.com/Jackzigen/agy-guard) — sandboxed runner for agent model calls.
- [`redgreen`](https://github.com/Jackzigen/redgreen) — dynamic red/green proof the fix is real.
- `assertguard` (this) — static gate against test tampering.

All three: no API keys, no cloud, fully auditable.

## License

MIT
