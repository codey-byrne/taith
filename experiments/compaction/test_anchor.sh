#!/usr/bin/env bash
# Tests for mod/bin/anchor.py against a fake .planning/ tree. No model, no session.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
anchor="$here/mod/bin/anchor.py"
export TAITH_ROOT="$(cd "$here/../.." && pwd)"
proj="$(mktemp -d)"
trap 'rm -rf "$proj"' EXIT
export CLAUDE_PROJECT_DIR="$proj"
feat="$proj/.planning/export-csv"
fails=0

run() { python3 "$anchor" "$@"; }
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
expect_phase() {
  local got; got="$(run state | python3 -c 'import json,sys;print(json.load(sys.stdin)["phase"])')"
  [[ "$got" == "$1" ]] && ok "phase is '$1'" || bad "phase: want '$1', got '$got'"
}

[[ "$(run state)" == "null" ]] && ok "no .planning: state is null" || bad "no .planning"
[[ -z "$(echo '{}' | run precompact)" ]] && ok "no .planning: hooks are silent" || bad "hooks not silent"

mkdir -p "$feat/slices"
printf 'Tier: feature\nExport the report as CSV.\n' > "$feat/task.md"
expect_phase "research"
echo "# Research" > "$feat/research.md"
printf -- '---\nfeature: export-csv\nstatus: open\n---\n# Design\n## Decisions\n### D1. CSV only\n' > "$feat/design.md"
expect_phase "design"
sed -i 's/status: open/status: settled/' "$feat/design.md"
expect_phase "outline"
{ printf -- '---\nfeature: export-csv\n---\n# Export CSV\n## Digest\n'
  for n in 1 2 3; do printf '## Slice %s. Behaviour %s\n' "$n" "$n"; done
  python3 -c 'print("x" * 12000)'; } > "$feat/outline.md"
echo "brief 1" > "$feat/slices/1-brief.md"
expect_phase "build (slice 1 of 3)"
echo "notes" > "$feat/slices/1-notes.md"; echo "brief 2" > "$feat/slices/2-brief.md"
expect_phase "build (slice 2 of 3)"

# PreCompact: instructions name the anchors and the phase, stay under the cap
pc="$(echo '{"hook_event_name":"PreCompact","trigger":"auto","custom_instructions":null}' | run precompact)"
[[ "$pc" == *"phase on disk"* || "$pc" == *"build (slice 2 of 3)"* ]] && ok "precompact names the phase" || bad "precompact phase"
[[ "$pc" == *"$feat/outline.md"* ]] && ok "precompact lists outline.md as an anchor" || bad "precompact anchors"
(( ${#pc} < 10000 )) && ok "precompact under 10k chars (${#pc})" || bad "precompact too long"
pcm="$(echo '{"trigger":"manual","custom_instructions":"keep the CSV quoting debate"}' | run precompact)"
[[ "$pcm" == *"keep the CSV quoting debate"* ]] && ok "manual /compact text is kept" || bad "manual text"

# SessionStart(compact): small anchors inline, the 12k-char outline is gated
ss="$(echo '{"hook_event_name":"SessionStart","source":"compact"}' | run reinject)"
ctx="$(python3 -c 'import json,sys;print(json.load(sys.stdin)["hookSpecificOutput"]["additionalContext"])' <<<"$ss")"
(( ${#ctx} <= 10000 )) && ok "additionalContext within cap (${#ctx})" || bad "context over cap"
[[ "$ctx" == *'playbooks/feature.md">'* ]] && ok "playbook inlined" || bad "playbook not inlined"
[[ "$ctx" == *"skills/build/SKILL.md"* ]] && ok "the build skill is an anchor in the build phase" || bad "phase skill missing"
[[ "$ctx" == *"Read these files in full"*"outline.md"* ]] && ok "outline.md gated, not inlined" || bad "outline gating"
[[ -f "$feat/.compaction-reread" ]] && ok "gate armed" || bad "gate not armed"
[[ -z "$(echo '{"source":"startup"}' | run reinject)" ]] && ok "startup source ignored" || bad "startup source"

# PreToolUse gate
deny="$(echo '{"tool_name":"Bash","tool_input":{"command":"ls"}}' | run gate)"
[[ "$deny" == *'"deny"'* ]] && ok "gate denies Bash while armed" || bad "gate let Bash through"
[[ -z "$(echo '{"agent_id":"a1","tool_name":"Bash","tool_input":{}}' | run gate)" ]] && ok "gate ignores subagents" || bad "gate hit subagent"
[[ -z "$(echo "{\"tool_name\":\"Read\",\"tool_input\":{\"file_path\":\"$feat/outline.md\"}}" | run gate)" ]] && ok "gate allows Read of an anchor" || bad "gate blocked anchor read"

# PostToolUse: a partial read does not clear, full reads do
pending() { python3 -c "import json;print(len(json.load(open('$feat/.compaction-reread'))))" 2>/dev/null || echo 0; }
before="$(pending)"
echo "{\"tool_name\":\"Read\",\"tool_input\":{\"file_path\":\"$feat/outline.md\",\"offset\":50,\"limit\":10}}" | run mark-read
[[ "$(pending)" == "$before" ]] && ok "partial read keeps the gate" || bad "partial read cleared"
for f in $(python3 -c "import json;print(' '.join(json.load(open('$feat/.compaction-reread'))))"); do
  echo "{\"tool_name\":\"Read\",\"tool_input\":{\"file_path\":\"$f\"}}" | run mark-read
done
[[ ! -f "$feat/.compaction-reread" ]] && ok "gate disarmed after full reads" || bad "gate still armed"
[[ -z "$(echo '{"tool_name":"Bash","tool_input":{"command":"ls"}}' | run gate)" ]] && ok "gate open again" || bad "gate still denies"

echo "notes" > "$feat/slices/2-notes.md"; echo "notes" > "$feat/slices/3-notes.md"
expect_phase "review and PR"

echo; (( fails == 0 )) && echo "all passed" || { echo "$fails failed"; exit 1; }
