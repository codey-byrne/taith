//! The edges, against a fake hc: launch, signals, crash recovery, steering, hooks.
use serde_json::json;
use std::fs;
use std::time::Duration;
use taith::hc::{FakeHc, Hc, TermState};
use taith::hooks::{self, HookOut};
use taith::journal::{Meta, RunDir};
use taith::machine::{Action, Event, Outcome, Phase};
use taith::runner::{self, WaitResult};

struct Fixture {
    _tmp: tempfile::TempDir,
    dir: RunDir,
    hc: FakeHc,
}

fn fixture(book: &str, lead: Option<&str>) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let planning = tmp.path().join("repo/.planning/auth");
    let dir = RunDir::at(&planning);
    let meta = Meta { run_id: "auth-1".into(), feature: "auth".into(), lead_terminal: lead.map(String::from) };
    dir.create(book, &meta).unwrap();
    for s in ["research", "design", "outline", "build", "review"] {
        fs::write(planning.join(format!("{s}.brief.md")), "brief").unwrap();
    }
    Fixture { _tmp: tmp, dir, hc: FakeHc::default() }
}

const FEATURE: &str = include_str!("../playbooks/feature.toml");

impl Fixture {
    fn write(&self, file: &str, text: &str) {
        fs::write(self.dir.planning().join(file), text).unwrap();
    }
    fn done_lead(&self, step: &str) {
        let ep = self.dir.load().unwrap().next_epoch(step);
        self.dir
            .transact("test", |_| {
                Ok((vec![
                    Event::Began { step: step.into(), epoch: ep },
                    Event::Finished { step: step.into(), epoch: ep, outcome: Outcome::Done },
                ], ()))
            })
            .unwrap();
    }
    fn phase(&self, step: &str) -> Phase {
        self.dir.load().unwrap().phase(step).clone()
    }
}

#[test]
fn spawn_labels_the_worker_and_writes_its_hooks_with_run_and_epoch() {
    let mut f = fixture(FEATURE, Some("lead-t"));
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    let spec = &f.hc.runs[0];
    assert_eq!(spec.name, "auth-research-1");
    assert!(spec.labels.contains(&"taith.run=auth-1".to_string()));
    assert_eq!(spec.parent.as_deref(), Some("lead-t"));
    assert!(spec.outlive_parent, "a lead crash must not kill workers");
    assert_eq!(&spec.argv[..2], &["claude", "-p"]);
    let settings = fs::read_to_string(f.dir.root.join("workers/research-1.settings.json")).unwrap();
    assert!(settings.contains("--step research --epoch 1"), "{settings}");
    assert!(settings.contains("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS"));
    assert_eq!(f.dir.load().unwrap().state("research").terminal.as_deref(), Some(t.as_str()));
}

#[test]
fn spawn_refuses_a_worker_with_no_brief() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    fs::remove_file(f.dir.planning().join("research.brief.md")).unwrap();
    let err = runner::spawn(&f.dir, &mut f.hc, "research").unwrap_err();
    assert!(err.contains("brief"), "{err}");
    assert!(f.hc.runs.is_empty());
}

#[test]
fn spawn_refuses_out_of_order_and_launches_nothing() {
    let mut f = fixture(FEATURE, None);
    let err = runner::spawn(&f.dir, &mut f.hc, "build").unwrap_err();
    assert!(err.contains("needs outline first"), "{err}");
    assert!(f.hc.runs.is_empty());
}

#[test]
fn a_headless_exit_with_a_valid_report_settles_the_step_via_wait() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    f.write("research.md", "STATUS: DONE\n\n# Research\n");
    f.hc.finish(&t, 0);
    match runner::wait(&f.dir, &mut f.hc, Duration::from_secs(1)).unwrap() {
        WaitResult::Changed(lines) => assert_eq!(lines, vec!["research: done"]),
        WaitResult::CheckIn => panic!("expected a change"),
    }
    assert_eq!(f.phase("research"), Phase::Done);
}

#[test]
fn a_worker_that_exits_without_its_report_is_a_recorded_failure_not_a_hang() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    f.hc.finish(&t, 1);
    runner::reconcile(&f.dir, &mut f.hc).unwrap();
    assert!(matches!(f.phase("research"), Phase::Failed(r) if r.contains("does not exist")));
    // One retry is offered, then the person decides.
    let t2 = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    f.hc.lose(&t2);
    runner::reconcile(&f.dir, &mut f.hc).unwrap();
    assert!(runner::spawn(&f.dir, &mut f.hc, "research").unwrap_err().contains("failed 2 times"));
}

#[test]
fn a_crash_after_the_intent_but_before_hc_ran_rolls_back_on_the_next_call() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    // Simulate: intent written, then the CLI died before terminal.run.
    f.dir.transact("cli", |_| Ok((vec![Event::SpawnIntent {
        step: "research".into(), epoch: 1, name: "auth-research-1".into(), session_id: "u".into() }], ()))).unwrap();
    let notes = runner::reconcile(&f.dir, &mut f.hc).unwrap();
    assert!(notes[0].contains("rolled back"), "{notes:?}");
    assert_eq!(f.phase("research"), Phase::Pending);
    assert_eq!(f.dir.load().unwrap().state("research").tries, 0, "the lost launch is not a try");
    runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    assert_eq!(f.hc.runs[0].name, "auth-research-2", "a fresh epoch, so names never collide");
}

#[test]
fn a_crash_after_hc_ran_but_before_the_confirm_adopts_the_worker() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    f.dir.transact("cli", |_| Ok((vec![Event::SpawnIntent {
        step: "research".into(), epoch: 1, name: "auth-research-1".into(), session_id: "u".into() }], ()))).unwrap();
    // hc did start it, then the CLI died.
    let spec = taith::hc::RunSpec { name: "auth-research-1".into(), labels: vec!["taith.run=auth-1".into()], ..Default::default() };
    let t = f.hc.run(&spec).unwrap();
    let notes = runner::reconcile(&f.dir, &mut f.hc).unwrap();
    assert!(notes[0].contains("adopted"), "{notes:?}");
    assert_eq!(f.dir.load().unwrap().state("research").terminal.as_deref(), Some(t.as_str()));
    assert_eq!(f.hc.runs.len(), 1, "no second worker was started");
}

#[test]
fn hc_refusing_the_launch_is_recorded_and_retryable() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    f.hc.fail_next_run = Some("unavailable".into());
    assert!(runner::spawn(&f.dir, &mut f.hc, "research").is_err());
    assert_eq!(f.phase("research"), Phase::Pending);
    runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
}

#[test]
fn a_blocked_headless_worker_is_resumed_in_its_own_session_with_the_answer() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    let session = f.dir.load().unwrap().state("research").session_id.clone().unwrap();
    f.write("research.md", "STATUS: BLOCKED: Which auth provider?\n");
    f.hc.finish(&t, 0);
    runner::reconcile(&f.dir, &mut f.hc).unwrap();
    let run = f.dir.load().unwrap();
    assert_eq!(run.next(), vec![Action::AskPerson { step: "research".into(), why: "Which auth provider?".into() }]);
    runner::answer(&f.dir, &mut f.hc, "research", "Okta").unwrap();
    let resumed = f.hc.runs.last().unwrap();
    assert!(resumed.argv.windows(2).any(|w| w == ["--resume", session.as_str()]));
    assert_eq!(resumed.argv.last().unwrap(), "Okta");
    // The stale BLOCKED report was cleared, so it can't re-block the resumed run.
    assert!(!f.dir.planning().join("research.md").exists());
    assert_eq!(f.phase("research"), Phase::Running);
}

#[test]
fn rewind_stops_live_workers_and_their_late_hooks_are_stale() {
    let mut f = fixture(FEATURE, Some("lead-t"));
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    let killed = runner::rewind(&f.dir, &mut f.hc, "research", "wrong question").unwrap();
    assert_eq!(killed, vec![t.clone()]);
    f.write("research.md", "STATUS: DONE\n");
    // The killed worker's Stop hook still fires with epoch 1.
    let out = hooks::worker_stop(&f.dir, None, "research", 1, &json!({})).unwrap();
    assert_eq!(out, HookOut::Silent);
    assert_eq!(f.phase("research"), Phase::Pending, "the old worker did not settle the reopened step");
}

#[test]
fn the_headless_stop_hook_sends_the_worker_back_once_when_its_report_is_missing() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    let first = hooks::worker_stop(&f.dir, None, "research", 1, &json!({"stop_hook_active": false})).unwrap();
    assert!(matches!(first, HookOut::Block(r) if r.contains("STATUS: DONE")));
    let second = hooks::worker_stop(&f.dir, None, "research", 1, &json!({"stop_hook_active": true})).unwrap();
    assert_eq!(second, HookOut::Silent, "no loop: let it exit, and the exit records the failure");
}

#[test]
fn an_interactive_designer_settles_only_when_accepted_and_rings_the_lead() {
    let mut f = fixture(FEATURE, Some("lead-t"));
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    f.write("research.md", "STATUS: DONE\n");
    f.hc.finish(&t, 0);
    runner::reconcile(&f.dir, &mut f.hc).unwrap();
    runner::spawn(&f.dir, &mut f.hc, "design").unwrap();
    // A normal conversational turn ends: nothing happens.
    f.write("design.md", "# Design\nStatus: draft\n");
    let mut hc = FakeHc::default();
    assert_eq!(hooks::worker_stop(&f.dir, Some(&mut hc as &mut dyn Hc), "design", 1, &json!({})).unwrap(), HookOut::Silent);
    assert!(hc.sent.is_empty());
    // The person signs off in the designer's pane; the designer writes the line.
    f.write("design.md", "# Design\nStatus: accepted\n");
    hooks::worker_stop(&f.dir, Some(&mut hc as &mut dyn Hc), "design", 1, &json!({})).unwrap();
    assert_eq!(f.phase("design"), Phase::AwaitingSignoff);
    assert_eq!(hc.sent[0].0, "lead-t");
    assert!(hc.sent[0].1.starts_with("taith: design done. Next: ask the person to sign off"), "{}", hc.sent[0].1);
    assert!(fs::read_to_string(f.dir.root.join("doorbell")).unwrap().contains("design done"));
}

#[test]
fn concurrent_writers_serialise_on_the_journal_lock() {
    let f = fixture(FEATURE, None);
    f.done_lead("clarify");
    // Two processes race to approve the same consent gate: one wins, the journal stays valid.
    let planning = f.dir.planning().to_path_buf();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let p = planning.clone();
            std::thread::spawn(move || {
                let d = RunDir::at(&p);
                d.transact("t", |_| Ok((vec![Event::Skipped { step: "research".into(), reason: "race".into() }], ()))).is_ok()
            })
        })
        .collect();
    let wins = handles.into_iter().map(|h| h.join().unwrap()).filter(|w| *w).count();
    assert_eq!(wins, 1);
    assert_eq!(f.dir.load().unwrap().journal.len(), 3);
}

#[test]
fn a_torn_last_line_from_a_crashed_writer_is_dropped_and_the_next_write_seals_it() {
    let f = fixture(FEATURE, None);
    f.done_lead("clarify");
    let j = f.dir.journal_path();
    let mut text = fs::read_to_string(&j).unwrap();
    text.push_str("{\"ts\":1,\"by\":\"cli\",\"e\":\"spawn_in");
    fs::write(&j, text).unwrap();
    assert_eq!(f.dir.load().unwrap().journal.len(), 2);
    f.dir.transact("cli", |_| Ok((vec![Event::Skipped { step: "research".into(), reason: "r".into() }], ()))).unwrap();
    assert_eq!(f.dir.load().unwrap().journal.len(), 3);
}

#[test]
fn the_native_playbook_runs_with_no_hc_at_all() {
    let f = fixture(include_str!("../playbooks/feature-native.toml"), None);
    for s in ["clarify", "research", "design", "outline"] {
        f.done_lead(s);
    }
    let run = f.dir.load().unwrap();
    assert_eq!(run.next(), vec![Action::AskPerson { step: "outline".into(), why: "sign off".into() }]);
    assert!(run.live().is_empty());
}

#[test]
fn reconcile_ignores_terminals_that_are_still_running() {
    let mut f = fixture(FEATURE, None);
    f.done_lead("clarify");
    let t = runner::spawn(&f.dir, &mut f.hc, "research").unwrap();
    assert!(runner::reconcile(&f.dir, &mut f.hc).unwrap().is_empty());
    assert_eq!(f.hc.terms.iter().find(|x| x.address == t).unwrap().state, TermState::Running);
    assert!(matches!(runner::wait(&f.dir, &mut f.hc, Duration::from_millis(1)).unwrap(), WaitResult::CheckIn));
}

#[test]
fn the_guard_denies_irreversible_commands_with_the_fix() {
    let bash = |c: &str| json!({"tool_name": "Bash", "tool_input": {"command": c}});
    let denied = |c: &str, consent: bool| matches!(hooks::guard(&bash(c), consent), HookOut::Deny(_));
    assert!(denied("gh pr merge 12 --squash", true));
    assert!(denied("git fetch && gh pr merge 12", true));
    assert!(denied("gh api -X PUT repos/o/r/pulls/1/merge", true));
    assert!(denied("git push --force origin feat", true));
    assert!(denied("git push --force-with-lease origin feat", true));
    assert!(!denied("git push --force-with-lease=feat:abc123 origin feat", true));
    assert!(denied("git push origin main", true));
    assert!(denied("git add .planning/auth/design.md", true));
    assert!(denied("gh pr create --fill", false));
    assert!(!denied("gh pr create --fill", true));
    assert!(!denied("cargo test", false));
}
