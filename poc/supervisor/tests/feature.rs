use taith_supervisor_poc::*;

fn book() -> Playbook {
    Playbook::parse(include_str!("../playbooks/feature.toml")).unwrap()
}

fn spawn(s: &str) -> Event {
    Event::Spawned { step: s.into() }
}
fn done(s: &str) -> Event {
    Event::Finished { step: s.into(), outcome: Outcome::Done }
}
fn issues(s: &str) -> Event {
    Event::Finished { step: s.into(), outcome: Outcome::Issues }
}
fn approve(s: &str) -> Event {
    Event::Approved { step: s.into() }
}

fn run_to_build(r: &mut Run) {
    for e in [
        spawn("clarify"), done("clarify"),
        spawn("research"), done("research"),
        spawn("design"), done("design"), approve("design"),
        spawn("outline"), done("outline"),
    ] {
        r.apply(e).unwrap();
    }
}

#[test]
fn happy_path_needs_no_model_routing() {
    let mut r = Run::new(book());
    assert_eq!(r.next(), vec![Action::Spawn("clarify".into())]);
    run_to_build(&mut r);
    assert_eq!(r.next(), vec![Action::Spawn("build".into())]);
    for e in [spawn("build"), done("build"), spawn("review"), done("review"), spawn("pr"), done("pr")] {
        r.apply(e).unwrap();
    }
    assert_eq!(r.next(), vec![Action::AskPerson { step: "pr".into(), why: "consent".into() }]);
    r.apply(approve("pr")).unwrap();
    assert!(r.finished());
}

#[test]
fn builder_before_outline_is_refused_with_the_fix() {
    let mut r = Run::new(book());
    let err = r.apply(spawn("build")).unwrap_err();
    assert!(err.contains("needs outline first"), "{err}");
}

#[test]
fn design_waits_for_signoff_not_for_the_worker() {
    let mut r = Run::new(book());
    for e in [spawn("clarify"), done("clarify"), spawn("research"), done("research"), spawn("design"), done("design")] {
        r.apply(e).unwrap();
    }
    assert_eq!(*r.phase("design"), Phase::AwaitingPerson);
    assert!(r.apply(spawn("outline")).is_err());
}

#[test]
fn review_loops_back_to_build_and_stops_at_round_three() {
    let mut r = Run::new(book());
    run_to_build(&mut r);
    for _ in 0..2 {
        r.apply(spawn("build")).unwrap();
        r.apply(done("build")).unwrap();
        r.apply(spawn("review")).unwrap();
        r.apply(issues("review")).unwrap();
        assert_eq!(r.next(), vec![Action::Spawn("build".into())]);
    }
    r.apply(spawn("build")).unwrap();
    r.apply(done("build")).unwrap();
    r.apply(spawn("review")).unwrap();
    r.apply(issues("review")).unwrap();
    // Round 3 had issues: carried into the PR, no fourth round.
    assert_eq!(*r.phase("review"), Phase::Done);
    assert_eq!(r.next(), vec![Action::Spawn("pr".into())]);
}

#[test]
fn a_question_reaches_the_person_and_the_answer_resumes() {
    let mut r = Run::new(book());
    r.apply(spawn("clarify")).unwrap();
    r.apply(done("clarify")).unwrap();
    r.apply(spawn("research")).unwrap();
    let q = "Which auth provider?".to_string();
    r.apply(Event::Finished { step: "research".into(), outcome: Outcome::Blocked { question: q.clone() } }).unwrap();
    assert_eq!(r.next(), vec![Action::AskPerson { step: "research".into(), why: q }]);
    r.apply(Event::Answered { step: "research".into() }).unwrap();
    assert_eq!(*r.phase("research"), Phase::Running);
}

#[test]
fn a_worker_that_dies_twice_goes_to_the_person() {
    let mut r = Run::new(book());
    r.apply(spawn("clarify")).unwrap();
    r.apply(done("clarify")).unwrap();
    for _ in 0..2 {
        r.apply(spawn("research")).unwrap();
        r.apply(Event::Finished { step: "research".into(), outcome: Outcome::Failed { reason: "exit 1, no report".into() } }).unwrap();
    }
    assert!(r.apply(spawn("research")).is_err());
    assert!(matches!(r.next()[0], Action::AskPerson { .. }));
}

#[test]
fn skipping_needs_a_reason_and_unblocks_the_next_step() {
    let mut r = Run::new(book());
    run_to_build(&mut r);
    // The person says "skip review, it's a one-line change".
    assert!(r.apply(Event::Skipped { step: "review".into(), reason: " ".into() }).is_err());
    r.apply(spawn("build")).unwrap();
    r.apply(done("build")).unwrap();
    r.apply(Event::Skipped { step: "review".into(), reason: "person said so".into() }).unwrap();
    assert_eq!(r.next(), vec![Action::Spawn("pr".into())]);
}

#[test]
fn rewinding_to_design_reopens_everything_downstream() {
    let mut r = Run::new(book());
    run_to_build(&mut r);
    r.apply(Event::Rewound { step: "design".into(), reason: "build found the design wrong".into() }).unwrap();
    for s in ["design", "outline", "build", "review", "pr"] {
        assert_eq!(*r.phase(s), Phase::Pending, "{s}");
    }
    assert_eq!(*r.phase("research"), Phase::Done);
}

#[test]
fn a_restarted_supervisor_replays_to_the_same_state() {
    let mut r = Run::new(book());
    run_to_build(&mut r);
    r.apply(spawn("build")).unwrap();
    let lines: Vec<String> = r.journal.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
    let back: Vec<Event> = lines.iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    let again = Run::replay(book(), &back).unwrap();
    assert_eq!(again.steps, r.steps);
    assert_eq!(again.next(), r.next());
}
