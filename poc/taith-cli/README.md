# `taith` CLI: proof of concept for option D

Research spike for the direction study (option D: a Rust state machine the lead session
calls). Not part of the plugin, and not for main. The write-up is
`direction-study/rust-cli-path.md` in the project files.

It grows the path-C proof of concept (`claude/project-thread-h4dg33`, `poc/supervisor/`)
into the thing the lead would actually call: no daemon, one short-lived process per call,
a journal as the only state, and hc reached over JSON-RPC through `hc connect`.

| File | What it holds |
| --- | --- |
| `playbooks/feature.toml` | Feature as data: who runs each step (lead, headless or interactive worker), artifact and check, gates, round cap, loop-back |
| `playbooks/feature-native.toml` | The same playbook with no hc: every step is the lead's own (option B's shape) |
| `src/machine.rs` | The fold. Commands are validated; observations are folded tolerantly. Launch epochs make late outcomes stale |
| `src/journal.rs` | Run folder, exclusive lock per transaction, fsync, torn-line recovery, playbook copied at start |
| `src/runner.rs` | spawn (intent → launch → confirm), observe, reconcile, wait, answer (resume), rewind (kill) |
| `src/hc.rs` | JSON-RPC client for `hc connect` (**untested against a real core**) and a fake |
| `src/hooks.rs` | Bash guard, worker Stop hook, the lead's re-grounding context, the doorbell |
| `src/status.rs` | `taith status --json`, schema 1, the read interface for any view |
| `tests/` | 29 tests: order, gates, caps, steering, replay, crash windows, races, hooks |
| `smoke/` | The built binary end to end against a fake `hc connect` |

`cargo test` runs the tests. `smoke/run.sh` runs the binary (needs python3).

Not built, and where the remaining cost is: worktrees and slice merge, Program fan-out,
a builder stall detector, budgets and deadlines, nono, and every claim about real hc and
real Claude Code behaviour (see the write-up's spike list).
