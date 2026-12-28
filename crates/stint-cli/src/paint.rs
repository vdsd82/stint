//! CPU rasterizer for the live tab's display list.
use crate::{query, tab::Tab};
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

pub fn snapshot(tab: &Tab, format: &str, size: (u32, u32)) -> Result<Vec<u8>, String> {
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
    let blocks: Vec<Block> =
        serde_json::from_value(query::evaluate(tab, script)?).map_err(|e| e.to_string())?;
    let (w, h) = (size.0 as usize, size.1 as usize);
    let mut pixels = vec![255; w * h * 3];
    let font = font()?;
    let mut budget = 150_000_000usize;
    for b in blocks {
        let left = (b.x as usize).min(w);
        let right = ((b.x + b.w) as usize).clamp(left, w);
        let top = (b.y as usize).min(h);
        let bottom = ((b.y + b.h) as usize).clamp(top, h);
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
        let size = b.size.clamp(1., 180.);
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
    let mut bytes = vec![];
    if format == "png" {
        let mut encoder = png::Encoder::new(&mut bytes, size.0, size.1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .map_err(|e| e.to_string())?
            .write_image_data(&pixels)
            .map_err(|e| e.to_string())?;
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 92)
            .encode(&pixels, w as u32, h as u32, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        if format == "pdf" {
            return Ok(pdf(w, h, &bytes));
        }
    }
    Ok(bytes)
}

// Single-page PDF with a JPEG image at 96 CSS pixels per inch.
fn pdf(w: usize, h: usize, jpeg: &[u8]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = vec![];
    let (pw, ph) = (w as f64 * 0.75, h as f64 * 0.75);
    let commands = format!("q {pw} 0 0 {ph} 0 0 cm /Img Do Q\n");
    for (i,body) in [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /XObject << /Img 4 0 R >> >> /Contents 5 0 R >>"),
        format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream",jpeg.len()),
        format!("<< /Length {} >>\nstream\n{commands}endstream",commands.len()),
    ].iter().enumerate(){
        offsets.push(out.len());
        writeln!(out,"{} 0 obj\n{body}",i+1).unwrap();
        if i==3{out.extend(jpeg);out.extend(b"\nendstream\n")}
        out.extend(b"endobj\n");
    }
    let start = out.len();
    out.extend(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ").unwrap();
    }
    writeln!(
        out,
        "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF"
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
        let png = snapshot(&tab, "png", (4, 4)).unwrap();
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
        let png = snapshot(&tab, "png", (40, 40)).unwrap();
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
        let png = snapshot(&tab, "png", (44, 24)).unwrap();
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
        let data = snapshot(&tab, "png", (128, 64)).unwrap();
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
