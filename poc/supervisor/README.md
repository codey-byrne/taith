# Supervisor core: proof of concept (path C)

Research spike for the direction study. Not part of the taith plugin, and not for main.

It sizes the deterministic core of a Rust taith supervisor:

- `playbooks/feature.toml`: the Feature playbook as data (order, gates, round cap, loop-back).
- `src/lib.rs`: a run is a journal of events. State is a fold over it, so a restarted
  supervisor replays its journal. `apply` refuses illegal events with the fix in the message.
  `next` lists the legal actions with no model turn.
- `tests/feature.rs`: happy path, early builder refused, design waits for sign-off,
  review loops and stops at round 3, question and answer, two failures go to the person,
  skip needs a reason, rewind reopens downstream steps, replay gives the same state.

`cargo test` runs the 9 tests.

What it leaves out is where the cost of path C lives: launching workers through hc's
JSON-RPC API, turning hc events, exits and artifacts into outcomes, reconciling the journal
with live terminals and worktrees after a crash, the person's natural-language steering,
and Program's per-PR fan-out, which a static step list cannot express.
