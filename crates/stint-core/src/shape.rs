//! The structure of a JSON answer, without the values it held.
//!
//! Shapes are learned only for traced loads. Merging the shapes of several
//! answers says which fields can be missing or null.
use std::collections::BTreeMap;

use serde_json::Value;

/// Larger answers are reported without a shape.
const MAX_BYTES: usize = 4 << 20;
/// An object with more keys than this is a dictionary, not a record.
const MAX_FIELDS: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub nullable: bool,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Nothing is known: only null, or an empty array's items.
    #[default]
    Unknown,
    Bool,
    Integer,
    Number,
    String,
    Array(Box<Shape>),
    /// An object whose keys are data, such as identifiers. They are dropped.
    Map(Box<Shape>),
    Object(BTreeMap<String, Field>),
    /// Answers disagreed.
    Mixed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub shape: Shape,
    pub optional: bool,
}

impl Shape {
    /// The shape of a JSON text, or nothing if it is not JSON.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_BYTES {
            return None;
        }
        serde_json::from_str(text)
            .ok()
            .map(|value| Self::of(&value))
    }

    fn of(value: &Value) -> Self {
        let kind = match value {
            Value::Null => {
                return Self {
                    nullable: true,
                    kind: Kind::Unknown,
                };
            }
            Value::Bool(_) => Kind::Bool,
            Value::Number(n) if n.is_f64() => Kind::Number,
            Value::Number(_) => Kind::Integer,
            Value::String(_) => Kind::String,
            Value::Array(items) => Kind::Array(Box::new(Self::all(items.iter()))),
            Value::Object(fields)
                if fields.len() > MAX_FIELDS || !fields.keys().all(|key| is_name(key)) =>
            {
                Kind::Map(Box::new(Self::all(fields.values())))
            }
            Value::Object(fields) => Kind::Object(
                fields
                    .iter()
                    .map(|(key, value)| {
                        let field = Field {
                            shape: Self::of(value),
                            optional: false,
                        };
                        (key.clone(), field)
                    })
                    .collect(),
            ),
        };
        Self {
            nullable: false,
            kind,
        }
    }

    fn all<'a>(values: impl Iterator<Item = &'a Value>) -> Self {
        values.map(Self::of).reduce(Self::merge).unwrap_or_default()
    }

    /// The shape that covers both.
    pub fn merge(self, other: Self) -> Self {
        Self {
            nullable: self.nullable || other.nullable,
            kind: self.kind.merge(other.kind),
        }
    }
}

impl Kind {
    fn merge(self, other: Self) -> Self {
        use Kind::{Array, Integer, Map, Mixed, Number, Object, Unknown};
        match (self, other) {
            (Unknown, kind) | (kind, Unknown) => kind,
            (Integer, Number) | (Number, Integer) => Number,
            (Array(a), Array(b)) => Array(Box::new(a.merge(*b))),
            (Map(a), Map(b)) => Map(Box::new(a.merge(*b))),
            (Map(map), Object(fields)) | (Object(fields), Map(map)) => Map(Box::new(
                fields.into_values().fold(*map, |all, f| all.merge(f.shape)),
            )),
            (Object(mut a), Object(b)) => {
                for (key, field) in &mut a {
                    field.optional |= !b.contains_key(key);
                }
                for (key, mut field) in b {
                    match a.remove(&key) {
                        Some(known) => {
                            field.shape = known.shape.merge(field.shape);
                            field.optional |= known.optional;
                        }
                        None => field.optional = true,
                    }
                    a.insert(key, field);
                }
                Object(a)
            }
            (a, b) if a == b => a,
            _ => Mixed,
        }
    }
}

/// Whether a key or a parameter reads as a name rather than as data.
pub fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "_$-.:@[] ".contains(c))
        && !text.chars().skip(1).any(|c| c == '@')
        && !is_id(text)
}

/// Whether a path segment or a key looks like an identifier: a number, a
/// UUID, a hash, a token or an address. This is a guess.
pub fn is_id(text: &str) -> bool {
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let hex = text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    (digits > 0 && text.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
        || (digits > 0 && hex && text.len() >= 12)
        || (digits > 2 && text.len() >= 16)
        || text.char_indices().any(|(i, c)| i > 0 && c == '@')
        || text.to_ascii_lowercase().contains("%40")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_merge_into_optional_and_nullable_fields() {
        let shape = Shape::parse(r#"[{"id":1,"a":null},{"id":2.5,"a":"x","b":true}]"#).unwrap();
        let Kind::Array(item) = shape.kind else {
            panic!()
        };
        let Kind::Object(fields) = item.kind else {
            panic!()
        };
        assert_eq!(fields["id"].shape.kind, Kind::Number);
        assert!(!fields["id"].optional);
        assert_eq!(fields["a"].shape.kind, Kind::String);
        assert!(fields["a"].shape.nullable && !fields["a"].optional);
        assert!(fields["b"].optional);
        assert!(Shape::parse("<html>").is_none());
    }

    #[test]
    fn keys_that_are_data_are_dropped() {
        let shape = Shape::parse(r#"{"pat@example.com":1,"ab":2}"#).unwrap();
        assert!(matches!(shape.kind, Kind::Map(_)));
        for id in [
            "42",
            "2026-12-28",
            "9f1c2d3e4b5a",
            "a@b.c",
            "user_0123456789abcd",
        ] {
            assert!(is_id(id), "{id}");
        }
        for name in [
            "v1",
            "users",
            "@type",
            "filter[name]",
            "created_at",
            "added",
        ] {
            assert!(is_name(name), "{name}");
        }
    }
}
