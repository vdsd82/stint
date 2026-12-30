//! A page's frames, as its client knows them: which there are, the contexts
//! their documents are, and where they are on the page.
use super::{Error, Target, Value, json, start_time, wire::Wire, wire::lock};
use std::sync::atomic::Ordering;
use stint_core::loader::{FrameInfo, LivePage};
use stint_dom::NodeKey;
use stint_js::JsValue;
use stint_net::{Destination, Request, Shower};

/// The number of a context: that of the load, of the document and of the
/// world, with room for each.
pub fn context(loader: u64, document: u64, world: usize) -> u64 {
    loader * 100_000 + document * 100 + world as u64 + 1
}

/// The document whose context has this number, in the page of this load.
/// Those of a page that has gone are taken for the page there is, but for
/// its frames'.
fn document_of(context: u64, loader: u64) -> Option<u64> {
    let document = context % 100_000 / 100;
    (document == 0 || context / 100_000 == loader).then_some(document)
}

pub const GONE: &str = "Cannot find context with specified id";

/// What a handle is known by: its document's number is the last of it.
pub fn handle(loader: &str, serial: u64, document: u64) -> String {
    match document {
        0 => format!("{loader}:{serial}"),
        _ => format!("{loader}:{serial}@{document}"),
    }
}

pub fn of_handle(id: &str) -> u64 {
    id.rsplit_once('@')
        .and_then(|(_, document)| document.parse().ok())
        .unwrap_or(0)
}

/// The number a client knows a node by.
pub fn number(document: u64, key: NodeKey) -> u64 {
    (document << 32) + u64::from(key.index) + 1
}

/// The frame a client is told of, and what it shows once that is told too.
pub type Known = (u64, Option<FrameInfo>);

impl Wire {
    pub fn frame_id(&self, frame: u64) -> String {
        match frame {
            0 => self.target.clone(),
            _ => format!(
                "{}-{}.{frame}",
                self.target,
                self.shown.load(Ordering::SeqCst)
            ),
        }
    }
    /// The frame that goes by this name now, as the client knows it.
    pub fn frame_of(&self, id: &str) -> Option<FrameInfo> {
        let known = lock(&self.known);
        let mut told = known.iter().filter_map(|(_, info)| info.as_ref());
        told.find(|info| self.frame_id(info.frame) == id).cloned()
    }
    pub fn document_id(&self, document: u64) -> String {
        format!(
            "{}-{}-{document}",
            self.target,
            self.shown.load(Ordering::SeqCst)
        )
    }
    /// What a frame is, for the client.
    fn describe(&self, info: &FrameInfo) -> Value {
        json!({"id":self.frame_id(info.frame),"parentId":self.frame_id(info.over),
            "loaderId":self.document_id(info.document),"name":info.name,"url":info.url,
            "domainAndRegistry":"","securityOrigin":info.origin,"mimeType":"text/html",
            "secureContextType":"InsecureScheme","crossOriginIsolatedContextType":"NotIsolated",
            "gatedAPIFeatures":[]})
    }
    /// The frames under this one, as `Page.getFrameTree` has them.
    pub fn tree(&self, over: u64) -> Vec<Value> {
        let known = lock(&self.known).clone();
        let under = known.iter().filter_map(|(_, info)| info.as_ref());
        under
            .filter(|info| info.over == over)
            .map(|info| json!({"frame":self.describe(info),"childFrames":self.tree(info.frame)}))
            .collect()
    }
    /// The context a document is in one of the worlds.
    pub fn context(&self, info: &FrameInfo, world: usize) -> Value {
        let id = context(self.shown.load(Ordering::SeqCst), info.document, world);
        let kind = if world == 0 { "default" } else { "isolated" };
        json!({"context":{"id":id,"uniqueId":format!("{}-{id}", self.target),"origin":info.origin,
            "name":lock(&self.worlds)[world],"auxData":{"isDefault":world == 0,"type":kind,
            "frameId":self.frame_id(info.frame)}}})
    }
    /// The contexts of all the frames' documents, for one just listening.
    pub fn tell_contexts(&self, session: &Value) {
        for info in lock(&self.known)
            .iter()
            .filter_map(|(_, info)| info.as_ref())
        {
            self.socket.event(
                session,
                "Runtime.executionContextCreated",
                self.context(info, 0),
            );
        }
    }
    /// Another page is shown, with frames of its own.
    pub fn forget_frames(&self) {
        lock(&self.known).clear();
    }
    /// Tell of a frame whose document is only now asked for. Whether the
    /// client knows of it.
    pub fn attached(&self, shower: Shower) -> bool {
        let mut known = lock(&self.known);
        let knows = |frame: u64| known.iter().any(|(known, _)| *known == frame);
        if knows(shower.frame) {
            return true;
        }
        if shower.over != 0 && !knows(shower.over) {
            return false;
        }
        known.push((shower.frame, None));
        self.attach_frame(shower.frame, shower.over);
        true
    }
    fn attach_frame(&self, frame: u64, over: u64) {
        self.event(
            "Page.frameAttached",
            json!({"frameId":self.frame_id(frame),"parentFrameId":self.frame_id(over)}),
        );
    }
    fn end_contexts(&self, info: &FrameInfo) {
        for world in 0..lock(&self.worlds).len() {
            let id = context(self.shown.load(Ordering::SeqCst), info.document, world);
            self.event(
                "Runtime.executionContextDestroyed",
                json!({"executionContextId":id,"executionContextUniqueId":format!("{}-{id}", self.target)}),
            );
        }
    }
    /// Tell of what has become of the frames since they were last told of.
    pub fn tell_frames(&self, page: &mut LivePage<'_>) {
        let now = page.frames();
        let mut known = lock(&self.known);
        let mut kept = Vec::new();
        for (frame, info) in std::mem::take(&mut *known) {
            if now.iter().any(|info| info.frame == frame) {
                kept.push((frame, info));
                continue;
            }
            if let Some(info) = &info {
                self.end_contexts(info);
            }
            self.event(
                "Page.frameDetached",
                json!({"frameId":self.frame_id(frame),"reason":"remove"}),
            );
        }
        *known = kept;
        for info in now {
            let at = known.iter().position(|(frame, _)| *frame == info.frame);
            let at = at.unwrap_or_else(|| {
                self.attach_frame(info.frame, info.over);
                known.push((info.frame, None));
                known.len() - 1
            });
            match known[at].1.replace(info.clone()) {
                Some(before) if before.document == info.document => {
                    if before.url != info.url {
                        let to = json!({"frameId":self.frame_id(info.frame),"url":info.url});
                        self.event("Page.navigatedWithinDocument", to);
                    }
                }
                before => {
                    if let Some(before) = before {
                        self.end_contexts(&before);
                    }
                    self.tell_document(&info);
                }
            }
        }
    }
    /// Tell of a document a frame shows, which has loaded by now.
    fn tell_document(&self, info: &FrameInfo) {
        let frame = self.frame_id(info.frame);
        let loader = self.document_id(info.document);
        let lifecycle = |name: &str| {
            let about =
                json!({"frameId":frame,"loaderId":loader,"name":name,"timestamp":start_time()});
            self.event("Page.lifecycleEvent", about);
        };
        self.event("Page.frameStartedLoading", json!({"frameId":frame}));
        lifecycle("init");
        self.event(
            "Page.frameNavigated",
            json!({"frame":self.describe(info),"type":"Navigation"}),
        );
        let worlds = lock(&self.worlds).len();
        for world in 0..worlds {
            self.event("Runtime.executionContextCreated", self.context(info, world));
        }
        for name in [
            "DOMContentLoaded",
            "load",
            "networkAlmostIdle",
            "networkIdle",
        ] {
            lifecycle(name);
        }
        self.event("Page.frameStoppedLoading", json!({"frameId":frame}));
    }
}

/// The document of the frame `over`, among these.
fn over(frames: &[FrameInfo], over: u64) -> u64 {
    let found = frames.iter().find(|info| info.frame == over);
    found.map_or(0, |info| info.document)
}

/// Apply a function to a node of a document, with these arguments, and read
/// the numbers it answers.
fn on_node(page: &mut LivePage<'_>, document: u64, key: NodeKey, source: &str) -> Option<Vec<f64>> {
    const HANDLE: &str = "cdp:place";
    let answer = page.within(document, |page| {
        page.resolve(key, HANDLE)?;
        let answer = page.call(source, Some(&[HANDLE.into()]), false, true, None);
        page.release(HANDLE);
        answer.ok()
    })??;
    let JsValue::String(answer) = answer else {
        return None;
    };
    serde_json::from_str(&answer).ok()
}

/// The frames as they are, each told how large it is by now.
pub fn fitted(page: &mut LivePage<'_>) -> Vec<FrameInfo> {
    let frames = page.frames();
    for info in &frames {
        page.fit_frame(info.document);
    }
    frames
}

/// The `iframe`s around a document, the nearest first, each with the number
/// of the document it is in.
fn around(frames: &[FrameInfo], mut document: u64) -> Vec<(u64, NodeKey)> {
    let mut found = Vec::new();
    while let Some(info) = frames.iter().find(|info| info.document == document) {
        document = over(frames, info.over);
        found.push((document, info.element));
    }
    found
}

/// The corners of a node, from the top left of the page's window.
pub fn corners(page: &mut LivePage<'_>, document: u64, key: NodeKey) -> Option<Vec<f64>> {
    let frames = fitted(page);
    let source = "(el=>{const r=el.getBoundingClientRect();return [r.left,r.top,r.right,r.top,r.right,r.bottom,r.left,r.bottom]})";
    let mut corners = on_node(page, document, key, source)?;
    for (document, element) in around(&frames, document) {
        let source = "(el=>{const r=el.getBoundingClientRect();return [r.left,r.top]})";
        let place = on_node(page, document, element, source)?;
        for (i, at) in corners.iter_mut().enumerate() {
            *at += place.get(i % 2)?;
        }
    }
    Some(corners)
}

/// Bring a node into view, and each frame it is in.
pub fn scroll_to(page: &mut LivePage<'_>, document: u64, key: NodeKey) {
    let frames = fitted(page);
    let mut nodes = around(&frames, document);
    nodes.insert(0, (document, key));
    for (document, key) in nodes {
        let source = "(el=>{el.scrollIntoViewIfNeeded?.();return []})";
        on_node(page, document, key, source);
    }
}

/// Give the page a mouse event, or a key: to the frame under the mouse, or
/// the one that has the focus.
fn input(page: &mut LivePage<'_>, p: &Value) -> Result<(), String> {
    let mut p = p.clone();
    let frames = fitted(page);
    let mut document = 0;
    if p["type"]
        .as_str()
        .is_some_and(|kind| kind.starts_with("mouse"))
    {
        let place = |p: &Value| {
            (
                p["x"].as_f64().unwrap_or(0.0),
                p["y"].as_f64().unwrap_or(0.0),
            )
        };
        while let Some((under, by)) = frames
            .iter()
            .filter(|info| over(&frames, info.over) == document)
            .find_map(|info| {
                let (x, y) = place(&p);
                let source = format!(
                    "(el=>{{const r=el.getBoundingClientRect();return document.elementFromPoint({x},{y})===el?[r.left,r.top]:[]}})"
                );
                let by = on_node(page, document, info.element, &source)?;
                (by.len() == 2).then_some((info.document, by))
            })
        {
            let (x, y) = place(&p);
            (p["x"], p["y"]) = (json!(x - by[0]), json!(y - by[1]));
            document = under;
        }
    } else {
        let mut last = 0.0;
        for candidate in std::iter::once(0).chain(frames.iter().map(|info| info.document)) {
            let at = page.within(candidate, |page| page.peek("__stintFocused()"));
            if let Some(Some(JsValue::Number(at))) = at
                && at > last
            {
                (last, document) = (at, candidate);
            }
        }
    }
    let source = format!("__stintInput({p})");
    let done = page.within(document, |page| page.evaluate(&source, true, true));
    match done {
        Some(Err(error)) => Err(error.describe()),
        _ => Ok(()),
    }
}

impl Target {
    /// Do something in one of the page's documents.
    pub(super) fn on<T: Send + 'static>(
        &self,
        document: u64,
        act: impl FnOnce(&mut LivePage<'_>) -> T + Send + 'static,
    ) -> Result<T, String> {
        self.tab
            .run(move |page| page.within(document, act))?
            .ok_or_else(|| GONE.into())
    }
    /// The document a script is for: that of what it is given, or of the
    /// context that is named.
    pub(super) fn whose(&self, p: &Value) -> Result<u64, String> {
        let given = p["objectId"].as_str().or_else(|| {
            let mut arguments = p["arguments"].as_array().into_iter().flatten();
            arguments.find_map(|argument| argument["objectId"].as_str())
        });
        if let Some(id) = given {
            return Ok(of_handle(id));
        }
        let unique = p["uniqueContextId"].as_str();
        let unique = unique.and_then(|id| id.rsplit_once('-')?.1.parse().ok());
        let context = p["contextId"]
            .as_u64()
            .or_else(|| p["executionContextId"].as_u64())
            .or(unique);
        let Some(context) = context else {
            return Ok(0);
        };
        document_of(context, self.loader).ok_or_else(|| GONE.into())
    }
    pub(super) fn input(&self, p: &Value) -> Result<(), String> {
        let p = p.clone();
        self.tab.run(move |page| input(page, &p))?
    }
    /// Show another page in one of the frames.
    pub(super) fn navigate_frame(&self, info: &FrameInfo, url: &str) -> Result<Value, Error> {
        let mut request = Request::new(url, Destination::Iframe);
        request = request.with_referrer(&self.tab.url);
        let (frame, document) = (info.frame, info.document);
        let (moved, now) = self.tab.run(move |page| {
            let moved = page.move_frame(document, request);
            let now = page.frames().into_iter().find(|info| info.frame == frame);
            (moved, now)
        })?;
        let mut answer = json!({"frameId":self.wire.frame_id(frame),
            "loaderId":self.wire.document_id(now.map_or(document, |info| info.document))});
        if let Err(why) = moved {
            answer["errorText"] = json!(why);
        }
        Ok(answer)
    }
}
