use super::{Error, Socket, Target, Value, event, json};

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
        crate::query::evaluate(&self.tab, script)?;
        if add {
            self.bindings.insert(name.into());
        } else {
            self.bindings.remove(name);
        }
        // Key zero runs before user-supplied new-document scripts.
        let init = self
            .bindings
            .iter()
            .map(|n| format!("__stintBind({},true);", json!(n)))
            .collect::<String>();
        self.tab.scripts.insert(0, init);
        Ok(json!({}))
    }

    pub(super) fn emit_bindings(&self, s: &mut Socket, session: &Value) -> Result<(), Error> {
        if self.bindings.is_empty() || self.tab.url.is_empty() {
            return Ok(());
        }
        if let Ok(Value::Array(calls)) = crate::query::evaluate(&self.tab, "__stintDrain()".into())
        {
            for call in calls {
                if let (Some(name), Some(payload)) = (call[0].as_str(), call[1].as_str())
                    && self.bindings.contains(name)
                {
                    event(
                        s,
                        session,
                        "Runtime.bindingCalled",
                        json!({"name":name,"payload":payload,"executionContextId":self.loader*1000+1}),
                    )?;
                }
            }
        }
        Ok(())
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
