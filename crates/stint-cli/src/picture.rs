//! How a picture or a PDF of a page is to look, as clients say it.
use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};

/// How a PNG or JPEG is made.
#[derive(Args, Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Picture {
    /// Pixels to each CSS pixel, 0.1 to 4: 2 is what a sharp screen shows.
    #[arg(long, value_name = "N")]
    pub scale: Option<f64>,

    /// Have the page as for someone who prefers dark colors.
    #[arg(long)]
    pub dark: bool,

    /// Leave out the white behind a page that has no background. PNG only.
    #[arg(long)]
    pub transparent: bool,

    /// How good a JPEG is, 1 to 100.
    #[arg(long, value_name = "N")]
    pub quality: Option<u8>,

    /// Picture only the first element this CSS selector matches.
    #[arg(long, value_name = "CSS")]
    pub selector: Option<String>,

    /// Picture only this part of the page, as `x,y,width,height`.
    #[arg(
        long,
        value_name = "X,Y,W,H",
        value_delimiter = ',',
        num_args = 1,
        conflicts_with = "selector"
    )]
    pub clip: Option<Vec<f64>>,
}

impl Picture {
    pub fn check(&self, format: &str) -> Result<(), String> {
        if self.scale.is_some_and(|n| !(0.1..=4.0).contains(&n)) {
            return Err("A picture's scale is 0.1 to 4".into());
        }
        if self.quality.is_some_and(|n| !(1..=100).contains(&n)) {
            return Err("A picture's quality is 1 to 100".into());
        }
        if self.transparent && format == "jpeg" {
            return Err("A JPEG cannot be transparent. Use PNG".into());
        }
        if let Some(clip) = &self.clip {
            let fits = clip.len() == 4
                && clip.iter().all(|n| (0.0..=16384.0).contains(n))
                && clip[2] >= 1.0
                && clip[3] >= 1.0;
            if !fits || self.selector.is_some() {
                return Err("clip is x, y, width and height, and goes without a selector".into());
            }
        }
        if let Some(selector) = &self.selector {
            stint_dom::SelectorList::parse(selector).map_err(|e| format!("selector: {e}"))?;
        }
        Ok(())
    }
}

/// How a PDF is laid out on pages. Without any of it, it is one page as long
/// as the document.
#[derive(Args, Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Paper {
    /// Lay it out on paper: a3, a4, a5, letter, legal, tabloid, or a width
    /// and height such as `210mmx297mm`.
    #[arg(long, value_name = "SIZE")]
    pub paper: Option<String>,

    /// Turn the paper on its side.
    #[arg(long)]
    pub landscape: bool,

    /// Room around each page, as CSS has it: one to four lengths, such as
    /// `1cm` or `0.5in 1in`. 0.4in otherwise.
    #[arg(long, value_name = "LENGTHS")]
    pub margin: Option<String>,

    /// Keep only these pages, such as `1-3,5,8-`.
    #[arg(long, value_name = "PAGES")]
    pub pages: Option<String>,

    /// A line at the top of each page, in which `{page}`, `{pages}`,
    /// `{title}`, `{url}` and `{date}` stand for those.
    #[arg(long, value_name = "TEXT")]
    pub header: Option<String>,

    /// The same at the bottom.
    #[arg(long, value_name = "TEXT")]
    pub footer: Option<String>,

    /// Leave out background colors and images, as printers do.
    #[arg(long)]
    pub no_background: bool,

    /// How large the page is on the paper, 0.1 to 2.
    #[arg(long = "scale", value_name = "N")]
    pub scale: Option<f64>,
}

/// A length in points, of which there are 72 to an inch.
fn points(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase();
    let at = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let unit = match &text[at..] {
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "pt" => 1.0,
        "px" | "" => 0.75,
        _ => return None,
    };
    let length = text[..at].trim().parse::<f64>().ok()? * unit;
    (0.0..=14400.0).contains(&length).then_some(length)
}

fn paper(name: &str) -> Option<(f64, f64)> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "a3" => (841.89, 1190.55),
        "a4" => (595.28, 841.89),
        "a5" => (419.53, 595.28),
        "letter" => (612.0, 792.0),
        "legal" => (612.0, 1008.0),
        "tabloid" => (792.0, 1224.0),
        size => {
            let (width, height) = size
                .split_once(['x', '×'])
                .filter(|_| !size.contains("px"))?;
            let (width, height) = (points(width)?, points(height)?);
            if width < 36.0 || height < 36.0 {
                return None;
            }
            (width, height)
        }
    })
}

/// The pages wanted, as pairs of the first and the last, which may be open.
fn ranges(text: &str) -> Option<Vec<(u32, Option<u32>)>> {
    let one = |text: &str| text.trim().parse::<u32>().ok().filter(|n| *n > 0);
    let list: Option<Vec<_>> = text
        .split(',')
        .map(|part| match part.split_once('-') {
            None => one(part).map(|n| (n, Some(n))),
            Some((from, to)) => {
                let from = if from.trim().is_empty() {
                    1
                } else {
                    one(from)?
                };
                let to = if to.trim().is_empty() {
                    None
                } else {
                    Some(one(to)?)
                };
                to.is_none_or(|to| to >= from).then_some((from, to))
            }
        })
        .collect();
    list.filter(|list| list.len() <= 100)
}

impl Paper {
    /// What a renderer is told: lengths in points, or nothing for the one
    /// long page.
    pub fn told(&self) -> Result<Option<Value>, String> {
        if *self == Self::default() {
            return Ok(None);
        }
        let (mut width, mut height) = match &self.paper {
            None => (595.28, 841.89),
            Some(name) => paper(name).ok_or_else(|| {
                format!("{name:?} is no paper. Use a4, letter or a size such as 210mmx297mm")
            })?,
        };
        if self.landscape {
            std::mem::swap(&mut width, &mut height);
        }
        let margin = match &self.margin {
            None => vec![28.8],
            Some(text) => text
                .split_whitespace()
                .map(points)
                .collect::<Option<Vec<_>>>()
                .ok_or("margin is one to four lengths, such as 1cm")?,
        };
        let [top, right, bottom, left] = match margin[..] {
            [all] => [all; 4],
            [ends, sides] => [ends, sides, ends, sides],
            [top, sides, bottom] => [top, sides, bottom, sides],
            [top, right, bottom, left] => [top, right, bottom, left],
            _ => return Err("margin is one to four lengths, such as 1cm".into()),
        };
        if left + right > width - 36.0 || top + bottom > height - 36.0 {
            return Err("The margins leave no room on the paper".into());
        }
        let scale = self.scale.unwrap_or(1.0);
        if !(0.1..=2.0).contains(&scale) {
            return Err("A PDF's scale is 0.1 to 2".into());
        }
        let pages = match &self.pages {
            None => Vec::new(),
            Some(text) => ranges(text).ok_or("pages are such as 1-3,5,8-")?,
        };
        if [&self.header, &self.footer]
            .iter()
            .any(|line| line.as_ref().is_some_and(|line| line.len() > 1000))
        {
            return Err("A header or footer holds 1000 bytes".into());
        }
        Ok(Some(
            json!({"width":width,"height":height,"margin":[top,right,bottom,left],
            "scale":scale,"background":!self.no_background,"pages":pages,
            "header":self.header,"footer":self.footer}),
        ))
    }
}

/// `1280x720`, as a command line has it.
pub fn viewport(text: &str) -> Result<(u32, u32), String> {
    let size = text.split_once('x').and_then(|(width, height)| {
        let one = |n: &str| n.parse().ok().filter(|n| (1..=4096).contains(n));
        Some((one(width)?, one(height)?))
    });
    size.ok_or_else(|| "a viewport is such as 1280x720, up to 4096 each".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_is_measured_in_points() {
        let told = |paper: Paper| paper.told();
        assert_eq!(told(Paper::default()), Ok(None));
        let given = Paper {
            paper: Some("Letter".into()),
            landscape: true,
            margin: Some("1in 0.5in".into()),
            pages: Some("1-2, 4,6-".into()),
            ..Paper::default()
        };
        let value = told(given).unwrap().unwrap();
        assert_eq!(
            (&value["width"], &value["height"]),
            (&json!(792.0), &json!(612.0))
        );
        assert_eq!(value["margin"], json!([72.0, 36.0, 72.0, 36.0]));
        assert_eq!(value["pages"], json!([[1, 2], [4, 4], [6, null]]));
        assert_eq!(paper("210mmx297mm").map(|(w, _)| w.round()), Some(595.0));
        for (size, margin, pages) in [
            (Some("a9"), None, None),
            (Some("1mmx1mm"), None, None),
            (None, Some("5in"), None),
            (None, Some("1 2 3 4 5"), None),
            (None, None, Some("0")),
            (None, None, Some("3-1")),
        ] {
            let own = |text: Option<&str>| text.map(str::to_owned);
            let wrong = Paper {
                paper: own(size),
                margin: own(margin),
                pages: own(pages),
                ..Paper::default()
            };
            assert!(told(wrong).is_err(), "{size:?} {margin:?} {pages:?}");
        }
    }

    #[test]
    fn a_picture_that_cannot_be_is_refused() {
        let check = |picture: Value, format| {
            serde_json::from_value::<Picture>(picture)
                .unwrap()
                .check(format)
        };
        assert!(check(json!({"scale":2,"dark":true,"transparent":true}), "png").is_ok());
        assert!(check(json!({"clip":[0,0,10,10]}), "png").is_ok());
        for (picture, format) in [
            (json!({"scale":9}), "png"),
            (json!({"transparent":true}), "jpeg"),
            (json!({"quality":0}), "jpeg"),
            (json!({"clip":[0,0,10]}), "png"),
            (json!({"selector":"a["}), "png"),
        ] {
            assert!(check(picture.clone(), format).is_err(), "{picture}");
        }
    }
}
