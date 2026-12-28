//! Standalone WebDriver BiDi sessions on the loopback WebSocket listener.
use crate::tab::Shared;
use crate::tab::Tab;
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::TcpStream};
use stint_js::JsValue;
use tungstenite::{Message, WebSocket};

#[derive(Default)]
struct Session {
    active: bool,
    tabs: BTreeMap<String, Tab>,
    session: Shared,
    sequence: u64,
}
impl Session {
    fn dispatch(
        &mut self,
        io: &tokio::runtime::Handle,
        method: &str,
        p: &Value,
    ) -> Result<Value, String> {
        self.sequence += 1;
        let id = self.sequence.to_string();
        if method == "session.status" {
            return Ok(json!({"ready":!self.active,"message":"Stint"}));
        }
        if method == "session.new" && !self.active {
            self.active = true;
            return Ok(
                json!({"sessionId":crate::http::session_id(),"capabilities":{"browserName":"stint","browserVersion":stint_core::VERSION,"platformName":std::env::consts::OS,"acceptInsecureCerts":false}}),
            );
        }
        if !self.active {
            return Err("invalid session id".into());
        }
        let key = p["context"]
            .as_str()
            .or_else(|| p["target"]["context"].as_str())
            .unwrap_or("");
        match method {
            "session.end" | "browser.close" => {
                *self = Self::default();
                Ok(json!({}))
            }
            "browsingContext.create" if self.tabs.len() < 32 => {
                let mut tab = Tab::new(io, self.session.new_tab());
                tab.load("about:blank")?;
                self.tabs.insert(id.clone(), tab);
                Ok(json!({"context":id}))
            }
            "browsingContext.getTree" => {
                let contexts=self.tabs.iter().filter(|(id,_)|p["root"].as_str().is_none_or(|root|root==*id))
                    .map(|(key,tab)|json!({"context":key,"children":[],"url":tab.url,"clientWindow":"1","parent":null,"originalOpener":null,"userContext":"default"})).collect::<Vec<_>>();
                Ok(json!({"contexts":contexts}))
            }
            "browsingContext.close" => {
                self.tabs.remove(key).ok_or("no such frame")?;
                Ok(json!({}))
            }
            "browsingContext.navigate" | "browsingContext.reload" => {
                let tab = self.tabs.get_mut(key).ok_or("no such frame")?;
                let url = if method.ends_with("reload") {
                    tab.url.clone()
                } else {
                    p["url"].as_str().ok_or("invalid argument")?.into()
                };
                tab.load(&url)?;
                Ok(json!({"navigation":id,"url":tab.url}))
            }
            "script.evaluate" => {
                let tab = self.tabs.get_mut(key).ok_or("no such frame")?;
                let source = p["expression"]
                    .as_str()
                    .ok_or("invalid argument")?
                    .to_owned();
                let wait = p["awaitPromise"] == true;
                let result = tab.run(move |page| page.evaluate(&source, wait, true))?;
                tab.follow(false)?;
                let value = match result {
                    Ok(JsValue::String(text)) => {
                        typed(&serde_json::from_str(&text).map_err(|_| "invalid argument")?)
                    }
                    Ok(_) => json!({"type":"undefined"}),
                    Err(e) => {
                        return Ok(
                            json!({"type":"exception","realm":key,"exceptionDetails":{"text":e.describe(),"columnNumber":0,"lineNumber":0,"stackTrace":{"callFrames":[]},"exception":{"type":"error"}}}),
                        );
                    }
                };
                Ok(json!({"type":"success","realm":key,"result":value}))
            }
            _ => Err("unknown command".into()),
        }
    }
}
fn typed(value: &Value) -> Value {
    match value {
        Value::Null => json!({"type":"null"}),
        Value::Bool(_) => json!({"type":"boolean","value":value}),
        Value::String(_) => json!({"type":"string","value":value}),
        Value::Number(_) => json!({"type":"number","value":value}),
        Value::Array(items) => {
            json!({"type":"array","value":items.iter().map(typed).collect::<Vec<_>>()})
        }
        Value::Object(items) => {
            json!({"type":"object","value":items.iter().map(|(k,v)|(k,typed(v))).collect::<Vec<_>>()})
        }
    }
}

pub fn commands(
    socket: &mut WebSocket<TcpStream>,
    io: &tokio::runtime::Handle,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut session = Session::default();
    loop {
        let msg: Value = match socket.read()? {
            Message::Text(text) => serde_json::from_str(&text)?,
            Message::Close(_) => {
                let _ = socket.flush();
                return Ok(());
            }
            _ => continue,
        };
        let id = &msg["id"];
        let result =
            match session.dispatch(io, msg["method"].as_str().unwrap_or(""), &msg["params"]) {
                Ok(result) => json!({"type":"success","id":id,"result":result}),
                Err(message) => {
                    let kind = match message.as_str() {
                        "no such frame" | "invalid argument" | "invalid session id"
                        | "unknown command" => message.as_str(),
                        _ => "unknown error",
                    };
                    json!({"type":"error","id":id,"error":kind,"message":message})
                }
            };
        socket.send(Message::Text(result.to_string().into()))?;
    }
}
