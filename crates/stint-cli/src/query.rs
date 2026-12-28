//! One extraction implementation for the CLI and MCP.
use crate::tab::Tab;
use serde_json::{Value, json};
use std::process::ExitCode;
use stint_js::JsValue;

pub fn evaluate(tab: &Tab, script: String) -> Result<Value, String> {
    let value = tab
        .run(move |page| page.evaluate(&script, true, true))?
        .map_err(|e| e.describe())?;
    match value {
        JsValue::String(s) => serde_json::from_str(&s).map_err(|e| e.to_string()),
        JsValue::Undefined => Ok(Value::Null),
        _ => Err("Could not serialize evaluation result".into()),
    }
}

pub fn read(tab: &Tab, format: &str, selector: Option<&str>) -> Result<String, String> {
    if format == "snapshot" {
        return crate::snapshot::read(tab, selector, false, 100).map(|v| v.to_string());
    }
    if selector.is_none() {
        match format {
            "text" => return tab.run(|p| p.text()),
            "html" => return tab.run(|p| p.html()),
            _ => {}
        }
    }
    let value = evaluate(
        tab,
        format!(
            "({})({}, {})",
            include_str!("query.js"),
            json!(format),
            json!(selector)
        ),
    )?;
    Ok(if let Value::String(s) = value {
        s
    } else {
        value.to_string()
    })
}

pub fn run(
    url: String,
    format: &str,
    selector: Option<&str>,
    script: Option<String>,
    settle: u64,
) -> ExitCode {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut tab = Tab::new(rt.handle(), Default::default());
    tab.settle = std::time::Duration::from_millis(settle);
    let result = tab.load(&url).and_then(|()| match script {
        Some(source) => evaluate(&tab, source).map(|v| v.to_string()),
        None => read(&tab, format, selector),
    });
    match result {
        Ok(data) => {
            println!("{data}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("stint: {err}");
            ExitCode::FAILURE
        }
    }
}
