//! Starts the service with the app (`native::service`), and keeps what the user must read about it
//! for the page, which asks for it while the service is not there.

use std::sync::{Arc, Mutex};

/// What `appd launch` said that the user must read, once it is done.
#[derive(Clone, Default)]
pub struct Note(Arc<Mutex<Option<String>>>);

impl Note {
    pub fn get(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Runs `appd launch` of the app this program is in, if it is in one, on a thread of its own.
    pub fn start(&self) {
        let note = self.0.clone();
        native::service::start(move |said| {
            *note.lock().unwrap_or_else(|e| e.into_inner()) = said;
        });
    }
}
