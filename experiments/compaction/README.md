# Deterministic compaction for a single-session lead (experiment)

A prototype for the simple-path direction study: one Claude Code session runs the whole taith playbook, subagents do the reading and the code, and compaction is shaped by code instead of left to the summarizer. Not wired into the plugin. The write-up is `direction-study/simple-compaction.md` in the project files.

Both variants derive the phase and the files the lead must hold from `.planning/<feature>/` alone, with `mod/bin/anchor.py`:

| Phase on disk | Re-attached verbatim after every compaction | On demand only |
| --- | --- | --- |
| research, design | lead `SKILL.md`, the tier's playbook, the phase's skill, `task.md`, `design.md` | `research.md` |
| outline | as above, plus `outline.md` | `research.md` |
| build (slice N of M) | lead `SKILL.md`, playbook, `build/SKILL.md`, `task.md`, `outline.md`, `slices/N-brief.md` | `design.md`, `research.md` |
| review and PR | lead `SKILL.md`, playbook, `review/SKILL.md`, `task.md`, `outline.md` | `design.md`, `research.md` |

## Variant A: settings hooks (works everywhere hooks run)

`settings.example.json` wires four hooks to `anchor.py`:

- `PreCompact` prints taith's summary instructions: keep unwritten decisions, the todo list, in-flight subagents and counters; do not restate anchored files.
- `SessionStart` with matcher `compact` inlines what fits in the 10,000-character hook cap, and arms a gate for the rest.
- `PreToolUse` denies every main-agent tool call except a `Read` of a pending anchor while the gate is armed. Subagents are never gated.
- `PostToolUse` on `Read` clears an anchor once it has been read in full.

Test: `./test_anchor.sh` (24 checks, no model, no session).

## Variant B: a mod (`mod/`)

- `session.compact` sets the same instructions, then appends each anchor file as a message after the summary. No hook cap applies.
- `turn.complete` plus `session.state` compact once, between turns, when the phase moves from design or outline into the build and the context is over 120k tokens. That is the lead skill's "fresh lead reads outline.md" split, done in place.

Test: `cd mod && node --test tests/harness.test.mjs` (8 checks, stubbed `$`). `tests/anchor.test.ts` is the same suite for `claude plugin test`, which could not run in the cloud container because hooks modules are turned off there by policy. Neither variant has run against a live session yet.

## Cost model

`python3 cost_model.py` prints the main session's cost under each window and policy. Every input is an assumption stated in the file.
