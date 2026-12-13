//! Hook entry points. Claude Code runs `taith hook <name>` with the event JSON on stdin.
//! Every hook is a no-op outside a taith run, so ordinary Claude use is untouched.

use crate::check::{Verdict, check};
use crate::hc::Hc;
use crate::journal::RunDir;
use crate::machine::{Phase, Run, describe, describe_action};
use crate::playbook::{Gate, RunMode};
use crate::runner::{observe, outcome_line};
use serde_json::{Value, json};

/// What a hook prints and how it exits.
#[derive(Debug, Clone, PartialEq)]
pub enum HookOut {
    Silent,
    /// PreToolUse deny, with the fix in the reason.
    Deny(String),
    /// Stop: keep working, with the reason as the next instruction.
    Block(String),
    /// SessionStart / UserPromptSubmit context.
    Context(String),
}

impl HookOut {
    pub fn render(&self, event: &str) -> Option<String> {
        match self {
            HookOut::Silent => None,
            HookOut::Deny(r) => Some(
                json!({"hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": r }})
                .to_string(),
            ),
            HookOut::Block(r) => Some(json!({"decision": "block", "reason": r}).to_string()),
            HookOut::Context(c) => Some(
                json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": c}}).to_string(),
            ),
        }
    }
}

/// The Bash guard. `pr_consented` is true when the active run has the person's consent for
/// its PR step (or there is no taith run, in which case only the always-rules apply).
pub fn guard(input: &Value, pr_consented: bool) -> HookOut {
    if input.get("tool_name").and_then(Value::as_str) != Some("Bash") {
        return HookOut::Silent;
    }
    let cmd = input.pointer("/tool_input/command").and_then(Value::as_str).unwrap_or("");
    // Check each simple command separately: `a && gh pr merge 1` must not slip through.
    for part in cmd.split(['\n', ';', '|', '&']) {
        let w: Vec<&str> = part.split_whitespace().collect();
        let has = |x: &str| w.contains(&x);
        if w.starts_with(&["gh", "pr", "merge"]) {
            return HookOut::Deny("taith never merges. Stop at merge-ready and tell the person.".into());
        }
        if w.starts_with(&["gh", "api"]) && part.contains("/merge") {
            return HookOut::Deny("taith never merges, through the API either.".into());
        }
        if w.starts_with(&["git", "push"]) {
            let bare_lease = w.iter().any(|a| *a == "--force-with-lease");
            if has("--force") || has("-f") || bare_lease {
                return HookOut::Deny(
                    "Force-push only with a pinned lease: `git push --force-with-lease=<branch>:<sha>`.".into(),
                );
            }
            if w.iter().any(|a| matches!(*a, "main" | "master" | "HEAD:main" | "HEAD:master")) {
                return HookOut::Deny("Never push to the default branch. Push the feature branch.".into());
            }
        }
        if w.starts_with(&["git", "add"]) && w.iter().any(|a| a.starts_with(".planning")) {
            return HookOut::Deny(".planning/ is never committed. Stage the code only.".into());
        }
        if w.starts_with(&["gh", "pr", "create"]) && !pr_consented {
            return HookOut::Deny(
                "Opening a PR needs the person's consent: ask, then `taith approve pr`, then retry.".into(),
            );
        }
    }
    HookOut::Silent
}

pub fn pr_consented(run: Option<&Run>) -> bool {
    let Some(run) = run else { return true };
    run.book
        .steps
        .iter()
        .filter(|s| s.gate == Some(Gate::Consent))
        .all(|s| run.state(&s.id).consented || run.settled(&s.id))
}

/// A worker's Stop hook. The run folder, step and epoch were written into the command at
/// spawn, so the worker supplies nothing. `stop_hook_active` guards against a block loop.
pub fn worker_stop(
    dir: &RunDir,
    hc: Option<&mut dyn Hc>,
    step: &str,
    epoch: u32,
    input: &Value,
) -> Result<HookOut, String> {
    let run = dir.load()?;
    let s = run.book.step(step).ok_or(format!("no step {step}"))?.clone();
    let outcome = observe(dir, step, epoch, false, &format!("hook:stop:{step}"))?;
    match outcome {
        Some(o) => {
            ring(dir, hc, &format!("taith: {step} {}", outcome_line(&o)))?;
            Ok(HookOut::Silent)
        }
        None if s.run == RunMode::Headless => {
            // A -p worker is about to exit with no valid artifact. Send it back once or twice;
            // after that let it exit, and the exit becomes a recorded failure.
            let again = input.get("stop_hook_active").and_then(Value::as_bool).unwrap_or(false);
            let (kind, path) = (s.check.unwrap(), dir.planning().join(s.produces.as_ref().unwrap()));
            match check(kind, &path) {
                Verdict::NotYet(why) if !again => Ok(HookOut::Block(format!(
                    "You can't finish yet: {why}. Write it, then stop."
                ))),
                _ => Ok(HookOut::Silent),
            }
        }
        // An interactive worker ends turns all the time (the designer talks to the person).
        None => Ok(HookOut::Silent),
    }
}

/// Tell the lead something changed: a line into its hc terminal, and a doorbell file that a
/// `FileChanged` + `asyncRewake` hook can watch. Either alone wakes it; the journal holds
/// the facts, so a doubled wake costs one `taith status`.
pub fn ring(dir: &RunDir, hc: Option<&mut dyn Hc>, line: &str) -> Result<(), String> {
    let next = dir.load().map(|r| r.next()).unwrap_or_default();
    let then = next.first().map(describe_action).unwrap_or_else(|| "the run is finished".into());
    let msg = format!("{line}. Next: {then}");
    std::fs::write(dir.root.join("doorbell"), &msg).map_err(|e| e.to_string())?;
    if let (Some(hc), Ok(meta)) = (hc, dir.meta()) {
        if let Some(lead) = meta.lead_terminal {
            // Best effort: the doorbell and the lead's next `taith` call cover a failed send.
            let _ = hc.send(&lead, &msg);
        }
    }
    Ok(())
}

/// The lead's re-grounding text, for SessionStart (resume, compact) and UserPromptSubmit.
pub fn context(run: &Run, feature: &str) -> String {
    let mut out = format!("taith run `{feature}` ({}):\n", run.book.name);
    for s in &run.book.steps {
        let st = run.state(&s.id);
        let mut line = format!("- {}: {}", s.id, describe(&st.phase));
        if let Some(max) = s.max_rounds {
            line.push_str(&format!(" (round {}/{max})", st.rounds));
        }
        if st.phase == Phase::Running && s.run != RunMode::Lead {
            if let Some(t) = &st.terminal {
                line.push_str(&format!(" in {t}"));
            }
        }
        out.push_str(&line);
        out.push('\n');
    }
    let next = run.next();
    if next.is_empty() {
        out.push_str("Next: nothing. The run is finished.\n");
    } else {
        out.push_str("Next:\n");
        for a in next {
            out.push_str(&format!("- {}\n", describe_action(&a)));
        }
    }
    out
}
