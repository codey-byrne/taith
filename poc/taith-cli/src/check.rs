//! Artifact validators. A worker never has to *say* it is done: code reads what it wrote.

use crate::machine::Outcome;
use crate::playbook::Check;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Settled(Outcome),
    /// Nothing valid yet. The message says exactly what line is expected.
    NotYet(String),
}

pub fn check(kind: Check, path: &Path) -> Verdict {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => {
            let want = match kind {
                Check::Exists => String::new(),
                Check::Report => ", and line 1 must be `STATUS: DONE`, `STATUS: ISSUES` or `STATUS: BLOCKED: <question>`".into(),
                Check::Accepted => ", with a `Status: accepted` line once the person agrees".into(),
            };
            return Verdict::NotYet(format!("{} does not exist yet{want}", path.display()));
        }
    };
    match kind {
        Check::Exists if text.trim().is_empty() => Verdict::NotYet(format!("{} is empty", path.display())),
        Check::Exists => Verdict::Settled(Outcome::Done),
        Check::Report => report(&text, path),
        Check::Accepted => {
            if text.lines().any(|l| l.trim() == "Status: accepted") {
                Verdict::Settled(Outcome::Done)
            } else {
                Verdict::NotYet(format!("{} has no `Status: accepted` line", path.display()))
            }
        }
    }
}

fn report(text: &str, path: &Path) -> Verdict {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let expected = format!(
        "line 1 of {} must be `STATUS: DONE`, `STATUS: ISSUES` or `STATUS: BLOCKED: <question>`",
        path.display()
    );
    let Some(rest) = first.strip_prefix("STATUS:") else {
        return Verdict::NotYet(expected);
    };
    let rest = rest.trim();
    match rest {
        "DONE" => Verdict::Settled(Outcome::Done),
        "ISSUES" => Verdict::Settled(Outcome::Issues),
        _ => match rest.strip_prefix("BLOCKED:") {
            Some(q) if !q.trim().is_empty() => {
                Verdict::Settled(Outcome::Blocked { question: q.trim().to_string() })
            }
            _ => Verdict::NotYet(expected),
        },
    }
}
