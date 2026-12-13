//! `taith status --json`: the one read interface for views (a herdr-app mod, a Claude Code
//! mod pane, a TUI). Versioned, so a view can refuse a shape it doesn't know.

use crate::machine::{Phase, Run, describe_action};
use crate::playbook::{Gate, RunMode};
use serde_json::{Value, json};

pub const STATUS_SCHEMA: u32 = 1;

pub fn status_json(run: &Run, run_id: &str, feature: &str) -> Value {
    let steps: Vec<Value> = run
        .book
        .steps
        .iter()
        .map(|s| {
            let st = run.state(&s.id);
            let (phase, detail) = match &st.phase {
                Phase::Pending => ("pending", None),
                Phase::Spawning | Phase::Running => ("running", None),
                Phase::Blocked(q) => ("blocked", Some(q.clone())),
                Phase::AwaitingSignoff => ("awaiting_person", Some("sign off".to_string())),
                Phase::Done => ("done", None),
                Phase::Skipped => ("skipped", None),
                Phase::Failed(r) => ("failed", Some(r.clone())),
            };
            let phase = if phase == "pending" && s.gate == Some(Gate::Consent) && !st.consented
                && s.after.iter().all(|d| run.settled(d))
            {
                "awaiting_person"
            } else {
                phase
            };
            json!({
                "id": s.id,
                "run": match s.run { RunMode::Lead => "lead", RunMode::Headless => "headless", RunMode::Interactive => "interactive" },
                "skill": s.skill,
                "after": s.after,
                "phase": phase,
                "detail": detail,
                "gate": s.gate.map(|g| match g { Gate::Signoff => "signoff", Gate::Consent => "consent" }),
                "round": st.rounds,
                "max_rounds": s.max_rounds,
                "tries": st.tries,
                "epoch": st.epoch,
                "terminal": st.terminal,
            })
        })
        .collect();
    json!({
        "schema": STATUS_SCHEMA,
        "run": run_id,
        "feature": feature,
        "playbook": run.book.name,
        "finished": run.finished(),
        "steps": steps,
        "next": run.next().iter().map(describe_action).collect::<Vec<_>>(),
        "stale": run.stale,
    })
}
