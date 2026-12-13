//! Proof of concept for path C: the core of a taith supervisor.
//!
//! A playbook is data (`playbooks/*.toml`). A run is a journal of events.
//! State is a pure fold over the journal, so a crashed supervisor restarts by
//! replaying it. `apply` refuses illegal events with a reason, which is the
//! "loud deviation instead of silent drift" property. Nothing here talks to
//! hc or Claude Code: that edge is where the real cost of path C lives.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
pub struct Playbook {
    pub name: String,
    #[serde(rename = "step")]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Step {
    pub id: String,
    pub role: String,
    pub mode: Mode,
    #[serde(default)]
    pub after: Vec<String>,
    pub produces: Option<String>,
    pub gate: Option<Gate>,
    pub max_rounds: Option<u32>,
    /// On an `issues` outcome, reopen this step and run this one again.
    pub on_issues: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Inline,
    Headless,
    Interactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gate {
    /// The person signs off on the artifact (design).
    Signoff,
    /// The person consents to an outward action (opening the PR).
    Consent,
}

/// One journal line. Workers never write these: the supervisor writes them
/// after observing hc events, process exits or the person's commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum Event {
    Spawned { step: String },
    Finished { step: String, outcome: Outcome },
    Answered { step: String },
    Approved { step: String },
    Skipped { step: String, reason: String },
    Rewound { step: String, reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Issues,
    Blocked { question: String },
    /// Exited without a valid artifact, crashed, or stalled past its deadline.
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Pending,
    Running,
    Blocked(String),
    AwaitingPerson,
    Done,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepState {
    pub phase: Phase,
    pub attempts: u32,
    pub rounds: u32,
}

/// What the supervisor may do next. A real supervisor turns `Spawn` into an hc
/// launch and `AskPerson` into a notification and a question in the inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Spawn(String),
    AskPerson { step: String, why: String },
}

pub const MAX_ATTEMPTS: u32 = 2;

#[derive(Debug, Clone)]
pub struct Run {
    pub book: Playbook,
    pub steps: BTreeMap<String, StepState>,
    pub journal: Vec<Event>,
}

impl Playbook {
    pub fn parse(text: &str) -> Result<Self, String> {
        let book: Playbook = toml::from_str(text).map_err(|e| e.to_string())?;
        for s in &book.steps {
            for dep in s.after.iter().chain(s.on_issues.iter()) {
                if !book.steps.iter().any(|t| &t.id == dep) {
                    return Err(format!("step {} names unknown step {dep}", s.id));
                }
            }
        }
        Ok(book)
    }

    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }
}

impl Run {
    pub fn new(book: Playbook) -> Self {
        let steps = book
            .steps
            .iter()
            .map(|s| (s.id.clone(), StepState { phase: Phase::Pending, attempts: 0, rounds: 0 }))
            .collect();
        Run { book, steps, journal: Vec::new() }
    }

    /// Rebuild a run from its journal, as a restarted supervisor does.
    pub fn replay(book: Playbook, journal: &[Event]) -> Result<Self, String> {
        let mut run = Run::new(book);
        for e in journal {
            run.apply(e.clone())?;
        }
        Ok(run)
    }

    pub fn phase(&self, id: &str) -> &Phase {
        &self.steps[id].phase
    }

    fn settled(&self, id: &str) -> bool {
        matches!(self.steps[id].phase, Phase::Done | Phase::Skipped)
    }

    fn ready(&self, step: &Step) -> bool {
        step.after.iter().all(|d| self.settled(d))
    }

    /// Validate an event against the playbook, then record it.
    pub fn apply(&mut self, event: Event) -> Result<(), String> {
        let id = match &event {
            Event::Spawned { step }
            | Event::Finished { step, .. }
            | Event::Answered { step }
            | Event::Approved { step }
            | Event::Skipped { step, .. }
            | Event::Rewound { step, .. } => step.clone(),
        };
        let step = self.book.step(&id).ok_or(format!("no step {id}"))?.clone();
        let cur = self.steps[&id].clone();
        let mut next = cur.clone();

        match &event {
            Event::Spawned { .. } => {
                if !self.ready(&step) {
                    let missing: Vec<_> = step.after.iter().filter(|d| !self.settled(d)).cloned().collect();
                    return Err(format!("{id} needs {} first (or `taith skip <step> --reason`)", missing.join(", ")));
                }
                if cur.phase != Phase::Pending && cur.phase != Phase::Failed {
                    return Err(format!("{id} is {:?}, not startable", cur.phase));
                }
                if cur.attempts >= MAX_ATTEMPTS {
                    return Err(format!("{id} failed {MAX_ATTEMPTS} times: the person decides"));
                }
                next.phase = Phase::Running;
                next.attempts += 1;
            }
            Event::Finished { outcome, .. } => {
                if cur.phase != Phase::Running {
                    return Err(format!("{id} is not running"));
                }
                next.phase = match outcome {
                    Outcome::Blocked { question } => Phase::Blocked(question.clone()),
                    Outcome::Failed { .. } => Phase::Failed,
                    Outcome::Done if step.gate.is_some() => Phase::AwaitingPerson,
                    Outcome::Done => Phase::Done,
                    Outcome::Issues => {
                        next.rounds += 1;
                        match (&step.on_issues, step.max_rounds) {
                            // Cap reached: carry the open findings forward.
                            (_, Some(max)) if next.rounds >= max => Phase::Done,
                            (Some(back), _) => {
                                self.reopen(back);
                                next.attempts = 0;
                                Phase::Pending
                            }
                            (None, _) => Phase::Done,
                        }
                    }
                };
            }
            Event::Answered { .. } => {
                if !matches!(cur.phase, Phase::Blocked(_)) {
                    return Err(format!("{id} has no open question"));
                }
                next.phase = Phase::Running; // resumed with the answer
            }
            Event::Approved { .. } => {
                if cur.phase != Phase::AwaitingPerson {
                    return Err(format!("{id} is not waiting for the person"));
                }
                next.phase = Phase::Done;
            }
            Event::Skipped { reason, .. } => {
                if reason.trim().is_empty() {
                    return Err("a skip needs a reason".into());
                }
                if self.settled(&id) {
                    return Err(format!("{id} is already settled"));
                }
                next.phase = Phase::Skipped;
            }
            Event::Rewound { .. } => {
                // Reopen this step and everything downstream of it.
                for d in self.downstream(&id) {
                    self.reopen(&d);
                }
                next = StepState { phase: Phase::Pending, attempts: 0, rounds: cur.rounds };
            }
        }
        self.steps.insert(id, next);
        self.journal.push(event);
        Ok(())
    }

    fn reopen(&mut self, id: &str) {
        let s = self.steps.get_mut(id).expect("validated id");
        s.phase = Phase::Pending;
        s.attempts = 0;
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

    /// The legal next actions. No model turn is needed to compute these.
    pub fn next(&self) -> Vec<Action> {
        let mut acts = Vec::new();
        for s in &self.book.steps {
            let st = &self.steps[&s.id];
            match &st.phase {
                Phase::Pending if self.ready(s) => acts.push(Action::Spawn(s.id.clone())),
                Phase::Failed if st.attempts < MAX_ATTEMPTS => acts.push(Action::Spawn(s.id.clone())),
                Phase::Failed => acts.push(Action::AskPerson { step: s.id.clone(), why: "failed twice".into() }),
                Phase::Blocked(q) => acts.push(Action::AskPerson { step: s.id.clone(), why: q.clone() }),
                Phase::AwaitingPerson => {
                    let why = match s.gate {
                        Some(Gate::Signoff) => "sign off",
                        _ => "consent",
                    };
                    acts.push(Action::AskPerson { step: s.id.clone(), why: why.into() })
                }
                _ => {}
            }
        }
        acts
    }

    pub fn finished(&self) -> bool {
        self.book.steps.iter().all(|s| self.settled(&s.id))
    }
}
