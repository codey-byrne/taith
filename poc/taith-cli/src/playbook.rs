//! A playbook is data: steps, who runs them, what they must produce, gates and caps.

use serde::Deserialize;

/// The playbook schema this binary understands. A plugin that ships a newer
/// playbook than the installed binary is refused, not half-read.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playbook {
    pub name: String,
    pub version: u32,
    #[serde(rename = "step")]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub run: RunMode,
    /// The taith skill a spawned worker starts with (`/taith:<skill>`).
    pub skill: Option<String>,
    #[serde(default)]
    pub after: Vec<String>,
    /// Artifact path, relative to the run folder.
    pub produces: Option<String>,
    pub check: Option<Check>,
    pub gate: Option<Gate>,
    pub max_rounds: Option<u32>,
    /// On an `issues` outcome, reopen this step, then run this one again.
    pub on_issues: Option<String>,
    pub max_attempts: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// The lead does it in its own session, then calls `taith done <step>`.
    Lead,
    /// `claude -p` in an hc terminal. The process exit is the signal.
    Headless,
    /// `claude` in an hc terminal. Its Stop hook records the outcome.
    Interactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    /// The file exists and is not empty.
    Exists,
    /// Line 1 is `STATUS: DONE | ISSUES | BLOCKED: <question>`.
    Report,
    /// A line `Status: accepted` (design, outline).
    Accepted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gate {
    /// The person signs off the artifact after the step produced it.
    Signoff,
    /// The person consents before the step starts (an outward action).
    Consent,
}

pub const DEFAULT_MAX_ATTEMPTS: u32 = 2;

impl Playbook {
    pub fn parse(text: &str) -> Result<Self, String> {
        let book: Playbook = toml::from_str(text).map_err(|e| format!("playbook: {e}"))?;
        if book.version != SCHEMA_VERSION {
            return Err(format!(
                "playbook {} is schema v{}, this taith understands v{SCHEMA_VERSION}: update the binary",
                book.name, book.version
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for s in &book.steps {
            if !seen.insert(&s.id) {
                return Err(format!("step {} is defined twice", s.id));
            }
            for dep in s.after.iter().chain(s.on_issues.iter()) {
                if !book.steps.iter().any(|t| &t.id == dep) {
                    return Err(format!("step {} names unknown step {dep}", s.id));
                }
            }
            if s.run != RunMode::Lead && s.skill.is_none() {
                return Err(format!("step {} is spawned but names no skill", s.id));
            }
            if s.produces.is_some() != s.check.is_some() {
                return Err(format!("step {}: produces and check go together", s.id));
            }
        }
        // `after` must be acyclic, or `next` can never offer some steps.
        let mut done: Vec<&str> = Vec::new();
        while done.len() < book.steps.len() {
            let before = done.len();
            for s in &book.steps {
                if !done.contains(&s.id.as_str()) && s.after.iter().all(|d| done.contains(&d.as_str())) {
                    done.push(&s.id);
                }
            }
            if done.len() == before {
                return Err("the steps' `after` lists form a cycle".into());
            }
        }
        Ok(book)
    }

    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }
}

impl Step {
    pub fn max_attempts(&self) -> u32 {
        self.max_attempts.unwrap_or(DEFAULT_MAX_ATTEMPTS)
    }
}
