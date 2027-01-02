//! Rasterize a batch of path commands in premultiplied RGBA.
use serde_json::Value;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, GradientStop, IntSize, LineCap, LineJoin,
    LinearGradient, Mask, Paint, Path, PathBuilder, Pattern, Pixmap, PixmapPaint, Point,
    RadialGradient, Rect, Shader, SpreadMode, Stroke, StrokeDash, Transform,
};

/// How far from the canvas a path may go, past which it is as good as here.
const FAR: f32 = 1e7;

fn color(value: &Value, alpha: f32) -> Option<Color> {
    let [r, g, b, a]: [f32; 4] = serde_json::from_value(value.clone()).ok()?;
    Some(Color::from_rgba8(
        r as u8,
        g as u8,
        b as u8,
        (a * alpha) as u8,
    ))
}

fn size(spec: &Value) -> Option<IntSize> {
    let [w, h]: [u32; 2] = serde_json::from_value(spec["size"].clone()).ok()?;
    if u64::from(w) * u64::from(h) > 4194304 {
        return None;
    }
    IntSize::from_wh(w, h)
}

/// The path of a drawing. The inner `None` is one that has nothing in it.
fn path(spec: &Value) -> Option<Option<Path>> {
    let mut path = PathBuilder::new();
    for segment in spec["path"].as_array()? {
        let mut coords: Vec<f32> = serde_json::from_value(segment.clone()).ok()?;
        for coord in &mut coords {
            *coord = coord.clamp(-FAR, FAR);
        }
        match coords.as_slice() {
            [0., x, y] => path.move_to(*x, *y),
            [1., x, y] => path.line_to(*x, *y),
            [2., a, b, x, y] => path.quad_to(*a, *b, *x, *y),
            [3., a, b, c, d, x, y] => path.cubic_to(*a, *b, *c, *d, *x, *y),
            [4.] => path.close(),
            _ => return None,
        }
    }
    Some(path.finish())
}

fn rule(spec: &Value) -> FillRule {
    if spec["rule"] == "evenodd" {
        FillRule::EvenOdd
    } else {
        FillRule::Winding
    }
}

/// Where drawing is left possible by a path, and by the clip before it.
pub fn clip(before: Vec<u8>, spec: &str) -> Option<Vec<u8>> {
    let spec: Value = serde_json::from_str(spec).ok()?;
    let size = size(&spec)?;
    let mut mask = Mask::new(size.width(), size.height())?;
    if let Some(path) = path(&spec)? {
        mask.fill_path(&path, rule(&spec), true, Transform::identity());
    }
    let mut mask = mask.data().to_vec();
    if before.len() == mask.len() {
        for (now, before) in mask.iter_mut().zip(before) {
            *now = ((u16::from(*now) * u16::from(before) + 127) / 255) as u8;
        }
    }
    Some(mask)
}

fn premultiply(data: &mut [u8]) {
    for p in data.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for channel in &mut p[..3] {
            *channel = ((u16::from(*channel) * a + 127) / 255) as u8;
        }
    }
}

fn stops(style: &Value, alpha: f32) -> Option<Vec<GradientStop>> {
    style["stops"]
        .as_array()?
        .iter()
        .map(|pair| {
            Some(GradientStop::new(
                pair[0].as_f64()? as f32,
                color(&pair[1], alpha)?,
            ))
        })
        .collect()
}

/// What `globalCompositeOperation` names, and whether it also changes what
/// is outside the shape.
fn blend(name: &str) -> (BlendMode, bool) {
    match name {
        "source-in" => (BlendMode::SourceIn, true),
        "source-out" => (BlendMode::SourceOut, true),
        "destination-in" => (BlendMode::DestinationIn, true),
        "destination-atop" => (BlendMode::DestinationAtop, true),
        "copy" => (BlendMode::Source, true),
        "source-atop" => (BlendMode::SourceAtop, false),
        "destination-over" => (BlendMode::DestinationOver, false),
        "destination-out" => (BlendMode::DestinationOut, false),
        "lighter" => (BlendMode::Plus, false),
        "xor" => (BlendMode::Xor, false),
        "multiply" => (BlendMode::Multiply, false),
        "screen" => (BlendMode::Screen, false),
        "overlay" => (BlendMode::Overlay, false),
        "darken" => (BlendMode::Darken, false),
        "lighten" => (BlendMode::Lighten, false),
        "color-dodge" => (BlendMode::ColorDodge, false),
        "color-burn" => (BlendMode::ColorBurn, false),
        "hard-light" => (BlendMode::HardLight, false),
        "soft-light" => (BlendMode::SoftLight, false),
        "difference" => (BlendMode::Difference, false),
        "exclusion" => (BlendMode::Exclusion, false),
        "hue" => (BlendMode::Hue, false),
        "saturation" => (BlendMode::Saturation, false),
        "color" => (BlendMode::Color, false),
        "luminosity" => (BlendMode::Luminosity, false),
        _ => (BlendMode::SourceOver, false),
    }
}

/// A gradient that goes around a point, as an image of what is drawn on,
/// which starts at `origin` of the canvas.
fn around(size: IntSize, style: &Value, alpha: f32, origin: [f32; 2]) -> Option<Pixmap> {
    let [angle, x, y]: [f32; 3] = serde_json::from_value(style["around"].clone()).ok()?;
    let mut stops: Vec<(f32, [f32; 4])> = Vec::new();
    for pair in style["stops"].as_array()? {
        let color = color(&pair[1], alpha)?;
        stops.push((
            pair[0].as_f64()? as f32,
            [color.red(), color.green(), color.blue(), color.alpha()],
        ));
    }
    let (first, last) = (*stops.first()?, *stops.last()?);
    let mut image = Pixmap::new(size.width(), size.height())?;
    let width = size.width() as usize;
    for (at, pixel) in image.pixels_mut().iter_mut().enumerate() {
        let (px, py) = (
            (at % width) as f32 + 0.5 + origin[0],
            (at / width) as f32 + 0.5 + origin[1],
        );
        let turn = ((py - y).atan2(px - x) - angle) / std::f32::consts::TAU;
        let turn = turn.rem_euclid(1.);
        let next = stops.partition_point(|stop| stop.0 <= turn);
        let [r, g, b, a] = if next == 0 {
            first.1
        } else if next == stops.len() {
            last.1
        } else {
            let (from, to) = (stops[next - 1], stops[next]);
            let part = (turn - from.0) / (to.0 - from.0);
            std::array::from_fn(|i| from.1[i] + (to.1[i] - from.1[i]) * part)
        };
        *pixel = Color::from_rgba(r, g, b, a)?.premultiply().to_color_u8();
    }
    Some(image)
}

/// Draw on `data`, within `clip` when there is one. `image` is what a
/// pattern repeats, or the image to draw. Both are of the part of the
/// canvas that starts at the drawing's `origin`.
pub fn draw(
    mut data: Vec<u8>,
    spec: &str,
    clip: Option<Vec<u8>>,
    image: Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    if spec.len() > 4 << 20 {
        return None;
    }
    let v: Value = serde_json::from_str(spec).ok()?;
    let size = size(&v)?;
    if data.len() != size.width() as usize * size.height() as usize * 4 {
        return None;
    }
    let Some(path) = path(&v)? else {
        return Some(data);
    };
    let origin: [f32; 2] = serde_json::from_value(v["origin"].clone()).unwrap_or_default();
    let here = Transform::from_translate(-origin[0], -origin[1]);
    let mut mask = match clip {
        Some(clip) => Some(Mask::from_vec(clip, size)?),
        None => None,
    };
    let mut paint = Paint::default();
    if v["replace"] == true {
        paint.blend_mode = tiny_skia::BlendMode::Source;
        paint.anti_alias = false;
    }
    let style = &v["style"];
    let (mode, beyond) = blend(v["blend"].as_str().unwrap_or_default());
    // Clearing is the same whatever drawing does.
    let beyond = beyond && !style.is_null();
    if !style.is_null() && v["replace"] != true && !beyond {
        paint.blend_mode = mode;
    }
    let alpha = v["alpha"].as_f64()?.clamp(0., 1.) as f32;
    let repeated;
    if style.is_null() {
        paint.blend_mode = tiny_skia::BlendMode::Clear;
    } else if style.is_array() {
        paint.set_color(color(style, alpha)?);
    } else {
        let shader: Option<Shader<'_>> = if style["pattern"].is_array() {
            let [w, h]: [u32; 2] = serde_json::from_value(style["pattern"].clone()).ok()?;
            let [a, b, c, d, e, f]: [f32; 6] =
                serde_json::from_value(style["matrix"].clone()).ok()?;
            let placed = Transform::from_row(a, b, c, d, e, f);
            let mut image = image?;
            premultiply(&mut image);
            repeated = Pixmap::from_vec(image, IntSize::from_wh(w, h)?)?;
            let quality = if style["smooth"] == true {
                FilterQuality::Bilinear
            } else {
                FilterQuality::Nearest
            };
            // One image, drawn once: the path is its edge.
            let single = style["repeat"].is_null();
            // What does not repeat is not drawn past its end.
            let across = style["repeat"] == "repeat" || style["repeat"] == "repeat-x";
            let down = style["repeat"] == "repeat" || style["repeat"] == "repeat-y";
            if !(single || across && down) {
                let span = |repeats: bool, length: u32| {
                    if repeats {
                        (-1e5, 2e5)
                    } else {
                        (0., length as f32)
                    }
                };
                let ((x, wide), (y, high)) = (span(across, w), span(down, h));
                let once = PathBuilder::from_rect(Rect::from_xywh(x, y, wide, high)?);
                match &mut mask {
                    Some(mask) => {
                        mask.intersect_path(
                            &once,
                            FillRule::Winding,
                            true,
                            placed.post_concat(here),
                        );
                    }
                    None => {
                        let mut only = Mask::new(size.width(), size.height())?;
                        only.fill_path(&once, FillRule::Winding, true, placed.post_concat(here));
                        mask = Some(only);
                    }
                }
            }
            Some(Pattern::new(
                repeated.as_ref(),
                if single {
                    SpreadMode::Pad
                } else {
                    SpreadMode::Repeat
                },
                quality,
                alpha,
                placed,
            ))
        } else if style["around"].is_array() {
            repeated = around(size, style, alpha, origin)?;
            let whole = Transform::from_translate(origin[0], origin[1]);
            let image = repeated.as_ref();
            let mode = SpreadMode::Pad;
            Some(Pattern::new(image, mode, FilterQuality::Nearest, 1., whole))
        } else {
            let stops = stops(style, alpha)?;
            let [a, b, c, d]: [f32; 4] = serde_json::from_value(style["points"].clone()).ok()?;
            let (start, end) = (Point::from_xy(a, b), Point::from_xy(c, d));
            let (pad, whole) = (SpreadMode::Pad, Transform::identity());
            if let Some(radius) = style["radius"].as_f64() {
                RadialGradient::new(start, end, radius as f32, stops, pad, whole)
            } else {
                LinearGradient::new(start, end, stops, pad, whole)
            }
        };
        // One that starts where it ends draws nothing.
        let Some(shader) = shader else {
            return Some(data);
        };
        paint.shader = shader;
    }
    premultiply(&mut data);
    let mut pixels = Pixmap::from_vec(data, size)?;
    // What changes more than the shape is drawn apart, and put on whole.
    let mut apart = if beyond {
        Some(Pixmap::new(size.width(), size.height())?)
    } else {
        None
    };
    let onto = apart.as_mut().unwrap_or(&mut pixels);
    let within = mask.as_ref().filter(|_| !beyond);
    if let Some(width) = v["line"].as_f64() {
        let dash: Vec<f32> = serde_json::from_value(v["dash"].clone()).unwrap_or_default();
        let stroke = Stroke {
            width: width.clamp(0.01, 4096.) as f32,
            miter_limit: v["miter"].as_f64().unwrap_or(10.) as f32,
            line_cap: match v["cap"].as_str() {
                Some("round") => LineCap::Round,
                Some("square") => LineCap::Square,
                _ => LineCap::Butt,
            },
            line_join: match v["join"].as_str() {
                Some("round") => LineJoin::Round,
                Some("bevel") => LineJoin::Bevel,
                _ => LineJoin::Miter,
            },
            dash: StrokeDash::new(dash, v["offset"].as_f64().unwrap_or(0.) as f32),
        };
        onto.stroke_path(&path, &paint, &stroke, here, within);
    } else {
        onto.fill_path(&path, &paint, rule(&v), here, within);
    }
    if let Some(apart) = apart {
        let paint = PixmapPaint {
            blend_mode: mode,
            ..PixmapPaint::default()
        };
        let whole = Transform::identity();
        pixels.draw_pixmap(0, 0, apart.as_ref(), &paint, whole, mask.as_ref());
    }
    let mut data = pixels.take();
    for p in data.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a == 255 {
            continue;
        }
        for channel in &mut p[..3] {
            *channel = (u16::from(*channel) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or_default()
                .min(255) as u8;
        }
    }
    Some(data)
}

pub fn glyph(text: &str, size: f32) -> Option<String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use fontdue::Font;
    static FONT: std::sync::OnceLock<Option<Font>> = std::sync::OnceLock::new();
    let font = FONT
        .get_or_init(|| {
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
                .find_map(|path| {
                    Font::from_bytes(std::fs::read(path).ok()?, Default::default()).ok()
                })
        })
        .as_ref()?;
    if !size.is_finite() {
        return None;
    }
    let (m, mask) = font.rasterize(text.chars().next()?, size.clamp(1., 512.));
    Some(
        serde_json::json!([
            m.advance_width,
            m.xmin,
            m.ymin,
            m.width,
            m.height,
            STANDARD.encode(mask)
        ])
        .to_string(),
    )
}
