#!/usr/bin/env bash
# End-to-end smoke test of the built binary against fake-hc. No Claude, no real hc.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin="$here/../target/debug/taith"
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
cd "$work"; git init -q .
export TAITH_HC="$here/fake-hc" FAKE_HC_STATE="$work/hc.json" TAITH_LEAD_TERMINAL=lead
finish() { python3 - "$FAKE_HC_STATE" "$1" "$2" <<'PY'
import json, sys
s = json.load(open(sys.argv[1]))
for t in s["terms"]:
    if t["address"] == sys.argv[2]: t["state"] = "finished"; t["exit_code"] = int(sys.argv[3])
json.dump(s, open(sys.argv[1], "w"))
PY
}
step() { echo; echo "\$ taith $*"; "$bin" "$@"; }

step start "$here/../playbooks/feature.toml" --feature auth
step spawn research 2>&1 | sed 's/^/  /' || true
echo "Task: add Okta login" > .planning/auth/task.md
for s in research design outline build review; do echo brief > .planning/auth/$s.brief.md; done
step done clarify
step spawn research
echo "STATUS: DONE" > .planning/auth/research.md
finish t1 0
step wait --timeout 5
step spawn design
echo -e "# Design\nStatus: accepted" > .planning/auth/design.md
echo; echo '$ (designer turn ends: Claude Code runs its Stop hook)'
echo '{"hook_event_name":"Stop","stop_hook_active":false}' \
  | "$bin" hook worker-stop --planning .planning/auth --step design --epoch 1
echo "lead received: $(python3 -c "import json;print(json.load(open('$FAKE_HC_STATE'))['sent'])")"
step approve design
echo; echo '$ (lead tries to merge)'
echo '{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"gh pr merge 3"}}' | "$bin" hook guard
echo; echo '$ (lead resumes after a crash: SessionStart hook)'
echo '{"hook_event_name":"SessionStart","source":"resume"}' | "$bin" hook context
echo; echo "\$ taith status --json"; "$bin" status --json | python3 -c 'import json,sys; d=json.load(sys.stdin); print("schema", d["schema"], [ (s["id"], s["phase"]) for s in d["steps"] ])'
echo; echo "journal:"; cat .planning/auth/run/journal.jsonl
echo; echo "hook latency (100 guard calls):"
time (for i in $(seq 100); do echo '{"tool_name":"Bash","tool_input":{"command":"ls"}}' | "$bin" hook guard >/dev/null; done)
