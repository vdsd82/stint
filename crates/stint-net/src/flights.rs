//! One download for requests on their way together: the first goes, and
//! whoever asks for the same while its answer is still to come takes it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use bytes::Bytes;
use tokio::sync::Notify;

use crate::error::{ErrorKind, NetError};
use crate::request::{Credentials, Request};
use crate::response::{Head, Keeping, Kept};

/// The most of an answer that is kept for others: a larger one is asked
/// for again by each.
pub(crate) const MAX_BYTES: usize = 8 << 20;

/// The downloads on their way. Clones share them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Flights(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    map: Mutex<HashMap<Key, Arc<Flight>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    url: String,
    credentials: Credentials,
}

/// A flight being led. A leader that gives up before its answer has a
/// head lands with that, so that no follower waits for good; once the head
/// is had, the reading of the body lands the flight.
#[derive(Debug)]
pub(crate) struct Leading(Option<Arc<Flight>>);

impl Leading {
    pub(crate) fn new(flight: Arc<Flight>) -> Self {
        Self(Some(flight))
    }

    /// The flight, to read the body of its answer for.
    pub(crate) fn flight(&self) -> Option<&Arc<Flight>> {
        self.0.as_ref()
    }

    /// The answer has a head, and its body is being read: the flight is no
    /// longer this one's to land.
    pub(crate) fn armed(mut self) {
        self.0 = None;
    }
}

impl Drop for Leading {
    fn drop(&mut self) {
        if let Some(flight) = self.0.take() {
            flight.land(Err(NetError::new(
                ErrorKind::Body,
                "the request was abandoned",
            )));
        }
    }
}

/// What came of asking to fly with another.
pub(crate) enum Joined {
    /// Nothing was on its way: this request goes, and others may take its
    /// answer.
    Leads(Arc<Flight>),
    /// One is on its way: its answer is to be waited for.
    Follows(Arc<Flight>),
}

/// One request on its way, whose answer others may take.
#[derive(Debug)]
pub(crate) struct Flight {
    key: Key,
    shared: Weak<Shared>,
    state: Mutex<State>,
    landed: Notify,
}

#[derive(Debug)]
enum State {
    Flying {
        /// Whether anyone waits for the answer.
        wanted: bool,
        /// How much of the body has come by, and how much of that is kept.
        seen: usize,
        kept: usize,
    },
    Landed(Result<(Head, Bytes), NetError>),
}

impl Flights {
    /// Whether `request` goes alone or with another. Only one that changes
    /// nothing, and says nothing of its own, flies with another.
    pub(crate) fn enter(&self, request: &Request) -> Option<Joined> {
        if request.method() != "GET" || request.body().is_some() || !request.headers().is_empty() {
            return None;
        }
        let key = Key::of(request);
        let mut map = self.lock();
        if let Some(flight) = map.get(&key) {
            let mut state = flight.state();
            if let State::Flying { wanted, seen, kept } = &mut *state
                && *seen == *kept
            {
                // Nothing of the body has gone by that is not kept: the
                // answer can be this one's whole.
                *wanted = true;
                return Some(Joined::Follows(Arc::clone(flight)));
            }
            return None;
        }
        let flight = Arc::new(Flight {
            key: key.clone(),
            shared: Arc::downgrade(&self.0),
            state: Mutex::new(State::Flying {
                wanted: false,
                seen: 0,
                kept: 0,
            }),
            landed: Notify::new(),
        });
        map.insert(key, Arc::clone(&flight));
        Some(Joined::Leads(flight))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Arc<Flight>>> {
        self.0.map.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Key {
    fn of(request: &Request) -> Self {
        Self {
            url: request.url().to_owned(),
            credentials: request.credentials(),
        }
    }
}

impl Flight {
    /// Say what came of the flight to those waiting, and leave the way
    /// free for the next request. The first word of it is the word.
    pub(crate) fn land(&self, result: Result<(Head, Bytes), NetError>) {
        {
            let mut state = self.state();
            if matches!(*state, State::Landed(_)) {
                return;
            }
            *state = State::Landed(result);
        }
        self.landed.notify_waiters();
        if let Some(shared) = self.shared.upgrade() {
            shared
                .map
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.key);
        }
    }

    /// The answer of the flight, once it has landed.
    pub(crate) async fn answer(&self) -> Result<(Head, Bytes), NetError> {
        loop {
            let notified = self.landed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let State::Landed(result) = &*self.state() {
                return result.clone();
            }
            notified.await;
        }
    }

    /// Whether a chunk of this length is worth keeping for those waiting.
    /// It is kept for the flight, or when `otherwise` says so, as for the
    /// cache: what was kept for another reason is had whole for a follower
    /// that comes late. Once more came than is kept for anyone, the answer
    /// is no answer whole, and `true` says so: the reading then gives up.
    fn wants(&self, len: usize, otherwise: bool) -> bool {
        let mut state = self.state();
        let State::Flying { wanted, seen, kept } = &mut *state else {
            return false;
        };
        *seen += len;
        let room = *kept + len <= MAX_BYTES;
        if *wanted && !room {
            *wanted = false;
            return true;
        }
        if room && (*wanted || otherwise) {
            *kept += len;
        }
        *wanted
    }

    /// How to read the body for the flight, for [`crate::response::Body`]:
    /// what to keep, and what to do with it. `otherwise` says whether what
    /// is read is kept for another reason, as by the cache.
    pub(crate) fn reading(
        self: &Arc<Self>,
        head: Head,
        otherwise: bool,
    ) -> (Keeping, Box<dyn FnOnce(Kept) + Send>) {
        let wanted: Keeping = {
            let flight = Arc::clone(self);
            Arc::new(move |len| {
                let for_flight = flight.wants(len, otherwise);
                otherwise || for_flight
            })
        };
        let flight = Arc::clone(self);
        let done: Box<dyn FnOnce(Kept) + Send> = Box::new(move |kept| {
            flight.land(match kept {
                Kept::Whole(body) => Ok((head, body)),
                Kept::TooLarge => Err(NetError::new(
                    ErrorKind::TooLarge,
                    "the answer was too large to share",
                )),
                Kept::Failed(error) => Err(error),
            });
        });
        (wanted, done)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
