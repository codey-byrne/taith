# What the taith-run mod needs from the taith CLI

The mod holds no run state. Everything it shows or does goes through these five things,
which a Rust `taith` CLI (option D) needs for its own hooks and lead anyway.

**Status, 13 December 2026:** the CLI prototype on taith branch `claude/project-thread-i29fzy`
(`poc/taith-cli/`) provides all five. The mod was aligned to its real output: `skill` and
`run` (the step's mode) instead of `role`, `detail` instead of `note`, `taith.epoch` on
terminals, and `--planning <.planning/feature>` to name the run.

1. **`taith status --json --planning <.planning/feature>`**. Exit 0 and
   one JSON object on stdout, schema 1:

   ```json
   {
     "schema": 1,
     "run": "feat-login",              // run id, also the value of the taith.run label
     "feature": "feat-login",
     "playbook": "feature",
     "finished": false,
     "stale": [],                      // late or duplicate reports the CLI recorded and ignored
     "steps": [
       { "id": "design", "skill": "design", "run": "interactive", "after": ["research"],
         "phase": "awaiting_person",    // pending | running | blocked | awaiting_person | done | skipped | failed
         "gate": "signoff",             // signoff | consent | null
         "round": 0, "max_rounds": 3, "tries": 0, "epoch": 1,
         "terminal": "t5",              // last hc terminal for the step, if any
         "detail": "design.md: 7 decisions" }
     ],
     "next": [{ "kind": "ask_person", "step": "design", "why": "sign off design.md" }]
   }
   ```

   The mod refuses any other `schema` value and says so, rather than misdraw.

2. **Labels on every terminal the CLI starts**: `taith.run=<run>`, `taith.step=<step>` and `taith.epoch=<n>`
   (plus `herdr.space=<id>` if it should show in a space). Live status comes from these.

3. **The run folder changes on every transition** (the journal is appended there), so
   `watchFolder(folder)` is enough to refresh. On Linux, watch the run folder itself: a
   watch on the repo root skips git-ignored folders such as `.planning/`.

4. **`taith approve <step>`**: records a gate approval. It must be safe against
   the lead approving the same gate at the same moment (one writer, compare-and-set on the
   journal), and fail with a message when the step is not awaiting the person.

5. **`taith observe <step>`** (only for the optional pump): look at the step's worker and
   artifact now, append an outcome if there is one, otherwise do nothing. Idempotent, because
   a Stop hook or the lead may report the same moment.

Optional: after each transition the CLI may run `herdr-app do taith-run.refresh`. It is a
no-op when no copy is shown, and the folder watch makes it redundant.
