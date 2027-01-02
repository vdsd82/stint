//! One extraction implementation for the CLI and MCP.
use crate::tab::Tab;
use serde_json::{Value, json};
use std::process::ExitCode;
use stint_js::JsValue;

pub fn evaluate(tab: &Tab, script: String) -> Result<Value, String> {
    let value = tab
        .run(move |page| page.evaluate(&script, true, true))?
        .map_err(|e| e.describe())?;
    decode(value)
}

pub fn decode(value: JsValue) -> Result<Value, String> {
    match value {
        JsValue::String(s) => serde_json::from_str(&s).map_err(|e| e.to_string()),
        JsValue::Undefined => Ok(Value::Null),
        _ => Err("Could not serialize evaluation result".into()),
    }
}

/// Call one of the scripts that read a page, `query.js` or `extract.js`, on
/// the tab's page or on `html` parsed apart from it. The script gets `shown`,
/// which reads text without what the page's styles hide.
pub fn extract(
    tab: &Tab,
    html: Option<&str>,
    script: &'static str,
    arguments: String,
) -> Result<Value, String> {
    // The parsed document is where `DOMParser` put it.
    let parsed = html.map(|html| {
        let document = stint_dom::parse_html(html.as_bytes()).document;
        let styles = stint_dom::Styles::in_document(&document, tab.size);
        stint_dom::hidden_elements(&document, &styles)
    });
    let document = if parsed.is_some() {
        "globalThis.__parsed"
    } else {
        "document"
    };
    let value = tab
        .run(move |page| {
            // Found in the same job, so that the page cannot change between.
            let hidden = parsed.unwrap_or_else(|| page.hidden());
            page.evaluate(&reading(&hidden, document, script, &arguments), true, true)
        })?
        .map_err(|e| e.describe())?;
    decode(value)
}

/// The source that calls `script` on `document`, for the elements hidden.
pub fn reading(
    hidden: &stint_dom::Hidden,
    document: &str,
    script: &str,
    arguments: &str,
) -> String {
    format!(
        "((document)=>((shown)=>({script})({arguments}))(({})(document,{})))({document})",
        include_str!("hidden.js"),
        json!([
            hidden.removed,
            hidden.invisible,
            hidden.lined,
            hidden.spaced
        ]),
    )
}

/// What a loaded page says in one of the formats, or of what `selector`
/// matches.
pub fn ask(
    page: &mut stint_core::loader::LivePage<'_>,
    format: &str,
    selector: Option<&str>,
) -> Result<Value, String> {
    let hidden = page.hidden();
    let arguments = format!("{}, {}", json!(format), json!(selector));
    let source = reading(&hidden, "document", include_str!("query.js"), &arguments);
    let value = page.evaluate(&source, true, true);
    decode(value.map_err(|error| error.describe())?)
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
    let arguments = format!("{}, {}", json!(format), json!(selector));
    let value = extract(tab, None, include_str!("query.js"), arguments)?;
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

/// Print the addresses of a page's site.
pub fn map(url: &str, sitemap: crate::crawl::Sitemap, settle: u64) -> ExitCode {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let settle = std::time::Duration::from_millis(settle);
    match crate::crawl::map(rt.handle(), url, sitemap, settle) {
        Ok(found) => {
            println!("{found}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("stint: {err}");
            ExitCode::FAILURE
        }
    }
}
