#!/usr/bin/env python3
"""Deterministic compaction anchors for a single-session taith lead.

The phase and the files the lead must hold after a compaction are derived from
the artifacts under .planning/<feature>/, never from what the model remembers.

Subcommands (each reads the hook's JSON from stdin when it is a hook):

  state        print the derived state as JSON (used by the mod)
  precompact   PreCompact hook: print instructions for the summary
  reinject     SessionStart hook (matcher "compact"): print additionalContext
               JSON, and arm the re-read gate for anchors it could not inline
  gate         PreToolUse hook: while the gate is armed, deny every main-agent
               tool call except a Read of a pending anchor
  mark-read    PostToolUse hook (matcher "Read"): clear a pending anchor

The project directory is CLAUDE_PROJECT_DIR, else the hook's cwd, else ".".
The taith checkout (for skills/lead) is TAITH_ROOT, else four levels above
this file (experiments/compaction/mod/bin/anchor.py -> repo root).
"""
from __future__ import annotations

import json
import os
import re
import sys
from pathlib import Path

HOOK_TEXT_CAP = 10_000          # Claude Code's cap per hook string
INLINE_BUDGET = 9_400           # leave room for the cap's own marker
PENDING_FILE = ".compaction-reread"


def taith_root() -> Path:
    env = os.environ.get("TAITH_ROOT")
    if env:
        return Path(env)
    return Path(__file__).resolve().parents[4]


def project_dir(hook: dict) -> Path:
    return Path(os.environ.get("CLAUDE_PROJECT_DIR") or hook.get("cwd") or ".")


def read_hook() -> dict:
    if sys.stdin.isatty():
        return {}
    raw = sys.stdin.read()
    try:
        return json.loads(raw) if raw.strip() else {}
    except json.JSONDecodeError:
        return {}


def active_feature(proj: Path) -> Path | None:
    planning = proj / ".planning"
    if not planning.is_dir():
        return None
    pinned = planning / ".active"
    if pinned.is_file():
        name = pinned.read_text().strip()
        if name and (planning / name).is_dir():
            return planning / name
    tasks = sorted(planning.glob("*/task.md"), key=lambda p: p.stat().st_mtime)
    return tasks[-1].parent if tasks else None


def frontmatter(path: Path) -> dict:
    if not path.is_file():
        return {}
    text = path.read_text(errors="replace")
    m = re.match(r"^---\n(.*?)\n---\n", text, re.S)
    if not m:
        return {}
    out = {}
    for line in m.group(1).splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            out[k.strip()] = v.strip()
    return out


def tier_of(feature: Path) -> str:
    task = feature / "task.md"
    if task.is_file():
        m = re.search(r"^tier:\s*(\w+)", task.read_text(errors="replace"), re.M | re.I)
        if m:
            return m.group(1).lower()
    return "feature"


def derive(proj: Path) -> dict | None:
    feature = active_feature(proj)
    if feature is None:
        return None
    root = taith_root()
    tier = tier_of(feature)
    lead = root / "skills/lead/SKILL.md"
    playbook = root / f"skills/lead/playbooks/{tier}.md"
    f = lambda name: feature / name  # noqa: E731

    slices_total, next_slice = 0, None
    if f("outline.md").is_file():
        nums = [int(n) for n in re.findall(r"^## Slice (\d+)\.", f("outline.md").read_text(errors="replace"), re.M)]
        slices_total = len(nums)
        next_slice = next((n for n in sorted(nums) if not (feature / f"slices/{n}-notes.md").is_file()), None)

    if not f("task.md").is_file():
        phase = "clarify"
    elif not f("research.md").is_file():
        phase = "research"
    elif frontmatter(f("design.md")).get("status") != "settled":
        phase = "design"
    elif not f("outline.md").is_file():
        phase = "outline"
    elif next_slice is not None:
        phase = f"build (slice {next_slice} of {slices_total})"
    else:
        phase = "review and PR"

    # The skill that runs the current step: read by path, so Claude Code's own
    # skill re-attachment after compaction does not cover it.
    phase_skill = {"clarify": None, "research": "research", "design": "design", "outline": "outline",
                   "build": "build", "review": "review"}.get(phase.split(" ")[0])
    skill = root / f"skills/{phase_skill}/SKILL.md" if phase_skill else None

    # What must be in context, verbatim, for this phase. Order = priority.
    must = [lead, playbook] + ([skill] if skill else []) + [f("task.md")]
    refs = [f("research.md")]
    if phase.startswith("design"):
        must += [f("design.md")]
    elif phase == "outline":
        must += [f("design.md"), f("outline.md")]
    elif phase.startswith("build"):
        # A fresh lead reads outline.md and nothing else (lead/SKILL.md).
        must += [f("outline.md"), feature / f"slices/{next_slice}-brief.md"]
        refs += [f("design.md")]
    elif phase == "review and PR":
        must += [f("outline.md")]
        refs += [f("design.md")]

    def entry(p: Path) -> dict:
        return {"path": str(p), "chars": p.stat().st_size if p.is_file() else None}

    return {
        "feature": feature.name,
        "dir": str(feature),
        "tier": tier,
        "phase": phase,
        "must": [entry(p) for p in must if p.is_file()],
        "refs": [entry(p) for p in refs if p.is_file()],
    }


def summary_instructions(state: dict, extra: str | None) -> str:
    must = "\n".join(f"- {m['path']}" for m in state["must"])
    text = f"""This session is a taith lead running the {state['tier']} playbook for the feature "{state['feature']}". Phase, derived from the artifacts on disk: {state['phase']}.

These files are put back verbatim right after this compaction. Do not restate their content; refer to them by path:
{must}

Keep, as exact text where it matters:
1. The person's instructions, preferences and corrections that are not yet written to a file. Quote them.
2. Any decision agreed in conversation that is not yet in design.md. Mark each UNWRITTEN.
3. The todo list copied from the playbook, with each step's state and any `skip: <reason>`.
4. Every subagent or worker in flight: what it was asked, where its report will land.
5. Counters a step depends on: review rounds, slice retries, failed verify commands with their last error line.
6. The next action you were about to take.

Drop: file contents and tool output already on disk, explorer reports already in research.md, and the history of how a settled decision was reached."""
    if extra:
        text += f"\n\nThe person also asked: {extra}"
    return text[:HOOK_TEXT_CAP - 200]


def pending_path(state: dict) -> Path:
    return Path(state["dir"]) / PENDING_FILE


def load_pending(state: dict) -> list[str]:
    p = pending_path(state)
    if not p.is_file():
        return []
    try:
        return [x for x in json.loads(p.read_text()) if Path(x).is_file()]
    except (json.JSONDecodeError, OSError):
        return []


def save_pending(state: dict, items: list[str]) -> None:
    p = pending_path(state)
    if items:
        p.write_text(json.dumps(items))
    elif p.exists():
        p.unlink()


def reinject_context(state: dict) -> tuple[str, list[str]]:
    head = (
        f"[taith compaction anchor] Feature \"{state['feature']}\", {state['tier']} playbook, "
        f"phase: {state['phase']}. Artifacts: {state['dir']}/. Continue the playbook from this phase.\n"
    )
    parts, gated, used = [head], [], len(head)
    for m in state["must"]:
        body = Path(m["path"]).read_text(errors="replace")
        block = f"\n<file path=\"{m['path']}\">\n{body}\n</file>\n"
        if used + len(block) <= INLINE_BUDGET:
            parts.append(block)
            used += len(block)
        else:
            gated.append(m["path"])
    if gated:
        note = "\nBefore any other tool call, Read these files in full (a hook holds every other call until you do):\n" + "".join(
            f"- {p}\n" for p in gated
        )
        parts.append(note)
    if state["refs"]:
        parts.append("\nOn demand only, by section: " + ", ".join(r["path"] for r in state["refs"]) + "\n")
    return "".join(parts)[:HOOK_TEXT_CAP], gated


def main() -> int:
    cmd = sys.argv[1] if len(sys.argv) > 1 else "state"
    hook = {} if cmd == "state" else read_hook()
    state = derive(project_dir(hook))

    if cmd == "state":
        print(json.dumps(state))
        return 0
    if state is None:  # not a taith session: every hook is a no-op
        return 0
    if hook.get("agent_id"):  # subagents keep their own context and rules
        return 0

    if cmd == "precompact":
        print(summary_instructions(state, hook.get("custom_instructions")))
    elif cmd == "reinject":
        if hook.get("source", "compact") != "compact":
            return 0
        text, gated = reinject_context(state)
        save_pending(state, gated)
        print(json.dumps({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}}))
    elif cmd == "gate":
        pending = load_pending(state)
        if not pending:
            return 0
        tool = hook.get("tool_name")
        args = hook.get("tool_input") or {}
        if tool == "Read" and str(Path(args.get("file_path", "")).resolve()) in {str(Path(p).resolve()) for p in pending}:
            return 0
        reason = "Compaction anchor: Read these files in full before anything else: " + ", ".join(pending)
        print(json.dumps({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason}}))
    elif cmd == "mark-read":
        args = hook.get("tool_input") or {}
        if args.get("offset") not in (None, 0, 1) or args.get("limit"):
            return 0  # a partial read does not count
        target = str(Path(args.get("file_path", "")).resolve())
        save_pending(state, [p for p in load_pending(state) if str(Path(p).resolve()) != target])
    return 0


if __name__ == "__main__":
    sys.exit(main())
