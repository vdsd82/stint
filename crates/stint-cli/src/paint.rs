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

fn color(value: &str) -> Option<[u8; 3]> {
    let s = value.trim().to_ascii_lowercase();
    if let Some(rgb) = s.strip_prefix('#') {
        let n = u32::from_str_radix(rgb, 16).ok()?;
        return match rgb.len() {
            6 => Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            3 => Some([
                ((n >> 8) & 15) as u8 * 17,
                ((n >> 4) & 15) as u8 * 17,
                (n & 15) as u8 * 17,
            ]),
            _ => None,
        };
    }
    if let Some(s) = s.strip_prefix("rgb(")?.strip_suffix(')') {
        let mut channels = s.split(',').map(|c| c.trim().parse().ok());
        return Some([channels.next()??, channels.next()??, channels.next()??]);
    }
    None
}
fn rgb(value: &str) -> Option<[u8; 3]> {
    match value.trim().to_ascii_lowercase().as_str() {
        "white" => Some([255; 3]),
        "black" => Some([0; 3]),
        "red" => Some([255, 0, 0]),
        "blue" => Some([0, 0, 255]),
        "green" => Some([0, 128, 0]),
        "gray" | "grey" => Some([128; 3]),
        "yellow" => Some([255, 255, 0]),
        "orange" => Some([255, 165, 0]),
        _ => color(value),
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

fn jpeg(w: usize, h: usize, pixels: &[u8], quality: u8) -> Result<Vec<u8>, String> {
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
    let script = format!(
        "__stintPaint({},{})",
        serde_json::json!(css),
        serde_json::json!(sizes)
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
    let font = font()?;
    let mut budget = 150_000_000usize;
    for b in blocks {
        let left = (b.x.max(0.0) as usize).min(w);
        let right = ((b.x + b.w).max(0.0) as usize).clamp(left, w);
        let top = (b.y.max(0.0) as usize).min(h);
        let bottom = ((b.y + b.h).max(0.0) as usize).clamp(top, h);
        if let Some(bg) = rgb(&b.bg) {
            budget = budget
                .checked_sub((right - left) * (bottom - top))
                .ok_or("Paint limit exceeded")?;
            for y in top..bottom {
                for pixel in pixels[(y * w + left) * 3..(y * w + right) * 3]
                    .as_chunks_mut::<3>()
                    .0
                {
                    pixel.copy_from_slice(&bg)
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
        let ink = rgb(&b.color).unwrap_or([0; 3]);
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
                        for j in 0..3 {
                            pixels[pos + j] = ((u32::from(ink[j]) * u32::from(a)
                                + u32::from(pixels[pos + j]) * u32::from(255 - a))
                                / 255) as u8;
                        }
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
fn pdf(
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
