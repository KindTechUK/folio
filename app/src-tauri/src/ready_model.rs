//! A speech model got ready before a recording starts, so live text needn't
//! wait for it to load. At most one model is held, for one key (which model,
//! from which folder). It is released once nothing has used it for the keep
//! time, and never loaded while a recording holds it, so there's never a second
//! copy in memory. See docs/research/model-loading-2026-12.md.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What a recording that starts gets.
pub enum Taken<M> {
    /// The model was ready.
    Ready(M),
    /// It was still loading: [`Taken::into_model`] waits for it.
    Loading(Receiver<Option<M>>),
    /// None was ready or loading for this recording's key.
    Nothing,
}

impl<M> Taken<M> {
    /// The model, waiting for one still loading. `None` when there was none, or
    /// its load failed.
    pub fn into_model(self) -> Option<M> {
        match self {
            Taken::Ready(model) => Some(model),
            Taken::Loading(loaded) => loaded.recv().ok().flatten(),
            Taken::Nothing => None,
        }
    }
}

enum Slot<K, M> {
    Empty,
    Loading { key: K, id: u64, wanted: Option<Sender<Option<M>>> },
    Ready { key: K, id: u64, model: M, until: Instant },
    /// A recording holds the model, or is loading its own.
    InUse,
}

struct State<K, M> {
    slot: Slot<K, M>,
    next_id: u64,
}

pub struct ReadyModel<K, M> {
    state: Arc<Mutex<State<K, M>>>,
    keep: Duration,
}

impl<K, M> ReadyModel<K, M>
where
    K: Clone + PartialEq + Send + 'static,
    M: Send + 'static,
{
    /// `keep`: how long a model nothing uses stays loaded.
    pub fn new(keep: Duration) -> Self {
        Self { state: Arc::new(Mutex::new(State { slot: Slot::Empty, next_id: 0 })), keep }
    }

    /// Get the model for `key` ready for the next recording, loading it with
    /// `load` on a thread of its own. If it is ready already, it is kept for
    /// the keep time from now. Nothing happens while a recording holds one.
    pub fn get_ready(&self, key: K, load: impl FnOnce() -> Result<M, String> + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        let replaced = match &mut state.slot {
            Slot::InUse => return,
            Slot::Loading { key: loading, .. } if *loading == key => return,
            Slot::Ready { key: ready, until, .. } if *ready == key => {
                *until = Instant::now() + self.keep;
                return;
            }
            // Another model: dropped, or left to finish loading unwanted.
            _ => std::mem::replace(&mut state.slot, Slot::Empty),
        };
        state.next_id += 1;
        let id = state.next_id;
        state.slot = Slot::Loading { key: key.clone(), id, wanted: None };
        drop(state);
        drop(replaced);

        let (shared, keep) = (self.state.clone(), self.keep);
        std::thread::spawn(move || {
            let loaded = load();
            if let Err(e) = &loaded {
                eprintln!("getting the speech model ready failed: {e}");
            }
            let mut state = shared.lock().unwrap();
            let Slot::Loading { id: loading, .. } = &state.slot else { return };
            if *loading != id {
                return;
            }
            match std::mem::replace(&mut state.slot, Slot::Empty) {
                // A recording is waiting for it, and holds it from now.
                Slot::Loading { wanted: Some(recording), .. } => {
                    state.slot = Slot::InUse;
                    let _ = recording.send(loaded.ok());
                }
                _ => {
                    if let Ok(model) = loaded {
                        state.slot = Slot::Ready { key, id, model, until: Instant::now() + keep };
                        drop(state);
                        release_when_unused(shared.clone(), id);
                    }
                }
            }
        });
    }

    /// For a recording of `key` that is starting: the model ready or loading
    /// for it. Another key's model is released. The recording holds the slot
    /// until [`ReadyModel::hand_back`].
    pub fn take(&self, key: &K) -> Taken<M> {
        let mut state = self.state.lock().unwrap();
        match std::mem::replace(&mut state.slot, Slot::InUse) {
            Slot::Ready { key: ready, model, .. } if ready == *key => Taken::Ready(model),
            Slot::Loading { key: loading, id, wanted: None } if loading == *key => {
                let (recording, loaded) = mpsc::channel();
                state.slot = Slot::Loading { key: loading, id, wanted: Some(recording) };
                Taken::Loading(loaded)
            }
            other => {
                drop(state);
                drop(other);
                Taken::Nothing
            }
        }
    }

    /// A recording has ended: keep its model, if it has one, for the next.
    pub fn hand_back(&self, key: K, model: Option<M>) {
        let mut state = self.state.lock().unwrap();
        let Some(model) = model else {
            if matches!(state.slot, Slot::InUse) {
                state.slot = Slot::Empty;
            }
            return;
        };
        state.next_id += 1;
        let id = state.next_id;
        let until = Instant::now() + self.keep;
        let old = std::mem::replace(&mut state.slot, Slot::Ready { key, id, model, until });
        drop(state);
        drop(old);
        release_when_unused(self.state.clone(), id);
    }

    /// Release a model ready or loading, as something else is about to load
    /// one. A recording's is left alone.
    pub fn release(&self) {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.slot, Slot::InUse) {
            let old = std::mem::replace(&mut state.slot, Slot::Empty);
            drop(state);
            drop(old);
        }
    }
}

/// Wait until the model `id` has gone unused for its keep time, then drop it.
fn release_when_unused<K, M>(shared: Arc<Mutex<State<K, M>>>, id: u64)
where
    K: Send + 'static,
    M: Send + 'static,
{
    std::thread::spawn(move || loop {
        let mut state = shared.lock().unwrap();
        let Slot::Ready { id: ready, until, .. } = &state.slot else { return };
        if *ready != id {
            return;
        }
        let now = Instant::now();
        if now >= *until {
            let old = std::mem::replace(&mut state.slot, Slot::Empty);
            drop(state);
            drop(old);
            return;
        }
        let wait = *until - now;
        drop(state);
        std::thread::sleep(wait);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIVE_MINUTES: Duration = Duration::from_secs(5 * 60);

    #[test]
    fn a_model_got_ready_is_handed_to_the_next_recording_of_that_model() {
        let models = ReadyModel::new(FIVE_MINUTES);
        models.get_ready("parakeet", || Ok("parakeet, loaded before Start"));

        let handed = models.take(&"parakeet").into_model();

        assert_eq!(handed, Some("parakeet, loaded before Start"));
    }

    #[test]
    fn a_model_got_ready_is_not_handed_to_a_recording_of_another_model() {
        let models = ReadyModel::new(FIVE_MINUTES);
        models.get_ready("parakeet", || Ok("parakeet, loaded before Start"));

        let handed = models.take(&"small.en").into_model();

        assert_eq!(handed, None);
    }

    #[test]
    fn a_model_got_ready_is_not_handed_over_once_it_has_been_released() {
        let models = ReadyModel::new(Duration::from_millis(20));
        models.get_ready("parakeet", || Ok("parakeet, loaded before Start"));
        std::thread::sleep(Duration::from_secs(1));

        let handed = models.take(&"parakeet").into_model();

        assert_eq!(handed, None);
    }
}
