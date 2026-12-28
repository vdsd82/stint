//! Cutting Web IDL into tokens.

use crate::Error;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Ident(String),
    Integer(u64),
    Float(f64),
    Str(String),
    P(&'static str),
    Eof,
}

pub(crate) struct Token {
    pub kind: Kind,
    /// Where it starts, in bytes.
    pub at: usize,
}

/// The punctuation of IDL.
const PUNCT: &[&str] = &[
    "...", "{", "}", "(", ")", "[", "]", "<", ">", ",", ";", ":", "?", "=", "-", "+", "*",
];

pub(crate) fn lex(text: &str) -> Result<Vec<Token>, Error> {
    let mut tokens = Vec::new();
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &text[at..];
        let first = rest.chars().next().expect("not empty");
        if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("/*") {
            let Some(end) = rest.find("*/") else {
                return Err(Error(format!("comment at byte {at} is never closed")));
            };
            at += end + 2;
            continue;
        }
        if first == '"' {
            let mut value = String::new();
            let mut chars = rest[1..].char_indices();
            let mut closed = None;
            while let Some((offset, letter)) = chars.next() {
                match letter {
                    '"' => {
                        // Past the closing quote, from the opening one.
                        closed = Some(offset + 2);
                        break;
                    }
                    '\\' => {
                        let (_, escaped) = chars
                            .next()
                            .ok_or_else(|| Error(format!("string at byte {at} is never closed")))?;
                        value.push(match escaped {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            other => other,
                        });
                    }
                    other => value.push(other),
                }
            }
            let Some(end) = closed else {
                return Err(Error(format!("string at byte {at} is never closed")));
            };
            tokens.push(Token {
                kind: Kind::Str(value),
                at,
            });
            at += end;
            continue;
        }
        if first.is_ascii_digit()
            || first == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            let length = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '+' || c == '-'))
                .unwrap_or(rest.len());
            let word = &rest[..length];
            let number = if word.starts_with("0x") || word.starts_with("0X") {
                u64::from_str_radix(&word[2..], 16).ok().map(Kind::Integer)
            } else if word.contains('.') || word.contains('e') || word.contains('E') {
                word.parse::<f64>().ok().map(Kind::Float)
            } else {
                word.parse::<u64>().ok().map(Kind::Integer)
            };
            let Some(kind) = number else {
                return Err(Error(format!("`{word}` at byte {at} is not a number")));
            };
            tokens.push(Token { kind, at });
            at += length;
            continue;
        }
        if first.is_alphabetic() || first == '_' {
            let length = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            tokens.push(Token {
                kind: Kind::Ident(rest[..length].to_owned()),
                at,
            });
            at += length;
            continue;
        }
        let Some(punct) = PUNCT.iter().find(|punct| rest.starts_with(**punct)) else {
            return Err(Error(format!("`{first}` at byte {at} is not IDL")));
        };
        tokens.push(Token {
            kind: Kind::P(punct),
            at,
        });
        at += punct.len();
    }
    tokens.push(Token {
        kind: Kind::Eof,
        at,
    });
    Ok(tokens)
}
