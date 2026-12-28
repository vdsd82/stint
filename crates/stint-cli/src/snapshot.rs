//! CLI and MCP share the outline. Only the dedicated MCP tool saves a baseline.
use crate::{query, tab::Tab};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct Snapshot {
    scope: Option<String>,
    interactive: bool,
    limit: u64,
    outline: Value,
}

pub fn read(
    tab: &Tab,
    scope: Option<&str>,
    interactive: bool,
    limit: u64,
) -> Result<Value, String> {
    query::evaluate(
        tab,
        format!(
            "({})({}, {interactive}, {limit})",
            include_str!("snapshot.js"),
            json!(scope)
        ),
    )
}
fn index(outline: &Value) -> BTreeMap<&str, &Value> {
    outline["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| Some((node["selector"].as_str()?, node)))
        .collect()
}
fn diff(before: &Value, after: &Value) -> Value {
    let old = index(before);
    let new = index(after);
    let mut added = vec![];
    let mut changed = vec![];
    for (selector, node) in &new {
        match old.get(selector) {
            None => added.push(node),
            Some(prev) if prev != node => changed.push(node),
            _ => {}
        }
    }
    let removed: Vec<_> = old.keys().filter(|s| !new.contains_key(**s)).collect();
    json!({"added":added,"changed":changed,"removed":removed,"truncated":after["truncated"]})
}
pub fn tool(tab: &mut Tab, args: &Value) -> Result<String, String> {
    let boolean = |key: &str| match args.get(key) {
        None => Ok(false),
        Some(v) => v.as_bool().ok_or_else(|| format!("{key} must be boolean")),
    };
    let interactive = boolean("interactive")?;
    let scope = args
        .get("selector")
        .map(|v| v.as_str().ok_or("selector must be a string"))
        .transpose()?;
    let limit = match args.get("limit") {
        None => 100,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=500).contains(n))
            .ok_or("limit must be 1..500")?,
    };
    let previous = if boolean("diff")? {
        Some(
            tab.snapshot
                .as_ref()
                .filter(|s| {
                    s.scope.as_deref() == scope && s.interactive == interactive && s.limit == limit
                })
                .ok_or("Take a snapshot with the same options on this page first")?,
        )
    } else {
        None
    };
    let outline = read(tab, scope, interactive, limit)?;
    let result = if let Some(old) = previous {
        if old.outline["truncated"] != false || outline["truncated"] != false {
            return Err("Cannot compare truncated snapshots. Narrow the selector or raise the limit and take a new snapshot".into());
        }
        diff(&old.outline, &outline).to_string()
    } else {
        outline.to_string()
    };
    tab.snapshot = Some(Snapshot {
        scope: scope.map(str::to_owned),
        interactive,
        limit,
        outline,
    });
    Ok(result)
}
