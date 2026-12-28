//! The bindings generated from the Web IDL in `idl/` whenever the crate is
//! built: what `stint-codegen` writes for the interfaces described there.
//!
//! The IDL is the record of what the engine exposes of those interfaces.
//! [`INTERFACES`] is that record at run time, for tests and tools: every
//! interface, with its parent and its members as the IDL tells them.

#![allow(dead_code, unused_imports, unused_variables, clippy::all)]

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
