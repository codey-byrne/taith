# Role sheet

Each role has a backend, a model and an effort level. A skill names the role. Read the role's line here and pass its values to the `Agent` tool or to `scripts/taith-worker`.

A line for the same role in `~/.claude/rules/taith-roles.md` overrides the line here. The **setup** skill writes that file. Claude Code loads it into every session, so an override is already in context when it exists.

If the `Agent` tool rejects a model, omit `model` so the subagent runs on the session model, and say so.

No role runs above `xhigh`. For the hardest work, raise a role one step. Use Fable only when the person names it, or after two failed `opus` runs of the same brief, and only if the `Agent` tool accepts it.

## Native subagents

| Role | `subagent_type` | Model | Effort | Used by |
| --- | --- | --- | --- | --- |
| lookup | `Explore` | haiku | low | `how` lookups from any skill |
| explorer | `taith:explorer` | sonnet | medium | `research` |
| how explainer | `taith:explorer` | opus | high | `how` walkthroughs |
| why investigator | `general-purpose` | opus | high | `why` |
| web researcher | `taith:web-researcher` | sonnet | medium | `research` |
| architect runner | `general-purpose` | opus | high | `architect`, only when it runs `arena` |
| slice checker | `taith:slice-checker` | opus | medium | `build` |
| review axis | `Explore` | opus | high | `review` lanes and its recheck |
| comment reviewer | `taith:comment-sicko` | opus | medium | `review` |
| native implementer | `taith:delegate` | opus, or sonnet when the brief says the slice is mechanical | high | `build`, when hc is absent |
| delegate | `taith:delegate` | opus, or sonnet when the brief says the task is mechanical | high | a code-writing or helper task from the lead, a PR owner or a loop runner |
| arena runner | `general-purpose` | opus | high | `arena`, when the caller names no role |
| interrogate adversary | `general-purpose` | opus | high | `interrogate` |
| swarm worker | `general-purpose` | opus | high | `swarm` lanes that write |
| swarm reader | `Explore` | sonnet | medium | `swarm` lanes that only read |
| reflect reader | `Explore` | opus | high | `reflect`, one per worker transcript |
| recall investigator | `general-purpose` | sonnet | medium | `recall`, one per source |
| history miner | `Explore` | haiku | low | `recall`, `automate-me` |
| trail reviewer | `Explore` | opus | high | `show-me-your-work`, when the cross-vendor seat is absent |
| design walker | `general-purpose` | sonnet | high | `improve-codebase-design` |
| transcript reader | `Explore` | opus | medium | the eval playbook, one per candidate transcript |

The lead, a coordinator, and design judging run on the strongest model available. That is the session model, so start the lead on it.

## hc workers

`scripts/taith-worker spawn --role <role>` starts these. The slash command is the worker's launch prompt.

| Role | Launch prompt | Model | Permission mode | Lives for |
| --- | --- | --- | --- | --- |
| implementer | `/taith:build-slice <brief file>` | opus at high, or sonnet when the brief says the slice is mechanical | `acceptEdits`, plus the allowlist the script writes from the brief's verify commands | one slice |
| pr-owner | `/taith:own-pr <brief file>` | opus | as implementer | one PR, build to merge-ready |
| loop-runner | `/taith:run-loop <brief file>` | opus | as implementer | one babysit, hillclimb, shipping or autonomous run |
| vendor-reviewer | a plain-text prompt that names a brief file by absolute path | another vendor's model, from the recipes below | read-only | one review, one `arena` judging pass or one `interrogate` attack |

A PR owner and a loop runner have no native fallback, because each must start its own subagents. Without hc the lead does the job itself, as the **own-pr** and **run-loop** skills say.

The hc path is not verified. See `docs/conventions.md`.

## Cross-vendor seat recipes

The seat reads the repo, runs checks and writes one report file. It needs no skill and no slash command, because its brief is self-contained. The lead waits on the report file, not on a message from the seat.

None of these recipes has been run. Each needs one spike (plan section 9, item 6) to confirm that it launches unattended, stays read-only and writes its report.

| Harness | Launch command | Default |
| --- | --- | --- |
| opencode | `opencode run --model <provider/model> "<prompt>"` | yes |
| Codex CLI | `codex exec --sandbox read-only "<prompt>"` | no |
| Pi | `pi -p "<prompt>"` | no |

`<prompt>` is one sentence: "Read the brief at `<absolute path>` and follow it." The **setup** skill records which harness and model the person uses.
