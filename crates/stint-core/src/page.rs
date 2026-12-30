//! A page while it loads: its frames, each a realm with a document of its
//! own, and the watchdog that keeps a script from running past its time.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use stint_dom::{Document, NodeKey};
use stint_js::{Engine, EngineOptions, JsError, JsValue, Watchdog, Watched};
use stint_net::{Identity, Platform};
use stint_webapi::structured_clone::Sent;
use stint_webapi::{
    ConsoleEntry, Interface, Level, Realm, RealmError, RealmOptions, Target, TimerRun, WorkerEvent,
    WorkerStart, World,
};

use crate::budget::Budget;
use stint_webapi::evaluation::Evaluation;

/// One frame of the page: a realm with a document of its own.
pub(crate) struct Frame {
    pub realm: Realm,
    /// The frame whose document holds the `iframe` showing this one, and
    /// the element there. The top-level frame has none.
    pub shown_by: Option<(usize, NodeKey)>,
    /// How many frames are over it: the top-level one has none.
    pub depth: u8,
    /// Whether the loader has yet to show what the `iframe` asks for.
    pub to_load: bool,
    /// The number of the document it shows, which no other of the page has.
    /// The top-level frame's is zero.
    pub document: u64,
    /// The `srcdoc` and `src` its `iframe` had when it was last asked.
    pub asked: (Option<String>, Option<String>),
    /// How many times its scripts have left its document for another.
    pub moves: usize,
    /// The number of its first document, by which the frame is known from
    /// outside: a place here may be another frame's later.
    pub born: u64,
    /// The number of the document its `iframe` is in.
    pub inside: u64,
    /// Whether it has gone, and left its place to the next.
    pub gone: bool,
}

/// A document a frame shows, as the page hands it back.
pub struct Shown {
    /// Whether the frame had gone by then, and shows nothing.
    pub gone: bool,
    /// The frame's address, as its `document.URL` reports it.
    pub url: String,
    /// The frame whose document holds the `iframe`, and the element there.
    pub shown_by: Option<(usize, NodeKey)>,
    pub document: Document,
    /// What its styles hide, when that was asked for.
    pub styles: stint_dom::Styles,
}

/// A worker one of the frames asked for, as the pool is to start it.
pub(crate) struct Asked {
    /// The id the pool and this page know the worker under.
    pub id: u64,
    pub frame: usize,
    pub start: WorkerStart,
}

pub(crate) struct Page {
    engine: Engine,
    /// Who is looking at the page, as each frame's realm is told too.
    identity: Identity,
    /// The top-level frame, then every frame a document showed, in the
    /// order they were attached.
    frames: Vec<Frame>,
    budget: Budget,
    started: Instant,
    /// What the watchdog is told of each script, and what it says back.
    watched: Watched,
    watchdog: Option<Watchdog>,
    /// How many scripts began to run in any frame, the ones cut off
    /// included: one budget for the whole page.
    pub scripts: usize,
    /// The scripts asked for before their turn.
    pub ahead: crate::ahead::Ahead,
    /// The workers the frames made, by the id the pool knows them under:
    /// which frame, and the id its own script gave it.
    workers: HashMap<u64, (usize, u64)>,
    next_worker: u64,
    /// The number the next document of a frame gets.
    next_document: u64,
    /// What documents said that frames have left since.
    left: Vec<(u64, ConsoleEntry)>,
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop_watchdog();
    }
}

impl Page {
    /// A page at `url`, saying `identity` is looking at it.
    pub fn new(
        url: &str,
        identity: &Identity,
        budget: Budget,
        started: Instant,
    ) -> Result<Self, RealmError> {
        let options = realm_options(url, identity);
        let mut engine = Engine::new(&EngineOptions {
            platform: stint_js::platform::headless_defaults(),
            memory: budget.memory(),
        });
        let realm = Realm::create(&mut engine, &options)?;
        Ok(Self {
            engine,
            identity: identity.clone(),
            frames: vec![Frame {
                realm,
                shown_by: None,
                depth: 0,
                to_load: false,
                document: 0,
                asked: Default::default(),
                moves: 0,
                born: 0,
                inside: 0,
                gone: false,
            }],
            budget,
            started,
            watched: Watched::default(),
            watchdog: None,
            scripts: 0,
            ahead: Default::default(),
            workers: HashMap::new(),
            next_worker: 1,
            next_document: 1,
            left: Vec::new(),
        })
    }

    /// How many frames the page has, the top-level one first.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Show another frame: an empty `about:blank` document in the `iframe`
    /// `element` of the frame `shown_by`, taking that frame's origin and
    /// base URL as its own, as a browser's does, so the two reach one
    /// another from the start. The frame is to show what the `iframe` asks
    /// for when `to_load`. Its id is its place among the frames.
    pub fn add_frame(
        &mut self,
        shown_by: usize,
        element: NodeKey,
        to_load: bool,
    ) -> Result<usize, RealmError> {
        let realm = self.written_realm(shown_by, "about:blank")?;
        // The empty document is whole as it is, with its `body` for the
        // frame that showed it to write into.
        realm.with_world(&mut self.engine, World::finish_parsing);
        let (top, showing) = (&self.frames[0].realm, &self.frames[shown_by].realm);
        showing.shows(&mut self.engine, &realm, element, top);
        let depth = self.frames[shown_by].depth + 1;
        let frame = Frame {
            realm,
            shown_by: Some((shown_by, element)),
            depth,
            to_load,
            document: self.next_document,
            asked: Default::default(),
            moves: 0,
            born: self.next_document,
            inside: self.frames[shown_by].document,
            gone: false,
        };
        self.next_document += 1;
        // A frame comes after the one that shows it.
        let place = (shown_by + 1..self.frames.len()).find(|&at| self.frames[at].gone);
        Ok(match place {
            Some(place) => {
                self.frames[place] = frame;
                place
            }
            None => {
                self.frames.push(frame);
                self.frames.len() - 1
            }
        })
    }

    /// How many frames there are but for those that have gone.
    pub fn live_frames(&self) -> usize {
        self.frames.iter().filter(|frame| !frame.gone).count()
    }

    /// Let a frame go that is no longer part of the page. What scripts hold
    /// of it they keep, but it does nothing more.
    pub fn end_frame(&mut self, frame: usize) -> Result<(), RealmError> {
        self.keep_said(frame);
        let options = realm_options("about:blank", &self.identity);
        let realm = Realm::create(&mut self.engine, &options)?;
        realm.with_world(&mut self.engine, World::finish_parsing);
        if let Some((over, element)) = self.frames[frame].shown_by {
            let of = self.frames[frame].realm.id();
            self.world_in(over, |world| {
                let children = &mut world.frames.children;
                children.retain(|child| child.element != element || child.realm != of);
            });
        }
        self.frames[frame] = Frame {
            realm,
            shown_by: None,
            depth: 0,
            to_load: false,
            document: self.next_document,
            asked: Default::default(),
            moves: 0,
            born: self.next_document,
            inside: 0,
            gone: true,
        };
        self.next_document += 1;
        Ok(())
    }

    pub fn frame(&self, frame: usize) -> &Frame {
        &self.frames[frame]
    }

    pub fn frame_mut(&mut self, frame: usize) -> &mut Frame {
        &mut self.frames[frame]
    }

    /// The number the next document of a frame gets.
    pub fn next_document(&self) -> u64 {
        self.next_document
    }

    /// The frame that shows the document of this number, if one does.
    pub fn showing(&self, document: u64) -> Option<usize> {
        self.frames
            .iter()
            .position(|frame| frame.document == document)
    }

    /// Whether the frame is still part of the page: its `iframe` is in a
    /// document that is.
    pub fn is_shown(&mut self, frame: usize) -> bool {
        if self.frames[frame].gone {
            return false;
        }
        let mut at = frame;
        while let Some((over, element)) = self.shown_by(at) {
            if self.frames[over].document != self.frames[at].inside
                || !self.world_in(over, |w| w.with_document(|d| d.is_connected(element)))
            {
                return false;
            }
            at = over;
        }
        true
    }

    /// A realm for a document the frame `shown_by` has in itself: an empty
    /// one, or what an `iframe` was given as its `srcdoc`. As a browser has
    /// it, these are of the origin and the base URL of the frame that shows
    /// them, so the two reach one another from the start.
    fn written_realm(&mut self, shown_by: usize, url: &str) -> Result<Realm, RealmError> {
        let showing = &self.frames[shown_by].realm;
        let (origin, base) = showing.with_world(&mut self.engine, |world| {
            (world.origin(), world.base().to_owned())
        });
        let mut options = self.said_of(shown_by);
        options.url = url.to_owned();
        options.inherited = Some((origin, base));
        let realm = Realm::create(&mut self.engine, &options)?;
        realm.trust(&mut self.engine, showing);
        Ok(realm)
    }

    /// The frame whose document holds the `iframe` showing this one, and
    /// the element there; `None` for the top-level frame.
    pub fn shown_by(&self, frame: usize) -> Option<(usize, NodeKey)> {
        self.frames[frame].shown_by
    }

    /// The first frame still to show what its `iframe` asks for: any of
    /// the page's, or only one the frame `shown_by` shows, in the order
    /// they were attached.
    pub fn next_to_load(&self, shown_by: Option<usize>) -> Option<usize> {
        (1..self.frames.len()).find(|frame| {
            self.frames[*frame].to_load
                && shown_by.is_none_or(|over| {
                    self.frames[*frame]
                        .shown_by
                        .is_some_and(|(at, _)| at == over)
                })
        })
    }

    /// Note that the loader has shown, or tried to, what the frame's
    /// `iframe` asked for.
    pub fn clear_to_load(&mut self, frame: usize) {
        self.frames[frame].to_load = false;
    }

    /// How deep a frame is: the top-level frame is zero deep, and a frame
    /// it shows is one deep.
    pub fn depth(&self, frame: usize) -> u8 {
        self.frames[frame].depth
    }

    /// Whether any frame has a module waiting to be fetched or a request
    /// of its scripts that no download is bringing.
    pub fn waiting(&mut self, downloading: bool) -> bool {
        (0..self.frames.len()).any(|frame| {
            self.world_in(frame, |world| {
                !world.modules.pending.is_empty() || (!world.requests.is_empty() && !downloading)
            })
        })
    }

    /// Show `url` in the frame: in a realm of its own, as a browser shows
    /// a document in a window of its own, of the address's origin, which
    /// the frames of that origin reach and no other does. What was given as
    /// the `iframe`'s `srcdoc` is of the showing frame's origin, as its
    /// empty document was. What held that empty window keeps it, and
    /// nothing of the document: a frame's window may be held from before
    /// its document came, by the frame that showed it, whatever origin the
    /// document turns out to be of.
    pub fn move_frame_to(&mut self, frame: usize, url: &str) -> Result<(), RealmError> {
        let (shown_by, element) = self.frames[frame]
            .shown_by
            .expect("only a frame another shows is moved");
        let realm = if matches!(url, "about:srcdoc" | "about:blank") {
            self.written_realm(shown_by, url)?
        } else {
            let options = realm_options(url, &self.identity);
            let realm = Realm::create(&mut self.engine, &options)?;
            let origin = realm.with_world(&mut self.engine, |world| world.origin());
            let same = (0..self.frames.len()).find(|&other| {
                other != frame
                    && self.frames[other]
                        .realm
                        .with_world(&mut self.engine, |world| world.origin())
                        == origin
            });
            if let Some(same) = same {
                realm.trust(&mut self.engine, &self.frames[same].realm);
            }
            realm
        };
        let (top, showing) = (&self.frames[0].realm, &self.frames[shown_by].realm);
        showing.shows(&mut self.engine, &realm, element, top);
        self.keep_said(frame);
        if url == "about:blank" {
            realm.with_world(&mut self.engine, World::finish_parsing);
        }
        self.frames[frame].realm = realm;
        self.frames[frame].document = self.next_document;
        self.next_document += 1;
        Ok(())
    }

    /// Keep what a frame's document said, which is to be left for another.
    fn keep_said(&mut self, frame: usize) {
        let document = self.frames[frame].document;
        let entries = self.world_in(frame, World::take_console);
        self.left
            .extend(entries.into_iter().map(|entry| (document, entry)));
    }

    /// Forget the workers a frame's document made, for the loader to end.
    pub fn leave_workers(&mut self, frame: usize) -> Vec<u64> {
        let gone = self.workers.extract_if(|_, (of, _)| *of == frame);
        gone.map(|(id, _)| id).collect()
    }

    /// What the loader is to do for the workers the frames' scripts asked
    /// for since last asked: which to start, which to post to, and which to
    /// end. A worker is known to the loader under an id of the page's, as
    /// each frame numbers its own from one.
    pub fn take_workers(&mut self) -> (Vec<Asked>, Vec<(u64, Sent)>, Vec<u64>) {
        let mut asked = Vec::new();
        let mut posted = Vec::new();
        let mut ended = Vec::new();
        // What was given an id before keeps it, whatever is asked of it
        // now.
        let mut known: HashMap<(usize, u64), u64> =
            self.workers.iter().map(|(id, at)| (*at, *id)).collect();
        let mut next = self.next_worker;
        let mut id_of = |frame: usize, local: u64| -> u64 {
            *known.entry((frame, local)).or_insert_with(|| {
                let id = next;
                next += 1;
                id
            })
        };
        for frame in 0..self.frames.len() {
            self.frames[frame]
                .realm
                .with_world(&mut self.engine, |world| {
                    for start in world.workers.starts.drain(..) {
                        let id = id_of(frame, start.id);
                        asked.push(Asked { id, frame, start });
                    }
                    posted.extend(
                        world
                            .workers
                            .posts
                            .drain(..)
                            .map(|(local, sent)| (id_of(frame, local), sent)),
                    );
                    ended.extend(
                        world
                            .workers
                            .ends
                            .drain(..)
                            .map(|local| id_of(frame, local)),
                    );
                });
        }
        self.workers
            .extend(known.into_iter().map(|(at, id)| (id, at)));
        self.next_worker = next;
        (asked, posted, ended)
    }

    pub fn budget(&self) -> Budget {
        self.budget
    }

    /// Have it in this time zone, or the process's own. `false` if there is
    /// none of that name.
    pub fn set_timezone(&mut self, zone: Option<&str>) -> bool {
        self.engine.set_timezone(zone)
    }

    /// How long the load has been going on.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// A frame's address, as its `document.URL` reports it.
    pub fn url_in(&mut self, frame: usize) -> String {
        self.world_in(frame, |world| world.url.clone())
    }

    pub fn world<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        self.world_in(0, f)
    }

    /// Run `f` with a frame's world, on the isolate's thread.
    pub fn world_in<R>(&mut self, frame: usize, f: impl FnOnce(&mut World) -> R) -> R {
        self.frames[frame].realm.with_world(&mut self.engine, f)
    }

    /// What a frame says of itself.
    pub fn said_of(&self, frame: usize) -> RealmOptions {
        self.frames[frame].realm.options().clone()
    }

    /// Tell the `Worker` object a script made under `id` what its worker
    /// said, as an event at it. [`None`] when the page has no such worker.
    pub fn worker_event(
        &mut self,
        id: u64,
        event: WorkerEvent<'_>,
    ) -> Result<Option<bool>, JsError> {
        let Some(&(frame, local)) = self.workers.get(&id) else {
            return Ok(None);
        };
        self.enter_script();
        let heard = self.frames[frame]
            .realm
            .worker_event(&mut self.engine, local, event);
        self.finish_task(frame, heard)
    }

    /// Run a script in the top-level frame. The watchdog counts its time
    /// against the budget.
    pub fn eval(&mut self, source: &str, name: &str) -> Result<JsValue, JsError> {
        self.eval_in(0, source, name)
    }

    /// Run a script in a frame.
    pub fn eval_in(&mut self, frame: usize, source: &str, name: &str) -> Result<JsValue, JsError> {
        self.enter_script();
        let result = self.frames[frame]
            .realm
            .eval(&mut self.engine, source, name);
        self.finish_task(frame, result)
    }

    pub fn compile_module_in(
        &mut self,
        frame: usize,
        key: &str,
        base: &str,
        code: &str,
    ) -> Result<Vec<String>, JsError> {
        self.enter_script();
        let result = stint_webapi::modules::compile(
            &self.frames[frame].realm,
            &mut self.engine,
            key,
            base,
            code,
        );
        self.finish_task(frame, result)
    }

    pub fn run_module_in(
        &mut self,
        frame: usize,
        key: &str,
        request: Option<stint_webapi::modules::Import>,
        failed: bool,
    ) -> Result<(), JsError> {
        self.enter_script();
        let result = stint_webapi::modules::run(
            &self.frames[frame].realm,
            &mut self.engine,
            key,
            request,
            failed,
        );
        self.finish_task(frame, result)
    }

    /// Give a frame its side of the session's service workers.
    pub fn serve(
        &mut self,
        frame: usize,
        client: u64,
        container: Box<dyn stint_webapi::service::Container>,
    ) {
        self.frames[frame]
            .realm
            .serve_page(&mut self.engine, client, container);
    }

    /// Tell a frame what became of its service workers.
    pub fn service_event(
        &mut self,
        frame: usize,
        kind: &str,
        about: &str,
        sent: Option<&Sent>,
    ) -> Result<(), JsError> {
        self.enter_script();
        let heard = self.frames[frame]
            .realm
            .service_event(&mut self.engine, kind, about, sent);
        self.finish_task(frame, heard)
    }

    pub fn describe(&mut self, frame: usize, id: &str) -> Option<(NodeKey, u8, String)> {
        stint_webapi::evaluation::describe(&self.frames[frame].realm, &mut self.engine, id)
    }

    pub fn resolve(&mut self, frame: usize, key: NodeKey, id: &str) -> Option<()> {
        stint_webapi::evaluation::resolve(&self.frames[frame].realm, &mut self.engine, key, id)
    }

    pub fn begin_evaluation(
        &mut self,
        frame: usize,
        source: &str,
        arguments: Option<&[String]>,
        wait: bool,
    ) -> Result<Evaluation, JsError> {
        self.enter_script();
        let result = Evaluation::start(
            &self.frames[frame].realm,
            &mut self.engine,
            source,
            arguments,
            wait,
        );
        self.finish_task(frame, result)
    }

    pub fn expose_version(&mut self, frame: usize) {
        self.frames[frame].realm.expose_version(&mut self.engine);
    }

    pub fn pending(&mut self, result: &Evaluation) -> bool {
        result.pending(&self.frames[0].realm, &mut self.engine)
    }

    pub fn finish_evaluation(
        &mut self,
        frame: usize,
        result: Evaluation,
        wait: bool,
        by_value: bool,
        retain: Option<&str>,
    ) -> Result<JsValue, JsError> {
        self.enter_script();
        let result = result.finish(
            &self.frames[frame].realm,
            &mut self.engine,
            wait,
            by_value,
            retain,
        );
        self.finish_task(frame, result)
    }

    // Keep the watchdog armed through the checkpoint. V8 can consume a
    // termination inside a promise callback without returning an error.
    fn finish_task<T>(&mut self, frame: usize, result: Result<T, JsError>) -> Result<T, JsError> {
        if !matches!(&result, Err(error) if error.terminated) {
            self.frames[frame].realm.run_microtasks(&mut self.engine);
        }
        self.leave_script();
        if self.watched.interrupted.load(Ordering::Acquire) || self.engine.out_of_memory() {
            Err(JsError::terminated())
        } else {
            result
        }
    }

    /// Fire an event the engine itself makes at the top-level frame.
    /// `Ok(false)` when a listener cancelled it; `Err` when V8 stopped a
    /// listener, which the isolate does not remember by itself.
    pub fn fire(&mut self, target: Target, kind: &str, bubbles: bool) -> Result<bool, JsError> {
        self.fire_in(0, target, kind, bubbles)
    }

    /// Fire an event the engine itself makes at a frame.
    pub fn fire_in(
        &mut self,
        frame: usize,
        target: Target,
        kind: &str,
        bubbles: bool,
    ) -> Result<bool, JsError> {
        self.enter_script();
        let fired = self.frames[frame].realm.fire(
            &mut self.engine,
            target,
            Interface::Event,
            kind,
            bubbles,
            false,
        );
        self.finish_task(frame, fired)
    }

    /// The same in a frame.
    pub fn due_timers_in(&mut self, frame: usize, max: usize) -> (usize, bool) {
        let mut ran = 0;
        while ran < max && self.elapsed() < self.budget.timeout {
            self.enter_script();
            let run = self.frames[frame]
                .realm
                .run_due_timer(&mut self.engine, Instant::now());
            match run {
                TimerRun::Ran => {
                    ran += 1;
                    if self.finish_task(frame, Ok(())).is_err() {
                        return (ran, true);
                    }
                }
                TimerRun::Stopped => {
                    self.leave_script();
                    return (ran + 1, true);
                }
                TimerRun::None => {
                    self.leave_script();
                    break;
                }
            }
        }
        (ran, false)
    }

    /// Run the timers due now in every frame, at most `max` in each.
    /// Returns how many ran, and whether V8 stopped one.
    pub fn due_timers_all(&mut self, max: usize) -> (usize, bool) {
        let mut ran = 0;
        for frame in 0..self.frames.len() {
            let (due, stopped) = self.due_timers_in(frame, max);
            ran += due;
            if stopped {
                return (ran, true);
            }
        }
        (ran, false)
    }

    /// How many timers the page has pending in any frame, animation
    /// frames included.
    pub fn pending_timers(&mut self) -> usize {
        (0..self.frames.len())
            .map(|frame| self.world_in(frame, |world| world.pending_timers()))
            .sum()
    }

    /// The module the frames' scripts wait for next, and the frame that
    /// asked for it, oldest first.
    pub fn next_import(&mut self) -> Option<(usize, stint_webapi::modules::Import)> {
        let frame = (0..self.frames.len())
            .find(|frame| self.world_in(*frame, |world| !world.modules.pending.is_empty()))?;
        let request = self.world_in(frame, |world| world.modules.pending.pop_front())?;
        Some((frame, request))
    }

    /// Hand a frame what a request of its scripts brought.
    pub fn deliver_in(
        &mut self,
        frame: usize,
        request: stint_webapi::resources::Pending,
        reply: crate::resources::Reply,
    ) -> Result<(), JsError> {
        self.enter_script();
        let result = self.frames[frame].realm.deliver(
            &mut self.engine,
            request,
            reply.status,
            &reply.text,
            &reply.headers,
            reply.opaque,
        );
        self.finish_task(frame, result)
    }

    /// Hand each frame the messages the other frames posted to it. `Err`
    /// when V8 stopped a listener. Whether anything was delivered.
    pub fn deliver_posted(&mut self) -> Result<bool, JsError> {
        let mut any = false;
        for frame in 0..self.frames.len() {
            let waiting = self.world_in(frame, |world| world.frames.has_posted());
            if !waiting {
                continue;
            }
            any = true;
            self.enter_script();
            let result = self.frames[frame].realm.deliver_posted(&mut self.engine);
            self.finish_task(frame, result)?;
        }
        Ok(any)
    }

    /// The styles a frame's scripts gave its document, which are not in it.
    pub fn scripted(&mut self, frame: usize) -> crate::styles::Scripted {
        let mut scripted = crate::styles::Scripted::default();
        let Ok(JsValue::String(told)) =
            self.eval_in(frame, "document.__stintScriptedStyles", "<styles>")
        else {
            return scripted;
        };
        let Ok((owned, adopted)) = serde_json::from_str::<(Vec<(usize, String)>, _)>(&told) else {
            return scripted;
        };
        scripted.adopted = adopted;
        scripted.owned = self.world_in(frame, |world| {
            world.with_document(|document| {
                let elements = document.elements_by_tag_name(document.document_node(), "style");
                owned
                    .into_iter()
                    .filter_map(|(at, css)| Some((*elements.get(at)?, css)))
                    .collect()
            })
        });
        scripted
    }

    pub fn log(&mut self, level: Level, text: impl Into<String>) {
        self.log_in(0, level, text);
    }

    /// Say something on the console of a frame.
    pub fn log_in(&mut self, frame: usize, level: Level, text: impl Into<String>) {
        let text = text.into();
        self.world_in(frame, |world| world.log(level, text));
    }

    /// Whether V8 is refusing to run JavaScript right now. A stop is
    /// reported by the call it stopped, and V8 forgets it as soon as the
    /// exception is delivered, so this is only ever a safety net.
    /// Report an error a script of `frame` did not catch, to the page and
    /// then to its console.
    pub fn report_in(&mut self, frame: usize, error: &JsError) {
        self.enter_script();
        self.frames[frame].realm.report(&mut self.engine, error);
        let _ = self.finish_task(frame, Ok(()));
    }

    pub fn terminating(&self) -> bool {
        self.engine.is_terminating()
    }

    /// Whether a script was stopped for using too much memory.
    pub fn out_of_memory(&self) -> bool {
        self.engine.out_of_memory()
    }

    /// Let scripts run again after V8 stopped one.
    pub fn resume(&mut self) {
        self.engine.cancel_termination();
    }

    /// What every frame said since this was last asked, and the number of
    /// the document that said it.
    pub fn said(&mut self) -> Vec<(u64, ConsoleEntry)> {
        let mut said = std::mem::take(&mut self.left);
        for frame in 0..self.frames.len() {
            let document = self.frames[frame].document;
            let entries = self.world_in(frame, World::take_console);
            said.extend(entries.into_iter().map(|entry| (document, entry)));
        }
        said
    }

    /// The top-level document as it stands, what every frame said, and
    /// the documents the other frames show: each with its address, and the
    /// frame and `iframe` showing it, in the order they were attached. The
    /// page is spent by this.
    pub fn into_all(mut self) -> (Document, Vec<ConsoleEntry>, Vec<Shown>) {
        self.stop_watchdog();
        let document = self.world(World::take_document);
        let mut console = self.world(World::take_console);
        console.extend(self.left.drain(..).map(|(_, entry)| entry));
        let mut shown = Vec::new();
        for frame in 1..self.frames.len() {
            console.extend(self.world_in(frame, World::take_console));
            let url = self.world_in(frame, |world| world.url.clone());
            // A frame nothing was shown in is still an empty document being
            // "parsed", as far as its world knows.
            self.world_in(frame, World::finish_parsing);
            let document = self.world_in(frame, World::take_document);
            shown.push(Shown {
                gone: self.frames[frame].gone,
                url,
                shown_by: self.frames[frame].shown_by,
                document,
                styles: stint_dom::Styles::default(),
            });
        }
        (document, console, shown)
    }

    /// Tell the watchdog that a script is starting.
    fn enter_script(&self) {
        self.watched.enter_script();
    }

    fn leave_script(&self) {
        self.watched.leave_script();
    }

    /// Start the watchdog thread, for a load that began at `started`. It
    /// ends with [`Page::stop_watchdog`].
    pub fn restart_watchdog(&mut self, started: Instant) {
        self.started = started;
        self.start_watchdog();
    }

    pub(crate) fn start_watchdog(&mut self) {
        self.stop_watchdog();
        let (timeout, script_time) = (self.budget.timeout, self.budget.script_time);
        self.watchdog = Some(Watchdog::start(
            self.engine.stopper(),
            &self.watched,
            timeout,
            script_time,
            self.started,
        ));
    }

    /// End the watchdog, and wait for it: it must not outlive the isolate.
    fn stop_watchdog(&mut self) {
        if let Some(mut watchdog) = self.watchdog.take() {
            watchdog.stop();
        }
    }
}

/// What a realm at `url` says about itself, which `navigator` and
/// `location` report.
fn realm_options(url: &str, identity: &Identity) -> RealmOptions {
    let mut options = RealmOptions::new(url);
    options.user_agent = identity.user_agent().into_owned();
    options.platform = platform_of(identity.platform).to_owned();
    let languages: Vec<String> = identity
        .accept_language
        .split(',')
        .filter_map(|tag| tag.split(';').next())
        .map(|tag| tag.trim().to_owned())
        .filter(|tag| !tag.is_empty())
        .collect();
    if !languages.is_empty() {
        options.language = languages[0].clone();
        options.languages = languages;
    }
    options
}

/// What `navigator.platform` says for an identity's platform.
fn platform_of(platform: Platform) -> &'static str {
    match platform {
        Platform::Windows => "Win32",
        Platform::Macos => "MacIntel",
        Platform::Linux => "Linux x86_64",
        Platform::Android => "Linux armv8l",
        Platform::Ios => "iPhone",
    }
}
