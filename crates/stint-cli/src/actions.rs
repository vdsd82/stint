//! What a client does to a page and asks of it by name, over MCP and in the
//! `actions` of an HTTP request, beside clicking and filling in.
use crate::{
    query,
    tab::{Followed, Tab},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Those an HTTP request may do before it reads the page.
pub const ACTIONS: &[&str] = &[
    "click",
    "fill",
    "fill_form",
    "type",
    "press",
    "select",
    "check",
    "hover",
    "scroll",
    "set_files",
    "wait",
    "wait_for",
    "reload",
];

/// The longest wait there is, in milliseconds.
pub const LONGEST: u64 = 60_000;

/// Say what is wrong with an action before any of them is done.
pub fn validate(action: &Value) -> Result<(), String> {
    let name = action["name"].as_str().unwrap_or("");
    let args = &action["arguments"];
    let needs: &[&str] = match name {
        "click" | "check" | "hover" | "set_files" => &["selector"],
        "fill" => &["selector", "value"],
        "type" => &["selector", "text"],
        "select" => &["selector"],
        "fill_form" if !args["fields"].is_object() => {
            return Err("fill_form needs arguments.fields".into());
        }
        "press" => &["key"],
        "wait" if !args["time"].is_u64() => return Err("wait needs arguments.time".into()),
        "wait_for" if args["selector"].is_string() == args["script"].is_string() => {
            return Err("wait_for needs arguments.selector or arguments.script".into());
        }
        name if ACTIONS.contains(&name) => &[],
        _ => {
            return Err(format!(
                "Unknown action {name:?}. Use {}",
                ACTIONS.join(", ")
            ));
        }
    };
    match needs.iter().find(|key| !args[**key].is_string()) {
        Some(key) => Err(format!("{name} needs arguments.{key}")),
        None => Ok(()),
    }
}

/// Run `body` on the element, called `el`, that the selector finds first.
fn on(tab: &Tab, selector: &str, body: &str) -> Result<Value, String> {
    query::evaluate(
        tab,
        format!(
            "(()=>{{const el=document.querySelector({}); if(!el)throw Error('No matching element'); {body}}})()",
            json!(selector)
        ),
    )
}

/// What became of a page after something was done to it by hand.
pub fn followed(tab: &mut Tab) -> Result<String, String> {
    Ok(match tab.follow(true)? {
        Followed::Opened => json!({"url":tab.url,"status":tab.status}).to_string(),
        Followed::Saved => {
            json!({"downloaded":tab.files.last().map(crate::tab::File::about)}).to_string()
        }
        Followed::Stayed => "ok".into(),
        Followed::Missing(field) => format!("The form was not sent: check the field {field}"),
    })
}

fn press(tab: &Tab, key: &str) -> Result<(), String> {
    let code = match key.as_bytes() {
        [c] if c.is_ascii_alphabetic() => format!("Key{}", key.to_ascii_uppercase()),
        [c] if c.is_ascii_digit() => format!("Digit{key}"),
        [b' '] => "Space".into(),
        _ => key.to_owned(),
    };
    // A key that writes something is named by what it writes.
    let text = (key.chars().count() == 1).then_some(key);
    let down = json!({"type":"keyDown","key":key,"code":code,"text":text});
    let up = json!({"type":"keyUp","key":key,"code":code});
    query::evaluate(
        tab,
        format!("(__stintInput({down}),__stintInput({up}),true)"),
    )
    .map(drop)
}

/// Keep the page running for this long, or until it has nothing left to do,
/// and then the page it is left for.
pub fn linger(tab: &mut Tab, time: Duration) -> Result<(), String> {
    let until = Instant::now() + time;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let leaving = tab.run(move |page| {
            page.wait(left);
            page.is_leaving()
        })?;
        if !leaving {
            return Ok(());
        }
        tab.follow(false)?;
        if left.is_zero() {
            return Ok(());
        }
    }
}

/// Keep the page running until a script says something true, there or in the
/// page it is left for.
pub fn wait_until(tab: &mut Tab, script: &str, timeout: u64) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_millis(timeout);
    loop {
        let told = query::evaluate(tab, format!("Promise.resolve({script}\n).then(v=>!!v)"))?;
        if told == Value::Bool(true) {
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(format!("Condition unmet after {timeout} ms"));
        }
        let step = (deadline - now).min(Duration::from_millis(40));
        let leaving = tab.run(move |page| {
            page.wait(step);
            page.is_leaving()
        })?;
        if leaving {
            tab.follow(false)?;
        }
        // A page with no timers may return immediately.
        std::thread::sleep(step.saturating_sub(now.elapsed()));
    }
}

/// Do one of these, or answer nothing if it is not one of them.
pub fn act(tab: &mut Tab, name: &str, args: &Value) -> Option<Result<String, String>> {
    Some(match name {
        "type" | "press" | "select" | "check" | "hover" | "scroll" => touch(tab, name, args),
        "wait" => wait(tab, args),
        "fill_form" => fill_form(tab, args),
        "reload" => {
            let url = tab.url.clone();
            tab.load(&url)
                .map(|()| json!({"url":tab.url,"status":tab.status}).to_string())
        }
        "console" => console(tab).map(|said| said.to_string()),
        "get_cookies" => cookies(tab).map(|list| list.to_string()),
        "set_cookies" => set_cookies(tab, &args["cookies"]).map(|n| format!("{n} set")),
        "clear_cookies" => tab.cookies().map(|jar| {
            jar.remove(None, None, None);
            "ok".into()
        }),
        _ => return None,
    })
}

/// Fill in fields by what a person or a page calls them: a name, an id, a
/// label, a placeholder, or a CSS selector.
fn fill_form(tab: &mut Tab, args: &Value) -> Result<String, String> {
    if !args["fields"].is_object() {
        return Err("Expected fields as an object".into());
    }
    let submit = args["submit"] == true;
    let script = format!(
        r"(()=>{{const given=Object.entries({}), submit={submit};
        const all=[...document.querySelectorAll('input,select,textarea')].filter(el=>!['hidden','submit','button','reset','image'].includes(el.type));
        const plain=text=>(text||'').trim().replace(/[\s*:]+$/,'').replace(/\s+/g,' ').toLowerCase();
        const label=el=>[...document.querySelectorAll('label')].filter(l=>el.id&&l.getAttribute('for')===el.id||l.contains(el)).map(l=>plain(l.textContent));
        const find=key=>{{
          const by=[el=>el.getAttribute('name')===key, el=>el.id===key, el=>label(el).includes(plain(key)),
            el=>[el.getAttribute('aria-label'),el.getAttribute('placeholder')].some(text=>plain(text)===plain(key))];
          for(const is of by) {{ const found=all.filter(is); if(found.length) return found; }}
          try {{ return [...document.querySelectorAll(key)].filter(el=>'value' in el); }} catch {{ return []; }}
        }};
        const lost=given.filter(([key])=>!find(key).length).map(([key])=>key);
        if(lost.length) throw Error('No such field: '+lost.join(', '));
        let last;
        for(const [key,value] of given) {{
          const found=find(key), el=last=found[0];
          if(el.disabled) throw Error('Disabled: '+key);
          if(el.type==='radio') {{
            const one=found.find(el=>el.value===String(value)||label(el).includes(plain(String(value))));
            if(!one) throw Error('No such choice for '+key);
            if(!one.checked) one.click();
          }} else if(el.type==='checkbox') {{
            const wanted=Array.isArray(value)?value.map(String):null;
            for(const box of wanted?found:[el]) if(box.checked!==(wanted?wanted.includes(box.value):!!value)) box.click();
          }} else {{
            if(el.localName==='select') {{
              const wanted=[value].flat().map(String);
              const options=[...el.options].filter(o=>wanted.includes(o.value)||wanted.includes(o.textContent.trim()));
              if(!options.length) throw Error('No such choice for '+key);
              if(el.multiple) for(const o of el.options) o.selected=options.includes(o);
              else {{ el.value=options[0].value; options[0].selected=true; }}
            }} else {{ el.focus(); el.value=String(value); }}
            for(const type of ['input','change']) el.dispatchEvent(new Event(type,{{bubbles:true}}));
          }}
        }}
        if(submit) {{
          const form=last?.form??last?.closest('form');
          if(!form) throw Error('The fields are in no form');
          form.requestSubmit(form.querySelector('button:not([type]),[type=submit],[type=image]'));
        }}
        return true}})()",
        args["fields"]
    );
    query::evaluate(tab, script)?;
    followed(tab)
}

fn wait(tab: &mut Tab, args: &Value) -> Result<String, String> {
    let time = args["time"].as_u64().filter(|time| *time <= LONGEST);
    let time = time.ok_or("time must be 0..60000 ms")?;
    let time = Duration::from_millis(time);
    let started = Instant::now();
    linger(tab, time)?;
    // A page with nothing to do does not wait, but its caller asked to.
    std::thread::sleep(time.saturating_sub(started.elapsed()));
    Ok("ok".into())
}

fn touch(tab: &mut Tab, name: &str, args: &Value) -> Result<String, String> {
    let selector = args["selector"].as_str();
    let needed = || selector.ok_or("Missing string argument selector");
    match name {
        "type" | "press" => {
            if let Some(selector) = selector {
                on(tab, selector, "el.focus(); return true")?;
            } else if name == "type" {
                needed()?;
            }
            let given = args[if name == "type" { "text" } else { "key" }].as_str();
            let given = given.ok_or("Missing string argument text or key")?;
            if name == "press" {
                press(tab, given)?;
            } else {
                if given.len() > 10_000 {
                    return Err("type takes at most 10000 bytes. Use fill".into());
                }
                for c in given.chars() {
                    let key = if c == '\n' {
                        "Enter".into()
                    } else {
                        c.to_string()
                    };
                    press(tab, &key)?;
                }
            }
        }
        "select" => {
            let value = match (&args["value"], &args["label"]) {
                (Value::String(value), _) => json!([value]),
                (Value::Array(values), _) => json!(values),
                (_, Value::String(label)) => json!({ "label": label }),
                _ => return Err("select needs value or label".into()),
            };
            let body = format!(
                r"if(el.localName!=='select' || el.disabled) throw Error('Expected an enabled select');
                const wanted={value}, is=o=>wanted.label!==undefined ? o.label===wanted.label||o.textContent.trim()===wanted.label : wanted.includes(o.value);
                const found=Array.from(el.options).filter(is);
                if(!found.length && !(Array.isArray(wanted) && !wanted.length)) throw Error('No such option');
                if(el.multiple) for(const o of el.options) o.selected=found.includes(o); else if(found.length) el.value=found[0].value, found[0].selected=true;
                for(const type of ['input','change']) el.dispatchEvent(new Event(type,{{bubbles:true}}));
                return true"
            );
            on(tab, needed()?, &body)?;
        }
        "check" => {
            let checked = args["checked"].as_bool().unwrap_or(true);
            let body = format!(
                "if(!('checked' in el) || el.disabled) throw Error('Expected an enabled checkbox or radio');
                if(el.checked!=={checked}) el.click();
                if(el.checked!=={checked}) throw Error('It did not change');
                return true"
            );
            on(tab, needed()?, &body)?;
        }
        "hover" => {
            let body = "for(const type of ['pointerover','pointerenter','mouseover','mouseenter','pointermove','mousemove'])
                el.dispatchEvent(new (type.startsWith('p')?PointerEvent:MouseEvent)(type,{bubbles:!type.endsWith('enter'),cancelable:true,composed:true}));
                return true";
            on(tab, needed()?, body)?;
        }
        _ => {
            let place = match selector {
                Some(selector) => {
                    let body = "return el.getBoundingClientRect().top+scrollY";
                    on(tab, selector, body)?.as_f64().unwrap_or(0.0)
                }
                None if args["y"].is_number() => args["y"].as_f64().unwrap_or(0.0),
                None => f64::from(i32::MAX),
            };
            let script = format!(
                "(()=>{{const y=Math.max(0,Math.min({place},document.documentElement.scrollHeight-innerHeight));
                if(y!==scrollY) scrollTo(0,y);
                // One that is there already may still have more to show.
                else document.dispatchEvent(new Event('scroll',{{bubbles:true}}));
                return new Promise(done=>requestAnimationFrame(()=>done(true)))}})()"
            );
            query::evaluate(tab, script)?;
        }
    }
    followed(tab)
}

/// What the page said on its console since this was last asked.
pub fn console(tab: &Tab) -> Result<Value, String> {
    let said = tab.run(|page| page.console())?;
    let said = said.into_iter();
    Ok(said
        .map(|entry| json!({"level":entry.level.as_str(),"text":entry.text}))
        .collect())
}

/// Every cookie of the tab's session.
pub fn cookies(tab: &Tab) -> Result<Value, String> {
    serde_json::from_str(&tab.cookies()?.save()).map_err(|e| e.to_string())
}

/// Take cookies as [`cookies`] gives them. One that names no domain is for
/// the page that is open.
pub fn set_cookies(tab: &Tab, cookies: &Value) -> Result<usize, String> {
    let mut list = cookies.as_array().cloned().ok_or("Expected cookies")?;
    for cookie in &mut list {
        if !cookie.is_object() {
            return Err("Expected cookies as objects".into());
        }
        if cookie["domain"].is_null() && cookie["url"].is_null() {
            cookie["url"] = json!(tab.url);
        }
    }
    let list = Value::Array(list).to_string();
    // All of them or none.
    stint_net::Jar::default().load(&list)?;
    tab.cookies()?.load(&list)
}
