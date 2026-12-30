//! Installing every interface on a realm's templates.

use v8::PinScope;

use crate::builder::Templates;

/// Fill in the templates. Call before any of them turns into a function.
pub fn install(scope: &PinScope<'_, '_, ()>, templates: &Templates<'_>) {
    crate::events::install(scope, templates);
    crate::element_tag::install(scope, templates);
    crate::window::install(scope, templates);
    crate::dom_exception::install(scope, templates);
    crate::window::install_shared(scope, templates);
    // What the Web IDL describes. See `bindings.rs`.
    crate::bindings::install(scope, templates);
    crate::members::install(scope, templates);
    crate::demand::install(scope, templates);
}
