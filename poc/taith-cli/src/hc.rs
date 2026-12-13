//! hc over its JSON-RPC protocol: spawn `hc connect`, write one request per line, read one
//! message per line. herdr-app does the same (`src/hc.rs`); nothing links herdr-core.
//!
//! UNTESTED AGAINST A REAL CORE. Method and parameter names come from
//! `schema/hc.openrpc.json` as summarised in direction-study/ambitious-substrate.md. Result
//! and event shapes are read tolerantly (several field names tried) because they were not
//! seen on the wire. The fake below is what the tests use.

use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HcError {
    /// hc's stable `data.kind` (`not_found`, `conflict`, `unavailable`), or `transport`.
    pub kind: String,
    pub message: String,
}

impl std::fmt::Display for HcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "hc {}: {}", self.kind, self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermState {
    Running,
    Finished { code: Option<i32> },
    /// The core lost the process (its holder died).
    Lost,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermInfo {
    pub address: String,
    pub name: Option<String>,
    pub labels: Vec<String>,
    pub state: TermState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunSpec {
    pub argv: Vec<String>,
    pub cwd: String,
    pub name: String,
    pub labels: Vec<String>,
    pub env: Vec<(String, String)>,
    pub parent: Option<String>,
    pub outlive_parent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HcEvent {
    Finished { terminal: String, code: Option<i32> },
    Lost { terminal: String },
    /// OSC 7501 status from an interactive Claude: idle, working, blocked.
    Status { terminal: String, state: String },
    Turn { terminal: String },
    /// The subscriber fell behind: take a fresh snapshot.
    Missed,
    Other,
}

pub trait Hc {
    fn run(&mut self, spec: &RunSpec) -> Result<String, HcError>;
    fn list(&mut self, label: &str) -> Result<Vec<TermInfo>, HcError>;
    fn send(&mut self, terminal: &str, text: &str) -> Result<(), HcError>;
    fn kill(&mut self, terminal: &str) -> Result<(), HcError>;
    fn subscribe(&mut self, label: &str) -> Result<(), HcError>;
    /// `Ok(None)` on timeout.
    fn next_event(&mut self, timeout: Duration) -> Result<Option<HcEvent>, HcError>;
}

// ---------------------------------------------------------------- the real client

pub struct HcProc {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
    pending_events: VecDeque<Value>,
    next_id: u64,
}

/// The protocol generation this client speaks. A different one is refused, not guessed at.
pub const HC_GENERATION: u64 = 1;

impl HcProc {
    pub fn connect() -> Result<Self, HcError> {
        let hc = std::env::var("TAITH_HC").unwrap_or_else(|_| "hc".into());
        let mut child = Command::new(hc)
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| HcError { kind: "unavailable".into(), message: format!("cannot start `hc connect`: {e}") })?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut hc = HcProc { child, stdin, rx, pending_events: VecDeque::new(), next_id: 1 };
        let hello = hc.call("hello", json!({ "client": "taith" }))?;
        if let Some(g) = hello.get("generation").and_then(Value::as_u64) {
            if g != HC_GENERATION {
                return Err(HcError {
                    kind: "unavailable".into(),
                    message: format!("hc speaks protocol generation {g}, taith speaks {HC_GENERATION}"),
                });
            }
        }
        Ok(hc)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, HcError> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        writeln!(self.stdin, "{req}").map_err(transport)?;
        self.stdin.flush().map_err(transport)?;
        loop {
            let line = self
                .rx
                .recv_timeout(Duration::from_secs(30))
                .map_err(|e| HcError { kind: "transport".into(), message: format!("{method}: {e}") })?;
            let msg: Value = serde_json::from_str(&line).map_err(|e| HcError {
                kind: "transport".into(),
                message: format!("bad message from hc: {e}"),
            })?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    return Err(HcError {
                        kind: err.pointer("/data/kind").and_then(Value::as_str).unwrap_or("error").into(),
                        message: err.get("message").and_then(Value::as_str).unwrap_or("").into(),
                    });
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            if msg.get("id").is_none() {
                self.pending_events.push_back(msg);
            }
        }
    }
}

impl Drop for HcProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn transport(e: std::io::Error) -> HcError {
    HcError { kind: "transport".into(), message: e.to_string() }
}

fn str_field<'a>(v: &'a Value, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|n| v.get(*n).and_then(Value::as_str))
}

fn term_info(v: &Value) -> Option<TermInfo> {
    let address = str_field(v, &["address", "terminal", "id"])?.to_string();
    let labels = v
        .get("labels")
        .map(|l| match l {
            Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            Value::Object(o) => o.iter().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect(),
            _ => Vec::new(),
        })
        .unwrap_or_default();
    let state = match str_field(v, &["state"]) {
        Some("finished") | Some("exited") => {
            TermState::Finished { code: v.get("exit_code").and_then(Value::as_i64).map(|c| c as i32) }
        }
        Some("lost") => TermState::Lost,
        _ => TermState::Running,
    };
    Some(TermInfo { address, name: str_field(v, &["name"]).map(String::from), labels, state })
}

fn event(v: &Value) -> HcEvent {
    let p = v.get("params").unwrap_or(v);
    let kind = str_field(p, &["kind", "type", "event"]).unwrap_or("");
    let term = str_field(p, &["terminal", "address"]).unwrap_or("").to_string();
    match kind {
        "finished" => HcEvent::Finished {
            terminal: term,
            code: p.get("exit_code").and_then(Value::as_i64).map(|c| c as i32),
        },
        "lost" => HcEvent::Lost { terminal: term },
        "status" => HcEvent::Status {
            terminal: term,
            state: str_field(p, &["state", "status"]).unwrap_or("").into(),
        },
        "turn" => HcEvent::Turn { terminal: term },
        "missed" => HcEvent::Missed,
        _ => HcEvent::Other,
    }
}

impl Hc for HcProc {
    fn run(&mut self, s: &RunSpec) -> Result<String, HcError> {
        let env: serde_json::Map<String, Value> =
            s.env.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
        let mut p = json!({
            "argv": s.argv, "cwd": s.cwd, "name": s.name, "labels": s.labels, "env": env,
            "outlive_parent": s.outlive_parent,
        });
        match &s.parent {
            Some(parent) => p["parent"] = json!(parent),
            None => p["no_parent"] = json!(true),
        }
        let r = self.call("terminal.run", p)?;
        str_field(&r, &["address", "terminal", "id"])
            .map(String::from)
            .or_else(|| r.as_str().map(String::from))
            .ok_or(HcError { kind: "transport".into(), message: format!("terminal.run returned {r}") })
    }

    fn list(&mut self, label: &str) -> Result<Vec<TermInfo>, HcError> {
        let r = self.call("terminal.list", json!({ "labels": [label] }))?;
        let arr = r.get("terminals").unwrap_or(&r).as_array().cloned().unwrap_or_default();
        Ok(arr.iter().filter_map(term_info).collect())
    }

    fn send(&mut self, terminal: &str, text: &str) -> Result<(), HcError> {
        self.call("terminal.send", json!({ "terminal": terminal, "text": text, "if": "idle", "wait": true }))
            .map(|_| ())
    }

    fn kill(&mut self, terminal: &str) -> Result<(), HcError> {
        self.call("terminal.kill", json!({ "terminal": terminal })).map(|_| ())
    }

    fn subscribe(&mut self, label: &str) -> Result<(), HcError> {
        self.call("events.subscribe", json!({ "labels": [label] })).map(|_| ())
    }

    fn next_event(&mut self, timeout: Duration) -> Result<Option<HcEvent>, HcError> {
        if let Some(v) = self.pending_events.pop_front() {
            return Ok(Some(event(&v)));
        }
        match self.rx.recv_timeout(timeout) {
            Ok(line) => Ok(serde_json::from_str::<Value>(&line).ok().map(|v| event(&v))),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                Err(HcError { kind: "transport".into(), message: "hc connect exited".into() })
            }
        }
    }
}

// ---------------------------------------------------------------- the fake, for tests

#[derive(Default)]
pub struct FakeHc {
    pub terms: Vec<TermInfo>,
    pub events: VecDeque<HcEvent>,
    pub sent: Vec<(String, String)>,
    pub killed: Vec<String>,
    pub runs: Vec<RunSpec>,
    /// Fail the next `run` with this error kind (`conflict`, `unavailable`).
    pub fail_next_run: Option<String>,
    counter: u32,
}

impl FakeHc {
    pub fn finish(&mut self, terminal: &str, code: i32) {
        for t in &mut self.terms {
            if t.address == terminal {
                t.state = TermState::Finished { code: Some(code) };
            }
        }
        self.events.push_back(HcEvent::Finished { terminal: terminal.into(), code: Some(code) });
    }

    pub fn lose(&mut self, terminal: &str) {
        self.terms.retain(|t| t.address != terminal);
        self.events.push_back(HcEvent::Lost { terminal: terminal.into() });
    }
}

impl Hc for FakeHc {
    fn run(&mut self, s: &RunSpec) -> Result<String, HcError> {
        if let Some(kind) = self.fail_next_run.take() {
            return Err(HcError { kind, message: "injected".into() });
        }
        let live_same_name = self
            .terms
            .iter()
            .any(|t| t.name.as_deref() == Some(s.name.as_str()) && t.state == TermState::Running);
        if live_same_name {
            return Err(HcError { kind: "conflict".into(), message: format!("name {} is taken", s.name) });
        }
        self.counter += 1;
        let address = format!("t{}", self.counter);
        self.terms.push(TermInfo {
            address: address.clone(),
            name: Some(s.name.clone()),
            labels: s.labels.clone(),
            state: TermState::Running,
        });
        self.runs.push(s.clone());
        Ok(address)
    }

    fn list(&mut self, label: &str) -> Result<Vec<TermInfo>, HcError> {
        Ok(self.terms.iter().filter(|t| t.labels.iter().any(|l| l == label)).cloned().collect())
    }

    fn send(&mut self, terminal: &str, text: &str) -> Result<(), HcError> {
        self.sent.push((terminal.into(), text.into()));
        Ok(())
    }

    fn kill(&mut self, terminal: &str) -> Result<(), HcError> {
        self.killed.push(terminal.into());
        for t in &mut self.terms {
            if t.address == terminal {
                t.state = TermState::Finished { code: Some(143) };
            }
        }
        Ok(())
    }

    fn subscribe(&mut self, _label: &str) -> Result<(), HcError> {
        Ok(())
    }

    fn next_event(&mut self, _timeout: Duration) -> Result<Option<HcEvent>, HcError> {
        Ok(self.events.pop_front())
    }
}
