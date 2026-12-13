//! The state machine on its own: order, gates, caps, steering, replay.
use taith::machine::*;
use taith::playbook::Playbook;

fn book() -> Playbook {
    Playbook::parse(include_str!("../playbooks/feature.toml")).unwrap()
}

struct R(Run);
impl R {
    fn new() -> Self {
        R(Run::new(book()))
    }
    fn ok(&mut self, e: Event) -> &mut Self {
        self.0.apply(e).unwrap();
        self
    }
    /// Lead step: begin + done.
    fn lead(&mut self, s: &str) -> &mut Self {
        let ep = self.0.next_epoch(s);
        self.ok(Event::Began { step: s.into(), epoch: ep });
        self.ok(Event::Finished { step: s.into(), epoch: ep, outcome: Outcome::Done })
    }
    fn launch(&mut self, s: &str) -> u32 {
        let ep = self.0.next_epoch(s);
        self.ok(Event::SpawnIntent { step: s.into(), epoch: ep, name: format!("f-{s}-{ep}"), session_id: "u".into() });
        self.ok(Event::Spawned { step: s.into(), epoch: ep, terminal: format!("t-{s}-{ep}") });
        ep
    }
    fn worker(&mut self, s: &str, o: Outcome) -> &mut Self {
        let ep = self.launch(s);
        self.ok(Event::Finished { step: s.into(), epoch: ep, outcome: o })
    }
    fn to_build(&mut self) -> &mut Self {
        self.lead("clarify").worker("research", Outcome::Done).worker("design", Outcome::Done);
        self.ok(Event::Approved { step: "design".into() });
        self.worker("outline", Outcome::Done);
        self.ok(Event::Approved { step: "outline".into() })
    }
}

#[test]
fn next_names_the_one_legal_move_at_each_point() {
    let mut r = R::new();
    assert_eq!(r.0.next(), vec![Action::DoYourself("clarify".into())]);
    r.lead("clarify");
    assert_eq!(r.0.next(), vec![Action::Spawn("research".into())]);
    r.launch("research");
    assert_eq!(r.0.next(), vec![Action::Wait("research".into())]);
}

#[test]
fn a_build_before_the_outline_is_signed_off_is_refused_with_the_fix() {
    let mut r = R::new();
    r.lead("clarify").worker("research", Outcome::Done).worker("design", Outcome::Done);
    r.ok(Event::Approved { step: "design".into() });
    r.worker("outline", Outcome::Done);
    let err = r.0.can_start("build").unwrap_err();
    assert!(err.contains("needs outline first"), "{err}");
    assert!(err.contains("taith skip"), "{err}");
}

#[test]
fn review_loops_back_to_build_and_settles_at_round_three() {
    let mut r = R::new();
    r.to_build();
    for round in 1..=2 {
        r.worker("build", Outcome::Done).worker("review", Outcome::Issues);
        assert_eq!(r.0.state("review").rounds, round);
        assert_eq!(r.0.next(), vec![Action::Spawn("build".into())]);
    }
    r.worker("build", Outcome::Done).worker("review", Outcome::Issues);
    assert_eq!(*r.0.phase("review"), Phase::Done, "round 3 settles and carries findings to the PR");
    assert_eq!(r.0.next(), vec![Action::AskPerson { step: "pr".into(), why: "consent".into() }]);
}

#[test]
fn the_pr_needs_consent_before_it_starts() {
    let mut r = R::new();
    r.to_build().worker("build", Outcome::Done).worker("review", Outcome::Done);
    let err = r.0.can_start("pr").unwrap_err();
    assert!(err.contains("consent"), "{err}");
    r.ok(Event::Approved { step: "pr".into() });
    assert_eq!(r.0.next(), vec![Action::DoYourself("pr".into())]);
    r.lead("pr");
    assert!(r.0.finished());
}

#[test]
fn two_failures_go_to_the_person() {
    let mut r = R::new();
    r.lead("clarify");
    r.worker("research", Outcome::Failed { reason: "exit 1".into() });
    assert_eq!(r.0.next(), vec![Action::Spawn("research".into())]);
    r.worker("research", Outcome::Failed { reason: "exit 1".into() });
    assert!(r.0.can_start("research").is_err());
    assert!(matches!(&r.0.next()[0], Action::AskPerson { why, .. } if why.starts_with("failed 2 times")));
}

#[test]
fn a_late_outcome_from_a_replaced_worker_is_stale_not_an_error() {
    let mut r = R::new();
    r.to_build();
    let old = r.launch("build");
    r.ok(Event::Rewound { step: "build".into(), reason: "brief was wrong".into() });
    let new = r.launch("build");
    assert_ne!(old, new);
    // The killed worker's Stop hook fires late with its own epoch.
    let applied = r.0.apply(Event::Finished { step: "build".into(), epoch: old, outcome: Outcome::Done }).unwrap();
    assert!(matches!(applied, Applied::Stale(_)));
    assert_eq!(*r.0.phase("build"), Phase::Running);
}

#[test]
fn a_duplicate_outcome_from_two_signal_paths_changes_nothing() {
    let mut r = R::new();
    r.lead("clarify");
    let ep = r.launch("research");
    r.ok(Event::Finished { step: "research".into(), epoch: ep, outcome: Outcome::Done });
    // The exit (reconcile) and the Stop hook both report it.
    let again = r.0.apply(Event::Finished { step: "research".into(), epoch: ep, outcome: Outcome::Done }).unwrap();
    assert!(matches!(again, Applied::Stale(_)));
}

#[test]
fn blocked_then_answered_resumes_the_same_launch() {
    let mut r = R::new();
    r.lead("clarify");
    let ep = r.launch("research");
    r.ok(Event::Finished { step: "research".into(), epoch: ep, outcome: Outcome::Blocked { question: "Which provider?".into() } });
    assert_eq!(r.0.next(), vec![Action::AskPerson { step: "research".into(), why: "Which provider?".into() }]);
    r.ok(Event::Answered { step: "research".into(), epoch: ep });
    r.ok(Event::Spawned { step: "research".into(), epoch: ep, terminal: "t-resumed".into() });
    assert_eq!(r.0.state("research").terminal.as_deref(), Some("t-resumed"));
    assert_eq!(r.0.state("research").tries, 1, "an answer is not a new attempt");
}

#[test]
fn skip_needs_a_reason_and_cannot_skip_a_running_worker() {
    let mut r = R::new();
    r.to_build();
    r.launch("build");
    assert!(r.0.apply(Event::Skipped { step: "build".into(), reason: "x".into() }).is_err());
    assert!(r.0.apply(Event::Skipped { step: "review".into(), reason: " ".into() }).is_err());
}

#[test]
fn rewind_reopens_downstream_and_clears_consent() {
    let mut r = R::new();
    r.to_build().worker("build", Outcome::Done).worker("review", Outcome::Done);
    r.ok(Event::Approved { step: "pr".into() });
    r.ok(Event::Rewound { step: "design".into(), reason: "build found the design wrong".into() });
    for s in ["design", "outline", "build", "review", "pr"] {
        assert_eq!(*r.0.phase(s), Phase::Pending, "{s}");
    }
    assert!(!r.0.state("pr").consented, "consent was for the old design");
    assert_eq!(*r.0.phase("research"), Phase::Done);
}

#[test]
fn replay_gives_the_same_state_including_stale_lines() {
    let mut r = R::new();
    r.to_build();
    let old = r.launch("build");
    r.ok(Event::Rewound { step: "build".into(), reason: "r".into() });
    r.ok(Event::Finished { step: "build".into(), epoch: old, outcome: Outcome::Done });
    let lines: Vec<String> = r.0.journal.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
    let back: Vec<Event> = lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    let again = Run::replay(book(), &back).unwrap();
    assert_eq!(again.steps, r.0.steps);
    assert_eq!(again.next(), r.0.next());
}

#[test]
fn a_bad_playbook_is_refused_before_a_run_starts() {
    let cyc = "name='x'\nversion=1\n[[step]]\nid='a'\nrun='lead'\nafter=['b']\n[[step]]\nid='b'\nrun='lead'\nafter=['a']\n";
    assert!(Playbook::parse(cyc).unwrap_err().contains("cycle"));
    let newer = "name='x'\nversion=2\n[[step]]\nid='a'\nrun='lead'\n";
    assert!(Playbook::parse(newer).unwrap_err().contains("update the binary"));
    let typo = "name='x'\nversion=1\n[[step]]\nid='a'\nrun='lead'\nmax_round=3\n";
    assert!(Playbook::parse(typo).is_err(), "unknown keys are refused, not ignored");
}
