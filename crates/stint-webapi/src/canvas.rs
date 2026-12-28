//! Rasterize a batch of path commands in premultiplied RGBA.
use serde_json::Value;
use tiny_skia::{
    Color, FillRule, GradientStop, IntSize, LinearGradient, Paint, PathBuilder, Pixmap, Point,
    RadialGradient, SpreadMode, Stroke, Transform,
};

fn color(value: &Value, alpha: f32) -> Option<Color> {
    let [r, g, b, a]: [f32; 4] = serde_json::from_value(value.clone()).ok()?;
    Some(Color::from_rgba8(
        r as u8,
        g as u8,
        b as u8,
        (a * alpha) as u8,
    ))
}

pub fn draw(mut data: Vec<u8>, spec: &str) -> Option<Vec<u8>> {
    if spec.len() > 4 << 20 {
        return None;
    }
    let v: Value = serde_json::from_str(spec).ok()?;
    let [w, h]: [u32; 2] = serde_json::from_value(v["size"].clone()).ok()?;
    if u64::from(w) * u64::from(h) > 4194304 || data.len() != w as usize * h as usize * 4 {
        return None;
    }
    let mut path = PathBuilder::new();
    for segment in v["path"].as_array()? {
        let coords: Vec<f32> = serde_json::from_value(segment.clone()).ok()?;
        if coords.iter().any(|c| !c.is_finite() || c.abs() > 1e7) {
            return None;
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
    let Some(path) = path.finish() else {
        return Some(data);
    };
    for p in data.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for channel in &mut p[..3] {
            *channel = ((u16::from(*channel) * a + 127) / 255) as u8;
        }
    }
    let mut pixels = Pixmap::from_vec(data, IntSize::from_wh(w, h)?)?;
    let mut paint = Paint::default();
    if v["replace"] == true {
        paint.blend_mode = tiny_skia::BlendMode::Source;
        paint.anti_alias = false;
    }
    let style = &v["style"];
    let alpha = v["alpha"].as_f64()? as f32;
    if style.is_null() {
        paint.blend_mode = tiny_skia::BlendMode::Clear;
    } else if style.is_array() {
        paint.set_color(color(style, alpha)?);
    } else {
        let mut stops = Vec::new();
        for pair in style["stops"].as_array()? {
            stops.push(GradientStop::new(
                pair[0].as_f64()? as f32,
                color(&pair[1], alpha)?,
            ));
        }
        let [a, b, c, d]: [f32; 4] = serde_json::from_value(style["points"].clone()).ok()?;
        let (start, end) = (Point::from_xy(a, b), Point::from_xy(c, d));
        paint.shader = if let Some(radius) = style["radius"].as_f64() {
            RadialGradient::new(
                start,
                end,
                radius as f32,
                stops,
                SpreadMode::Pad,
                Transform::identity(),
            )?
        } else {
            LinearGradient::new(start, end, stops, SpreadMode::Pad, Transform::identity())?
        };
    }
    if let Some(width) = v["line"].as_f64() {
        let stroke = Stroke {
            width: width.clamp(0.01, 4096.) as f32,
            ..Default::default()
        };
        pixels.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    } else {
        let rule = if v["rule"] == "evenodd" {
            FillRule::EvenOdd
        } else {
            FillRule::Winding
        };
        pixels.fill_path(&path, &paint, rule, Transform::identity(), None);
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
