//! Every host call a flow makes, in order. A recorded journal is the fixture a flow is replayed against.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    pub call: String,
    pub args: Value,
    /// `{"ok": value}` or `{"error": message, "kind": name}`, exactly what the flow received.
    pub result: Value,
    #[serde(default)]
    pub ms: u64,
}

/// Whether a run keeps its host calls. A kept journal holds every answer, whole pages included, for the run's
/// lifetime, so live runs that nobody replays leave it off.
pub enum Journaling {
    Off,
    Record,
    /// Effects are answered from these entries instead of the network or the clock.
    Replay(Vec<Entry>),
}

#[derive(Debug, Default)]
pub struct Journal {
    keep: bool,
    entries: RefCell<Vec<Entry>>,
    replay: RefCell<Option<VecDeque<Entry>>>,
}

impl Journal {
    pub fn new(mode: Journaling) -> Self {
        match mode {
            Journaling::Off => Self::default(),
            Journaling::Record => Self { keep: true, ..Self::default() },
            Journaling::Replay(entries) => Self { keep: true, entries: RefCell::default(), replay: RefCell::new(Some(entries.into())) },
        }
    }

    pub fn is_replay(&self) -> bool {
        self.replay.borrow().is_some()
    }

    /// The recorded answer for the next call. Fails when the flow calls something else, or with other
    /// arguments, than the journal holds, so a changed flow cannot pass silently.
    pub fn next(&self, call: &str, args: &Value) -> Result<Value, String> {
        let mut replay = self.replay.borrow_mut();
        let queue = replay.as_mut().ok_or("not replaying")?;
        let Some(entry) = queue.pop_front() else {
            return Err(format!("{call} has no recorded entry, replay never goes live"));
        };
        if entry.call != call || &entry.args != args {
            return Err(format!("expected {} {} at seq {}, the flow called {call} {}", entry.call, entry.args, entry.seq, args));
        }
        self.push(call, args.clone(), entry.result.clone(), entry.ms);
        Ok(entry.result)
    }

    /// Calls the journal still expected when the flow finished, a replay that leaves some is a failure.
    pub fn leftover(&self) -> usize {
        self.replay.borrow().as_ref().map_or(0, VecDeque::len)
    }

    pub fn push(&self, call: &str, args: Value, result: Value, ms: u64) {
        if !self.keep {
            return;
        }
        let mut entries = self.entries.borrow_mut();
        let seq = entries.len() as u64;
        entries.push(Entry { seq, call: call.into(), args, result, ms });
    }

    pub fn take(&self) -> Vec<Entry> {
        std::mem::take(&mut *self.entries.borrow_mut())
    }
}
