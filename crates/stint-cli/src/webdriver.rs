//! Small W3C WebDriver subset. A session owns its page and element handles.
use crate::{
    http::{Sessions, lock},
    query,
    tab::Tab,
};
use serde_json::{Value, json};

const ELEMENT: &str = "element-6066-11e4-a52e-4f735466cecf";
pub struct Driver {
    tab: Tab,
    next: u64,
}

fn error(kind: &str, message: &str) -> Value {
    json!({"error":kind,"message":message,"stacktrace":""})
}
pub fn dispatch(
    io: &tokio::runtime::Handle,
    sessions: &Sessions<Driver>,
    method: &str,
    path: &str,
    body: &Value,
) -> (u16, Value) {
    let path = path.trim_matches('/').split('/').collect::<Vec<_>>();
    match (method, path.as_slice()) {
        ("GET", ["status"]) => (200, json!({"ready":!sessions.full(),"message":"Stint"})),
        ("POST", ["session"]) => {
            let mut tab = Tab::new(io, Default::default());
            if let Err(e) = tab.load("about:blank") {
                return (500, error("session not created", &e));
            }
            let Some(id) = sessions.open(|| Driver { tab, next: 0 }) else {
                return (500, error("session not created", "Close a session first"));
            };
            (
                200,
                json!({"sessionId":id,"capabilities":{"browserName":"stint","browserVersion":stint_core::VERSION,"platformName":std::env::consts::OS,"acceptInsecureCerts":false}}),
            )
        }
        ("DELETE", ["session", id]) => {
            sessions.close(id);
            (200, Value::Null)
        }
        (_, ["session", id, command @ ..]) => {
            let Some(driver) = sessions.get(id) else {
                return (404, error("invalid session id", "Session closed"));
            };
            let result = lock(&driver).command(method, command, body);
            match result {
                Ok(value) => (200, value),
                Err(e) if e == "no such element" || e == "unknown command" => (404, error(&e, &e)),
                Err(e) if e.contains("released object") => {
                    (404, error("stale element reference", &e))
                }
                Err(e) => (500, error("javascript error", &e)),
            }
        }
        _ => (404, error("unknown command", "Unsupported command")),
    }
}
impl Driver {
    fn invoke(&self, script: String, ids: Vec<String>) -> Result<Value, String> {
        let result = self
            .tab
            .run(move |p| p.call(&script, Some(&ids), true, true, None))?
            .map_err(|e| e.describe())?;
        if let stint_js::JsValue::String(json) = result {
            serde_json::from_str(&json).map_err(|e| e.to_string())
        } else {
            Ok(Value::Null)
        }
    }
    fn command(&mut self, method: &str, path: &[&str], body: &Value) -> Result<Value, String> {
        let acts = method == "POST" && path != ["url"];
        // A form may have been sent by a script that was still waiting.
        self.tab.follow(false)?;
        let result = self.perform(method, path, body)?;
        if acts {
            self.tab.follow(path.first() == Some(&"element"))?;
        }
        Ok(result)
    }
    fn perform(&mut self, method: &str, path: &[&str], body: &Value) -> Result<Value, String> {
        match (method, path) {
            ("POST", ["url"]) => {
                self.tab.load(body["url"].as_str().ok_or("Missing URL")?)?;
                Ok(Value::Null)
            }
            ("GET", ["url"]) => Ok(json!(self.tab.url)),
            ("GET", ["title"]) => query::evaluate(&self.tab, "document.title".into()),
            ("GET", ["source"]) => self.tab.run(|p| json!(p.html())),
            ("POST", ["refresh"]) => {
                self.tab.load(&self.tab.url.clone())?;
                Ok(Value::Null)
            }
            ("POST", ["execute", "sync"]) => {
                let mut ids = vec![];
                let args = body["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|arg| {
                        if let Some(id) = arg[ELEMENT].as_str() {
                            ids.push(id.to_owned());
                            format!("refs[{}]", ids.len() - 1)
                        } else {
                            format!("JSON.parse({})", json!(arg.to_string()))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                let source = body["script"].as_str().ok_or("Missing script")?;
                self.invoke(
                    format!("((...refs)=>(function(){{{source}\n}}).apply(globalThis,[{args}]))"),
                    ids,
                )
            }
            ("POST", ["element"]) if body["using"] == "css selector" => {
                self.next += 1;
                let key = self.next.to_string();
                let handle = key.clone();
                let source = format!("document.querySelector({})", body["value"]);
                let value = self
                    .tab
                    .run(move |p| p.call(&source, None, false, false, Some(&handle)))?
                    .map_err(|e| e.describe())?;
                if matches!(value, stint_js::JsValue::Null) {
                    return Err("no such element".into());
                }
                Ok(json!({(ELEMENT):key}))
            }
            (_, ["element", id, rest @ ..]) => {
                let expr = match (method, rest) {
                    ("GET", ["text"]) => "el.textContent.trim()".to_owned(),
                    ("GET", ["name"]) => "el.localName".into(),
                    ("GET", ["attribute", attr]) => format!("el.getAttribute({})", json!(attr)),
                    ("GET", ["property", prop]) => format!("el[{}]", json!(prop)),
                    ("POST", ["click"]) => "el.click()".into(),
                    ("POST", ["clear"]) => "void(el.value='')".into(),
                    ("POST", ["value"]) => format!("__stintType(el,{})", body["text"]),
                    _ => return Err("unknown command".into()),
                };
                self.invoke(format!("(el=>{expr})"), vec![id.to_string()])
            }
            _ => Err("unknown command".into()),
        }
    }
}
