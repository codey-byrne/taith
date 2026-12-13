//! The edges: turning commands into hc launches, and hc facts plus artifacts into outcomes.
//! Each function is one short-lived CLI call. There is no daemon: the journal is the state,
//! and anything that crashes is finished by the next call's `reconcile`.

use crate::check::{Verdict, check};
use crate::hc::{Hc, HcError, HcEvent, RunSpec, TermState};
use crate::journal::RunDir;
use crate::machine::{Event, Outcome, Phase};
use crate::playbook::RunMode;
use std::time::{Duration, Instant};

pub fn run_label(meta_run_id: &str) -> String {
    format!("taith.run={meta_run_id}")
}

/// A name hc can enforce uniqueness on: one per step launch.
pub fn worker_name(feature: &str, step: &str, epoch: u32) -> String {
    format!("{feature}-{step}-{epoch}")
}

fn session_uuid() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| format!("{:032x}", crate::journal::now() as u128 * 2654435761))
}

/// The argv a worker starts with. Hooks ride in a per-worker settings file with the run
/// folder and epoch written into each command, so the worker never has to remember either.
pub fn worker_argv(dir: &RunDir, step: &str, epoch: u32, skill: &str, mode: RunMode, session: &str) -> Vec<String> {
    let settings = dir.root.join(format!("workers/{step}-{epoch}.settings.json"));
    let brief = dir.planning().join(format!("{step}.brief.md"));
    let mut argv = vec!["claude".to_string()];
    if mode == RunMode::Headless {
        argv.push("-p".into());
    }
    argv.extend([
        "--session-id".into(),
        session.into(),
        "--settings".into(),
        settings.display().to_string(),
        format!("/taith:{skill} {}", brief.display()),
    ]);
    argv
}

pub fn worker_settings(dir: &RunDir, step: &str, epoch: u32, mode: RunMode) -> serde_json::Value {
    let stop = format!(
        "taith hook worker-stop --planning {} --step {step} --epoch {epoch}",
        dir.planning().display()
    );
    let mut settings = serde_json::json!({
        "hooks": {
            "Stop": [{ "hooks": [{ "type": "command", "command": stop }] }],
            "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": "taith hook guard" }] }]
        },
        "permissions": { "deny": ["AskUserQuestion"] }
    });
    if mode == RunMode::Headless {
        // A -p run otherwise drops its result after 10 idle minutes of background waiting.
        settings["env"] = serde_json::json!({ "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS": "0" });
    }
    settings
}

/// `taith spawn <step>`: intent, launch, confirm. A crash between any two leaves a journal
/// that `reconcile` can finish, because the hc name is fixed before the launch.
pub fn spawn(dir: &RunDir, hc: &mut dyn Hc, step: &str) -> Result<String, String> {
    let meta = dir.meta()?;
    let ((epoch, name, session, mode, skill), _, _) = dir.transact("cli", |run| {
        let s = run.book.step(step).ok_or(format!("no step {step}"))?;
        if s.run == RunMode::Lead {
            return Err(format!("{step} is the lead's own step: do it, then `taith done {step}`"));
        }
        let brief = dir.planning().join(format!("{step}.brief.md"));
        if !brief.exists() {
            return Err(format!("write the worker's brief to {} first", brief.display()));
        }
        let epoch = run.next_epoch(step);
        let name = worker_name(&meta.feature, step, epoch);
        let session = session_uuid();
        let ev = Event::SpawnIntent {
            step: step.into(),
            epoch,
            name: name.clone(),
            session_id: session.clone(),
        };
        Ok((vec![ev], (epoch, name, session, s.run, s.skill.clone().unwrap_or_default())))
    })?;

    let settings = worker_settings(dir, step, epoch, mode);
    let sp = dir.root.join(format!("workers/{step}-{epoch}.settings.json"));
    std::fs::create_dir_all(sp.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&sp, serde_json::to_string_pretty(&settings).unwrap()).map_err(|e| e.to_string())?;

    let spec = RunSpec {
        argv: worker_argv(dir, step, epoch, &skill, mode, &session),
        cwd: dir.planning().parent().and_then(|p| p.parent()).unwrap_or(dir.planning()).display().to_string(),
        name: name.clone(),
        labels: vec![
            run_label(&meta.run_id),
            format!("taith.step={step}"),
            format!("taith.epoch={epoch}"),
        ],
        env: vec![],
        parent: meta.lead_terminal.clone(),
        outlive_parent: true,
    };
    match hc.run(&spec) {
        Ok(terminal) => {
            let ev = Event::Spawned { step: step.into(), epoch, terminal: terminal.clone() };
            dir.transact("cli", |_| Ok((vec![ev], ())))?;
            Ok(terminal)
        }
        Err(e) => {
            let ev = Event::SpawnAborted { step: step.into(), epoch, reason: e.to_string() };
            dir.transact("cli", |_| Ok((vec![ev], ())))?;
            Err(format!("{step} did not start: {e}"))
        }
    }
}

/// Read the step's artifact and record an outcome if it has one. Idempotent: an outcome
/// already recorded for this epoch, or an old epoch, changes nothing.
/// `exited` says the worker process is gone, so "nothing valid yet" becomes a failure.
pub fn observe(dir: &RunDir, step: &str, epoch: u32, exited: bool, by: &str) -> Result<Option<Outcome>, String> {
    let (out, _, _) = dir.transact(by, |run| {
        let s = run.book.step(step).ok_or(format!("no step {step}"))?;
        let st = run.state(step);
        let live = matches!(st.phase, Phase::Running | Phase::Spawning);
        if st.epoch != epoch || !live {
            return Ok((vec![], None));
        }
        let verdict = match (s.check, &s.produces) {
            (Some(kind), Some(p)) => check(kind, &dir.planning().join(p)),
            _ => Verdict::Settled(Outcome::Done),
        };
        let outcome = match verdict {
            Verdict::Settled(o) => o,
            Verdict::NotYet(why) if exited => Outcome::Failed { reason: format!("exited, and {why}") },
            Verdict::NotYet(_) => return Ok((vec![], None)),
        };
        let ev = Event::Finished { step: step.into(), epoch, outcome: outcome.clone() };
        Ok((vec![ev], Some(outcome)))
    })?;
    Ok(out)
}

/// Bring the journal in line with what hc says is alive. Run at the start of every
/// command that reads state, so a crash anywhere is repaired by the next call.
pub fn reconcile(dir: &RunDir, hc: &mut dyn Hc) -> Result<Vec<String>, String> {
    let meta = dir.meta()?;
    let run = dir.load()?;
    let terms = hc.list(&run_label(&meta.run_id)).map_err(|e| e.to_string())?;
    let mut notes = Vec::new();
    for step in run.live() {
        let st = run.state(&step).clone();
        let by_name = terms.iter().find(|t| t.name == st.name);
        match (&st.phase, &st.terminal, by_name) {
            // Crashed between intent and confirm, and hc did start it: adopt it.
            (Phase::Spawning, None, Some(t)) => {
                let ev = Event::Spawned { step: step.clone(), epoch: st.epoch, terminal: t.address.clone() };
                dir.transact("reconcile", |_| Ok((vec![ev], ())))?;
                notes.push(format!("{step}: adopted worker {} after an interrupted spawn", t.address));
            }
            // Crashed between intent and launch: the launch never happened.
            (Phase::Spawning, None, None) => {
                let ev = Event::SpawnAborted {
                    step: step.clone(),
                    epoch: st.epoch,
                    reason: "spawn interrupted before hc started it".into(),
                };
                dir.transact("reconcile", |_| Ok((vec![ev], ())))?;
                notes.push(format!("{step}: interrupted spawn rolled back, start it again"));
            }
            _ => {
                let t = st.terminal.as_ref().and_then(|a| terms.iter().find(|t| &t.address == a));
                let exited = match t {
                    None => true,
                    Some(t) => t.state != TermState::Running,
                };
                if exited {
                    if let Some(o) = observe(dir, &step, st.epoch, true, "reconcile")? {
                        notes.push(format!("{step}: {}", outcome_line(&o)));
                    }
                } else if let Some(o) = observe(dir, &step, st.epoch, false, "reconcile")? {
                    notes.push(format!("{step}: {}", outcome_line(&o)));
                }
            }
        }
    }
    Ok(notes)
}

pub fn outcome_line(o: &Outcome) -> String {
    match o {
        Outcome::Done => "done".into(),
        Outcome::Issues => "issues".into(),
        Outcome::Blocked { question } => format!("blocked: {question}"),
        Outcome::Failed { reason } => format!("failed: {reason}"),
    }
}

pub enum WaitResult {
    /// One line per step that settled, blocked or failed.
    Changed(Vec<String>),
    /// Nothing happened before the timeout. Not an error: call again.
    CheckIn,
}

/// `taith wait`: block until any live step changes, using hc events as the wake-up and
/// `reconcile` as the truth. Every event leads to a reconcile, so a missed or misread event
/// costs a delay, never a wrong state.
pub fn wait(dir: &RunDir, hc: &mut dyn Hc, timeout: Duration) -> Result<WaitResult, String> {
    let meta = dir.meta()?;
    hc.subscribe(&run_label(&meta.run_id)).map_err(|e: HcError| e.to_string())?;
    let deadline = Instant::now() + timeout;
    loop {
        let notes = reconcile(dir, hc)?;
        if !notes.is_empty() {
            return Ok(WaitResult::Changed(notes));
        }
        if dir.load()?.live().is_empty() {
            return Ok(WaitResult::Changed(vec!["nothing is running".into()]));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(WaitResult::CheckIn);
        }
        // Any event, or a 30 s tick, triggers the next reconcile.
        match hc.next_event(left.min(Duration::from_secs(30))).map_err(|e| e.to_string())? {
            Some(HcEvent::Missed) | Some(_) | None => {}
        }
    }
}

/// `taith answer <step> "<text>"`: resume a blocked worker with the person's answer.
pub fn answer(dir: &RunDir, hc: &mut dyn Hc, step: &str, text: &str) -> Result<String, String> {
    let meta = dir.meta()?;
    let run = dir.load()?;
    let s = run.book.step(step).ok_or(format!("no step {step}"))?.clone();
    let st = run.state(step).clone();
    let ev = Event::Answered { step: step.into(), epoch: st.epoch };
    dir.transact("cli", |_| Ok((vec![ev], ())))?;
    match s.run {
        RunMode::Interactive => {
            let t = st.terminal.ok_or(format!("{step} has no terminal"))?;
            hc.send(&t, text).map_err(|e| e.to_string())?;
            Ok(format!("sent the answer to {t}"))
        }
        RunMode::Headless => {
            // The -p run exited when it blocked. Resume the same Claude session in a new terminal.
            let session = st.session_id.ok_or(format!("{step} has no session id"))?;
            let settings = dir.root.join(format!("workers/{step}-{}.settings.json", st.epoch));
            let spec = RunSpec {
                argv: vec![
                    "claude".into(),
                    "-p".into(),
                    "--resume".into(),
                    session,
                    "--settings".into(),
                    settings.display().to_string(),
                    text.into(),
                ],
                cwd: dir.planning().display().to_string(),
                name: format!("{}-r{}", worker_name(&meta.feature, step, st.epoch), crate::journal::now()),
                labels: vec![run_label(&meta.run_id), format!("taith.step={step}"), format!("taith.epoch={}", st.epoch)],
                env: vec![],
                parent: meta.lead_terminal.clone(),
                outlive_parent: true,
            };
            // The report still says BLOCKED until the worker rewrites it; clear the line so the
            // old question can't settle the resumed run.
            if let Some(p) = &s.produces {
                let _ = std::fs::remove_file(dir.planning().join(p));
            }
            let t = hc.run(&spec).map_err(|e| e.to_string())?;
            let ev = Event::Spawned { step: step.into(), epoch: st.epoch, terminal: t.clone() };
            dir.transact("cli", |_| Ok((vec![ev], ())))?;
            Ok(format!("resumed {step} in {t}"))
        }
        RunMode::Lead => Err(format!("{step} is the lead's own step")),
    }
}

/// `taith rewind <step> --reason`: reopen the step and everything after it, then stop
/// their live workers. The journal changes first, so a late Stop hook from a killed worker
/// arrives with an old epoch and is recorded as stale.
pub fn rewind(dir: &RunDir, hc: &mut dyn Hc, step: &str, reason: &str) -> Result<Vec<String>, String> {
    let (_, run, _) = dir.transact("cli", |_| {
        Ok((vec![Event::Rewound { step: step.into(), reason: reason.into() }], ()))
    })?;
    let meta = dir.meta()?;
    let mut killed = Vec::new();
    for t in hc.list(&run_label(&meta.run_id)).map_err(|e| e.to_string())? {
        let Some(step_of) = t.labels.iter().find_map(|l| l.strip_prefix("taith.step=")) else { continue };
        let reopened = run.steps.get(step_of).is_some_and(|s| s.phase == Phase::Pending);
        if t.state == TermState::Running && reopened {
            hc.kill(&t.address).map_err(|e| e.to_string())?;
            killed.push(t.address);
        }
    }
    Ok(killed)
}
