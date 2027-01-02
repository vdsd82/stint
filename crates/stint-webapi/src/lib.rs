//! The web interfaces, bound onto the DOM and the engine.
//!
//! A [`Realm`] is one V8 context with `window`, `document`, the nodes and
//! the events on it. Everything its scripts can reach lives in a
//! [`World`]: the document, the parser building it, the listeners, the
//! timers and what `console` was told. The engine drives the world from
//! outside, and JavaScript reaches it only through the native functions
//! here, each of which borrows it briefly and never across a call back
//! into JavaScript.
//!
//! ```no_run
//! # fn main() {}
//! ```

mod asymmetric;
pub mod bindings;
pub mod blobs;
mod builder;
pub mod caches;
mod canvas;
mod collection;
mod compression;
pub mod cookies;
pub mod demand;
mod dom_exception;
mod element_tag;
pub mod evaluation;
mod events;
mod facets;
pub mod frames;
pub mod glue;
mod hooks;
pub mod interfaces;
pub mod interop;
mod layout;
pub mod members;
pub mod modules;
pub mod native;
mod picture;
mod platform;
pub mod realm;
pub mod resources;
pub mod service;
mod socket;
pub mod storage;
pub mod structured_clone;
mod window;
pub mod world;

pub use realm::{Realm, RealmError, RealmOptions, TimerRun, WorkerError, WorkerEvent};
pub use socket::SocketRules;
pub use world::{
    Collection, ConsoleEntry, Interface, Leaving, Level, Listen, ReadyState, Script, Source,
    Target, WorkerStart, World,
};
