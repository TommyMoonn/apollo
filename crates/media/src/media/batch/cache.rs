//! Session-local successful probe reuse and single-flight ownership.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use super::{MediaFile, SourceIdentity};

const MAX_CACHED_INSPECTIONS: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Key {
    pub source: SourceIdentity,
    pub tool: SourceIdentity,
}

#[derive(Default)]
struct State {
    ready: VecDeque<(Key, Arc<MediaFile>)>,
    active: Vec<Key>,
    #[cfg(test)]
    waiting: Option<std::sync::mpsc::Sender<()>>,
}

/// Owned by one queue workflow, shared only with its inspection workers. No
/// filesystem or process operation runs under the cache mutex.
#[derive(Clone, Default)]
pub struct InspectionCache(Arc<(Mutex<State>, Condvar)>);

pub(super) enum Claim<'a> {
    Hit(Arc<MediaFile>),
    Probe(Flight<'a>),
}

impl InspectionCache {
    #[cfg(test)]
    pub(super) fn observe_waiting(&self) -> std::sync::mpsc::Receiver<()> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.0.0.lock().unwrap().waiting = Some(sender);
        receiver
    }

    pub(super) fn claim(&self, key: Key, cancellation: &AtomicBool) -> Result<Claim<'_>, String> {
        let (mutex, changed) = &*self.0;
        let mut state = mutex.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if cancellation.load(Ordering::Acquire) {
                return Err("Media inspection cancelled.".into());
            }
            if let Some(index) = state
                .ready
                .iter()
                .position(|(candidate, _)| candidate == &key)
            {
                let entry = state.ready.remove(index).expect("cache hit exists");
                let media = entry.1.clone();
                state.ready.push_back(entry);
                return Ok(Claim::Hit(media));
            }
            if !state.active.contains(&key) {
                state.active.push(key.clone());
                return Ok(Claim::Probe(Flight { cache: self, key }));
            }
            // Cancellation is owned by the caller. A retired follower must
            // leave promptly without interrupting the independent leader.
            #[cfg(test)]
            if let Some(sender) = state.waiting.take() {
                let _ = sender.send(());
            }
            (state, _) = changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

pub(super) struct Flight<'a> {
    cache: &'a InspectionCache,
    key: Key,
}

impl Flight<'_> {
    pub(super) fn publish(
        &self,
        media: MediaFile,
        cancellation: &AtomicBool,
    ) -> Result<(), String> {
        let (mutex, _) = &*self.cache.0;
        let mut state = mutex.lock().unwrap_or_else(|error| error.into_inner());
        if cancellation.load(Ordering::Acquire) {
            return Err("Media inspection cancelled.".into());
        }
        if state.ready.len() == MAX_CACHED_INSPECTIONS {
            state.ready.pop_front();
        }
        state.ready.push_back((self.key.clone(), Arc::new(media)));
        Ok(())
    }
}

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        let (mutex, changed) = &*self.cache.0;
        let mut state = mutex.lock().unwrap_or_else(|error| error.into_inner());
        state.active.retain(|key| key != &self.key);
        // Also releases followers after cancellation, failure or worker panic.
        changed.notify_all();
    }
}
