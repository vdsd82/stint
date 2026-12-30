//! An MCP client's browser: its tabs, one of which its tools work on, and
//! the files their pages gave.
use crate::{
    mcp,
    tab::{File, Shared, Tab},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Write, path::PathBuf};
use tokio::runtime::Handle;

const MAX_TABS: usize = 16;
/// The most of a file a client is handed as text or base64.
const MAX_SHOWN: usize = 8 << 20;

pub struct Agent {
    io: Handle,
    tabs: BTreeMap<u32, Tab>,
    at: u32,
    last: u32,
    /// Where files go, if they are to be written at all.
    folder: Option<PathBuf>,
    files: Vec<(File, Option<PathBuf>)>,
}

impl Agent {
    pub fn new(io: &Handle, folder: Option<PathBuf>) -> Self {
        Self {
            io: io.clone(),
            tabs: BTreeMap::from([(1, Tab::new(io, Shared::default()))]),
            at: 1,
            last: 1,
            folder,
            files: Vec::new(),
        }
    }

    pub fn tab(&mut self) -> &mut Tab {
        self.tabs.get_mut(&self.at).expect("one is always open")
    }

    /// Use a tool. What the page did beside it is told after its answer.
    pub fn call(&mut self, params: &Value) -> Result<(String, Vec<Value>), String> {
        let args = &params["arguments"];
        let answer = match params["name"].as_str().unwrap_or("") {
            "tabs" => self.tabs(args),
            "downloads" => self.downloads(args),
            _ => mcp::call(self.tab(), params),
        };
        let mut told = Vec::new();
        for file in std::mem::take(&mut self.tab().files) {
            told.push(json!({"downloaded":self.keep(file)}));
        }
        for (_, url) in std::mem::take(&mut self.tab().opened) {
            if url != "about:blank" {
                let opened = self.open(Some(&url));
                told.push(
                    json!({"opened":opened.unwrap_or_else(|why| json!({"url":url,"error":why}))}),
                );
            }
        }
        // A file in place of a page is no failure when it was kept.
        match answer {
            Err(_) if told.iter().any(|told| !told["downloaded"].is_null()) => {
                Ok((told.remove(0).to_string(), told))
            }
            answer => answer.map(|text| (text, told)),
        }
    }

    fn keep(&mut self, file: File) -> Value {
        let path = self.folder.as_ref().and_then(|folder| {
            (0..1000).find_map(|n| {
                let name = match n {
                    0 => file.name.clone(),
                    n => format!("{n}-{}", file.name),
                };
                let path = folder.join(name);
                let mut to = std::fs::File::create_new(&path).ok()?;
                to.write_all(&file.bytes).ok().map(|()| path)
            })
        });
        self.files.push((file, path));
        self.about(self.files.len() - 1)
    }

    fn about(&self, at: usize) -> Value {
        let (file, path) = &self.files[at];
        let mut about = file.about();
        about["download"] = json!(at + 1);
        if let Some(path) = path {
            about["path"] = json!(path);
        }
        about
    }

    fn downloads(&mut self, args: &Value) -> Result<String, String> {
        for file in std::mem::take(&mut self.tab().files) {
            self.keep(file);
        }
        let Some(number) = args["download"].as_u64() else {
            let list: Value = (0..self.files.len()).map(|at| self.about(at)).collect();
            return Ok(list.to_string());
        };
        let at = (number as usize).checked_sub(1);
        let (file, _) = at
            .and_then(|at| self.files.get(at))
            .ok_or("There is no such download")?;
        if file.bytes.len() > MAX_SHOWN {
            return Err("It is larger than 8 MiB. Start stint mcp with --download-dir".into());
        }
        let mut about = self.about(number as usize - 1);
        match std::str::from_utf8(&file.bytes) {
            Ok(text) => about["text"] = json!(text),
            Err(_) => {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(&*file.bytes);
                about["base64"] = json!(data);
            }
        }
        Ok(about.to_string())
    }

    /// Open a tab of the same session, and go on in it.
    fn open(&mut self, url: Option<&str>) -> Result<Value, String> {
        if self.tabs.len() >= MAX_TABS {
            return Err(format!("{MAX_TABS} tabs are open. Close one first"));
        }
        let session = self.tab().session().new_tab();
        let mut tab = Tab::new(&self.io, session);
        tab.size = self.tab().size;
        let mut about = json!({});
        if let Some(url) = url {
            tab.load(url)?;
            about = json!({"url":tab.url,"status":tab.status});
        }
        self.last += 1;
        self.at = self.last;
        self.tabs.insert(self.at, tab);
        about["tab"] = json!(self.at);
        Ok(about)
    }

    fn tabs(&mut self, args: &Value) -> Result<String, String> {
        let number = || {
            let number = args["tab"].as_u64().and_then(|n| u32::try_from(n).ok());
            number.ok_or("Say which tab, by its number")
        };
        match args["action"].as_str().unwrap_or("list") {
            "list" => {}
            "new" => return self.open(args["url"].as_str()).map(|tab| tab.to_string()),
            "switch" => {
                let number = number()?;
                if !self.tabs.contains_key(&number) {
                    return Err("There is no such tab".into());
                }
                self.at = number;
            }
            "close" => {
                let gone = self.tabs.remove(&number()?);
                let gone = gone.ok_or("There is no such tab")?;
                if self.tabs.is_empty() {
                    self.last += 1;
                    // Its login stays.
                    let tab = Tab::new(&self.io, gone.session().new_tab());
                    self.tabs.insert(self.last, tab);
                }
                if !self.tabs.contains_key(&self.at) {
                    self.at = *self.tabs.keys().next_back().expect("one is open");
                }
            }
            _ => return Err("action is list, new, switch or close".into()),
        }
        let list = self.tabs.iter();
        let list: Value = list
            .map(|(number, tab)| json!({"tab":number,"url":tab.url,"status":tab.status,"current":*number == self.at}))
            .collect();
        Ok(list.to_string())
    }
}
