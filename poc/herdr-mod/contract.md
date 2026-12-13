# What the taith-run mod needs from the taith CLI

The mod holds no run state. Everything it shows or does goes through these five things,
which a Rust `taith` CLI (option D) needs for its own hooks and lead anyway.

1. **`taith status --json`**, run with the run folder as the working directory. Exit 0 and
   one JSON object on stdout, schema 1:

   ```json
   {
     "schema": 1,
     "run": "feat-login",              // also the value of the taith.run label
     "playbook": "feature",
     "folder": "/abs/.planning/feat-login",
     "version": 9,                     // bumps on every journal append
     "finished": false,
     "steps": [
       { "id": "design", "role": "designer", "mode": "interactive", "after": ["research"],
         "phase": "awaiting_person",    // pending | running | blocked | awaiting_person | done | skipped | failed
         "gate": "signoff",             // signoff | consent | null
         "round": 0, "max_rounds": 3,   // only on looping steps
         "terminal": "t5",              // last hc terminal for the step, if any
         "note": "design.md: 7 decisions" }
     ],
     "next": [{ "kind": "ask_person", "step": "design", "why": "sign off design.md" }]
   }
   ```

   The mod refuses any other `schema` value and says so, rather than misdraw.

2. **Labels on every terminal the CLI starts**: `taith.run=<run>` and `taith.step=<step>`
   (plus `herdr.space=<id>` if it should show in a space). Live status comes from these.

3. **The run folder changes on every transition** (the journal is appended there), so
   `watchFolder(folder)` is enough to refresh. On Linux, watch the run folder itself: a
   watch on the repo root skips git-ignored folders such as `.planning/`.

4. **`taith approve <step> --by person`**: records a gate approval. It must be safe against
   the lead approving the same gate at the same moment (one writer, compare-and-set on the
   journal), and fail with a message when the step is not awaiting the person.

5. **`taith observe <step>`** (only for the optional pump): look at the step's worker and
   artifact now, append an outcome if there is one, otherwise do nothing. Idempotent, because
   a Stop hook or the lead may report the same moment.

Optional: after each transition the CLI may run `herdr-app do taith-run.refresh`. It is a
no-op when no copy is shown, and the folder watch makes it redundant.
