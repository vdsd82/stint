//! Resolve a single flex or grid formatting context on demand.
use serde_json::Value;
use taffy::prelude::*;

fn number(v: &Value) -> Option<f32> {
    v.as_f64().filter(|n| n.abs() <= 1e7).map(|n| n as f32)
}
fn dim(v: &Value) -> Dimension {
    number(v).map_or_else(auto, length)
}
fn align(v: &Value) -> Option<AlignItems> {
    Some(match v.as_str()? {
        "center" => AlignItems::Center,
        "start" => AlignItems::Start,
        "end" => AlignItems::End,
        "flex-end" => AlignItems::FlexEnd,
        "flex-start" => AlignItems::FlexStart,
        "stretch" => AlignItems::Stretch,
        "baseline" => AlignItems::Baseline,
        _ => return None,
    })
}
fn distribute(v: &Value) -> Option<AlignContent> {
    Some(match v.as_str()? {
        "center" => AlignContent::Center,
        "start" => AlignContent::Start,
        "end" => AlignContent::End,
        "flex-end" => AlignContent::FlexEnd,
        "flex-start" => AlignContent::FlexStart,
        "stretch" => AlignContent::Stretch,
        "space-around" => AlignContent::SpaceAround,
        "space-between" => AlignContent::SpaceBetween,
        "space-evenly" => AlignContent::SpaceEvenly,
        _ => return None,
    })
}
fn tracks(v: &Value) -> Option<Vec<GridTemplateComponent<String>>> {
    let list = v.as_array()?;
    if list.len() > 128 {
        return None;
    }
    list.iter()
        .map(|t| {
            let min = number(&t[0]).map_or_else(auto, length);
            let max = if let Some(n) = number(&t[2]) {
                fr(n)
            } else {
                number(&t[1]).map_or_else(auto, length)
            };
            Some(minmax(min, max))
        })
        .collect()
}
fn placement(v: &Value) -> Line<GridPlacement<String>> {
    let mut result = Line {
        start: auto(),
        end: auto(),
    };
    for (i, part) in v
        .as_str()
        .unwrap_or_default()
        .split('/')
        .take(2)
        .enumerate()
    {
        let part = part.trim();
        let dest = if i == 0 {
            &mut result.start
        } else {
            &mut result.end
        };
        if let Some(n) = part
            .strip_prefix("span ")
            .and_then(|n| n.parse::<u16>().ok())
            .filter(|n| (1..=64).contains(n))
        {
            *dest = span(n)
        } else if let Ok(n) = part.parse::<i16>()
            && n != 0
            && (-128..=128).contains(&n)
        {
            *dest = line(n)
        }
    }
    result
}
pub fn compute(spec: &str) -> Option<String> {
    if spec.len() > 1 << 20 {
        return None;
    }
    let s: Value = serde_json::from_str(spec).ok()?;
    let items = s["items"].as_array()?;
    let grid = s["grid"].as_bool()?;
    if items.len() > if grid { 256 } else { 4096 } {
        return None;
    }
    let mut tree = TaffyTree::<()>::new();
    tree.disable_rounding();
    let mut children = Vec::new();
    for item in items {
        let c = &item["css"];
        children.push(
            tree.new_leaf(Style {
                size: Size {
                    width: dim(&item["w"]),
                    height: dim(&item["h"]),
                },
                min_size: Size {
                    width: dim(&item["minW"]),
                    height: dim(&item["minH"]),
                },
                max_size: Size {
                    width: dim(&item["maxW"]),
                    height: dim(&item["maxH"]),
                },
                flex_grow: number(&item["grow"]).unwrap_or(0.0),
                flex_shrink: number(&item["shrink"]).unwrap_or(1.0),
                flex_basis: dim(&item["basis"]),
                align_self: align(&c["align-self"]),
                justify_self: align(&c["justify-self"]),
                grid_column: placement(&c["grid-column"]),
                grid_row: placement(&c["grid-row"]),
                ..Style::default()
            })
            .ok()?,
        );
    }
    let c = &s["css"];
    let root = tree
        .new_with_children(
            Style {
                display: if grid { Display::Grid } else { Display::Flex },
                size: Size {
                    width: dim(&s["w"]),
                    height: dim(&s["h"]),
                },
                gap: Size {
                    width: length(number(&s["gap"])?),
                    height: length(number(&s["rowGap"])?),
                },
                align_items: align(&c["align-items"]),
                justify_items: align(&c["justify-items"]),
                align_content: distribute(&c["align-content"]),
                justify_content: distribute(&c["justify-content"]),
                flex_direction: match c["flex-direction"].as_str() {
                    Some("column") => FlexDirection::Column,
                    Some("column-reverse") => FlexDirection::ColumnReverse,
                    Some("row-reverse") => FlexDirection::RowReverse,
                    _ => FlexDirection::Row,
                },
                flex_wrap: match c["flex-wrap"].as_str() {
                    Some("wrap") => FlexWrap::Wrap,
                    Some("wrap-reverse") => FlexWrap::WrapReverse,
                    _ => FlexWrap::NoWrap,
                },
                grid_template_columns: tracks(&s["columns"])?,
                grid_template_rows: tracks(&s["rows"])?,
                ..Style::default()
            },
            &children,
        )
        .ok()?;
    tree.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let mut boxes = Vec::new();
    for child in children {
        let b = tree.layout(child).ok()?;
        boxes.push([b.location.x, b.location.y, b.size.width, b.size.height]);
    }
    serde_json::to_string(&(tree.layout(root).ok()?.size.height, boxes)).ok()
}
