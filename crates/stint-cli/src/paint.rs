//! CPU rasterizer for the live tab's display list.
use crate::{query, render::Shot, tab::Tab};
use fontdue::Font;
use serde::Deserialize;
use std::io::Write;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Block {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    size: f32,
    color: String,
    bg: String,
    image: Option<String>,
    lines: Vec<(f32, f32, String)>,
}

/// A color of CSS and how much it covers what is behind it, from 0 to 255.
fn rgba(value: &str) -> Option<([u8; 3], u8)> {
    let color = stint_dom::css_color(value)?;
    let inside = color.split_once('(')?.1.strip_suffix(')')?;
    let mut parts = inside.split(',').map(str::trim);
    let mut channel = || parts.next()?.parse().ok();
    let rgb = [channel()?, channel()?, channel()?];
    let alpha = parts.next().map_or(Some(1.0), |alpha| alpha.parse().ok())?;
    Some((rgb, (alpha * 255.0f32).round() as u8))
}

/// Lay a color over a pixel, which it covers by so much of 255.
fn lay(pixel: &mut [u8], color: [u8; 3], alpha: u32) {
    for (under, over) in pixel.iter_mut().zip(color) {
        *under = ((u32::from(over) * alpha + u32::from(*under) * (255 - alpha)) / 255) as u8;
    }
}

fn font() -> Result<&'static Font, String> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(|| {
        std::env::var("STINT_FONT")
            .ok()
            .into_iter()
            .chain(
                [
                    "/System/Library/Fonts/Supplemental/Arial.ttf",
                    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                    "/usr/share/fonts/truetype/liberation2/LiberationSans-Regular.ttf",
                    "C:/Windows/Fonts/arial.ttf",
                ]
                .into_iter()
                .map(String::from),
            )
            .find_map(|p| Font::from_bytes(std::fs::read(p).ok()?, Default::default()).ok())
    })
    .as_ref()
    .ok_or_else(|| "Set STINT_FONT to a TrueType font path".into())
}

fn decode(bytes: Vec<u8>, budget: &mut u64) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(*budget);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    *budget = budget.checked_sub(u64::from(img.width()) * u64::from(img.height()) * 4)?;
    Some(img.into_rgba8())
}

/// A part of a page, in its own pixels.
type Part = [f64; 4];

/// Draw what the shot is of. Without anything to choose, that is `size`.
pub fn snapshot(
    tab: &Tab,
    shot: &Shot,
    clip: Option<Vec<f64>>,
    size: (u32, u32),
) -> Result<Vec<u8>, String> {
    let (picture, format) = (&shot.picture, shot.format.as_str());
    if picture.transparent {
        return Err("The built-in renderer draws nothing transparent. Set STINT_CSS_CHROME".into());
    }
    if format == "pdf" {
        return print(tab, shot, size);
    }
    let clip = match (&picture.selector, &clip) {
        (Some(selector), _) => {
            let script = format!(
                "(r=>r&&[r.x+scrollX,r.y+scrollY,r.width,r.height])(document.querySelector({})?.getBoundingClientRect())",
                serde_json::json!(selector)
            );
            let part: Option<Part> =
                serde_json::from_value(query::evaluate(tab, script)?).map_err(|e| e.to_string())?;
            Some(part.ok_or("Nothing matches the selector")?)
        }
        (None, Some(clip)) => clip.as_slice().try_into().ok(),
        _ => None,
    };
    let part = clip.unwrap_or([0.0, 0.0, f64::from(size.0), f64::from(size.1)]);
    if part[2] < 1.0 || part[3] < 1.0 {
        return Err("The part to picture is empty".into());
    }
    let quality = picture.quality.unwrap_or(92);
    let (w, h, pixels) = draw(tab, part, picture.scale.unwrap_or(1.0) as f32)?;
    if format == "jpeg" {
        return jpeg(w, h, &pixels, quality);
    }
    let mut bytes = vec![];
    let mut encoder = png::Encoder::new(&mut bytes, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .map_err(|e| e.to_string())?
        .write_image_data(&pixels)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

pub fn jpeg(w: usize, h: usize, pixels: &[u8], quality: u8) -> Result<Vec<u8>, String> {
    let mut bytes = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode(pixels, w as u32, h as u32, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The most pages drawn for one PDF.
const MOST_PAGES: usize = 200;

/// A PDF of pictures: one as large as the page, or as many sheets as it
/// takes.
fn print(tab: &Tab, shot: &Shot, size: (u32, u32)) -> Result<Vec<u8>, String> {
    let Some(paper) = shot.paper.told()? else {
        let part = [0.0, 0.0, f64::from(size.0), f64::from(size.1)];
        let (w, h, pixels) = draw(tab, part, 1.0)?;
        let sheet = (w, h, jpeg(w, h, &pixels, 92)?);
        let (pw, ph) = (w as f64 * 0.75, h as f64 * 0.75);
        return Ok(pdf(&[sheet], (pw, ph), (0.0, 0.0), 0.75));
    };
    if shot.paper.header.is_some() || shot.paper.footer.is_some() || shot.paper.no_background {
        return Err("Headers, footers and leaving out backgrounds take WebKit or Chrome. Set STINT_CSS_CHROME".into());
    }
    let number = |value: &serde_json::Value| value.as_f64().unwrap_or(0.0);
    let (width, height) = (number(&paper["width"]), number(&paper["height"]));
    let [top, right, bottom, left] = [0, 1, 2, 3].map(|side| number(&paper["margin"][side]));
    let unit = 0.75 * number(&paper["scale"]);
    let (wide, tall) = (
        ((width - left - right) / unit).floor(),
        ((height - top - bottom) / unit).floor(),
    );
    // Laid out for the paper, and then for the screen again.
    tab.run(move |page| page.resize((wide as u32, tall as u32)))?;
    let sheets = (|| {
        let whole = query::evaluate(tab, "document.documentElement.scrollHeight".into())?;
        let count = (number(&whole) / tall).ceil().max(1.0) as usize;
        let wanted: Vec<usize> = (1..=count.min(MOST_PAGES))
            .filter(|page| {
                let ranges = paper["pages"].as_array().into_iter().flatten();
                let mut ranges = ranges.peekable();
                ranges.peek().is_none()
                    || ranges.any(|range| {
                        *page as f64 >= number(&range[0])
                            && range[1].as_f64().is_none_or(|last| *page as f64 <= last)
                    })
            })
            .collect();
        if wanted.is_empty() {
            return Err(format!("It has {count} pages, and none of those"));
        }
        wanted
            .into_iter()
            .map(|page| {
                let part = [0.0, (page - 1) as f64 * tall, wide, tall];
                let (w, h, pixels) = draw(tab, part, 2.0)?;
                Ok((w, h, jpeg(w, h, &pixels, 90)?))
            })
            .collect::<Result<Vec<_>, String>>()
    })();
    tab.run(move |page| page.resize(size))?;
    Ok(pdf(&sheets?, (width, height), (left, top), unit / 2.0))
}

/// Paint a part of the page, so many pixels to each of its own: how wide and
/// high that is, and its colors.
fn draw(tab: &Tab, part: Part, scale: f32) -> Result<(usize, usize, Vec<u8>), String> {
    use stint_net::Destination;
    let (links, sources): (Vec<String>,Vec<String>) = serde_json::from_value(query::evaluate(tab,
        r#"(() => {
            const urls=(selector,key)=>[...new Set(Array.from(document.querySelectorAll(selector), e=>e.getAttribute(key)).filter(Boolean))].slice(0,32);
            return [urls('link[rel=stylesheet][href]','href'),urls('img[src]','src')];
        })()"#.into())?).map_err(|e| e.to_string())?;
    let css: Vec<_> = tab
        .run(move |p| p.snapshot_assets(links, Destination::Style))?
        .into_iter()
        .filter_map(|(src, data)| Some((src, String::from_utf8(data).ok()?)))
        .collect();
    let mut memory = 64 << 20;
    let images: std::collections::HashMap<_, _> = tab
        .run(move |p| p.snapshot_assets(sources, Destination::Image))?
        .into_iter()
        .filter_map(|(src, data)| Some((src, decode(data, &mut memory)?)))
        .collect();
    let sizes: Vec<_> = images
        .iter()
        .map(|(src, img)| (src, img.dimensions()))
        .collect();
    // From the space on: Latin, Greek and Cyrillic.
    let font = font()?;
    let widths: Vec<Option<f32>> = (' '..'\u{530}')
        .map(|c| {
            font.has_glyph(c)
                .then(|| font.metrics(c, 100.0).advance_width / 100.0)
        })
        .collect();
    let script = format!(
        "__stintPaint({},{},{})",
        serde_json::json!(css),
        serde_json::json!(sizes),
        serde_json::json!(widths)
    );
    let mut blocks: Vec<Block> =
        serde_json::from_value(query::evaluate(tab, script)?).map_err(|e| e.to_string())?;
    let (dx, dy) = (part[0] as f32, part[1] as f32);
    for b in &mut blocks {
        let (x, y) = ((b.x - dx) * scale, (b.y - dy) * scale);
        (b.w, b.h, b.size) = (b.w * scale, b.h * scale, b.size * scale);
        (b.x, b.y) = (x, y);
        for line in &mut b.lines {
            (line.0, line.1) = ((line.0 - dx) * scale, (line.1 - dy) * scale);
        }
    }
    let side = |n: f64| ((n as f32 * scale).round() as usize).clamp(1, 16384);
    let (w, h) = (side(part[2]), side(part[3]));
    if w * h > 100_000_000 {
        return Err("The picture is too large".into());
    }
    let mut pixels = vec![255; w * h * 3];
    let mut budget = 150_000_000usize;
    for b in blocks {
        let left = (b.x.max(0.0) as usize).min(w);
        let right = ((b.x + b.w).max(0.0) as usize).clamp(left, w);
        let top = (b.y.max(0.0) as usize).min(h);
        let bottom = ((b.y + b.h).max(0.0) as usize).clamp(top, h);
        if let Some((bg, alpha)) = rgba(&b.bg)
            && alpha > 0
        {
            budget = budget
                .checked_sub((right - left) * (bottom - top))
                .ok_or("Paint limit exceeded")?;
            for y in top..bottom {
                for pixel in pixels[(y * w + left) * 3..(y * w + right) * 3]
                    .as_chunks_mut::<3>()
                    .0
                {
                    lay(pixel, bg, u32::from(alpha));
                }
            }
        }
        let bitmap = b.image.as_deref().and_then(|src| {
            use base64::Engine;
            let data = src.strip_prefix("data:image/png;base64,")?;
            if data.len() > 24 << 20 {
                return None;
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()?;
            decode(bytes, &mut memory)
        });
        if let Some(img) = bitmap
            .as_ref()
            .or_else(|| b.image.as_ref().and_then(|src| images.get(src)))
        {
            budget = budget
                .checked_sub((right - left) * (bottom - top))
                .ok_or("Paint limit exceeded")?;
            for y in top..bottom {
                let iy =
                    (((y as f32 - b.y) / b.h * img.height() as f32) as u32).min(img.height() - 1);
                for x in left..right {
                    let ix =
                        (((x as f32 - b.x) / b.w * img.width() as f32) as u32).min(img.width() - 1);
                    let rgba = img.get_pixel(ix, iy).0;
                    let alpha = u32::from(rgba[3]);
                    let start = (y * w + x) * 3;
                    for (dst, src) in pixels[start..start + 3].iter_mut().zip(rgba) {
                        *dst = ((u32::from(src) * alpha + u32::from(*dst) * (255 - alpha) + 127)
                            / 255) as u8;
                    }
                }
            }
        }
        let (ink, cover) = rgba(&b.color).unwrap_or(([0; 3], 255));
        let size = b.size.clamp(1., 180. * scale.max(1.));
        for (mut x, y, text) in b.lines {
            if y >= h as f32 || y < -2. * size {
                continue;
            }
            for c in text.chars() {
                if x >= w as f32 {
                    break;
                }
                budget = budget
                    .checked_sub((size * size) as usize + 100)
                    .ok_or("Paint limit exceeded")?;
                let (m, alpha) = font.rasterize(c, size);
                let ox = x.round() as i64;
                let oy = (y + size) as i64 - m.height as i64 - i64::from(m.ymin);
                if ox >= -2048 {
                    for (i, a) in alpha.iter().copied().enumerate() {
                        if a == 0 {
                            continue;
                        }
                        let col = (ox + i64::from(m.xmin) + (i % m.width) as i64) as usize;
                        let row = (oy + (i / m.width) as i64) as usize;
                        if col >= w || row >= h {
                            continue;
                        }
                        let pos = (row * w + col) * 3;
                        let alpha = u32::from(a) * u32::from(cover) / 255;
                        lay(&mut pixels[pos..pos + 3], ink, alpha);
                    }
                }
                x += m.advance_width;
            }
        }
    }
    Ok((w, h, pixels))
}

/// A PDF with a JPEG on each sheet, its corner at `at` from the top left and
/// so many points to each of its pixels.
pub fn pdf(
    sheets: &[(usize, usize, Vec<u8>)],
    (width, height): (f64, f64),
    at: (f64, f64),
    unit: f64,
) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    let mut object = |head: String, data: Option<&[u8]>| {
        offsets.push(out.len());
        write!(out, "{} 0 obj\n{head}\n", offsets.len()).unwrap();
        if let Some(data) = data {
            out.extend(b"stream\n");
            out.extend(data);
            out.extend(b"\nendstream\n");
        }
        out.extend(b"endobj\n");
    };
    let kids: String = (0..sheets.len())
        .map(|i| format!("{} 0 R ", 3 + i * 3))
        .collect();
    object("<< /Type /Catalog /Pages 2 0 R >>".into(), None);
    object(
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", sheets.len()),
        None,
    );
    for (i, (w, h, jpeg)) in sheets.iter().enumerate() {
        let (image, content) = (4 + i * 3, 5 + i * 3);
        object(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] /Resources << /XObject << /Img {image} 0 R >> >> /Contents {content} 0 R >>"
            ),
            None,
        );
        object(
            format!(
                "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>",
                jpeg.len()
            ),
            Some(jpeg),
        );
        let (pw, ph) = (*w as f64 * unit, *h as f64 * unit);
        let commands = format!(
            "q {pw} 0 0 {ph} {} {} cm /Img Do Q",
            at.0,
            height - at.1 - ph
        );
        object(
            format!("<< /Length {} >>", commands.len()),
            Some(commands.as_bytes()),
        );
    }
    let start = out.len();
    let count = offsets.len() + 1;
    write!(out, "xref\n0 {count}\n0000000000 65535 f \n").unwrap();
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        out,
        "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
    )
    .unwrap();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paints_live_canvas_pixels_over_the_css_background() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.load("about:blank").unwrap();
        query::evaluate(&tab,r#"(()=>{
            document.body.innerHTML='<style>body{margin:0}canvas{background:blue}</style><canvas width=2 height=1></canvas>';
            const ctx=document.querySelector('canvas').getContext('2d');
            ctx.fillStyle='red';
            ctx.fillRect(0,0,1,1);
        })()"#.into()).unwrap();
        let png = snapshot(&tab, &Shot::of("png"), None, (4, 4)).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 0, 255]);
    }
    #[test]
    fn renders_external_css_and_translucent_image() {
        use stint_testing::{FixtureServer, Route};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 255, 128]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let server = rt
            .block_on(FixtureServer::start(vec![
                (
                    "/dir/",
                    Route::html(
                        "<link rel=stylesheet href='theme.css'><body><img src='../blue.png'>",
                    ),
                ),
                (
                    "/dir/theme.css",
                    Route::text(
                        "text/css",
                        "body{margin:0}img{width:20px;background:#ff0000}",
                    ),
                ),
                (
                    "/blue.png",
                    Route::Body {
                        status: 200,
                        content_type: "image/png",
                        body: bytes.into_inner(),
                    },
                ),
            ]))
            .unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.load(&server.url("/dir/")).unwrap();
        let png = snapshot(&tab, &Shot::of("png"), None, (40, 40)).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.get_pixel(19, 9).0, [127, 0, 128]);
        assert_eq!(img.get_pixel(19, 10).0, [255; 3]);
    }
    #[test]
    fn lays_out_fractional_grid_tracks_and_inherits_variables() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.load("about:blank").unwrap();
        query::evaluate(
            &tab,
            r##"document.body.innerHTML=`<style>
            body{margin:0;--ink:#123456}
            main{display:grid;grid-template-columns:1fr 3fr;gap:4px;width:44px}
            div{height:10px;background:var(--ink)}
            </style><main><div></div><div></div><div></div></main>`"##
                .into(),
        )
        .unwrap();
        let png = snapshot(&tab, &Shot::of("png"), None, (44, 24)).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        for (x, y) in [(9, 9), (14, 9), (43, 9), (0, 14)] {
            assert_eq!(img.get_pixel(x, y).0, [18, 52, 86]);
        }
        for (x, y) in [(10, 9), (0, 10), (14, 14)] {
            assert_eq!(img.get_pixel(x, y).0, [255; 3]);
        }
    }

    /// The rows and columns that hold something dark, first and last.
    fn ink(image: &image::RgbImage) -> [u32; 4] {
        let mut found = [u32::MAX, 0, u32::MAX, 0];
        for (x, y, pixel) in image.enumerate_pixels() {
            if pixel.0.iter().all(|channel| *channel < 100) {
                found = [
                    found[0].min(x),
                    found[1].max(x),
                    found[2].min(y),
                    found[3].max(y),
                ];
            }
        }
        found
    }

    #[test]
    fn text_is_as_wide_as_its_column_in_em_and_stands_in_the_middle() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.load("about:blank").unwrap();
        let picture = |style: &str| {
            let body = format!(
                "<style>html{{background:light-dark(#eee,#222)}}{style}</style><p>This text \
                 takes some lines in a column that is as wide as this one here.</p>"
            );
            let set = format!("document.body.innerHTML={}", serde_json::json!(body));
            query::evaluate(&tab, set).unwrap();
            let png = snapshot(&tab, &Shot::of("png"), None, (1280, 720)).unwrap();
            image::load_from_memory(&png).unwrap().to_rgb8()
        };
        let image = picture(
            "body{font:16px/1.6 system-ui,sans-serif;max-width:26em;margin:auto;\
             padding:25vh 2em 2em;text-align:center}",
        );
        assert_eq!(image.get_pixel(1279, 719).0, [0xee; 3]);
        let [left, right, top, bottom] = ink(&image);
        // Two lines within the 416 pixels in the middle.
        assert!(
            left >= 432 && right <= 848 && right - left > 208,
            "{left} {right}"
        );
        assert!((left + right).abs_diff(1280) <= 6, "{left} {right}");
        assert!(
            top >= 180 && (26..60).contains(&(bottom - top)),
            "{top} {bottom}"
        );
        // The sizes of what is inside go by those around it.
        let image = picture("body{margin:0;font-size:2em}p{margin:0;font-size:.5em;width:10em}");
        let [_, right, ..] = ink(&image);
        assert!((80..=160).contains(&right), "{right}");
        let image = picture("body{margin:0;text-align:right;color:rebeccapurple}p{margin:0}");
        assert_eq!(ink(&image)[0], u32::MAX, "not black");
    }

    #[test]
    fn rules_with_escaped_names_apply_and_only_to_what_has_them() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.load("about:blank").unwrap();
        let rules: String = (0..4000)
            .map(|i| format!(".md\\:w-\\[{i}px\\,1\\]{{width:{i}px}}"))
            .collect();
        let css = format!(
            "{rules}.\\32 xl{{height:7px}}.hover\\:h{{height:9px}}div.h{{height:8px}}\
             [data-a='x,y']{{height:11px}}.n:not(.o,.p){{height:12px}}:root .q{{height:13px}}\
             .r::before{{height:99px}}.r{{height:14px}}"
        );
        let body = format!(
            "<style>{css}</style><div class='md:w-[321px,1]'></div><div class='2xl'></div>\
             <div class='hover:h h'></div><div data-a='x,y'></div><div class=n></div>\
             <div class='n o'></div><div class=q></div><div class=r></div>{}",
            "<i class='md:w-[1px,1]'></i>".repeat(1000)
        );
        // `matches` is counted: each element is asked of a few rules alone.
        let script = format!(
            "(()=>{{let asked=0;const matches=Element.prototype.matches;\
             Element.prototype.matches=function(s){{asked++;return matches.call(this,s)}};\
             document.body.innerHTML={};const all=[...document.querySelectorAll('div')]\
             .map(e=>e.getBoundingClientRect());\
             return [all[0].width,...all.slice(1).map(r=>r.height),asked<30000]}})()",
            serde_json::json!(body)
        );
        assert_eq!(
            query::evaluate(&tab, script).unwrap(),
            serde_json::json!([321, 7, 8, 11, 12, 0, 13, 14, true])
        );
    }

    #[test]
    fn rasterizes_embedded_styles_and_text() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut tab = Tab::new(rt.handle(), Default::default());
        tab.load("about:blank").unwrap();
        query::evaluate(&tab,r##"document.body.innerHTML='<style>div{background:#ff0000;height:32px;width:100px}</style><div>Hello</div>'"##.into()).unwrap();
        let data = snapshot(&tab, &Shot::of("png"), None, (128, 64)).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(data))
            .read_info()
            .unwrap();
        let mut image = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut image).unwrap();
        let pixels = image.as_chunks::<3>().0;
        assert_eq!(pixels[0], [255; 3]);
        assert_eq!(pixels[16 * 128 + 102], [255, 0, 0]);
        assert!(pixels.iter().any(|p| p[0] < 128 && p[1] == 0 && p[2] == 0));
    }
}
