// Keep protocol node IDs tied to the same arena keys as runtime wrappers.
use super::{
    Target, Value,
    frames::{number, of_handle},
    json,
};
use std::collections::BTreeMap;
use stint_dom::{Document, NodeKey, SelectorList};

/// A document as the nodes in it are told of.
struct Place {
    number: u64,
    /// The frame that shows it.
    frame: String,
    /// The frames it shows: the `iframe`, what the frame goes by, and its
    /// document's number and node.
    frames: Vec<(NodeKey, String, u64, NodeKey)>,
}

fn attributes(doc: &Document, key: NodeKey) -> Value {
    json!(
        doc.attributes(key)
            .iter()
            .flat_map(|a| [a.name.local.to_string(), a.value.to_string()])
            .collect::<Vec<_>>()
    )
}

fn describe(
    doc: &Document,
    place: &Place,
    key: NodeKey,
    depth: usize,
    keys: &mut BTreeMap<u64, (u64, NodeKey)>,
) -> Result<Value, String> {
    let kind = doc.kind(key).ok_or("Unknown node")?;
    let id = number(place.number, key);
    keys.insert(id, (place.number, key));
    let local = doc.local_name(key).map_or("", |s| s.as_ref());
    let name = if local.is_empty() {
        kind.default_node_name().into()
    } else {
        local.to_ascii_uppercase()
    };
    let mut node = json!({"nodeId":id,"backendNodeId":id,"nodeType":kind.node_type(),"nodeName":name,
       "localName":local,"nodeValue":doc.data(key).unwrap_or(""),"childNodeCount":doc.children(key).count()});
    if kind.node_type() == 1 {
        node["attributes"] = attributes(doc, key);
    }
    if let Some(parent) = doc.parent(key) {
        node["parentId"] = json!(number(place.number, parent));
    }
    if doc.document_element() == Some(key) {
        node["frameId"] = json!(place.frame);
    }
    if let Some((_, frame, document, root)) = place.frames.iter().find(|shown| shown.0 == key) {
        let content = number(*document, *root);
        keys.insert(content, (*document, *root));
        node["frameId"] = json!(frame);
        node["contentDocument"] = json!({"nodeId":content,"backendNodeId":content,"nodeType":9,
            "nodeName":"#document","localName":"","nodeValue":"","frameId":frame});
    }
    if depth > 0 {
        let children = doc
            .children(key)
            .map(|child| describe(doc, place, child, depth - 1, keys))
            .collect::<Result<Vec<_>, _>>()?;
        node["children"] = Value::Array(children);
    }
    Ok(node)
}

impl Target {
    pub(super) fn node_key(&self, p: &Value) -> Result<(u64, NodeKey), String> {
        if let Some(id) = p["objectId"].as_str() {
            let id = id.to_owned();
            let document = of_handle(&id);
            return self
                .on(document, move |page| page.describe(&id))?
                .map(|x| (document, x.0))
                .ok_or("Unknown node".into());
        }
        let id = p["nodeId"]
            .as_u64()
            .or_else(|| p["backendNodeId"].as_u64())
            .ok_or("Missing node")?;
        if id == 1 {
            return self
                .tab
                .run(|page| (0, page.with_document(Document::document_node)));
        }
        self.nodes.get(&id).copied().ok_or("Unknown node".into())
    }

    pub(super) fn dom(&mut self, method: &str, p: &Value) -> Result<Value, String> {
        let (document, key) = if method == "DOM.getDocument" {
            self.node_key(&json!({"nodeId":1}))?
        } else {
            self.node_key(p)?
        };
        match method {
            "DOM.getDocument" | "DOM.describeNode" | "DOM.requestChildNodes" => {
                let depth = p["depth"]
                    .as_i64()
                    .unwrap_or(if method == "DOM.getDocument" { 2 } else { 1 });
                let depth = if depth < 0 {
                    64
                } else {
                    depth.min(64) as usize
                };
                let wire = self.wire.clone();
                let (mut node, keys) = self.on(document, move |page| {
                    let all = page.frames();
                    let own = all.iter().find(|info| info.document == document);
                    let own = own.map_or(0, |info| info.frame);
                    let under = all.iter().filter(|info| info.over == own);
                    let frames = under.filter_map(|info| {
                        let root = page.within(info.document, |page| {
                            page.with_document(Document::document_node)
                        })?;
                        Some((info.element, wire.frame_id(info.frame), info.document, root))
                    });
                    let place = Place {
                        number: document,
                        frame: wire.frame_id(own),
                        frames: frames.collect(),
                    };
                    page.with_document(|doc| {
                        let mut keys = BTreeMap::new();
                        describe(doc, &place, key, depth, &mut keys).map(|node| (node, keys))
                    })
                })??;
                self.nodes.extend(keys);
                if method == "DOM.getDocument" {
                    node["documentURL"] = json!(self.tab.url);
                    node["baseURL"] = json!(self.tab.url);
                    Ok(json!({"root":node}))
                } else {
                    Ok(json!({"node":node}))
                }
            }
            "DOM.requestNode" => {
                let id = number(document, key);
                self.nodes.insert(id, (document, key));
                Ok(json!({"nodeId":id}))
            }
            "DOM.getAttributes" => self.on(document, move |page| {
                page.with_document(|doc| json!({"attributes":attributes(doc,key)}))
            }),
            "DOM.getOuterHTML" => self.on(document, move |page| {
                page.with_document(|doc| json!({"outerHTML":stint_dom::to_html(doc,Some(key))}))
            }),
            "DOM.querySelector" | "DOM.querySelectorAll" => {
                let selector = p["selector"].as_str().ok_or("Missing selector")?.to_owned();
                let keys = self.on(document, move |page| {
                    page.with_document(|doc| {
                        SelectorList::parse(&selector)
                            .map(|s| {
                                let mut found = s.select_all(doc, key);
                                found.retain(|found| *found != key);
                                found
                            })
                            .map_err(|e| e.to_string())
                    })
                })??;
                let ids: Vec<_> = keys
                    .into_iter()
                    .map(|k| {
                        let id = number(document, k);
                        self.nodes.insert(id, (document, k));
                        id
                    })
                    .collect();
                Ok(if method == "DOM.querySelector" {
                    json!({"nodeId":ids.first().copied().unwrap_or(0)})
                } else {
                    json!({"nodeIds":ids})
                })
            }
            _ => {
                let name = &p["name"];
                let value = &p["value"];
                let action = match method {
                    "DOM.focus" => "el.focus()".to_string(),
                    "DOM.removeNode" => "el.parentNode.removeChild(el)".to_string(),
                    "DOM.setAttributeValue" => format!("el.setAttribute({name},{value})"),
                    "DOM.removeAttribute" => format!("el.removeAttribute({name})"),
                    "DOM.setNodeValue" => format!("el.nodeValue={value}"),
                    _ => return Err("Unknown DOM operation".into()),
                };
                self.on(document, move |page| {
                    let id = "cdp:temporary";
                    page.resolve(key, id).ok_or("Detached node")?;
                    let result = page.call(
                        &format!("(el=>{{{action}}})"),
                        Some(&[id.to_string()]),
                        false,
                        false,
                        None,
                    );
                    page.release(id);
                    result.map(|_| json!({})).map_err(|e| e.describe())
                })?
            }
        }
    }
}
