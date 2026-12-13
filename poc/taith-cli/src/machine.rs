//! The run as a fold over its journal.
//!
//! Two kinds of journal line:
//! - **commands** (`taith spawn`, `skip`, `approve`, ...) are validated before they are
//!   written, and refused with the fix in the message;
//! - **observations** (`Finished`, written by hooks and by reconcile) are facts. They are
//!   always written and folded tolerantly: a late or duplicate one is recorded as stale
//!   and changes nothing. So replay never fails on a race between two writers.
//!
//! Every launch of a step gets a fresh `epoch` that never resets, so an outcome from a
//! worker that was rewound or replaced can't settle its successor.

use crate::playbook::{Gate, Playbook, RunMode, Step};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum Event {
    /// A lead-run step started (implicit in `taith done` for one-shot steps).
    Began { step: String, epoch: u32 },
    /// Written before hc is asked to start the worker, so a crash between the two is visible.
    SpawnIntent { step: String, epoch: u32, name: String, session_id: String },
    /// hc started the worker (or a resumed one) in this terminal.
    Spawned { step: String, epoch: u32, terminal: String },
    /// The launch never happened (hc refused, or a crash before `terminal.run`).
    SpawnAborted { step: String, epoch: u32, reason: String },
    Finished { step: String, epoch: u32, outcome: Outcome },
    Answered { step: String, epoch: u32 },
    Approved { step: String },
    Skipped { step: String, reason: String },
    Rewound { step: String, reason: String },
}

impl Event {
    pub fn step(&self) -> &str {
        match self {
            Event::Began { step, .. }
            | Event::SpawnIntent { step, .. }
            | Event::Spawned { step, .. }
            | Event::SpawnAborted { step, .. }
            | Event::Finished { step, .. }
            | Event::Answered { step, .. }
            | Event::Approved { step }
            | Event::Skipped { step, .. }
            | Event::Rewound { step, .. } => step,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Issues,
    Blocked { question: String },
    /// Exited without a valid artifact, crashed, lost, or past its deadline.
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Pending,
    /// Intent written, hc not yet confirmed.
    Spawning,
    Running,
    Blocked(String),
    /// Produced, waiting for the person's sign-off.
    AwaitingSignoff,
    Done,
    Skipped,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepState {
    pub phase: Phase,
    /// Launch id. Monotonic for the life of the run.
    pub epoch: u32,
    /// Attempts since the step was last reopened. Counts toward `max_attempts`.
    pub tries: u32,
    pub rounds: u32,
    pub consented: bool,
    pub name: Option<String>,
    pub session_id: Option<String>,
    pub terminal: Option<String>,
}

/// What `apply` did with an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Changed,
    /// An observation that no longer matches the state (late, duplicate, old epoch).
    Stale(String),
}

/// What the lead may do next. Computed, never remembered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Run a lead step yourself, then `taith done <step>`.
    DoYourself(String),
    /// `taith spawn <step>`.
    Spawn(String),
    /// A worker is running: `taith wait`.
    Wait(String),
    AskPerson { step: String, why: String },
}

#[derive(Debug, Clone)]
pub struct Run {
    pub book: Playbook,
    pub steps: BTreeMap<String, StepState>,
    pub journal: Vec<Event>,
    pub stale: Vec<String>,
}

impl Run {
    pub fn new(book: Playbook) -> Self {
        let steps = book
            .steps
            .iter()
            .map(|s| {
                let st = StepState {
                    phase: Phase::Pending,
                    epoch: 0,
                    tries: 0,
                    rounds: 0,
                    consented: false,
                    name: None,
                    session_id: None,
                    terminal: None,
                };
                (s.id.clone(), st)
            })
            .collect();
        Run { book, steps, journal: Vec::new(), stale: Vec::new() }
    }

    /// Rebuild a run from its journal. Commands were valid when written and the fold is
    /// deterministic, so a refusal here means the journal was edited or the playbook changed.
    pub fn replay(book: Playbook, journal: &[Event]) -> Result<Self, String> {
        let mut run = Run::new(book);
        for (i, e) in journal.iter().enumerate() {
            run.apply(e.clone()).map_err(|err| format!("journal line {}: {err}", i + 1))?;
        }
        Ok(run)
    }

    pub fn state(&self, id: &str) -> &StepState {
        &self.steps[id]
    }

    pub fn phase(&self, id: &str) -> &Phase {
        &self.steps[id].phase
    }

    pub fn settled(&self, id: &str) -> bool {
        matches!(self.steps[id].phase, Phase::Done | Phase::Skipped)
    }

    fn ready(&self, step: &Step) -> bool {
        step.after.iter().all(|d| self.settled(d))
    }

    fn missing(&self, step: &Step) -> Vec<String> {
        step.after.iter().filter(|d| !self.settled(d)).cloned().collect()
    }

    /// The epoch the next launch of `id` will use.
    pub fn next_epoch(&self, id: &str) -> u32 {
        self.steps[id].epoch + 1
    }

    /// Check that `id` may start now. The error is what the lead reads.
    pub fn can_start(&self, id: &str) -> Result<(), String> {
        let step = self.book.step(id).ok_or(format!("no step {id} in playbook {}", self.book.name))?;
        let cur = &self.steps[id];
        if !self.ready(step) {
            return Err(format!(
                "{id} needs {} first (or `taith skip <step> --reason \"...\"`)",
                self.missing(step).join(", ")
            ));
        }
        match cur.phase {
            Phase::Pending | Phase::Failed(_) => {}
            ref p => return Err(format!("{id} is {}, not startable", describe(p))),
        }
        if cur.tries >= step.max_attempts() {
            return Err(format!(
                "{id} failed {} times: ask the person (retry with a new brief: `taith rewind {id} --reason`)",
                cur.tries
            ));
        }
        if step.gate == Some(Gate::Consent) && !cur.consented {
            return Err(format!("{id} needs the person's consent first: ask, then `taith approve {id}`"));
        }
        Ok(())
    }

    pub fn apply(&mut self, event: Event) -> Result<Applied, String> {
        let id = event.step().to_string();
        let step = self.book.step(&id).ok_or(format!("no step {id}"))?.clone();
        let cur = self.steps[&id].clone();
        let mut next = cur.clone();
        let mut applied = Applied::Changed;

        match &event {
            Event::Began { epoch, .. } => {
                if step.run != RunMode::Lead {
                    return Err(format!("{id} is run by a worker: `taith spawn {id}`"));
                }
                self.can_start(&id)?;
                check_epoch(&id, *epoch, cur.epoch + 1)?;
                next.phase = Phase::Running;
                next.epoch = *epoch;
                next.tries += 1;
            }
            Event::SpawnIntent { epoch, name, session_id, .. } => {
                if step.run == RunMode::Lead {
                    return Err(format!("{id} is the lead's own step: do it, then `taith done {id}`"));
                }
                self.can_start(&id)?;
                check_epoch(&id, *epoch, cur.epoch + 1)?;
                next.phase = Phase::Spawning;
                next.epoch = *epoch;
                next.tries += 1;
                next.name = Some(name.clone());
                next.session_id = Some(session_id.clone());
                next.terminal = None;
            }
            Event::Spawned { epoch, terminal, .. } => {
                let fresh = cur.phase == Phase::Spawning && *epoch == cur.epoch;
                let resumed = cur.phase == Phase::Running && *epoch == cur.epoch;
                if !(fresh || resumed) {
                    return Err(format!("{id}: no launch {epoch} is pending"));
                }
                next.phase = Phase::Running;
                next.terminal = Some(terminal.clone());
            }
            Event::SpawnAborted { epoch, .. } => {
                if !(cur.phase == Phase::Spawning && *epoch == cur.epoch) {
                    return Err(format!("{id}: no launch {epoch} is pending"));
                }
                // The launch never ran: give the try back.
                next.phase = Phase::Pending;
                next.tries = cur.tries.saturating_sub(1);
            }
            Event::Finished { epoch, outcome, .. } => {
                let live = matches!(cur.phase, Phase::Running | Phase::Spawning);
                if *epoch != cur.epoch || !live {
                    applied = Applied::Stale(format!(
                        "{id} epoch {epoch} finished {outcome:?}, but the step is {} at epoch {}",
                        describe(&cur.phase),
                        cur.epoch
                    ));
                } else {
                    next.phase = match outcome {
                        Outcome::Blocked { question } => Phase::Blocked(question.clone()),
                        Outcome::Failed { reason } => Phase::Failed(reason.clone()),
                        Outcome::Done if step.gate == Some(Gate::Signoff) => Phase::AwaitingSignoff,
                        Outcome::Done => Phase::Done,
                        Outcome::Issues => {
                            next.rounds += 1;
                            match (&step.on_issues, step.max_rounds) {
                                // Cap reached: settle, and carry the open findings into the PR.
                                (_, Some(max)) if next.rounds >= max => Phase::Done,
                                (Some(back), _) => {
                                    let back = back.clone();
                                    self.reopen(&back);
                                    next.tries = 0;
                                    Phase::Pending
                                }
                                (None, _) => Phase::Done,
                            }
                        }
                    };
                }
            }
            Event::Answered { epoch, .. } => {
                if !matches!(cur.phase, Phase::Blocked(_)) || *epoch != cur.epoch {
                    return Err(format!("{id} has no open question"));
                }
                next.phase = Phase::Running;
            }
            Event::Approved { .. } => match (step.gate, &cur.phase) {
                (Some(Gate::Signoff), Phase::AwaitingSignoff) => next.phase = Phase::Done,
                (Some(Gate::Consent), Phase::Pending) => next.consented = true,
                (Some(Gate::Consent), _) => return Err(format!("{id} already started")),
                (Some(Gate::Signoff), p) => {
                    return Err(format!("{id} is {}, nothing to sign off yet", describe(p)));
                }
                (None, _) => return Err(format!("{id} has no gate")),
            },
            Event::Skipped { reason, .. } => {
                if reason.trim().is_empty() {
                    return Err("a skip needs a reason".into());
                }
                if self.settled(&id) {
                    return Err(format!("{id} is already settled"));
                }
                if matches!(cur.phase, Phase::Running | Phase::Spawning) {
                    return Err(format!("{id} is running: `taith rewind {id}` stops it first"));
                }
                next.phase = Phase::Skipped;
            }
            Event::Rewound { reason, .. } => {
                if reason.trim().is_empty() {
                    return Err("a rewind needs a reason".into());
                }
                for d in self.downstream(&id) {
                    self.reopen(&d);
                }
                next.phase = Phase::Pending;
                next.tries = 0;
                next.consented = false;
                next.terminal = None;
            }
        }

        if let Applied::Stale(why) = &applied {
            self.stale.push(why.clone());
        } else {
            self.steps.insert(id, next);
        }
        self.journal.push(event);
        Ok(applied)
    }

    fn reopen(&mut self, id: &str) {
        let s = self.steps.get_mut(id).expect("validated id");
        s.phase = Phase::Pending;
        s.tries = 0;
        s.consented = false;
        s.terminal = None;
    }

    fn downstream(&self, id: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut frontier = vec![id.to_string()];
        while let Some(cur) = frontier.pop() {
            for s in &self.book.steps {
                if s.after.contains(&cur) && !out.contains(&s.id) {
                    out.push(s.id.clone());
                    frontier.push(s.id.clone());
                }
            }
        }
        out
    }

    /// Steps with a live worker (for reconcile and for `taith wait`).
    pub fn live(&self) -> Vec<String> {
        self.book
            .steps
            .iter()
            .filter(|s| s.run != RunMode::Lead)
            .filter(|s| matches!(self.steps[&s.id].phase, Phase::Running | Phase::Spawning))
            .map(|s| s.id.clone())
            .collect()
    }

    pub fn next(&self) -> Vec<Action> {
        let mut acts = Vec::new();
        for s in &self.book.steps {
            let st = &self.steps[&s.id];
            let start = |acts: &mut Vec<Action>| {
                if s.gate == Some(Gate::Consent) && !st.consented {
                    acts.push(Action::AskPerson { step: s.id.clone(), why: "consent".into() });
                } else if s.run == RunMode::Lead {
                    acts.push(Action::DoYourself(s.id.clone()));
                } else {
                    acts.push(Action::Spawn(s.id.clone()));
                }
            };
            match &st.phase {
                Phase::Pending if self.ready(s) => start(&mut acts),
                Phase::Failed(_) if st.tries < s.max_attempts() => start(&mut acts),
                Phase::Failed(why) => acts.push(Action::AskPerson {
                    step: s.id.clone(),
                    why: format!("failed {} times, last: {why}", st.tries),
                }),
                Phase::Blocked(q) => acts.push(Action::AskPerson { step: s.id.clone(), why: q.clone() }),
                Phase::AwaitingSignoff => {
                    acts.push(Action::AskPerson { step: s.id.clone(), why: "sign off".into() })
                }
                Phase::Running | Phase::Spawning if s.run != RunMode::Lead => {
                    acts.push(Action::Wait(s.id.clone()))
                }
                Phase::Running => acts.push(Action::DoYourself(s.id.clone())),
                _ => {}
            }
        }
        acts
    }

    pub fn finished(&self) -> bool {
        self.book.steps.iter().all(|s| self.settled(&s.id))
    }
}

fn check_epoch(id: &str, got: u32, want: u32) -> Result<(), String> {
    if got != want {
        return Err(format!("{id}: launch {got} is out of order (expected {want})"));
    }
    Ok(())
}

pub fn describe(p: &Phase) -> String {
    match p {
        Phase::Pending => "pending".into(),
        Phase::Spawning => "starting".into(),
        Phase::Running => "running".into(),
        Phase::Blocked(q) => format!("blocked ({q})"),
        Phase::AwaitingSignoff => "waiting for sign-off".into(),
        Phase::Done => "done".into(),
        Phase::Skipped => "skipped".into(),
        Phase::Failed(r) => format!("failed ({r})"),
    }
}

pub fn describe_action(a: &Action) -> String {
    match a {
        Action::DoYourself(s) => format!("do `{s}` yourself, then `taith done {s}`"),
        Action::Spawn(s) => format!("`taith spawn {s}`"),
        Action::Wait(s) => format!("{s} is running: `taith wait`"),
        Action::AskPerson { step, why } if why == "consent" => {
            format!("ask the person before `{step}`, then `taith approve {step}`")
        }
        Action::AskPerson { step, why } if why == "sign off" => {
            format!("ask the person to sign off `{step}`, then `taith approve {step}`")
        }
        Action::AskPerson { step, why } => {
            format!("ask the person about `{step}`: {why} (then `taith answer {step} \"...\"`)")
        }
    }
}
