//! Errors thrown by JavaScript, in a form Rust can hold on to.

use std::fmt;

/// An exception, or a termination, reported by V8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsError {
    /// `TypeError`, `ReferenceError`, `Error`, or empty for other values.
    pub name: String,
    /// The exception's message, or the value's text when it is not an Error.
    pub message: String,
    /// The script's name, when known.
    pub resource: Option<String>,
    /// 1-based line of the throw site.
    pub line: Option<u32>,
    /// 1-based column of the throw site.
    pub column: Option<u32>,
    /// The stack property, when the exception had one.
    pub stack: Option<String>,
    /// Set when execution was terminated rather than thrown into.
    pub terminated: bool,
}

/// The value the last captured exception was.
struct Thrown(v8::Global<v8::Value>);

/// Collect whatever a `TryCatch` scope holds. Use it in place of a scope
/// argument, so the TryCatch methods resolve:
///
/// ```ignore
/// v8::tc_scope!(let tc, scope);
/// let result = run(tc);
/// if result.is_none() { return Err(stint_js::caught!(tc)); }
/// ```
#[macro_export]
macro_rules! caught {
    ($tc:expr) => {{
        let terminated = $tc.has_terminated();
        let exception = $tc.exception();
        let message = $tc.message();
        let stack = $tc.stack_trace();
        $crate::error::JsError::capture($tc, exception, message, stack, terminated)
    }};
}

impl JsError {
    /// Assemble an error from the parts a `TryCatch` scope exposes. Prefer
    /// the [`caught!`] macro, which supplies them.
    pub fn capture(
        scope: &mut v8::PinScope<'_, '_>,
        exception: Option<v8::Local<'_, v8::Value>>,
        message: Option<v8::Local<'_, v8::Message>>,
        stack: Option<v8::Local<'_, v8::Value>>,
        terminated: bool,
    ) -> Self {
        let mut error = Self::message("");
        error.terminated = terminated;
        if terminated {
            error.name = "Terminated".to_owned();
            error.message = "script execution was terminated".to_owned();
            return error;
        }
        if let Some(message) = message {
            error.resource = message
                .get_script_resource_name(scope)
                .map(|name| name.to_rust_string_lossy(scope));
            error.line = message
                .get_line_number(scope)
                .and_then(|line| u32::try_from(line).ok());
            error.column = u32::try_from(message.get_start_column() + 1).ok();
        }
        if let Some(stack) = stack
            && stack.is_string()
        {
            error.stack = Some(stack.to_rust_string_lossy(scope));
        }
        if let Some(exception) = exception {
            error.describe_value(scope, exception);
            let kept = v8::Global::new(scope, exception);
            scope.set_slot(Thrown(kept));
        }
        error
    }

    /// The value last captured on the isolate, which an `error` event
    /// carries. Taken, so that it does not outlive its report.
    pub fn take_thrown<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Value>> {
        let Thrown(kept) = scope.remove_slot::<Thrown>()?;
        Some(v8::Local::new(scope, &kept))
    }

    /// Fill `name` and `message` from an exception value.
    pub fn describe_value(
        &mut self,
        scope: &mut v8::PinScope<'_, '_>,
        exception: v8::Local<'_, v8::Value>,
    ) {
        if exception.is_object()
            && let Some(object) = exception.to_object(scope)
        {
            let key = v8::String::new(scope, "name").expect("out of memory");
            if let Some(name) = object.get(scope, key.cast())
                && name.is_string()
            {
                self.name = name.to_rust_string_lossy(scope);
            }
            let key = v8::String::new(scope, "message").expect("out of memory");
            if let Some(message) = object.get(scope, key.cast())
                && message.is_string()
            {
                self.message = message.to_rust_string_lossy(scope);
                return;
            }
        }
        self.message = exception.to_rust_string_lossy(scope);
    }

    /// The error V8 raises when a script was stopped from outside.
    pub fn terminated() -> Self {
        Self {
            name: "Terminated".to_owned(),
            message: "script execution was terminated".to_owned(),
            resource: None,
            line: None,
            column: None,
            stack: None,
            terminated: true,
        }
    }

    /// An error with only a message, for failures that are not exceptions.
    pub fn message(text: impl Into<String>) -> Self {
        Self {
            name: String::new(),
            message: text.into(),
            resource: None,
            line: None,
            column: None,
            stack: None,
            terminated: false,
        }
    }

    /// `name: message`, or just the message when there is no name.
    pub fn describe(&self) -> String {
        if self.name.is_empty() {
            self.message.clone()
        } else {
            format!("{}: {}", self.name, self.message)
        }
    }
}

impl fmt::Display for JsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe())?;
        if let Some(resource) = &self.resource
            && let Some(line) = self.line
        {
            write!(f, " ({resource}:{line}")?;
            if let Some(column) = self.column {
                write!(f, ":{column}")?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

impl std::error::Error for JsError {}

#[cfg(test)]
mod tests {
    use crate::engine::{Engine, EngineOptions};

    fn engine() -> Engine {
        Engine::new(&EngineOptions::default())
    }

    #[test]
    fn reports_where_the_exception_was_thrown() {
        let mut engine = engine();
        let context = engine.create_context(None);
        let error = context
            .eval(&mut engine, "\n\nnotDefined(1)", "page.js")
            .expect_err("throws");
        assert_eq!(error.name, "ReferenceError");
        assert_eq!(error.message, "notDefined is not defined");
        assert_eq!(error.resource.as_deref(), Some("page.js"));
        assert_eq!(error.line, Some(3));
        assert_eq!(error.column, Some(1));
        assert!(error.stack.is_some(), "ReferenceErrors carry a stack");
    }

    #[test]
    fn reports_thrown_values_that_are_not_errors() {
        let mut engine = engine();
        let context = engine.create_context(None);
        let error = context
            .eval(&mut engine, "throw 42", "")
            .expect_err("throws");
        assert_eq!(error.name, "");
        assert_eq!(error.message, "42");
        assert_eq!(error.describe(), "42");

        let error = context
            .eval(&mut engine, "throw new RangeError('bad')", "")
            .expect_err("throws");
        assert_eq!(error.describe(), "RangeError: bad");
    }

    #[test]
    fn distinguishes_syntax_errors_from_runtime_errors() {
        let mut engine = engine();
        let context = engine.create_context(None);
        let error = context
            .eval(&mut engine, "let = ;", "a.js")
            .expect_err("throws");
        assert_eq!(error.name, "SyntaxError");
        assert_eq!(error.resource.as_deref(), Some("a.js"));
    }
}
