//! Service workers, as scripts see them: `navigator.serviceWorker` in a
//! page, and the global scope of the worker itself. The classes are in
//! `container.js` and `service.js`; what only the loader can do, which is
//! to run workers and to keep their registrations, is behind the two traits
//! here.

use crate::interop::{self, Args, Rv};
use crate::structured_clone::Sent;
use stint_js::{Engine, JsError};
use v8::{Global, Local, PinScope};

/// What a page asks of the service workers of its session.
pub trait Container {
    /// The page has begun to use them: the registrations of its origin and
    /// the worker that controls it, as JSON. What changes from here on is
    /// told with [`crate::Realm::service_event`].
    fn open(&mut self) -> String;
    /// Register a script for a scope, both absolute URLs. The answer comes
    /// as an event about `job`.
    fn register(&mut self, job: u64, script: &str, scope: &str, module: bool);
    /// Look for a newer version of a registration's script.
    fn update(&mut self, job: u64, registration: u64);
    /// Whether there was such a registration to remove.
    fn unregister(&mut self, registration: u64) -> bool;
    fn post(&mut self, worker: u64, sent: Sent);
    /// The page waits to hear how its workers get on, and not only that
    /// they were registered.
    fn heed(&mut self);
}

/// What a service worker asks of the session it is part of.
pub trait Scope {
    /// Part of the answer to the fetch `id`. `false` when nobody is there
    /// to take it.
    fn answer(&mut self, id: u64, answer: Answer) -> bool;
    /// The event `id` is over, with all it was told to wait for, and why it
    /// failed if it did.
    fn settled(&mut self, id: u64, failure: Option<String>);
    fn skip_waiting(&mut self);
    /// Take over the pages in scope. `false` when the worker is not the
    /// active one.
    fn claim(&mut self) -> bool;
    /// The pages of the origin, as JSON.
    fn clients(&mut self) -> String;
    fn post(&mut self, client: &str, sent: Sent);
    /// The worker and its registration, as JSON.
    fn state(&mut self) -> String;
    fn unregister(&mut self) -> bool;
}

/// What a service worker answers a page's request with, in this order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It leaves the request to the network.
    Pass,
    Head(Head),
    Chunk(Vec<u8>),
    End,
    /// The page sees a network error. The console is told why.
    Failed(String),
}

/// The start of a response a service worker made or fetched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Where the response came from, or empty for one the worker made.
    pub url: String,
    pub redirected: bool,
    /// Whether the page learns no more than that there was an answer.
    pub opaque: bool,
    /// Whether it came from another origin.
    pub foreign: bool,
}

/// What a service worker is asked to deal with.
#[derive(Clone, Debug)]
pub enum Event {
    Install,
    Activate,
    /// A request of the page `client`.
    Fetch {
        call: Box<crate::resources::Call>,
        client: String,
    },
    /// What a page posted, and the page, as [`Scope::clients`] has it.
    Message {
        sent: Sent,
        origin: String,
        client: String,
    },
}

/// The sides of it a realm has: a page's has at most the first two, and a
/// service worker's the last.
#[derive(Default)]
pub struct Service {
    /// The page's id among the session's, which its requests carry.
    pub client: Option<u64>,
    container: Option<Box<dyn Container>>,
    scope: Option<Box<dyn Scope>>,
}

fn list(headers: &str) -> Vec<(String, String)> {
    headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// What `container.js` calls: the name of what it wants, then the rest.
fn ask_container<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let what = interop::string_arg(scope, &args, 0)?;
        let number = |scope: &PinScope<'s, '_>, index| {
            interop::number_arg(scope, &args, index, 0.0).map(|number| number as u64)
        };
        macro_rules! host {
            () => {
                interop::world_mut(scope)
                    .service
                    .container
                    .as_mut()
                    .expect("a page's own")
            };
        }
        Ok(match what.as_str() {
            "open" => {
                let state = host!().open();
                interop::string(scope, &state)
            }
            "heed" => {
                host!().heed();
                interop::undefined(scope)
            }
            "register" => {
                let job = number(scope, 1)?;
                let script = interop::string_arg(scope, &args, 2)?;
                let within = interop::string_arg(scope, &args, 3)?;
                host!().register(job, &script, &within, args.get(4).is_true());
                interop::undefined(scope)
            }
            "update" => {
                let (job, registration) = (number(scope, 1)?, number(scope, 2)?);
                host!().update(job, registration);
                interop::undefined(scope)
            }
            "unregister" => {
                let registration = number(scope, 1)?;
                let removed = host!().unregister(registration);
                interop::boolean(scope, removed)
            }
            "post" => {
                let worker = number(scope, 1)?;
                let said = "Failed to execute 'postMessage' on 'ServiceWorker': ";
                let sent = crate::structured_clone::write(scope, args.get(2), args.get(3), said)?;
                host!().post(worker, sent);
                interop::undefined(scope)
            }
            _ => return Err(interop::illegal(scope)),
        })
    });
}

/// What `service.js` calls, in the same way.
fn ask_scope<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let what = interop::string_arg(scope, &args, 0)?;
        macro_rules! host {
            () => {
                interop::world_mut(scope)
                    .service
                    .scope
                    .as_mut()
                    .expect("a service worker's own")
            };
        }
        Ok(match what.as_str() {
            "skipWaiting" => {
                host!().skip_waiting();
                interop::undefined(scope)
            }
            "claim" => {
                let claimed = host!().claim();
                interop::boolean(scope, claimed)
            }
            "clients" => {
                let clients = host!().clients();
                interop::string(scope, &clients)
            }
            "state" => {
                let state = host!().state();
                interop::string(scope, &state)
            }
            "unregister" => {
                let removed = host!().unregister();
                interop::boolean(scope, removed)
            }
            "post" => {
                let client = interop::string_arg(scope, &args, 1)?;
                let said = "Failed to execute 'postMessage' on 'Client': ";
                let sent = crate::structured_clone::write(scope, args.get(2), args.get(3), said)?;
                host!().post(&client, sent);
                interop::undefined(scope)
            }
            "settled" => {
                let id = interop::number_arg(scope, &args, 1, 0.0)? as u64;
                let failure = interop::optional_string_arg(scope, &args, 2)?;
                host!().settled(id, failure);
                interop::undefined(scope)
            }
            answer => {
                let id = interop::number_arg(scope, &args, 1, 0.0)? as u64;
                let answer = match answer {
                    "pass" => Answer::Pass,
                    "end" => Answer::End,
                    "fail" => Answer::Failed(interop::string_arg(scope, &args, 2)?),
                    "chunk" => {
                        let chunk = Local::<v8::ArrayBufferView>::try_from(args.get(2))
                            .map_err(|_| interop::illegal(scope))?;
                        let mut bytes = vec![0; chunk.byte_length()];
                        chunk.copy_contents(&mut bytes);
                        Answer::Chunk(bytes)
                    }
                    "head" => Answer::Head(Head {
                        status: interop::number_arg(scope, &args, 2, 200.0)? as u16,
                        headers: list(&interop::string_arg(scope, &args, 3)?),
                        url: interop::string_arg(scope, &args, 4)?,
                        redirected: args.get(5).is_true(),
                        opaque: args.get(6).is_true(),
                        foreign: args.get(7).is_true(),
                    }),
                    _ => return Err(interop::illegal(scope)),
                };
                let taken = host!().answer(id, answer);
                interop::boolean(scope, taken)
            }
        })
    });
}

/// `navigator.serviceWorker`: made when a script first asks for it.
fn container<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        if let Some(made) = interop::world(scope).object("serviceWorker") {
            return Ok(interop::local(scope, &made).cast());
        }
        let factory = crate::resources::bundled(
            scope,
            include_str!("container.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/container.js.bin")),
        );
        let ask = v8::Function::new(scope, ask_container).expect("a function");
        let made = Local::<v8::Function>::try_from(factory)
            .ok()
            .and_then(|make| make.call(scope, interop::undefined(scope), &[ask.cast()]))
            .and_then(|made| made.to_object(scope))
            .ok_or(crate::glue::Thrown)?;
        let part = |name: &str| {
            made.get(scope, interop::name(scope, name).cast())
                .and_then(|part| part.to_object(scope))
                .ok_or(crate::glue::Thrown)
        };
        let (shown, hear) = (part("container")?, part("hear")?);
        let (kept, hear) = (Global::new(scope, shown), Global::new(scope, hear));
        let mut world = interop::world_mut(scope);
        world.set_object("serviceWorker", kept);
        world.set_object("serviceEvents", hear);
        drop(world);
        Ok(shown.cast())
    });
}

impl crate::Realm {
    /// Give a page `navigator.serviceWorker`, answered by `container`. The
    /// page is `client` among those of its session.
    pub fn serve_page(&self, engine: &mut Engine, client: u64, container_of: Box<dyn Container>) {
        self.with(engine, |scope| {
            {
                let mut world = interop::world_mut(scope);
                world.service.client = Some(client);
                world.service.container = Some(container_of);
            }
            let navigator = interop::window(scope)
                .get(scope, interop::name(scope, "navigator").cast())
                .and_then(|navigator| navigator.to_object(scope));
            let get = v8::Function::new(scope, container);
            if let (Some(navigator), Some(get)) = (navigator, get) {
                let mut property =
                    v8::PropertyDescriptor::new_from_get_set(get.cast(), interop::undefined(scope));
                property.set_enumerable(true);
                property.set_configurable(true);
                let name = interop::name(scope, "serviceWorker");
                let _ = navigator.define_property(scope, name, &property);
            }
        });
    }

    /// Make the global scope a service worker's, answered by `host`.
    pub fn serve_worker(&self, engine: &mut Engine, host: Box<dyn Scope>) {
        self.with(engine, |scope| {
            interop::world_mut(scope).service.scope = Some(host);
            let factory = crate::resources::bundled(
                scope,
                include_str!("service.js"),
                include_bytes!(concat!(env!("OUT_DIR"), "/service.js.bin")),
            );
            let ask = v8::Function::new(scope, ask_scope).expect("a function");
            let hear = Local::<v8::Function>::try_from(factory)
                .expect("a factory")
                .call(scope, interop::undefined(scope), &[ask.cast()])
                .and_then(|hear| hear.to_object(scope))
                .expect("install the service worker's scope");
            let hear = Global::new(scope, hear);
            interop::world_mut(scope).set_object("serviceEvents", hear);
        });
    }

    /// Tell a page what became of its service workers: `about` is JSON, and
    /// `sent` what one of them posted. Nothing, for a page that never asked
    /// for `navigator.serviceWorker`.
    pub fn service_event(
        &self,
        engine: &mut Engine,
        kind: &str,
        about: &str,
        sent: Option<&Sent>,
    ) -> Result<(), JsError> {
        self.hear(engine, |scope| {
            let data = sent.map(|sent| crate::structured_clone::read(scope, sent));
            let kind = if data.is_some_and(|data| data.is_none()) {
                "messageerror"
            } else {
                kind
            };
            let data = data.flatten().unwrap_or_else(|| interop::undefined(scope));
            vec![
                interop::string(scope, kind),
                interop::string(scope, about),
                data,
            ]
        })
    }

    /// Dispatch an event in a service worker, which knows it as `id` until
    /// it says that it has settled.
    pub fn serve(&self, engine: &mut Engine, id: u64, event: &Event) -> Result<(), JsError> {
        self.hear(engine, |scope| {
            let none = interop::undefined(scope);
            let (kind, about, data) = match event {
                Event::Install => ("install", "null".to_owned(), none),
                Event::Activate => ("activate", "null".to_owned(), none),
                Event::Message {
                    sent,
                    origin,
                    client,
                } => {
                    let data = crate::structured_clone::read(scope, sent);
                    let kind = if data.is_some() {
                        "message"
                    } else {
                        "messageerror"
                    };
                    let about = serde_json::json!({
                        "origin": origin,
                        "client": serde_json::from_str::<serde_json::Value>(client).ok(),
                    });
                    (kind, about.to_string(), data.unwrap_or(none))
                }
                Event::Fetch { call, client } => {
                    let about = serde_json::json!({
                        "url": call.url,
                        "client": client,
                        "init": {
                            "method": call.method,
                            "headers": call.headers,
                            "redirect": call.redirect,
                            "mode": match call.mode {
                                crate::resources::Mode::NoCors => "no-cors",
                                _ if call.same_origin_only => "same-origin",
                                crate::resources::Mode::Cors => "cors",
                            },
                            "credentials": match call.credentials {
                                crate::resources::Include::Never => "omit",
                                crate::resources::Include::SameOrigin => "same-origin",
                                crate::resources::Include::Always => "include",
                            },
                        },
                    });
                    let body = call
                        .body
                        .as_ref()
                        .map_or(none, |body| crate::resources::array(scope, body.clone()));
                    ("fetch", about.to_string(), body)
                }
            };
            vec![
                interop::string(scope, kind),
                interop::string(scope, &about),
                data,
                interop::number(scope, id as f64),
            ]
        })
    }

    fn hear(
        &self,
        engine: &mut Engine,
        passed: impl for<'s, 'i> FnOnce(&mut PinScope<'s, 'i>) -> Vec<Local<'s, v8::Value>>,
    ) -> Result<(), JsError> {
        self.with(engine, |scope| {
            v8::tc_scope!(let tc, scope);
            let Some(hear) = interop::world(tc).object("serviceEvents") else {
                return Ok(());
            };
            let hear = interop::local(tc, &hear).cast::<v8::Function>();
            let passed = passed(tc);
            match hear.call(tc, interop::undefined(tc), &passed) {
                Some(_) => Ok(()),
                None => Err(stint_js::caught!(tc)),
            }
        })
    }
}
