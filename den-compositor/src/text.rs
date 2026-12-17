//! Rasterises title-bar text with the system sans-serif font.

use std::sync::OnceLock;

use fontdue::{Font, FontSettings};

fn font() -> Option<&'static Font> {
    static FONT: OnceLock<Option<Font>> = OnceLock::new();
    FONT.get_or_init(|| {
        // The design asks for Inter 600; fontconfig picks it when installed, else the closest match.
        let out = std::process::Command::new("fc-match").args(["-f", "%{file}", "Inter,sans-serif:semibold"]).output().ok()?;
        let bytes = std::fs::read(String::from_utf8(out.stdout).ok()?.trim()).ok()?;
        Font::from_bytes(bytes, FontSettings::default()).map_err(|e| tracing::warn!("title font: {e}")).ok()
    })
    .as_ref()
}

/// One line of text in premultiplied ARGB8888 (little-endian BGRA bytes), cut with "…" to fit
/// `max_w`. Returns (pixels, width, height), or None without a font or room.
pub fn render(text: &str, px: f32, [r, g, b]: [u8; 3], max_w: i32) -> Option<(Vec<u8>, i32, i32)> {
    let font = font()?;
    let advance = |c: char| font.metrics(c, px).advance_width;
    let width = |s: &[char]| s.iter().map(|c| advance(*c)).sum::<f32>();

    let mut chars: Vec<char> = text.chars().collect();
    if width(&chars) > max_w as f32 {
        let room = max_w as f32 - advance('…');
        while !chars.is_empty() && width(&chars) > room {
            chars.pop();
        }
        while chars.last().is_some_and(|c| c.is_whitespace()) {
            chars.pop();
        }
        chars.push('…');
    }
    let w = width(&chars).ceil() as i32;
    let line = font.horizontal_line_metrics(px)?;
    let h = (line.ascent - line.descent).ceil() as i32;
    if w <= 0 || w > max_w || h <= 0 {
        return None;
    }

    let mut alpha = vec![0u8; (w * h) as usize];
    let mut pen = 0.0f32;
    for c in chars {
        let (m, bitmap) = font.rasterize(c, px);
        let x0 = (pen + m.xmin as f32).round() as i32;
        let y0 = (line.ascent - (m.height as i32 + m.ymin) as f32).round() as i32;
        for (i, cov) in bitmap.iter().enumerate() {
            let (x, y) = (x0 + (i % m.width) as i32, y0 + (i / m.width) as i32);
            if (0..w).contains(&x) && (0..h).contains(&y) {
                let a = &mut alpha[(y * w + x) as usize];
                *a = a.saturating_add(*cov);
            }
        }
        pen += m.advance_width;
    }

    let premul = |v: u8, a: u8| ((v as u16 * a as u16 + 127) / 255) as u8;
    let pixels = alpha.iter().flat_map(|&a| [premul(b, a), premul(g, a), premul(r, a), a]).collect();
    Some((pixels, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_and_truncates() {
        let Some((px, w, h)) = render("jeremy@cachyos: ~", 12.0, [255, 255, 255], 400) else {
            return; // no font on this machine
        };
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(px.chunks(4).any(|p| p[3] > 0), "draws something");
        let (_, long_w, _) = render(&"a very long window title ".repeat(20), 12.0, [255, 255, 255], 200).unwrap();
        assert!(long_w <= 200);
    }
}
