//! The run folder: `.planning/<feature>/run/`.
//!
//! - `playbook.toml`: a copy taken at `taith start`, so a plugin update mid-run can't
//!   change the rules of a run already under way.
//! - `meta.json`: feature, run id, the lead's hc terminal.
//! - `journal.jsonl`: one event per line. The only state.
//!
//! Every change goes through `transact`, which takes an exclusive lock on the journal,
//! replays it, lets the caller validate and append, then fsyncs. The lead's CLI calls and
//! the workers' hooks are separate processes that can race; the lock serialises them.

use crate::machine::{Applied, Event, Run};
use crate::playbook::Playbook;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Meta {
    pub run_id: String,
    pub feature: String,
    /// The hc terminal the lead runs in, if any. Workers are its children.
    pub lead_terminal: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Line {
    pub ts: u64,
    /// Which process wrote it: `cli`, `hook:<name>`, `reconcile`.
    pub by: String,
    #[serde(flatten)]
    pub event: Event,
}

pub struct RunDir {
    pub root: PathBuf,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl RunDir {
    pub fn at(planning: &Path) -> Self {
        RunDir { root: planning.join("run") }
    }

    /// The feature's `.planning/<feature>/` folder, where artifacts live.
    pub fn planning(&self) -> &Path {
        self.root.parent().expect("run dir has a parent")
    }

    pub fn journal_path(&self) -> PathBuf {
        self.root.join("journal.jsonl")
    }

    pub fn exists(&self) -> bool {
        self.journal_path().exists()
    }

    pub fn create(&self, playbook_text: &str, meta: &Meta) -> Result<(), String> {
        if self.exists() {
            return Err(format!("a run already exists in {}", self.root.display()));
        }
        Playbook::parse(playbook_text)?;
        fs::create_dir_all(&self.root).map_err(io)?;
        fs::write(self.root.join("playbook.toml"), playbook_text).map_err(io)?;
        let meta_json = serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?;
        fs::write(self.root.join("meta.json"), meta_json).map_err(io)?;
        File::create(self.journal_path()).map_err(io)?;
        Ok(())
    }

    pub fn meta(&self) -> Result<Meta, String> {
        let text = fs::read_to_string(self.root.join("meta.json")).map_err(io)?;
        serde_json::from_str(&text).map_err(|e| format!("meta.json: {e}"))
    }

    pub fn write_meta(&self, meta: &Meta) -> Result<(), String> {
        let tmp = self.root.join("meta.json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(meta).map_err(|e| e.to_string())?).map_err(io)?;
        fs::rename(tmp, self.root.join("meta.json")).map_err(io)
    }

    pub fn playbook(&self) -> Result<Playbook, String> {
        Playbook::parse(&fs::read_to_string(self.root.join("playbook.toml")).map_err(io)?)
    }

    /// Read-only view. Takes no lock: a reader may miss a line being written, never more.
    pub fn load(&self) -> Result<Run, String> {
        let mut f = File::open(self.journal_path()).map_err(io)?;
        let mut text = String::new();
        f.read_to_string(&mut text).map_err(io)?;
        Run::replay(self.playbook()?, &parse_lines(&text)?)
    }

    /// Lock, replay, let `f` decide what to append (validated through `Run::apply`), write.
    /// Returns what `f` returned plus the run after the change.
    pub fn transact<T>(
        &self,
        by: &str,
        f: impl FnOnce(&Run) -> Result<(Vec<Event>, T), String>,
    ) -> Result<(T, Run, Vec<Applied>), String> {
        let mut file = OpenOptions::new().read(true).append(true).open(self.journal_path()).map_err(io)?;
        file.lock().map_err(io)?;
        let result = (|| {
            let mut text = String::new();
            file.read_to_string(&mut text).map_err(io)?;
            let mut run = Run::replay(self.playbook()?, &parse_lines(&text)?)?;
            let (events, out) = f(&run)?;
            let mut applied = Vec::new();
            let mut buf = String::new();
            // Validate everything before writing anything: a refused command writes nothing.
            for e in events {
                applied.push(run.apply(e.clone())?);
                let line = Line { ts: now(), by: by.to_string(), event: e };
                buf.push_str(&serde_json::to_string(&line).map_err(|e| e.to_string())?);
                buf.push('\n');
            }
            if !text.is_empty() && !text.ends_with('\n') {
                // A torn line from a crashed writer: seal it so ours starts on a fresh line.
                buf.insert(0, '\n');
            }
            file.write_all(buf.as_bytes()).map_err(io)?;
            file.sync_data().map_err(io)?;
            Ok((out, run, applied))
        })();
        let _ = file.unlock();
        result
    }
}

/// Parse journal text. A torn line (a writer died mid-write, so the JSON stops early) is
/// dropped with a warning. Any other bad line is an error, because guessing would corrupt
/// the run.
pub fn parse_lines(text: &str) -> Result<Vec<Event>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.split('\n').enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<serde_json::Value>(raw) {
            Err(e) if e.is_eof() => {
                eprintln!("taith: ignoring torn journal line {} (a writer was interrupted)", i + 1);
                continue;
            }
            Err(e) => return Err(format!("journal line {}: {e}", i + 1)),
            Ok(_) => {}
        }
        let line: Line = serde_json::from_str(raw).map_err(|e| format!("journal line {}: {e}", i + 1))?;
        out.push(line.event);
    }
    Ok(out)
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}
