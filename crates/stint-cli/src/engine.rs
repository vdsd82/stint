//! Pictures of a page where the system has no WebKit: the document as its
//! scripts left it, laid out and drawn by Blitz. What it needs from the
//! network comes through the page's own client, by the same rules.
use crate::{query, render::Shot, tab::Tab};
use anyrender::{ImageRenderer as _, PaintScene as _};
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{
    BaseDocument, DocumentConfig, FontContext, NodeId, UserAgentStylesheet, qual_name,
};
use blitz_html::HtmlDocument;
use blitz_traits::{
    net::{Bytes, NetHandler, NetProvider, Request},
    shell::{ColorScheme, Viewport},
    time::Timestamp,
};
use parley::fontique::{
    Blob, Collection, CollectionOptions, FamilyId, FontInfoOverride, GenericFamily, Script,
    SourceCache,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};
use stint_net::Destination;

/// How long the styles, images and fonts of one picture may take together.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long laying out and drawing may take between two of those.
const WORK: Duration = Duration::from_secs(20);
/// Pages nest deeply, and so does laying them out.
const STACK: usize = 256 << 20;
/// The most pages drawn for one PDF.
const MOST_PAGES: usize = 200;
/// The tallest picture drawn, in its own pixels.
const TALLEST: f64 = 16384.0;

type Wanted = Vec<(String, Destination)>;
type Found = Vec<Option<(String, Vec<u8>)>>;

/// What the thread that draws says to the one that has the tab.
enum Said {
    Needs(Wanted),
    Done(Result<Vec<u8>, String>),
}

/// What is not in the document's HTML: the pixels of each canvas, what each
/// field holds, and the styles its scripts wrote.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Live {
    canvases: Vec<(u32, u32, Option<String>)>,
    fields: Vec<Option<String>>,
    styles: Vec<String>,
}

const LIVE: &str = r"(() => {
  let pixels = 16 * 1024 * 1024;
  const [owned, adopted] = JSON.parse(document.__stintScriptedStyles ?? '[[],[]]');
  return {
    canvases: Array.from(document.querySelectorAll('canvas'), el => {
      const {width, height} = el, fits = width && height && width <= 4096 && height <= 4096 && width * height <= pixels;
      if (fits) pixels -= width * height;
      let data = null;
      try { if (fits) data = el.toDataURL(); } catch {}
      return [width, height, data];
    }),
    fields: Array.from(document.querySelectorAll('input, textarea'), el => el.type === 'password' ? '•'.repeat(el.value.length) : typeof el.value === 'string' ? el.value : null),
    styles: [...owned.map(([, css]) => css), ...adopted],
  };
})()";

/// What a picture is of, for the thread that draws it.
struct Job {
    html: String,
    url: String,
    live: Live,
    shot: Shot,
    paper: Option<serde_json::Value>,
    clip: Option<Vec<f64>>,
    scrolled: bool,
    whole: bool,
    dark: bool,
    size: (u32, u32),
}

/// Draw what the shot is of. `None` if the engine broke down over the page.
pub fn snapshot(
    tab: &Tab,
    shot: &Shot,
    clip: Option<Vec<f64>>,
    scrolled: bool,
    whole: bool,
    dark: bool,
) -> Result<Option<Vec<u8>>, String> {
    let live = query::evaluate(tab, LIVE.into())
        .ok()
        .and_then(|live| serde_json::from_value(live).ok())
        .unwrap_or_default();
    let job = Job {
        html: tab.run(|page| page.html())?,
        url: tab.url.clone(),
        live,
        paper: shot.paper.told()?,
        shot: shot.clone(),
        clip,
        scrolled,
        whole,
        dark,
        size: tab.size,
    };
    let (say, said) = mpsc::channel();
    let (give, given) = mpsc::channel();
    // Its own thread, for the stack, and to be left behind if it never ends.
    std::thread::Builder::new()
        .name("picture".into())
        .stack_size(STACK)
        .spawn(move || {
            let drawn = draw(&job, &say, &given);
            let _ = say.send(Said::Done(drawn));
        })
        .map_err(|e| e.to_string())?;
    let started = Instant::now();
    loop {
        match said.recv_timeout(WORK) {
            Ok(Said::Needs(wanted)) => {
                let left = PATIENCE.saturating_sub(started.elapsed());
                let found = tab.run(move |page| page.picture_assets(wanted, left))?;
                let _ = give.send(found);
            }
            Ok(Said::Done(drawn)) => return drawn.map(Some),
            // It takes too long, or panicked.
            Err(_) => return Ok(None),
        }
    }
}

/// Keeps what the document asks for until it is all fetched at once.
#[derive(Default)]
struct Asked(Mutex<Vec<(Request, Box<dyn NetHandler>)>>);

impl NetProvider for Asked {
    fn fetch(&self, _: usize, request: Request, handler: Box<dyn NetHandler>) {
        self.0.lock().unwrap().push((request, handler));
    }
}

fn kind(request: &Request) -> Destination {
    let accept = request.headers.get("accept").and_then(|v| v.to_str().ok());
    if accept.is_some_and(|accept| accept.starts_with("text/css")) {
        return Destination::Style;
    }
    let path = request.url.path().to_ascii_lowercase();
    if [".woff2", ".woff", ".ttf", ".otf"]
        .iter()
        .any(|end| path.ends_with(end))
    {
        Destination::Font
    } else {
        Destination::Image
    }
}

/// Lay the document out, and again with what that asks for, until it asks
/// for nothing new.
fn settle(
    doc: &mut BaseDocument,
    asked: &Asked,
    say: &mpsc::Sender<Said>,
    given: &mpsc::Receiver<Found>,
    known: &mut HashMap<String, Option<(String, Bytes)>>,
) {
    // Styles import styles, which name fonts and images.
    for _ in 0..12 {
        let batch = std::mem::take(&mut *asked.0.lock().unwrap());
        if batch.is_empty() {
            doc.resolve_at_time_origin();
            if asked.0.lock().unwrap().is_empty() {
                return;
            }
            continue;
        }
        let mut wanted = Wanted::new();
        for (request, _) in &batch {
            let url = request.url.as_str();
            if known.contains_key(url) {
                continue;
            }
            let data = (request.url.scheme() == "data")
                .then(|| data_url::DataUrl::process(url).ok()?.decode_to_vec().ok())
                .flatten()
                .map(|(data, _)| (url.to_owned(), Bytes::from(data)));
            if request.url.scheme() != "data" {
                wanted.push((url.to_owned(), kind(request)));
            }
            known.insert(url.to_owned(), data);
        }
        if !wanted.is_empty() {
            let names: Vec<_> = wanted.iter().map(|(url, _)| url.clone()).collect();
            let Ok(found) = say
                .send(Said::Needs(wanted))
                .map_err(drop)
                .and_then(|()| given.recv().map_err(drop))
            else {
                return;
            };
            for (url, found) in names.into_iter().zip(found) {
                known.insert(url, found.map(|(from, data)| (from, Bytes::from(data))));
            }
        }
        for (request, handler) in batch {
            let url = request.url.to_string();
            match known.get(&url).cloned().flatten() {
                Some((from, data)) => handler.bytes(from, data),
                None => handler.error(url, "Not loaded".into()),
            }
        }
    }
    // Nothing more is waited for.
    for (request, handler) in std::mem::take(&mut *asked.0.lock().unwrap()) {
        handler.error(request.url.to_string(), "Not loaded".into());
    }
    doc.resolve_at_time_origin();
}

/// The styles scripts wrote, in the document's head after its own.
fn styled(html: &str, styles: &[String]) -> String {
    if styles.is_empty() {
        return html.to_owned();
    }
    let css = styles.join("\n").replace("</", "<\\/");
    let at = html.find("</head>").unwrap_or(0);
    format!("{}<style>{css}</style>{}", &html[..at], &html[at..])
}

/// Give the document what its HTML does not say.
fn enliven(doc: &mut BaseDocument, live: &Live) {
    let all = |doc: &BaseDocument, what: &str| doc.query_selector_all(what).unwrap_or_default();
    let style = |doc: &BaseDocument, id: NodeId, more: &str| {
        let own = doc
            .get_node(id)
            .and_then(|n| n.attr(qual_name!("style").local));
        format!("{};{more}", own.unwrap_or_default())
    };
    let canvases = all(doc, "canvas");
    if canvases.len() == live.canvases.len() {
        let mut sizes = String::new();
        for (at, (id, (width, height, data))) in canvases.iter().zip(&live.canvases).enumerate() {
            // Weaker than any style of the page's, as a canvas's own size is.
            sizes += &format!(
                "canvas[data-stint-canvas='{at}']{{display:inline-block;width:{width}px;height:{height}px;aspect-ratio:{width}/{height}}}"
            );
            let name = blitz_dom::QualName {
                local: "data-stint-canvas".into(),
                ..qual_name!("style")
            };
            doc.mutate().set_attribute(*id, name, &at.to_string());
            if let Some(data) = data {
                let style = style(
                    doc,
                    *id,
                    &format!(
                        "background-image:url({data})!important;background-size:100% 100%!important;background-repeat:no-repeat!important"
                    ),
                );
                doc.mutate().set_attribute(*id, qual_name!("style"), &style);
            }
        }
        doc.add_user_agent_stylesheet(UserAgentStylesheet::parse(&sizes));
    }
    let fields = all(doc, "input, textarea");
    let told = fields.len() == live.fields.len();
    for (at, id) in fields.into_iter().enumerate() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        let kind = node.attr(qual_name!("type").local).unwrap_or("text");
        if !matches!(
            kind.to_ascii_lowercase().as_str(),
            "text" | "search" | "email" | "url" | "tel" | "number" | "password"
        ) {
            continue;
        }
        let area = node
            .element_data()
            .is_some_and(|el| &*el.name.local == "textarea");
        let own = if area {
            Some(node.text_content())
        } else {
            node.attr(qual_name!("value").local).map(str::to_owned)
        };
        let hint = node
            .attr(qual_name!("placeholder").local)
            .map(str::to_owned);
        let value = told.then(|| live.fields[at].clone()).flatten().or(own);
        let shown = match (value, hint) {
            (Some(value), _) if !value.is_empty() => value,
            (_, Some(hint)) if !hint.is_empty() => {
                let style = style(doc, id, "color:#757575!important");
                doc.mutate().set_attribute(id, qual_name!("style"), &style);
                hint
            }
            _ => continue,
        };
        if area {
            let mut change = doc.mutate();
            let text = change.create_text_node(&shown);
            change.replace_children(id, &[text]);
        } else {
            doc.mutate().set_attribute(id, qual_name!("value"), &shown);
        }
    }
}

/// Say in other words what the engine lays out wrong as it is written.
/// What to add to the style of which element.
fn mend(doc: &BaseDocument) -> Vec<(NodeId, String)> {
    use blitz_dom::CopyStyleGetters as _;
    use style::values::computed::{Display, Length};
    /// The most text to keep on one line.
    const SHORT: usize = 40;
    let mut changes: Vec<(NodeId, String)> = vec![];
    for id in doc.query_selector_all("body *").unwrap_or_default() {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        let (Some(element), Some(style)) = (node.element_data(), node.primary_styles()) else {
            continue;
        };
        let display = style.clone_display();
        let children = || {
            node.children.iter().filter_map(|child| {
                let style = doc.get_node(*child)?.primary_styles()?;
                Some((*child, style.clone_display()))
            })
        };
        if &*element.name.local == "table" {
            // Its rows would all go in one.
            if display == Display::Block {
                changes.push((id, "display:table!important".into()));
            }
        } else if display == Display::Table {
            // One with no rows shows nothing of what it holds.
            let kinds: Vec<_> = children().collect();
            let rows = |display: Display| {
                matches!(
                    display,
                    Display::TableRow
                        | Display::TableRowGroup
                        | Display::TableHeaderGroup
                        | Display::TableFooterGroup
                        | Display::TableCell
                )
            };
            if kinds.iter().any(|(_, display)| rows(*display)) {
                continue;
            }
            let caption = kinds
                .iter()
                .find(|(_, display)| *display == Display::TableCaption);
            // As wide as its picture, which would else shrink to nothing.
            let picture = doc
                .query_selector_all_in(id, "img, canvas, video")
                .unwrap_or_default()
                .iter()
                .filter_map(|id| {
                    doc.get_node(*id)?
                        .attr(qual_name!("width").local)?
                        .parse()
                        .ok()
                })
                .fold(0.0, f32::max);
            let width = if picture > 0.0 {
                format!("{picture}px;max-width:100%;box-sizing:content-box")
            } else {
                "fit-content".into()
            };
            changes.push((id, format!("display:block!important;width:{width}")));
            if let Some((caption, _)) = caption {
                changes.push((*caption, "display:block!important".into()));
            }
        } else if display == Display::Inline
            && !matches!(&*element.name.local, "br" | "img" | "svg" | "input" | "wbr")
        {
            // The room around what is in a line is left out.
            let zero = Length::new(0.0);
            let sides = [
                style.get_padding().padding_left.0.resolve(zero).px(),
                style.get_padding().padding_right.0.resolve(zero).px(),
                style.get_border().border_left_width.0.to_f32_px(),
                style.get_border().border_right_width.0.to_f32_px(),
            ];
            let margin = |margin: &style::values::computed::Margin| match margin {
                style::values::generics::length::GenericMargin::LengthPercentage(length) => {
                    length.resolve(zero).px()
                }
                _ => 0.0,
            };
            let around = [
                margin(&style.get_margin().margin_left),
                margin(&style.get_margin().margin_right),
            ];
            let room: f32 = sides.iter().chain(&around).map(|side| side.abs()).sum();
            let text = node.text_content();
            // One that may be broken over lines, or starts with a space of
            // the line's, would lose by it.
            if room == 0.0
                || text.trim().chars().count() > SHORT
                || (!text.trim().is_empty() && text.trim() != text)
                || (room < 8.0 && text.contains(char::is_whitespace))
                || children().any(|(_, display)| display == Display::Block)
            {
                continue;
            }
            // What is above and below takes no room in the line.
            let above = style.get_padding().padding_top.0.resolve(zero).px()
                + style.get_border().border_top_width.0.to_f32_px();
            let below = style.get_padding().padding_bottom.0.resolve(zero).px()
                + style.get_border().border_bottom_width.0.to_f32_px();
            changes.push((
                id,
                format!("display:inline-block!important;width:auto!important;height:auto!important;margin-top:{}px!important;margin-bottom:{}px!important", -above, -below),
            ));
        }
    }
    changes
}

/// How high all of the document is.
fn height(doc: &BaseDocument) -> f64 {
    doc.try_root_element().map_or(0.0, |root| {
        f64::from(root.final_layout().size.height.max(root.scroll_height()))
    })
}

/// Lay out a page that scrolls inside one of its elements as one that
/// scrolls itself, as `unfold.js` does where the page has real sizes.
fn unfold(doc: &mut BaseDocument, (width, tall): (f32, f32)) {
    if height(doc) > f64::from(tall) * 1.5 {
        return;
    }
    for _ in 0..4 {
        let mut found: Option<(NodeId, f32)> = None;
        for id in doc.query_selector_all("body, body *").unwrap_or_default() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            let (w, h) = (node.final_layout().size.width, node.client_height());
            if w * 2.0 < width
                || h * 2.0 < tall
                || found.is_some_and(|(_, most)| w * h <= most)
                || node.scroll_height() <= h + 1.0
                || node
                    .attr(qual_name!("style").local)
                    .is_some_and(|s| s.ends_with(OPEN))
            {
                continue;
            }
            let body = node
                .element_data()
                .is_some_and(|el| &*el.name.local == "body");
            let scrolls = node.primary_styles().is_some_and(|style| {
                use blitz_dom::CopyStyleGetters as _;
                use style::values::computed::Overflow;
                match style.clone_overflow_y() {
                    Overflow::Auto | Overflow::Scroll => true,
                    Overflow::Hidden => body,
                    _ => false,
                }
            });
            if scrolls {
                found = Some((id, w * h));
            }
        }
        let Some((id, _)) = found else { return };
        let mut at = Some(id);
        while let Some(id) = at {
            let Some(node) = doc.get_node(id) else { break };
            at = node.parent;
            if node.element_data().is_none() {
                break;
            }
            let own = node.attr(qual_name!("style").local).unwrap_or_default();
            let apart = node.primary_styles().is_some_and(|style| {
                use blitz_dom::CopyStyleGetters as _;
                use style::values::computed::PositionProperty as Position;
                matches!(style.clone_position(), Position::Absolute | Position::Fixed)
            });
            let place = if apart {
                ";position:relative!important;inset:auto!important"
            } else {
                ""
            };
            let style = format!("{own}{place}{OPEN}");
            doc.mutate().set_attribute(id, qual_name!("style"), &style);
        }
        doc.resolve_at_frame_time();
    }
}
/// Of the pictures in a PDF. They have twice the pixels, so what this loses is not seen.
const PAPER_QUALITY: u8 = 78;
const OPEN: &str = ";height:auto!important;max-height:none!important;overflow:visible!important;flex-basis:auto!important;flex-shrink:0!important";

fn draw(
    job: &Job,
    say: &mpsc::Sender<Said>,
    given: &mpsc::Receiver<Found>,
) -> Result<Vec<u8>, String> {
    let (picture, format) = (&job.shot.picture, job.shot.format.as_str());
    let number = |value: &serde_json::Value| value.as_f64().unwrap_or(0.0);
    let scale = if format == "pdf" {
        2.0
    } else {
        picture.scale.unwrap_or(1.0)
    };
    // Paper is as wide as what fits on it.
    let sheet = job.paper.as_ref().map(|paper| {
        let (width, height) = (number(&paper["width"]), number(&paper["height"]));
        let [top, right, bottom, left] = [0, 1, 2, 3].map(|side| number(&paper["margin"][side]));
        let unit = 0.75 * number(&paper["scale"]);
        let (wide, tall) = (
            ((width - left - right) / unit).floor().max(1.0),
            ((height - top - bottom) / unit).floor().max(1.0),
        );
        ((width, height), (left, top), unit, (wide, tall))
    });
    if sheet.is_some()
        && (job.shot.paper.header.is_some()
            || job.shot.paper.footer.is_some()
            || job.shot.paper.no_background)
    {
        return Err("Headers, footers and leaving out backgrounds take WebKit or Chrome. Set STINT_CSS_CHROME".into());
    }
    let (wide, tall) = sheet.map_or(
        (f64::from(job.size.0), f64::from(job.size.1)),
        |(.., fits)| fits,
    );
    let asked = Arc::new(Asked::default());
    let html = styled(&job.html, &job.live.styles);
    let fonts = fonts()?;
    let open = || {
        let config = DocumentConfig {
            base_url: Some(job.url.clone()),
            net_provider: Some(asked.clone()),
            font_ctx: Some(fonts.clone()),
            viewport: Some(Viewport::new(
                (wide * scale) as u32,
                (tall * scale) as u32,
                scale as f32,
                if job.dark {
                    ColorScheme::Dark
                } else {
                    ColorScheme::Light
                },
            )),
            ua_stylesheets: vec![
                UserAgentStylesheet::default_sheet(),
                // Its scripts ran.
                UserAgentStylesheet::parse("noscript{display:none!important}"),
            ],
            ..Default::default()
        };
        let mut page = HtmlDocument::from_markup(&html, config);
        enliven(page.as_mut(), &job.live);
        page
    };
    let mut known = HashMap::new();
    let mut page = open();
    settle(page.as_mut(), &asked, say, given, &mut known);
    let changes = mend(page.as_ref());
    if !changes.is_empty() {
        // Afresh, as boxes of another kind are not always changed whole. The
        // same document has the same nodes.
        page = open();
        let doc: &mut BaseDocument = page.as_mut();
        for (id, more) in changes {
            let own = doc
                .get_node(id)
                .and_then(|n| n.attr(qual_name!("style").local));
            let style = format!("{};{more}", own.unwrap_or_default());
            doc.mutate().set_attribute(id, qual_name!("style"), &style);
        }
        settle(doc, &asked, say, given, &mut known);
    }
    let doc: &mut BaseDocument = page.as_mut();
    // What fades in has, and what slides in is there.
    doc.resolve_frame(Timestamp::from_duration(Duration::from_secs(10)));
    if job.whole {
        unfold(doc, (wide as f32, tall as f32));
    }
    let all = height(doc).max(tall);
    if let Some((paper, at, unit, _)) = sheet {
        let count = (height(doc) / tall).ceil().max(1.0) as usize;
        let ranges = job.paper.as_ref().and_then(|p| p["pages"].as_array());
        let sheets = (1..=count.min(MOST_PAGES))
            .filter(|page| {
                ranges.is_none_or(|ranges| {
                    ranges.is_empty()
                        || ranges.iter().any(|range| {
                            *page as f64 >= number(&range[0])
                                && range[1].as_f64().is_none_or(|last| *page as f64 <= last)
                        })
                })
            })
            .map(|page| {
                let part = [0.0, (page - 1) as f64 * tall, wide, tall];
                let (w, h, pixels) = paint(doc, part, scale, false)?;
                Ok((
                    w,
                    h,
                    crate::paint::jpeg(w, h, &opaque(&pixels), PAPER_QUALITY)?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if sheets.is_empty() {
            return Err(format!("It has {count} pages, and none of those"));
        }
        return Ok(crate::paint::pdf(&sheets, paper, at, unit / scale));
    }
    if format == "pdf" {
        // One sheet, of as many pictures as keep each a size that is drawn.
        let part = [0.0, 0.0, wide, all.min(TALLEST)];
        let scale = scale.min(TALLEST / part[3]);
        let (w, h, pixels) = paint(doc, part, scale, false)?;
        let sheet = (
            w,
            h,
            crate::paint::jpeg(w, h, &opaque(&pixels), PAPER_QUALITY)?,
        );
        let size = (wide * 0.75, part[3] * 0.75);
        return Ok(crate::paint::pdf(&[sheet], size, (0.0, 0.0), 0.75 / scale));
    }
    let part = if let Some(selector) = &picture.selector {
        let id = doc
            .query_selector(selector)
            .map_err(|_| "Not a selector")?
            .ok_or("Nothing matches the selector")?;
        let node = doc.get_node(id).ok_or("Nothing matches the selector")?;
        let (at, size) = (node.absolute_position(0.0, 0.0), node.final_layout().size);
        [at.x, at.y, size.width, size.height].map(f64::from)
    } else if let Some(clip) = &job.clip {
        let mut part: [f64; 4] = clip.as_slice().try_into().map_err(|_| "Not a part")?;
        if job.scrolled {
            part[1] = part[1].min(all - part[3]).max(0.0);
        }
        part
    } else {
        let shown = if job.whole {
            all.min(TALLEST / scale)
        } else {
            tall
        };
        [0.0, 0.0, wide, shown]
    };
    if part[2] < 1.0 || part[3] < 1.0 {
        return Err("The part to picture is empty".into());
    }
    let (w, h, pixels) = paint(doc, part, scale, picture.transparent)?;
    if format == "jpeg" {
        return crate::paint::jpeg(w, h, &opaque(&pixels), picture.quality.unwrap_or(92));
    }
    let mut bytes = vec![];
    let mut encoder = png::Encoder::new(&mut bytes, w as u32, h as u32);
    encoder.set_depth(png::BitDepth::Eight);
    let pixels = if picture.transparent {
        encoder.set_color(png::ColorType::Rgba);
        pixels
    } else {
        encoder.set_color(png::ColorType::Rgb);
        opaque(&pixels)
    };
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&pixels))
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn opaque(pixels: &[u8]) -> Vec<u8> {
    let pixels = pixels.as_chunks::<4>().0;
    pixels
        .iter()
        .flat_map(|[r, g, b, _]| [*r, *g, *b])
        .collect()
}

/// Draw a part of the page, so many pixels to each of its own.
fn paint(
    doc: &mut BaseDocument,
    [x, y, width, height]: [f64; 4],
    scale: f64,
    transparent: bool,
) -> Result<(usize, usize, Vec<u8>), String> {
    use peniko::{Color, Fill, kurbo::Rect};
    let side = |n: f64| (n * scale).round().clamp(1.0, TALLEST) as u32;
    let (w, h) = (side(width), side(height));
    if u64::from(w) * u64::from(h) > 100_000_000 {
        return Err("The picture is too large".into());
    }
    let laid = doc.viewport().scale_f64();
    // Scrolled there, as it would be to be seen.
    doc.set_viewport_scroll(blitz_dom::Point { x, y });
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 4);
    VelloCpuImageRenderer::new(w, h).render_to_vec(
        |scene| {
            if !transparent {
                let all = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
                scene.fill(
                    Fill::NonZero,
                    Default::default(),
                    Color::WHITE,
                    None,
                    &all,
                    Default::default(),
                );
            }
            blitz_paint::paint_scene(scene, doc, scale / laid, w, h, 0, 0);
        },
        &mut pixels,
    );
    Ok((w as usize, h as usize, pixels))
}

/// The fonts of this machine, read once.
fn fonts() -> Result<&'static FontContext, String> {
    static FONTS: OnceLock<Option<FontContext>> = OnceLock::new();
    FONTS
        .get_or_init(find_fonts)
        .as_ref()
        .ok_or_else(|| "Found no fonts. Install some, or set STINT_FONT to a TrueType font".into())
}

fn find_fonts() -> Option<FontContext> {
    let mut places: Vec<PathBuf> = std::env::var_os("STINT_FONT")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    places.extend(
        [
            "/usr/share/fonts",
            "/usr/local/share/fonts",
            "/System/Library/Fonts",
            "/Library/Fonts",
            "C:/Windows/Fonts",
        ]
        .map(PathBuf::from),
    );
    if let Some(home) = std::env::var_os("HOME") {
        places.extend([".fonts", ".local/share/fonts"].map(|dir| PathBuf::from(&home).join(dir)));
    }
    let mut fonts = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: false,
    });
    fonts.load_fonts_from_paths(places.iter().filter(|place| place.exists()));
    let names: Vec<String> = fonts.family_names().map(str::to_owned).collect();
    let first = fonts.family_ids().next()?;
    let mut pick = |wanted: &[&str]| wanted.iter().find_map(|name| fonts.family_id(name));
    let sans = pick(&[
        "Liberation Sans",
        "Arimo",
        "Arial",
        "Helvetica",
        "Noto Sans",
        "DejaVu Sans",
        "Ubuntu",
        "Roboto",
        "Open Sans",
        "FreeSans",
    ])
    .unwrap_or(first);
    let serif = pick(&[
        "Liberation Serif",
        "Tinos",
        "Times New Roman",
        "Noto Serif",
        "DejaVu Serif",
        "FreeSerif",
    ])
    .unwrap_or(sans);
    let mono = pick(&[
        "Liberation Mono",
        "Cousine",
        "Menlo",
        "Courier New",
        "Noto Sans Mono",
        "DejaVu Sans Mono",
        "Ubuntu Mono",
        "FreeMono",
    ])
    .unwrap_or(sans);
    let emoji = pick(&[
        "Noto Color Emoji",
        "Apple Color Emoji",
        "Segoe UI Emoji",
        "Twemoji",
    ]);
    use GenericFamily as G;
    for (generic, family) in [
        (G::SansSerif, sans),
        (G::SystemUi, sans),
        (G::UiSansSerif, sans),
        (G::UiRounded, sans),
        (G::Cursive, sans),
        (G::Fantasy, sans),
        (G::Serif, serif),
        (G::UiSerif, serif),
        (G::Math, serif),
        (G::FangSong, serif),
        (G::Monospace, mono),
        (G::UiMonospace, mono),
    ] {
        fonts.set_generic_families(generic, [family].into_iter());
    }
    fonts.set_generic_families(G::Emoji, emoji.into_iter());
    // The names pages ask for, where other fonts were made to their measure.
    for (names, family) in [
        (&["Arial", "Helvetica"][..], sans),
        (&["Times New Roman", "Times"], serif),
        (&["Courier New", "Courier"], mono),
    ] {
        for name in names {
            if fonts.family_id(name).is_none() {
                rename(&mut fonts, family, name);
            }
        }
    }
    fall_back(&mut fonts, &names, [sans, serif]);
    Some(FontContext {
        collection: fonts,
        source_cache: SourceCache::default(),
    })
}

/// Have a family under another name too.
fn rename(fonts: &mut Collection, family: FamilyId, name: &str) {
    let faces: Vec<Blob<u8>> = fonts
        .family(family)
        .iter()
        .flat_map(|family| family.fonts().to_vec())
        .filter(|font| font.index() == 0)
        .filter_map(|font| font.load(None))
        .collect();
    for face in faces {
        fonts.register_fonts(
            face,
            Some(FontInfoOverride {
                family_name: Some(name),
                ..Default::default()
            }),
        );
    }
}

/// Find, for each script, the families that can write it.
fn fall_back(fonts: &mut Collection, names: &[String], first: [FamilyId; 2]) {
    const SCRIPTS: [(&[u8; 4], char); 24] = [
        (b"Latn", 'a'),
        (b"Grek", 'α'),
        (b"Cyrl", 'я'),
        (b"Arab", 'ع'),
        (b"Hebr", 'א'),
        (b"Deva", 'क'),
        (b"Beng", 'ক'),
        (b"Guru", 'ਕ'),
        (b"Gujr", 'ક'),
        (b"Orya", 'କ'),
        (b"Taml", 'க'),
        (b"Telu", 'క'),
        (b"Knda", 'ಕ'),
        (b"Mlym", 'ക'),
        (b"Sinh", 'ක'),
        (b"Thai", 'ก'),
        (b"Laoo", 'ກ'),
        (b"Khmr", 'ក'),
        (b"Hani", '的'),
        (b"Hira", 'の'),
        (b"Kana", 'ノ'),
        (b"Hang", '한'),
        (b"Armn", 'ա'),
        (b"Geor", 'ა'),
    ];
    let mut can: HashMap<char, Vec<FamilyId>> = HashMap::new();
    // Sans before serif, and the plainer name first.
    let mut names: Vec<&String> = names.iter().filter(|name| !name.starts_with('.')).collect();
    names.sort_by_key(|name| (!name.contains("Sans"), name.contains("Mono"), name.len()));
    let ids: Vec<FamilyId> = names
        .iter()
        .filter_map(|name| fonts.family_id(name))
        .collect();
    for id in first.into_iter().chain(ids) {
        let Some(font) = fonts
            .family(id)
            .and_then(|family| family.default_font().cloned())
        else {
            continue;
        };
        let Some(data) = font.load(None) else {
            continue;
        };
        let Some(map) = font.charmap_index().charmap(data.as_ref()) else {
            continue;
        };
        for (_, sample) in SCRIPTS {
            let list = can.entry(sample).or_default();
            if list.len() < 3
                && !list.contains(&id)
                && map.map(sample).is_some_and(|glyph| glyph != 0)
            {
                list.push(id);
            }
        }
    }
    for (script, sample) in SCRIPTS {
        if let Some(families) = can.remove(&sample) {
            fonts.set_fallbacks(Script::from_bytes(*script), families.into_iter());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;
    use stint_testing::{FixtureServer, Route};

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255; 4];

    fn bytes(tab: &Tab, shot: &Shot, whole: bool) -> Vec<u8> {
        let drawn = snapshot(tab, shot, shot.picture.clip.clone(), false, whole, false);
        drawn.unwrap().expect("the engine draws it")
    }
    fn picture(tab: &Tab, shot: &Shot, whole: bool) -> RgbaImage {
        image::load_from_memory(&bytes(tab, shot, whole))
            .unwrap()
            .to_rgba8()
    }
    fn page(html: &str) -> (tokio::runtime::Runtime, Tab) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.size = (200, 100);
        tab.load("about:blank").unwrap();
        let set = format!("document.body.innerHTML={}", serde_json::json!(html));
        query::evaluate(&tab, set).unwrap();
        (rt, tab)
    }

    #[test]
    fn places_what_floats_moves_and_overlaps() {
        let (_rt, tab) = page(
            "<style>body{margin:0}div{width:20px;height:20px;background:red}\
             .f{float:right}.r{position:relative;left:40px}.t{transform:translate(80px,20px)}\
             .i{display:inline-block;background:blue}.u{position:absolute;top:60px;left:0;z-index:2}\
             .o{position:absolute;top:60px;left:0;background:blue;z-index:1}</style>\
             <div class=f></div><div class=r></div><div class=t></div>\
             <div class=u></div><div class=o></div>\
             <p style='position:absolute;top:80px;left:100px;margin:0;font-size:0'>\
             <div class=i style='position:absolute;left:120px;top:80px'></div></p>",
        );
        let image = picture(&tab, &Shot::of("png"), false);
        let at = |x, y| image.get_pixel(x, y).0;
        assert_eq!(at(190, 10), RED, "float");
        assert_eq!((at(10, 10), at(50, 10)), (WHITE, RED), "relative");
        assert_eq!((at(10, 30), at(90, 50)), (WHITE, RED), "transform");
        assert_eq!(at(10, 70), RED, "z-index");
        assert_eq!(at(130, 90), BLUE, "absolute");
    }

    #[test]
    fn draws_canvases_fields_and_styles_only_scripts_know() {
        let (_rt, tab) = page(
            "<style>body{margin:0}canvas{background:blue;vertical-align:top}\
             input{display:block;border:0;padding:0;font-size:20px;width:200px}</style>\
             <canvas width=40 height=20></canvas><input><input placeholder=MMMM><b></b>",
        );
        query::evaluate(
            &tab,
            "(()=>{const ctx=document.querySelector('canvas').getContext('2d');\
             ctx.fillStyle='red';ctx.fillRect(0,0,20,20);\
             document.querySelector('input').value='MMMM';\
             const sheet=new CSSStyleSheet();\
             sheet.replaceSync('b{position:absolute;right:0;bottom:0;width:9px;height:9px;background:red}');\
             document.adoptedStyleSheets=[sheet]})()"
                .into(),
        )
        .unwrap();
        let image = picture(&tab, &Shot::of("png"), false);
        assert_eq!(image.get_pixel(10, 10).0, RED);
        assert_eq!(image.get_pixel(30, 10).0, BLUE);
        assert_eq!(image.get_pixel(196, 96).0, RED, "adopted");
        let darkest = |from: u32, to: u32| {
            (from..to)
                .flat_map(|y| (0..80).map(move |x| (x, y)))
                .map(|(x, y)| image.get_pixel(x, y).0[0])
                .min()
                .unwrap()
        };
        assert!(darkest(21, 42) < 60, "what the field holds");
        assert!((80..160).contains(&darkest(48, 66)), "its placeholder");
        let html = query::evaluate(&tab, "document.body.innerHTML".into()).unwrap();
        assert!(!html.as_str().unwrap().contains("data-stint"), "{html}");
    }

    #[test]
    fn loads_styles_and_images_of_other_sites_too() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut dot = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(2, 1, image::Rgba(BLUE))
            .write_to(&mut dot, image::ImageFormat::Png)
            .unwrap();
        let other = rt
            .block_on(FixtureServer::start(vec![
                (
                    "/theme.css",
                    Route::text("text/css", "@import 'more.css';body{margin:0}"),
                ),
                (
                    "/more.css",
                    Route::text(
                        "text/css",
                        "img{width:20px;height:10px;display:block}\
                         p{margin:0;height:10px;background:url(dot.png)}",
                    ),
                ),
                (
                    "/dot.png",
                    Route::Body {
                        status: 200,
                        content_type: "image/png",
                        body: dot.into_inner(),
                    },
                ),
            ]))
            .unwrap();
        let moved = rt
            .block_on(FixtureServer::start(vec![(
                "/moved",
                Route::Redirect {
                    location: other.url("/dot.png"),
                    status: 302,
                },
            )]))
            .unwrap();
        let html = format!(
            "<link rel=stylesheet href='{}'><body><img src='{}'><p></p><img src='/none.png'>\
             <noscript>MMMM</noscript>",
            other.url("/theme.css"),
            moved.url("/moved")
        );
        let server = rt
            .block_on(FixtureServer::start(vec![("/", Route::html(&html))]))
            .unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.size = (40, 60);
        tab.load(&server.url("/")).unwrap();
        let image = picture(&tab, &Shot::of("png"), false);
        assert_eq!(image.get_pixel(19, 9).0, BLUE);
        assert_eq!(image.get_pixel(21, 9).0, WHITE);
        assert_eq!(image.get_pixel(39, 15).0, BLUE);
        assert!(
            (31..60).all(|y| image.get_pixel(5, y).0 == WHITE),
            "noscript"
        );
    }

    #[test]
    fn takes_in_all_of_a_page_and_any_part_of_it() {
        let (_rt, tab) = page(
            "<style>html,body{margin:0;height:100%}div{height:150px}</style>\
             <div style='background:red'></div><div id=b style='background:blue;width:50px'></div>",
        );
        let first = picture(&tab, &Shot::of("png"), false);
        assert_eq!(first.dimensions(), (200, 100));
        let all = picture(&tab, &Shot::of("png"), true);
        assert_eq!(all.dimensions(), (200, 300));
        assert_eq!(all.get_pixel(10, 290).0, BLUE);
        let mut shot = Shot::of("png");
        shot.picture.selector = Some("#b".into());
        shot.picture.scale = Some(2.0);
        let part = picture(&tab, &shot, false);
        assert_eq!(part.dimensions(), (100, 300));
        assert!(part.pixels().all(|pixel| pixel.0 == BLUE));
        shot.picture.selector = Some("#none".into());
        assert!(snapshot(&tab, &shot, None, false, false, false).is_err());
        let mut shot = Shot::of("png");
        shot.picture.clip = Some(vec![40.0, 140.0, 20.0, 20.0]);
        let part = picture(&tab, &shot, false);
        assert_eq!(part.dimensions(), (20, 20));
        assert_eq!(part.get_pixel(15, 5).0, RED);
        assert_eq!(part.get_pixel(5, 15).0, BLUE);
        let mut shot = Shot::of("png");
        shot.picture.transparent = true;
        let clear = picture(&tab, &shot, true);
        assert_eq!(clear.get_pixel(100, 200).0[3], 0);
        assert_eq!(clear.get_pixel(100, 20).0, RED);
        let pdf = bytes(&tab, &Shot::of("pdf"), true);
        assert!(pdf.starts_with(b"%PDF"));
        let head = String::from_utf8_lossy(&pdf);
        assert!(head.contains("/MediaBox [0 0 150 225]"));
    }

    #[test]
    fn opens_the_panel_a_page_scrolls_in() {
        let (_rt, tab) = page(
            "<style>html,body{margin:0;height:100%}main{height:100%;overflow:auto}\
             div{height:400px;background:red}</style><main><div></div></main>",
        );
        let all = picture(&tab, &Shot::of("png"), true);
        assert_eq!(all.dimensions(), (200, 400));
        assert_eq!(all.get_pixel(10, 390).0, RED);
    }

    #[test]
    fn keeps_rows_frames_and_the_room_in_a_line() {
        let (_rt, tab) = page(
            "<style>body{margin:0;font-size:0}td{padding:0;width:20px;height:10px}\
             .r{background:red}.b{background:blue}\
             table{border-collapse:collapse;border-spacing:0;display:block}\
             figure{display:table;margin:0}figcaption{display:table-caption}i{font-size:10px}</style>\
             <table><tr><td class=r><td class=b><tr><td class=b><td class=r></table>\
             <figure><canvas width=30 height=10 class=r></canvas><figcaption></figcaption></figure>\
             <i style='margin-left:50px;padding:5px 20px' class=b></i><b style='font-size:20px'>M</b>",
        );
        let image = picture(&tab, &Shot::of("png"), false);
        let at = |x, y| image.get_pixel(x, y).0;
        assert_eq!(
            [at(5, 5), at(25, 5), at(5, 15), at(25, 15)],
            [RED, BLUE, BLUE, RED]
        );
        assert_eq!(at(15, 25), RED, "what is in a frame");
        // Its middle, wherever the line has it.
        let row = (31..60)
            .map(|y| (0..200).filter(|x| at(*x, y) == BLUE).collect::<Vec<u32>>())
            .max_by_key(Vec::len)
            .unwrap();
        assert_eq!((row.first(), row.len()), (Some(&50), 40));
    }
}
