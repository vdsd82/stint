//! Reading Web IDL, and writing the Rust that binds what it describes to
//! the functions that implement it.
//!
//! The IDL is the record of what the engine exposes: interfaces, their
//! inheritance, operations, attributes and constants, transcribed from the
//! standards. The generator turns each member into the glue a JavaScript
//! call needs (finding the receiver, converting arguments, converting the
//! result) and calls a native function for the behaviour. A member without
//! a native function of the matching signature does not compile.
//!
//! ```
//! use stint_codegen::{Config, Wrapper, bindings};
//!
//! let idl = "interface ProcessingInstruction : CharacterData { readonly attribute DOMString target; };";
//! let config = Config { known: &[], kept: &[] };
//! let rust = bindings(&[("pi.widl", idl)], &config);
//! // CharacterData is not described, so the generator cannot tell what wraps it.
//! assert!(rust.is_err());
//! ```

pub mod ast;
mod lexer;
mod parser;
mod resolve;
pub mod rust;

use std::fmt;

pub use ast::{
    Argument, Attribute, Callback, Constant, Dictionary, Enum, Idl, IdlType, Includes, Interface,
    Member, Operation, Typedef,
};
pub use rust::bindings;

/// A source file: its name, and its text.
pub type Source<'a> = (&'a str, &'a str);

/// How a script holds on to an instance of an interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrapper {
    /// A node of the document, by key.
    Node,
    /// An event the realm keeps, by key.
    Event,
    /// Anything else the realm keeps, such as a `URL` or a storage area.
    Object,
    /// An event target, whichever the receiver is: a node or the window.
    /// `EventTarget`'s own members are the only ones.
    Target,
    /// An object the realm made once and keeps by name, such as
    /// `location`: a script is handed it as it is.
    Kept,
}

/// What the generator cannot learn from the IDL alone.
#[derive(Clone, Copy, Default)]
pub struct Config<'a> {
    /// Interfaces the IDL refers to but does not describe, with how
    /// their instances are held.
    pub known: &'a [(&'a str, Wrapper)],
    /// Members that are made but not put on the prototype: an interface
    /// and a name. Another takes the name there, and calls these.
    pub kept: &'a [(&'a str, &'a str)],
}

/// Read the IDL in `sources`, as one description.
pub fn parse(sources: &[Source<'_>]) -> Result<Idl, Error> {
    let mut idl = Idl::default();
    for (name, text) in sources {
        idl.merge(parser::parse(name, text)?);
    }
    resolve::check(&mut idl)?;
    Ok(idl)
}

/// Why the IDL could not be read, or bound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub(crate) fn error(message: impl fmt::Display) -> Error {
    Error(message.to_string())
}
