//! What the pages of settings and add-ons keep of the service: a request whose reply stays as it
//! came (a [`Resource`], by key), asked again when the service says it changed, and the outcome of
//! each change the person makes (`Saves`: "Saved" by the control, or why it failed).
//!
//! The page does this with `request` and `listen` in each component; here it is one place, so a
//! screen is a function from these and its own typed text. [`State`](crate::state::State) owns a
//! [`Pages`] and sends the requests; nothing here knows a socket.

use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// A request whose reply a screen keeps, and asks again when the service says it is out of date.
#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    /// Where the reply is kept: `State::pages.value(key)`. A screen's keys start with its own
    /// prefix (`settings:`), so that leaving it forgets them all at once.
    pub key: String,
    pub command: &'static str,
    pub fields: Value,
    /// The frames that make the reply stale (`permissions_changed`). A frame that names a bot, a
    /// project or a conversation makes stale only the resource that names the same one.
    pub events: &'static [&'static str],
}

impl Resource {
    pub fn new(
        key: impl Into<String>,
        command: &'static str,
        fields: Value,
        events: &'static [&'static str],
    ) -> Resource {
        Resource {
            key: key.into(),
            command,
            fields,
            events,
        }
    }
}

/// Why a request was refused: the service's words and its code (`changed`, `forbidden`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Failure {
    pub message: String,
    pub code: String,
}

impl Failure {
    /// It was asked, and no answer comes any more.
    pub fn lost() -> Failure {
        Failure {
            message: "the connection to the service was lost".to_owned(),
            code: "unavailable".to_owned(),
        }
    }

    /// It was not asked at all.
    pub fn no_connection() -> Failure {
        Failure {
            message: "there is no connection to the service".to_owned(),
            code: "unavailable".to_owned(),
        }
    }
}

/// What the screen has of a resource: the newest reply that came, and the newest failure. A reply
/// after a failure clears it, as the page's `run` does.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fetched {
    pub value: Option<Value>,
    pub error: Option<Failure>,
}

/// How the changes the person made went, by the key of the control that made them (`useSaves`).
#[derive(Debug, Clone, Default)]
pub struct Saves {
    /// The key that saved last: its "Saved" shows until the next edit or save.
    saved: Option<String>,
    errors: HashMap<String, Failure>,
    outputs: HashMap<String, Value>,
    busy: HashSet<String>,
}

impl Saves {
    /// A change under `key` is on its way: what came of the one before it is no longer said.
    pub fn start(&mut self, key: &str) {
        self.edit(key);
        self.errors.remove(key);
        self.outputs.remove(key);
        self.busy.insert(key.to_owned());
    }

    /// The change went: "Saved" shows by its control and its error goes. `output` is what the
    /// service answered (`export_bot`'s path).
    pub fn done(&mut self, key: &str, output: Value) {
        self.busy.remove(key);
        self.saved = Some(key.to_owned());
        self.errors.remove(key);
        self.outputs.insert(key.to_owned(), output);
    }

    /// The change did not go, or a read that no change caused failed: the words show by the control.
    pub fn failed(&mut self, key: &str, failure: Failure) {
        self.busy.remove(key);
        if self.saved.as_deref() == Some(key) {
            self.saved = None;
        }
        self.errors.insert(key.to_owned(), failure);
    }

    /// The control is being edited again: its "Saved" goes.
    pub fn edit(&mut self, key: &str) {
        if self.saved.as_deref() == Some(key) {
            self.saved = None;
        }
    }

    /// Takes what the last change under `key` answered away: it is no longer what is said.
    pub fn forget_output(&mut self, key: &str) {
        self.outputs.remove(key);
    }

    /// Takes the error of `key` away (the person is trying again).
    pub fn clear(&mut self, key: &str) {
        self.errors.remove(key);
    }

    pub fn saved(&self, key: &str) -> bool {
        self.saved.as_deref() == Some(key)
    }

    pub fn failure(&self, key: &str) -> Option<&Failure> {
        self.errors.get(key)
    }

    pub fn error(&self, key: &str) -> Option<&str> {
        self.errors.get(key).map(|f| f.message.as_str())
    }

    /// What the service answered to the change that went under `key`.
    pub fn output(&self, key: &str) -> Option<&Value> {
        self.outputs.get(key)
    }

    pub fn busy(&self, key: &str) -> bool {
        self.busy.contains(key)
    }

    fn forget(&mut self, prefix: &str) {
        if self.saved.as_deref().is_some_and(|k| k.starts_with(prefix)) {
            self.saved = None;
        }
        self.errors.retain(|k, _| !k.starts_with(prefix));
        self.outputs.retain(|k, _| !k.starts_with(prefix));
        self.busy.retain(|k| !k.starts_with(prefix));
    }
}

/// Every resource a screen has asked for, and what the service said of each.
#[derive(Debug, Default)]
pub struct Pages {
    watched: Vec<Resource>,
    fetched: HashMap<String, Fetched>,
    /// The id of the newest request for each key: an older one's reply is dropped.
    latest: HashMap<String, u64>,
    /// How many replies have been kept: a part that reads what came again does so when it moves.
    taken: u64,
    /// How many replies and failures each key has kept: a screen that waits for the next reply to
    /// one resource (a list read again after a change) compares it with what it saw before.
    replies: HashMap<String, u64>,
    pub saves: Saves,
    /// The bytes fetched so far and in all, while an install downloads (`workplace_progress`).
    pub progress: Option<(u64, u64)>,
}

impl Pages {
    /// The screen wants `resource` kept up to date (instead of one of the same key).
    pub fn watch(&mut self, resource: Resource) {
        self.watched.retain(|w| w.key != resource.key);
        self.watched.push(resource);
    }

    /// The screen is left: what it asked for, and what came of it, is forgotten, so that it opens on
    /// "Loading…" and not on what was true when it was left.
    pub fn unwatch(&mut self, prefix: &str) {
        self.watched.retain(|w| !w.key.starts_with(prefix));
        self.fetched.retain(|k, _| !k.starts_with(prefix));
        self.latest.retain(|k, _| !k.starts_with(prefix));
        self.saves.forget(prefix);
        self.replies.retain(|k, _| !k.starts_with(prefix));
    }

    /// Whether the resource under `key` is kept up to date.
    pub fn is_watched(&self, key: &str) -> bool {
        self.watched.iter().any(|w| w.key == key)
    }

    /// Every resource kept up to date.
    pub fn watched(&self) -> Vec<Resource> {
        self.watched.clone()
    }

    /// The resources that the frame `kind` makes stale.
    pub fn stale(&self, kind: &str, frame: &Value) -> Vec<Resource> {
        self.watched
            .iter()
            .filter(|r| r.events.contains(&kind) && same_scope(&r.fields, frame))
            .cloned()
            .collect()
    }

    /// The request `id` for `key` is the newest.
    pub fn asked(&mut self, key: &str, id: u64) {
        self.latest.insert(key.to_owned(), id);
    }

    /// Whether a request for `key` can still be answered.
    pub fn awaits(&self, key: &str) -> bool {
        self.latest.contains_key(key)
    }

    /// A reply that is still on its way for `key` is older than what the person has just done:
    /// it is dropped.
    pub fn outdate(&mut self, key: &str) {
        self.latest.remove(key);
    }

    /// The connection ended: no request is answered any more. A change that waited for its answer
    /// has failed, for nobody knows whether it was made.
    pub fn reset(&mut self) {
        self.latest.clear();
        for key in std::mem::take(&mut self.saves.busy) {
            self.saves.failed(&key, Failure::lost());
        }
    }

    /// Whether `id` is the newest request for `key`.
    pub fn is_newest(&self, key: &str, id: u64) -> bool {
        self.latest.get(key) == Some(&id)
    }

    /// The request under `key` went, and its answer was lost with the connection.
    pub fn lost(&self, key: &str) -> bool {
        self.fetched
            .get(key)
            .is_some_and(|f| f.error == Some(Failure::lost()))
    }

    /// Keeps `failure` under `key`, as the answer to a request that got none.
    pub fn refuse(&mut self, key: &str, failure: Failure) {
        self.taken += 1;
        *self.replies.entry(key.to_owned()).or_default() += 1;
        self.fetched.entry(key.to_owned()).or_default().error = Some(failure);
    }

    /// The reply to request `id` for `key`; false when a newer request was made since, and the
    /// reply is dropped.
    pub fn take(&mut self, key: &str, id: u64, reply: Result<Value, Failure>) -> bool {
        if !self.is_newest(key, id) {
            return false;
        }
        let value = match reply {
            Ok(value) => value,
            Err(failure) => {
                self.refuse(key, failure);
                return true;
            }
        };
        self.taken += 1;
        *self.replies.entry(key.to_owned()).or_default() += 1;
        let kept = Fetched {
            value: Some(value),
            error: None,
        };
        self.fetched.insert(key.to_owned(), kept);
        true
    }

    /// How many replies and failures have been kept, all told.
    pub fn taken(&self) -> u64 {
        self.taken
    }

    /// How many replies and failures have been kept under `key`.
    pub fn replies(&self, key: &str) -> u64 {
        self.replies.get(key).copied().unwrap_or(0)
    }

    pub fn fetched(&self, key: &str) -> Option<&Fetched> {
        self.fetched.get(key)
    }

    /// The newest reply under `key`, as it came.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fetched.get(key)?.value.as_ref()
    }

    /// The newest reply under `key`, read as `T`; none when there is none or it is not a `T`.
    pub fn value<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_value(self.get(key)?.clone()).ok()
    }

    /// Why the newest request under `key` failed, while no reply has come since.
    pub fn error(&self, key: &str) -> Option<&str> {
        self.fetched
            .get(key)?
            .error
            .as_ref()
            .map(|f| f.message.as_str())
    }

    /// Nothing has come under `key`, and nothing failed: the screen says "Loading…".
    pub fn loading(&self, key: &str) -> bool {
        self.fetched
            .get(key)
            .is_none_or(|f| f.value.is_none() && f.error.is_none())
    }
}

/// A frame about a bot, a project or a conversation is for the resources of that one only.
fn same_scope(fields: &Value, frame: &Value) -> bool {
    ["bot", "projectId", "conversation"].iter().all(|name| {
        match (fields[*name].as_str(), frame[*name].as_str()) {
            (Some(of), Some(about)) => of == about,
            _ => true,
        }
    })
}
