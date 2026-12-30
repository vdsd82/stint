//! What a site shows of its brand: its name, logos, colors, fonts, profiles
//! elsewhere, and what it says of the company.
use crate::{query, tab::Tab};
use clap::Args;
use serde_json::{Map, Value, json};
use std::process::ExitCode;
use stint_core::Cascade;
use stint_dom::{NodeKey, Step};

/// The most elements whose colors are counted.
const MAX_ELEMENTS: usize = 8000;
/// The most elements of one kind whose whole style is told.
const MAX_ALIKE: usize = 60;
/// The most `@font-face` rules told, and how long one may be.
const MAX_FACES: usize = 400;
const MAX_FACE: usize = 8 << 10;

/// What is told of an element's style.
const TOLD: &[&str] = &[
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-weight",
    "line-height",
    "letter-spacing",
    "text-transform",
    "text-decoration-line",
    "border-top-width",
    "border-top-style",
    "border-top-color",
    "border-top-left-radius",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "box-shadow",
];

#[derive(Args, Clone, Debug)]
#[group(skip)]
pub struct Brand {
    /// The site's address. `https://` may be left out.
    pub url: String,

    /// Keep running the page's timers for this long after it has loaded.
    #[arg(long, value_name = "MS", default_value_t = 1000)]
    pub settle: u64,
}

/// Which kind of element this is, if its whole style is of use.
fn kind(page: &Cascade<'_>, key: NodeKey) -> Option<&'static str> {
    let document = page.document;
    let attribute = |name| document.attribute(key, name).unwrap_or_default();
    let class = attribute("class").to_ascii_lowercase();
    let pressed = ["btn", "button", "cta"]
        .iter()
        .any(|word| class.contains(word));
    Some(match &**document.local_name(key)? {
        "html" => "html",
        "body" => "body",
        "h1" => "h1",
        "h2" => "h2",
        "h3" => "h3",
        "h4" => "h4",
        "p" => "p",
        "button" => "button",
        "input" if attribute("type").eq_ignore_ascii_case("submit") => "button",
        "a" if pressed => "button",
        "a" => "a",
        "div" | "main" if attribute("role") != "button" => "wrap",
        _ if attribute("role") == "button" => "button",
        _ => return None,
    })
}

/// The `@font-face` rules of a stylesheet, without the braces around them.
fn faces(css: &str) -> impl Iterator<Item = &str> {
    css.split("@font-face").skip(1).filter_map(|rest| {
        let inside = rest.trim_start().strip_prefix('{')?;
        let end = inside.find('}')?;
        (end <= MAX_FACE).then(|| &inside[..end])
    })
}

/// What the styles come to, for `brand.js`: elements go by their place in
/// tree order. Those `removed` are not displayed.
fn styles(page: &Cascade<'_>, removed: &[usize]) -> Value {
    let value = |key: NodeKey, name: &str| {
        let value = page.computed.value(page.setting, key, name);
        value.map(|value| value.to_string()).unwrap_or_default()
    };
    let document = page.document;
    let (mut elements, mut kinds) = (Vec::new(), Map::new());
    let mut colors: Map<String, Value> = Map::new();
    let mut count = |color: String, at: usize| {
        let counts = colors.entry(color).or_insert_with(|| json!([0, 0]));
        counts[at] = json!(counts[at].as_u64().unwrap_or(0) + 1);
    };
    let (mut place, mut looked, mut within_removed) = (0, 0, None);
    let mut variables = Map::new();
    document.visit(document.document_node(), |step| {
        match step {
            Step::Enter(key) if document.is_element(key) => {
                let here = place;
                place += 1;
                let unseen = matches!(
                    document.local_name(key).map(|name| &**name),
                    Some("head" | "script" | "style" | "noscript" | "template")
                );
                if within_removed.is_none() && (unseen || removed.binary_search(&here).is_ok()) {
                    within_removed = Some(key);
                }
                if within_removed.is_some() {
                    return true;
                }
                looked += 1;
                if looked > MAX_ELEMENTS {
                    return false;
                }
                count(value(key, "background-color"), 0);
                let speaks = document.children(key).any(|child| {
                    !document.is_element(child) && !document.text_content(child).trim().is_empty()
                });
                if speaks {
                    count(value(key, "color"), 1);
                }
                let Some(kind) = kind(page, key) else {
                    return true;
                };
                if kind == "html" {
                    for name in page.computed.others(page.setting, key) {
                        let lower = name.to_ascii_lowercase();
                        if ["brand", "primary", "accent"]
                            .iter()
                            .any(|word| lower.contains(word))
                        {
                            variables.insert(name.clone(), json!(value(key, &name)));
                        }
                    }
                }
                let alike = kinds.entry(kind).or_insert_with(|| json!(0));
                let before = alike.as_u64().unwrap_or(0);
                if before < MAX_ALIKE as u64 {
                    *alike = json!(before + 1);
                    let told: Vec<_> = TOLD.iter().map(|name| value(key, name)).collect();
                    elements.push(json!([here, kind, told]));
                }
            }
            Step::Leave(key) if within_removed == Some(key) => within_removed = None,
            _ => {}
        }
        true
    });
    let faces: Vec<_> = page
        .sheets
        .iter()
        .flat_map(|(base, css)| faces(css).map(move |face| json!([base, face])))
        .take(MAX_FACES)
        .collect();
    json!({"told":TOLD,"elements":elements,"colors":colors,"variables":variables,"faces":faces})
}

/// The brand of the site whose page is open.
pub fn look(tab: &Tab) -> Result<Value, String> {
    // The page of an error, or of a check for robots, is not the site's.
    if tab.status >= 400 {
        return Err(format!(
            "The page answered with status {}, so it does not show the site's brand",
            tab.status
        ));
    }
    let value = tab
        .run(|page| {
            // In one job, so that the page cannot change between.
            let hidden = page.hidden();
            let styles = page.styled(|page| styles(page, &hidden.removed));
            let script = include_str!("brand.js");
            let source = query::reading(&hidden, "document", script, &styles.to_string());
            page.evaluate(&source, true, true)
        })?
        .map_err(|error| error.describe())?;
    query::decode(value)
}

impl Brand {
    fn report(&self) -> Result<Value, String> {
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        let mut tab = Tab::new(runtime.handle(), Default::default());
        tab.settle = std::time::Duration::from_millis(self.settle);
        let url = if self.url.contains("://") {
            self.url.clone()
        } else {
            format!("https://{}", self.url)
        };
        tab.load(&url)?;
        let brand = look(&tab);
        if brand.is_ok() || self.settle == 0 || tab.status >= 400 {
            return brand;
        }
        // One whose timers never end is stopped at a limit, and then answers
        // no more. What it shows once loaded is there without them.
        tab.settle = std::time::Duration::ZERO;
        tab.load(&url)?;
        look(&tab)
    }

    pub fn run(&self) -> ExitCode {
        match self.report() {
            Ok(report) => {
                println!("{report:#}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("stint: {error}");
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::faces;

    #[test]
    fn font_faces_are_cut_out_of_a_stylesheet() {
        let css = "a{}@font-face{font-family:A;src:url(a.woff2)}b{}@font-face {font-family:B}@font-face{open";
        let found: Vec<_> = faces(css).collect();
        assert_eq!(found, ["font-family:A;src:url(a.woff2)", "font-family:B"]);
    }
}
