//! `taith`: the CLI the lead session calls, and the hook entry point.
//! Exit codes: 0 ok, 1 refused (the message says what to do), 2 usage, 4 check-in (wait timed out).

use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use taith::check::{Verdict, check};
use taith::hc::{Hc, HcProc};
use taith::hooks::{self, HookOut};
use taith::journal::{Meta, RunDir, now};
use taith::machine::{Event, Outcome, describe_action};
use taith::playbook::{Check, RunMode};
use taith::runner::{self, WaitResult};
use taith::status::status_json;

const USAGE: &str = "\
taith start <playbook.toml> --feature <name> [--lead-terminal <addr>]
taith status [--json]            facts, then the legal next steps
taith next                       the legal next steps only
taith spawn <step>               start a worker step under hc
taith done <step>                finish a lead step (its artifact is checked)
taith wait [--timeout <secs>]    block until a worker step changes (exit 4: check in again)
taith answer <step> <text>       resume a blocked worker with the person's answer
taith approve <step>             record the person's sign-off or consent
taith skip <step> --reason <r>   deliberate deviation, recorded
taith rewind <step> --reason <r> reopen a step and everything after it, stopping its workers
taith observe <step>             re-check a step's artifact now (idempotent)
taith check <exists|report|accepted> <path>
taith hook <guard|worker-stop|context> [...]   (Claude Code runs these)

Options: --planning <dir> picks the run (default: the one active run under .planning/).
TAITH_HC=none runs without hc (lead-only playbooks).";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match real_main(args) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("taith: {msg}");
            ExitCode::from(1)
        }
    }
}

struct Args {
    pos: Vec<String>,
    flags: Vec<(String, String)>,
    switches: Vec<String>,
}

fn parse(args: Vec<String>) -> Args {
    let mut a = Args { pos: vec![], flags: vec![], switches: vec![] };
    let mut it = args.into_iter().peekable();
    while let Some(x) = it.next() {
        if let Some(name) = x.strip_prefix("--") {
            let takes_value = matches!(
                name,
                "feature" | "lead-terminal" | "timeout" | "reason" | "planning" | "step" | "epoch"
            );
            if takes_value {
                a.flags.push((name.into(), it.next().unwrap_or_default()));
            } else {
                a.switches.push(name.into());
            }
        } else {
            a.pos.push(x);
        }
    }
    a
}

impl Args {
    fn flag(&self, n: &str) -> Option<&str> {
        self.flags.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str())
    }
    fn has(&self, n: &str) -> bool {
        self.switches.iter().any(|s| s == n)
    }
    fn pos(&self, i: usize, what: &str) -> Result<&str, String> {
        self.pos.get(i).map(String::as_str).ok_or(format!("missing {what}\n\n{USAGE}"))
    }
}

/// The one active run under `.planning/`, or the one named with `--planning`.
fn find_run(a: &Args) -> Result<Option<RunDir>, String> {
    if let Some(p) = a.flag("planning").map(String::from).or_else(|| std::env::var("TAITH_PLANNING").ok()) {
        return Ok(Some(RunDir::at(Path::new(&p))));
    }
    let base = std::env::var("CLAUDE_PROJECT_DIR").map(PathBuf::from).unwrap_or_else(|_| ".".into());
    let mut active = Vec::new();
    if let Ok(rd) = std::fs::read_dir(base.join(".planning")) {
        for e in rd.flatten() {
            let dir = RunDir::at(&e.path());
            if dir.exists() && dir.load().map(|r| !r.finished()).unwrap_or(true) {
                active.push(dir);
            }
        }
    }
    match active.len() {
        0 => Ok(None),
        1 => Ok(active.pop()),
        _ => Err("more than one active taith run: pass --planning .planning/<feature>".into()),
    }
}

fn need_run(a: &Args) -> Result<RunDir, String> {
    find_run(a)?.ok_or("no active taith run here (start one with `taith start`)".into())
}

fn connect() -> Result<Option<Box<dyn Hc>>, String> {
    if std::env::var("TAITH_HC").as_deref() == Ok("none") {
        return Ok(None);
    }
    HcProc::connect().map(|h| Some(Box::new(h) as Box<dyn Hc>)).map_err(|e| e.to_string())
}

fn need_hc() -> Result<Box<dyn Hc>, String> {
    connect()?.ok_or("this step needs hc, and TAITH_HC=none is set".into())
}

/// Repair the journal from hc's view before reading it, when the run has live workers.
fn reconcile_if_live(dir: &RunDir) -> Result<Vec<String>, String> {
    if dir.load()?.live().is_empty() {
        return Ok(vec![]);
    }
    match connect() {
        Ok(Some(mut hc)) => runner::reconcile(dir, hc.as_mut()),
        Ok(None) => Ok(vec![]),
        Err(e) => Ok(vec![format!("could not reach hc to check live workers: {e}")]),
    }
}

fn real_main(raw: Vec<String>) -> Result<ExitCode, String> {
    let a = parse(raw);
    let cmd = a.pos.first().map(String::as_str).unwrap_or("help");
    match cmd {
        "start" => {
            let book = std::fs::read_to_string(a.pos(1, "playbook path")?).map_err(|e| e.to_string())?;
            let feature = a.flag("feature").ok_or("--feature is required")?.to_string();
            let planning = a.flag("planning").map(PathBuf::from).unwrap_or(PathBuf::from(".planning").join(&feature));
            let dir = RunDir::at(&planning);
            let meta = Meta {
                run_id: format!("{feature}-{}", now()),
                feature: feature.clone(),
                lead_terminal: a.flag("lead-terminal").map(String::from).or_else(|| std::env::var("TAITH_LEAD_TERMINAL").ok()),
            };
            dir.create(&book, &meta)?;
            print!("{}", hooks::context(&dir.load()?, &feature));
        }
        "status" | "next" => {
            let dir = need_run(&a)?;
            for n in reconcile_if_live(&dir)? {
                eprintln!("taith: {n}");
            }
            let run = dir.load()?;
            let meta = dir.meta()?;
            if a.has("json") {
                println!("{}", status_json(&run, &meta.run_id, &meta.feature));
            } else if cmd == "next" {
                for act in run.next() {
                    println!("{}", describe_action(&act));
                }
            } else {
                print!("{}", hooks::context(&run, &meta.feature));
            }
        }
        "spawn" => {
            let dir = need_run(&a)?;
            let step = a.pos(1, "step")?;
            let mut hc = need_hc()?;
            let t = runner::spawn(&dir, hc.as_mut(), step)?;
            println!("{step} started in {t}. Run `taith wait` in the background; you'll also get a note when it changes.");
        }
        "done" => {
            let dir = need_run(&a)?;
            let step = a.pos(1, "step")?.to_string();
            let (line, run, _) = dir.transact("cli", |run| {
                let s = run.book.step(&step).ok_or(format!("no step {step}"))?;
                if s.run != RunMode::Lead {
                    return Err(format!("{step} is run by a worker: its outcome is recorded when it finishes (`taith wait`)"));
                }
                let mut evs = Vec::new();
                let epoch = if run.state(&step).phase == taith::machine::Phase::Running {
                    run.state(&step).epoch
                } else {
                    run.can_start(&step)?;
                    let e = run.next_epoch(&step);
                    evs.push(Event::Began { step: step.clone(), epoch: e });
                    e
                };
                let outcome = match (s.check, &s.produces) {
                    (Some(kind), Some(p)) => match check(kind, &dir.planning().join(p)) {
                        Verdict::Settled(o) => o,
                        Verdict::NotYet(why) => return Err(format!("{step} is not done: {why}")),
                    },
                    _ => Outcome::Done,
                };
                let line = runner::outcome_line(&outcome);
                evs.push(Event::Finished { step: step.clone(), epoch, outcome });
                Ok((evs, line))
            })?;
            println!("{step}: {line}");
            for act in run.next() {
                println!("next: {}", describe_action(&act));
            }
        }
        "wait" => {
            let dir = need_run(&a)?;
            let secs: u64 = a.flag("timeout").unwrap_or("1500").parse().map_err(|_| "bad --timeout")?;
            let mut hc = need_hc()?;
            match runner::wait(&dir, hc.as_mut(), Duration::from_secs(secs))? {
                WaitResult::Changed(lines) => {
                    for l in lines {
                        println!("{l}");
                    }
                    for act in dir.load()?.next() {
                        println!("next: {}", describe_action(&act));
                    }
                }
                WaitResult::CheckIn => {
                    println!("still running after {secs}s. Nothing to do: run `taith wait` again.");
                    return Ok(ExitCode::from(4));
                }
            }
        }
        "answer" => {
            let dir = need_run(&a)?;
            let mut hc = need_hc()?;
            println!("{}", runner::answer(&dir, hc.as_mut(), a.pos(1, "step")?, a.pos(2, "answer")?)?);
        }
        "approve" | "skip" => {
            let dir = need_run(&a)?;
            let step = a.pos(1, "step")?.to_string();
            let ev = if cmd == "approve" {
                Event::Approved { step: step.clone() }
            } else {
                Event::Skipped { step: step.clone(), reason: a.flag("reason").unwrap_or("").into() }
            };
            let (_, run, _) = dir.transact("cli", |_| Ok((vec![ev], ())))?;
            for act in run.next() {
                println!("next: {}", describe_action(&act));
            }
        }
        "rewind" => {
            let dir = need_run(&a)?;
            let step = a.pos(1, "step")?;
            let reason = a.flag("reason").unwrap_or("");
            let killed = match connect()? {
                Some(mut hc) => runner::rewind(&dir, hc.as_mut(), step, reason)?,
                None => {
                    dir.transact("cli", |_| Ok((vec![Event::Rewound { step: step.into(), reason: reason.into() }], ())))?;
                    vec![]
                }
            };
            if !killed.is_empty() {
                println!("stopped {}", killed.join(", "));
            }
            print!("{}", hooks::context(&dir.load()?, &dir.meta()?.feature));
        }
        "observe" => {
            let dir = need_run(&a)?;
            let step = a.pos(1, "step")?;
            let epoch = dir.load()?.state(step).epoch;
            match runner::observe(&dir, step, epoch, false, "cli:observe")? {
                Some(o) => println!("{step}: {}", runner::outcome_line(&o)),
                None => println!("{step}: no change"),
            }
        }
        "check" => {
            let kind = match a.pos(1, "kind")? {
                "exists" => Check::Exists,
                "report" => Check::Report,
                "accepted" => Check::Accepted,
                k => return Err(format!("unknown check {k}")),
            };
            match check(kind, Path::new(a.pos(2, "path")?)) {
                Verdict::Settled(o) => println!("ok: {}", runner::outcome_line(&o)),
                Verdict::NotYet(why) => return Err(why),
            }
        }
        "hook" => return hook(&a),
        _ => {
            println!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Hooks fail open on taith's own errors (print to stderr, exit 0), except where failing
/// open is the dangerous direction: the guard. A broken guard denies.
fn hook(a: &Args) -> Result<ExitCode, String> {
    let mut stdin = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin);
    let input: Value = serde_json::from_str(&stdin).unwrap_or(Value::Null);
    let event = input.get("hook_event_name").and_then(Value::as_str).unwrap_or("").to_string();
    let out = match a.pos(1, "hook name")? {
        "guard" => {
            let run = find_run(a).ok().flatten().and_then(|d| d.load().ok());
            hooks::guard(&input, hooks::pr_consented(run.as_ref()))
        }
        "worker-stop" => {
            let dir = RunDir::at(Path::new(a.flag("planning").ok_or("--planning")?));
            let step = a.flag("step").ok_or("--step")?;
            let epoch: u32 = a.flag("epoch").ok_or("--epoch")?.parse().map_err(|_| "--epoch")?;
            let mut hc = connect().ok().flatten();
            let res = match hc.as_mut() {
                Some(h) => hooks::worker_stop(&dir, Some(h.as_mut()), step, epoch, &input),
                None => hooks::worker_stop(&dir, None, step, epoch, &input),
            };
            res.unwrap_or_else(|e| {
                eprintln!("taith: {e}");
                HookOut::Silent
            })
        }
        "context" => match find_run(a) {
            Ok(Some(dir)) => {
                let _ = reconcile_if_live(&dir);
                match (dir.load(), dir.meta()) {
                    (Ok(run), Ok(meta)) => HookOut::Context(hooks::context(&run, &meta.feature)),
                    _ => HookOut::Silent,
                }
            }
            _ => HookOut::Silent,
        },
        h => return Err(format!("unknown hook {h}")),
    };
    if let Some(s) = out.render(&event) {
        println!("{s}");
    }
    Ok(ExitCode::SUCCESS)
}
