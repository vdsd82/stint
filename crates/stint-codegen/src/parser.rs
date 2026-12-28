//! Reading IDL tokens into what they say.

use super::lexer::{Kind, Token, lex};
use crate::ast::*;
use crate::{Error, error};

/// Read one file.
pub(crate) fn parse(file: &str, text: &str) -> Result<Idl, Error> {
    let tokens = lex(text)?;
    let mut parser = Parser {
        file,
        text,
        tokens,
        at: 0,
    };
    parser.definitions()
}

struct Parser<'a> {
    file: &'a str,
    text: &'a str,
    tokens: Vec<Token>,
    at: usize,
}

/// The words that begin an iterable declaration.
const ITERABLES: &[&str] = &[
    "iterable",
    "asyncIterable",
    "maplike",
    "asyncMaplike",
    "setlike",
    "asyncSetlike",
];

impl Parser<'_> {
    fn peek(&self) -> &Kind {
        &self.tokens[self.at].kind
    }

    fn bump(&mut self) -> Kind {
        let kind = self.tokens[self.at].kind.clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        kind
    }

    fn is_p(&self, punct: &str) -> bool {
        matches!(self.peek(), Kind::P(found) if *found == punct)
    }

    /// `Node includes ParentNode;`: a name, `includes`, a name.
    fn is_includes(&self) -> bool {
        let tokens = self.tokens.get(self.at..self.at + 3);
        matches!(
            tokens,
            Some([
                Token { kind: Kind::Ident(_), .. },
                Token { kind: Kind::Ident(word), .. },
                Token { kind: Kind::Ident(_), .. },
            ]) if word == "includes"
        )
    }

    fn is_ident(&self, word: &str) -> bool {
        matches!(self.peek(), Kind::Ident(found) if found == word)
    }

    fn eat_p(&mut self, punct: &str) -> bool {
        let found = self.is_p(punct);
        if found {
            self.bump();
        }
        found
    }

    fn eat_ident(&mut self, word: &str) -> bool {
        let found = self.is_ident(word);
        if found {
            self.bump();
        }
        found
    }

    fn expect_p(&mut self, punct: &str) -> Result<(), Error> {
        if self.eat_p(punct) {
            Ok(())
        } else {
            Err(self.fail(format!("expected `{punct}`")))
        }
    }

    fn expect_ident(&mut self) -> Result<String, Error> {
        match self.bump() {
            Kind::Ident(word) => Ok(word),
            other => Err(self.fail(format!("expected a name, found {}", shown(&other)))),
        }
    }

    /// An error at the token being read.
    fn fail(&self, message: impl std::fmt::Display) -> Error {
        let at = self.tokens[self.at].at.min(self.text.len());
        let before = &self.text[..at];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        error(format!(
            "{}:{line}:{column}: {message}, found {}",
            self.file,
            shown(self.peek())
        ))
    }

    fn definitions(&mut self) -> Result<Idl, Error> {
        let mut idl = Idl::default();
        while !matches!(self.peek(), Kind::Eof) {
            let ext = self.ext_attributes()?;
            if self.is_includes() {
                let interface = self.expect_ident()?;
                self.bump(); // `includes`
                let mixin = self.expect_ident()?;
                self.expect_p(";")?;
                idl.includes.push(Includes { interface, mixin });
                continue;
            }
            if self.is_ident("partial") {
                self.bump();
                if self.eat_ident("interface") {
                    self.interface(ext, true, false, &mut idl)?;
                } else if self.eat_ident("namespace") {
                    self.skip_namespace()?;
                } else if self.eat_ident("dictionary") {
                    self.dictionary(ext, true, &mut idl)?;
                } else {
                    return Err(self.fail("expected a definition after `partial`"));
                }
                continue;
            }
            if self.eat_ident("interface") {
                self.interface(ext, false, false, &mut idl)?;
            } else if self.eat_ident("namespace") {
                // A namespace is not something a script reaches: skip it.
                self.skip_namespace()?;
            } else if self.eat_ident("dictionary") {
                self.dictionary(ext, false, &mut idl)?;
            } else if self.eat_ident("enum") {
                idl.enums.push(self.enumeration(ext)?);
            } else if self.eat_ident("typedef") {
                let type_ = self.type_()?;
                let name = self.expect_ident()?;
                self.expect_p(";")?;
                idl.typedefs.push(Typedef { name, type_ });
            } else if self.eat_ident("callback") {
                if self.eat_ident("interface") {
                    self.interface(ext, false, true, &mut idl)?;
                    continue;
                }
                let name = self.expect_ident()?;
                self.expect_p("=")?;
                let return_type = self.type_()?;
                let args = self.arguments()?;
                self.expect_p(";")?;
                idl.callbacks.push(Callback {
                    name,
                    return_type,
                    args,
                });
            } else {
                return Err(self.fail("expected a definition"));
            }
        }
        Ok(idl)
    }

    fn interface(
        &mut self,
        ext: Vec<Ext>,
        partial: bool,
        callback: bool,
        idl: &mut Idl,
    ) -> Result<(), Error> {
        let mixin = !callback && self.eat_ident("mixin");
        let name = self.expect_ident()?;
        let parent = if self.eat_p(":") {
            Some(self.expect_ident()?)
        } else {
            None
        };
        self.expect_p("{")?;
        let mut members = Vec::new();
        while !self.is_p("}") {
            if matches!(self.peek(), Kind::Eof) {
                return Err(self.fail("the interface is never closed"));
            }
            members.push(self.member()?);
        }
        self.bump();
        self.eat_p(";");
        idl.interfaces.push(Interface {
            name,
            parent,
            ext,
            members,
            partial,
            mixin,
            callback,
        });
        Ok(())
    }

    fn member(&mut self) -> Result<Member, Error> {
        let ext = self.ext_attributes()?;
        if self.eat_ident("const") {
            let type_ = self.type_()?;
            let name = self.expect_ident()?;
            self.expect_p("=")?;
            let value = self.default_value()?;
            self.expect_p(";")?;
            return Ok(Member::Constant(Constant {
                name,
                type_,
                value,
                ext,
            }));
        }
        let readonly = self.eat_ident("readonly");
        if let Some(kind) = ITERABLES.iter().find(|kind| self.is_ident(kind)) {
            let kind = kind.to_string();
            self.bump();
            let mut args = Vec::new();
            if self.eat_p("<") {
                args.push(self.type_()?);
                if self.eat_p(",") {
                    args.push(self.type_()?);
                }
                self.expect_p(">")?;
            }
            self.expect_p(";")?;
            let kind = if readonly {
                format!("readonly {kind}")
            } else {
                kind
            };
            return Ok(Member::Iterable(Iterable { kind, args, ext }));
        }
        let inherit = self.eat_ident("inherit");
        let stringifier = self.eat_ident("stringifier");
        // A stringifier comes first in what the standards write:
        // `stringifier readonly attribute USVString href`.
        let readonly = readonly || (stringifier && self.eat_ident("readonly"));
        let attribute = self.eat_ident("attribute");
        if attribute {
            return Ok(Member::Attribute(self.attribute(
                ext,
                readonly,
                inherit,
                stringifier,
            )?));
        }
        if readonly || inherit {
            return Err(self.fail("expected `attribute`"));
        }
        if stringifier && self.eat_p(";") {
            // `stringifier;`: the `toString` of the interface, by default.
            return Ok(Member::Operation(Operation {
                name: None,
                return_type: IdlType::DomString,
                args: Vec::new(),
                ext,
                overload: 0,
                is_static: false,
                special: Some(Special::Stringifier),
            }));
        }
        let is_static = self.eat_ident("static");
        let special = if self.eat_ident("getter") {
            Some(Special::Getter)
        } else if self.eat_ident("setter") {
            Some(Special::Setter)
        } else if self.eat_ident("deleter") {
            Some(Special::Deleter)
        } else if stringifier {
            Some(Special::Stringifier)
        } else {
            None
        };
        if matches!(special, Some(Special::Getter | Special::Setter)) && self.eat_ident("attribute")
        {
            return Ok(Member::Attribute(self.attribute(
                ext,
                special == Some(Special::Getter),
                false,
                false,
            )?));
        }
        // `constructor(...)`: an operation named for the keyword.
        if self.is_ident("constructor")
            && matches!(
                self.tokens.get(self.at + 1),
                Some(Token {
                    kind: Kind::P("("),
                    ..
                })
            )
        {
            self.bump();
            let args = self.arguments()?;
            self.expect_p(";")?;
            return Ok(Member::Operation(Operation {
                name: Some("constructor".to_owned()),
                return_type: IdlType::Undefined,
                args,
                ext,
                overload: 0,
                is_static: false,
                special: None,
            }));
        }
        let return_type = self.type_()?;
        let name = match self.peek() {
            Kind::Ident(word) => Some(word.clone()),
            _ => None,
        };
        if name.is_some() {
            self.bump();
        }
        let args = self.arguments()?;
        self.expect_p(";")?;
        Ok(Member::Operation(Operation {
            name,
            return_type,
            args,
            ext,
            overload: 0,
            is_static,
            special,
        }))
    }

    fn attribute(
        &mut self,
        ext: Vec<Ext>,
        readonly: bool,
        inherit: bool,
        stringifier: bool,
    ) -> Result<Attribute, Error> {
        let type_ = self.type_()?;
        let name = self.expect_ident()?;
        self.expect_p(";")?;
        Ok(Attribute {
            name,
            type_,
            readonly,
            ext,
            inherit,
            stringifier,
        })
    }

    fn arguments(&mut self) -> Result<Vec<Argument>, Error> {
        self.expect_p("(")?;
        let mut args = Vec::new();
        while !self.is_p(")") {
            if matches!(self.peek(), Kind::Eof) {
                return Err(self.fail("the argument list is never closed"));
            }
            let ext = self.ext_attributes()?;
            let optional = self.eat_ident("optional");
            let type_ = self.type_()?;
            let variadic = self.eat_p("...");
            let name = self.expect_ident()?;
            let default = if self.eat_p("=") {
                Some(self.default_value()?)
            } else {
                None
            };
            args.push(Argument {
                name,
                type_,
                optional,
                default,
                variadic,
                ext,
            });
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_p(")")?;
        Ok(args)
    }

    fn default_value(&mut self) -> Result<DefaultValue, Error> {
        let negative = self.eat_p("-");
        let value = match self.bump() {
            Kind::Integer(value) => DefaultValue::Integer(if negative {
                -(value as i64)
            } else {
                value as i64
            }),
            Kind::Float(value) => DefaultValue::Float(if negative { -value } else { value }),
            Kind::Str(value) => DefaultValue::Str(value),
            Kind::Ident(word) => match word.as_str() {
                "true" => DefaultValue::Bool(true),
                "false" => DefaultValue::Bool(false),
                "null" => DefaultValue::Null,
                "Infinity" => DefaultValue::Float(if negative {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }),
                "NaN" => DefaultValue::Float(f64::NAN),
                other => DefaultValue::Ident(other.to_owned()),
            },
            Kind::P("[") => {
                self.expect_p("]")?;
                DefaultValue::EmptySequence
            }
            Kind::P("{") => {
                self.expect_p("}")?;
                DefaultValue::EmptyDictionary
            }
            _other => return Err(self.fail("expected a value")),
        };
        if negative && !matches!(value, DefaultValue::Integer(_) | DefaultValue::Float(_)) {
            return Err(self.fail("`-` comes before a number or `Infinity`"));
        }
        Ok(value)
    }

    /// `[Exposed=Window, LegacyNullToEmptyString]`.
    fn ext_attributes(&mut self) -> Result<Vec<Ext>, Error> {
        if !self.eat_p("[") {
            return Ok(Vec::new());
        }
        let mut ext = Vec::new();
        let mut name = String::new();
        let mut value: Option<String> = None;
        let mut depth = 0usize;
        loop {
            let token = self.bump();
            match token {
                Kind::Eof => return Err(self.fail("the extended attribute list is never closed")),
                Kind::P("[") => {
                    depth += 1;
                    keep(&mut name, &mut value, "[");
                }
                Kind::P("]") => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    keep(&mut name, &mut value, "]");
                }
                Kind::P(open @ ("(" | "<")) => {
                    depth += 1;
                    keep(&mut name, &mut value, open);
                }
                Kind::P(close @ (")" | ">")) => {
                    depth -= 1;
                    keep(&mut name, &mut value, close);
                }
                Kind::P(",") if depth == 0 => {
                    finish(&mut ext, &mut name, &mut value);
                }
                Kind::P("=") if depth == 0 => value = Some(String::new()),
                Kind::Ident(word) => keep(&mut name, &mut value, &word),
                Kind::Str(word) => {
                    keep(&mut name, &mut value, "\"");
                    keep(&mut name, &mut value, &word);
                    keep(&mut name, &mut value, "\"");
                }
                Kind::Integer(number) => keep(&mut name, &mut value, &number.to_string()),
                Kind::Float(number) => keep(&mut name, &mut value, &number.to_string()),
                Kind::P(other) => keep(&mut name, &mut value, other),
            }
        }
        finish(&mut ext, &mut name, &mut value);
        Ok(ext)
    }

    fn type_(&mut self) -> Result<IdlType, Error> {
        let type_ = if self.is_ident("sequence")
            || self.is_ident("FrozenArray")
            || self.is_ident("ObservableArray")
        {
            let frozen = self.is_ident("FrozenArray");
            self.bump();
            let inner = self.angle()?;
            if frozen {
                Ok(IdlType::FrozenArray(Box::new(inner)))
            } else {
                Ok(IdlType::Sequence(Box::new(inner)))
            }
        } else if self.is_ident("record") {
            self.bump();
            self.expect_p("<")?;
            let key = self.type_()?;
            self.eat_p(",");
            let value = self.type_()?;
            self.expect_p(">")?;
            Ok(IdlType::Record(Box::new(key), Box::new(value)))
        } else if self.is_ident("Promise") {
            self.bump();
            Ok(IdlType::Promise(Box::new(self.angle()?)))
        } else if self.is_p("(") {
            self.bump();
            let mut choices = Vec::new();
            while !self.is_p(")") {
                choices.push(self.type_()?);
                if !self.eat_ident("or") {
                    break;
                }
            }
            self.expect_p(")")?;
            Ok(IdlType::Union(choices))
        } else {
            self.base_type()
        };
        let mut type_ = type_?;
        if self.eat_p("?") {
            type_ = IdlType::Nullable(Box::new(type_));
        }
        Ok(type_)
    }

    /// What is between `<` and `>`.
    fn angle(&mut self) -> Result<IdlType, Error> {
        self.expect_p("<")?;
        let inner = self.type_()?;
        self.expect_p(">")?;
        Ok(inner)
    }

    fn base_type(&mut self) -> Result<IdlType, Error> {
        Ok(if self.eat_ident("unsigned") {
            if self.eat_ident("long") {
                if self.eat_ident("long") {
                    return Ok(IdlType::UnsignedLongLong);
                }
                IdlType::UnsignedLong
            } else if self.eat_ident("short") {
                IdlType::UnsignedShort
            } else if self.eat_ident("octet") {
                IdlType::Octet
            } else {
                return Err(self.fail("expected a type after `unsigned`"));
            }
        } else if self.eat_ident("unrestricted") {
            if self.eat_ident("double") {
                IdlType::UnrestrictedDouble
            } else if self.eat_ident("float") {
                IdlType::UnrestrictedFloat
            } else {
                return Err(self.fail("expected a type after `unrestricted`"));
            }
        } else if self.eat_ident("long") {
            if self.eat_ident("long") {
                IdlType::LongLong
            } else {
                IdlType::Long
            }
        } else if self.eat_ident("short") {
            IdlType::Short
        } else if self.eat_ident("byte") {
            IdlType::Byte
        } else if self.eat_ident("float") {
            IdlType::Float
        } else if self.eat_ident("double") {
            IdlType::Double
        } else {
            let Kind::Ident(word) = self.peek().clone() else {
                return Err(self.fail("expected a type"));
            };
            self.bump();
            match word.as_str() {
                "boolean" => IdlType::Boolean,
                "octet" => IdlType::Octet,
                "DOMString" => IdlType::DomString,
                "USVString" => IdlType::UsvString,
                "ByteString" => IdlType::ByteString,
                "object" => IdlType::Object,
                "any" => IdlType::Any,
                "undefined" | "void" => IdlType::Undefined,
                other => IdlType::Named(other.to_owned()),
            }
        })
    }

    /// Step over `Name { members }`, which follows `namespace`.
    fn skip_namespace(&mut self) -> Result<(), Error> {
        self.expect_ident()?;
        self.expect_p("{")?;
        let mut depth = 1;
        while depth > 0 {
            match self.bump() {
                Kind::P("{") => depth += 1,
                Kind::P("}") => depth -= 1,
                Kind::Eof => return Err(self.fail("the namespace is never closed")),
                _ => {}
            }
        }
        self.eat_p(";");
        Ok(())
    }

    fn enumeration(&mut self, _ext: Vec<Ext>) -> Result<Enum, Error> {
        let name = self.expect_ident()?;
        self.expect_p("{")?;
        let mut values = Vec::new();
        while let Kind::Str(value) = self.bump() {
            values.push(value);
            if !self.eat_p(",") {
                break;
            }
        }
        self.expect_p("}")?;
        self.eat_p(";");
        Ok(Enum { name, values })
    }

    fn dictionary(&mut self, _ext: Vec<Ext>, partial: bool, idl: &mut Idl) -> Result<(), Error> {
        let name = self.expect_ident()?;
        let parent = if self.eat_p(":") {
            Some(self.expect_ident()?)
        } else {
            None
        };
        self.expect_p("{")?;
        let mut members = Vec::new();
        while !self.is_p("}") {
            if matches!(self.peek(), Kind::Eof) {
                return Err(self.fail("the dictionary is never closed"));
            }
            let ext = self.ext_attributes()?;
            let required = self.eat_ident("required");
            let type_ = self.type_()?;
            let name = self.expect_ident()?;
            let default = if self.eat_p("=") {
                Some(self.default_value()?)
            } else {
                None
            };
            self.expect_p(";")?;
            members.push(DictMember {
                name,
                type_,
                required,
                default,
                ext,
            });
        }
        self.bump();
        self.eat_p(";");
        idl.dictionaries.push(Dictionary {
            name,
            parent,
            members,
            partial,
        });
        Ok(())
    }
}

/// A token, as a message shows it.
fn shown(kind: &Kind) -> String {
    match kind {
        Kind::Ident(word) => format!("`{word}`"),
        Kind::Integer(number) => format!("`{number}`"),
        Kind::Float(number) => format!("`{number}`"),
        Kind::Str(value) => format!("`\"{value}\"`"),
        Kind::P(punct) => format!("`{punct}`"),
        Kind::Eof => "the end of the file".to_owned(),
    }
}

/// Put a piece of an extended attribute where it belongs: in its value
/// once `=` has come, in its name before.
fn keep(name: &mut String, value: &mut Option<String>, piece: &str) {
    if let Some(value) = value {
        value.push_str(piece);
    } else {
        name.push_str(piece);
    }
}

/// Set an extended attribute aside, and start the next.
fn finish(ext: &mut Vec<Ext>, name: &mut String, value: &mut Option<String>) {
    if !name.is_empty() {
        ext.push(Ext {
            name: std::mem::take(name),
            value: value.take(),
        });
    }
}
