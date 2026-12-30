use super::{Error, Target, Value, json};
use std::sync::PoisonError;

impl Target {
    pub(super) fn storage(&self, method: &str, p: &Value) -> Result<Value, String> {
        let area = &p["storageId"];
        let origin = area["securityOrigin"]
            .as_str()
            .or_else(|| area["storageKey"].as_str())
            .ok_or("Missing storage origin")?;
        if origin.trim_end_matches('/') != self.origin() {
            return Err("Storage origin does not match document".into());
        }
        let store = if area["isLocalStorage"] == true {
            "localStorage"
        } else {
            "sessionStorage"
        };
        let key = &p["key"];
        let value = &p["value"];
        let js=match method{
            "DOMStorage.getDOMStorageItems"=>"({entries:Array.from({length:s.length},(_,i)=>{const k=s.key(i);return [k,s.getItem(k)]})})".to_owned(),
            "DOMStorage.setDOMStorageItem"=>format!("(s.setItem({key},{value}),{{}})"),
            "DOMStorage.removeDOMStorageItem"=>format!("(s.removeItem({key}),{{}})"),
            _=>"(s.clear(),{})".into()
        };
        crate::query::evaluate(&self.tab, format!("(s=>{js})({store})"))
    }

    pub(super) fn binding(&mut self, p: &Value, add: bool) -> Result<Value, String> {
        let name = p["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing binding name")?;
        let script = format!("__stintBind({}, {add})", json!(name));
        self.tab.run(move |page| {
            let frames = page.frames().into_iter().map(|info| info.document);
            for document in std::iter::once(0).chain(frames.collect::<Vec<_>>()) {
                page.within(document, |page| page.peek(&script));
            }
        })?;
        let kept = &self.wire.bindings;
        let mut bindings = kept.lock().unwrap_or_else(PoisonError::into_inner);
        if add {
            bindings.insert(name.into());
        } else {
            bindings.remove(name);
        }
        // Key zero runs before user-supplied new-document scripts.
        let init = bindings
            .iter()
            .map(|n| format!("__stintBind({},true);", json!(n)))
            .collect::<String>();
        self.tab.scripts.insert(0, init);
        Ok(json!({}))
    }

    pub(super) fn properties(&mut self, p: &Value) -> Result<Value, Error> {
        let id = &p["objectId"];
        let result=self.evaluate(&json!({"objectId":id,"returnByValue":true,"functionDeclaration":r#"function(){
            return Object.getOwnPropertyNames(this).map(name=>{
                const d=Object.getOwnPropertyDescriptor(this,name);
                return {name,enumerable:d.enumerable,configurable:d.configurable,writable:d.writable,
                    isOwn:true,fields:['value','get','set'].filter(k=>k in d)};
            })
        }"#}))?;
        if result["exceptionDetails"].is_object() {
            return Ok(json!({"result":[],"exceptionDetails":result["exceptionDetails"]}));
        }
        let mut descriptors = Vec::new();
        for mut d in result["result"]["value"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
        {
            let fields = d["fields"].take();
            let Some(descriptor) = d.as_object_mut() else {
                continue;
            };
            descriptor.remove("fields");
            if p["accessorPropertiesOnly"] == true && d["writable"].is_boolean() {
                continue;
            }
            for key in fields
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !matches!(key, "value" | "get" | "set") {
                    continue;
                }
                let prop=self.evaluate(&json!({"objectId":id,"functionDeclaration":"function(name,key){return Object.getOwnPropertyDescriptor(this,name)[key]}",
                    "arguments":[{"value":d["name"]},{"value":key}]}))?;
                d[key] = prop["result"].clone();
            }
            descriptors.push(d);
        }
        Ok(json!({"result":descriptors}))
    }
}
