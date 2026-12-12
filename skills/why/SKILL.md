---
name: why
description: "Use for 'why does X work this way', 'why we picked Y', design rationale, regressions, postmortems, or data-backed thresholds. Returns a cited read on decisions and tradeoffs. Use how for runtime behavior."
disable-model-invocation: true
---

# Why

Answer what forces gave the code its shape. The companion `how` skill answers what the code does.

History is bulk, so one subagent reads it and you keep the answer. Spawn one `Agent` with `subagent_type: "general-purpose"` on the `why investigator` role in the role sheet (`../lead/references/roles.md`), and set `model` and `effort` from that role's line. Do not use a read-only agent type: it strips MCP access, and the trail may live in a tracker or a doc that only an MCP server can reach.

If the target is vague, make your best guess from the conversation and state it, so the person can redirect.

Give the subagent the target, the question, and this brief:

> Answer from the record, not the code: read the commits and PR discussions that introduced the target and each later change, and other sources if the trail is thin. Cite what the authors wrote, mark your own inferences as inferences, and say what the record does not answer. Change no file.

Present its answer. Light edits for clarity are fine. Do not substantially rewrite it.

## When research calls this skill

The **research** skill (`../research/SKILL.md`) sends history questions here. It supplies a section file path. Tell the subagent to write its full answer to that path and to reply with a summary of at most about 150 words.
