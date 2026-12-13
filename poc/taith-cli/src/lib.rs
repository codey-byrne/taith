//! Option D prototype: a state-machine CLI that the lead Claude Code session calls.
//! It holds run state, enforces order and caps, starts and watches hc workers, and serves
//! the hooks. It never drives Claude: the lead decides when to call it.

pub mod check;
pub mod hc;
pub mod hooks;
pub mod journal;
pub mod machine;
pub mod playbook;
pub mod runner;
pub mod status;
