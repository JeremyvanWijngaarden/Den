//! Screenshots: Den draws one screen offscreen, without the cursor or the shell's selection
//! overlay ("den-shot"), saves it as a PNG and puts it on the clipboard.

use std::{io::Write, path::PathBuf, process::Command, sync::Arc};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{damage::OutputDamageTracker, gles::{GlesRenderer, GlesTexture}, Bind, ExportMem, Offscreen},
    },
    output::Output,
    utils::{Buffer, Rectangle, Size, Transform},
};

use crate::{render::{frame_elements, BACKGROUND}, state::Den, ui::Ui};

/// A screenshot to take on the next frame of `output`; `area` is x, y, w, h in that screen's logical pixels.
pub struct Shot {
    pub output: Output,
    pub area: Option<[i32; 4]>,
}

/// The pixels to keep: `area` scaled to the screen's pixels and clipped to it; all of it when None.
fn region(area: Option<[i32; 4]>, scale: f64, screen: Size<i32, Buffer>) -> Option<Rectangle<i32, Buffer>> {
    let [x, y, w, h] = area.unwrap_or([0, 0, i32::MAX / 4, i32::MAX / 4]);
    let px = |v: i32| (v as f64 * scale).round() as i32;
    let (x0, y0) = (px(x).clamp(0, screen.w), px(y).clamp(0, screen.h));
    let (x1, y1) = (px(x.saturating_add(w)).clamp(0, screen.w), px(y.saturating_add(h)).clamp(0, screen.h));
    (x1 > x0 && y1 > y0).then(|| Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into()))
}

/// Takes the screenshot now; saving and the notification happen on a thread.
// shortcut: assumes an unrotated screen; rotate the pixels by the output transform once Den rotates screens.
pub fn take(state: &mut Den, renderer: &mut GlesRenderer, ui: &Ui, shot: Shot) {
    let Some(mode) = shot.output.current_mode() else { return };
    let scale = shot.output.current_scale().fractional_scale();
    let Some(region) = region(shot.area, scale, mode.size.to_logical(1).to_buffer(1, Transform::Normal)) else { return };
    state.capturing = true;
    let elements = frame_elements(state, renderer, ui, &shot.output);
    state.capturing = false;
    let pixels = (|| -> Result<Vec<u8>, String> {
        let mut texture: GlesTexture =
            renderer.create_buffer(Fourcc::Abgr8888, mode.size.to_logical(1).to_buffer(1, Transform::Normal)).map_err(|e| e.to_string())?;
        let mut target = renderer.bind(&mut texture).map_err(|e| e.to_string())?;
        let mut damage = OutputDamageTracker::new(mode.size, scale, Transform::Normal);
        damage.render_output(renderer, &mut target, 0, &elements, BACKGROUND).map_err(|e| format!("{e:?}"))?;
        let mapping = renderer.copy_framebuffer(&target, region, Fourcc::Abgr8888).map_err(|e| e.to_string())?;
        // Top row first: GlesRenderer draws offscreen textures upside down, so reading back undoes it
        // (the mapping still says `flipped`, which is about the texture, not these bytes).
        Ok(renderer.map_texture(&mapping).map_err(|e| e.to_string())?.to_vec())
    })();
    let pixels = match pixels {
        Ok(p) => p,
        Err(e) => return tracing::error!("screenshot failed: {e}"),
    };
    let (w, h) = (region.size.w as u32, region.size.h as u32);
    let done = state.shot_done.clone();
    std::thread::spawn(move || match save(&pixels, w, h) {
        Ok((path, png)) => {
            let shown = path.display().to_string();
            let _ = Command::new("notify-send")
                .args(["-a", "Den", "-i", &shown, "Schermafbeelding gemaakt", "Opgeslagen in Screenshots en gekopieerd naar het klembord."])
                .spawn();
            if let Some(done) = done {
                let _ = done.send(png);
            }
        }
        Err(e) => tracing::error!("screenshot not saved: {e}"),
    });
}

/// Writes ~/Pictures/Screenshots/Schermafbeelding_<date>.png; returns its path and bytes.
fn save(rgba: &[u8], w: u32, h: u32) -> std::io::Result<(PathBuf, Arc<Vec<u8>>)> {
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(rgba).map_err(std::io::Error::other)?;
    }
    let out = |cmd: &mut Command| cmd.output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
    let pictures = out(Command::new("xdg-user-dir").arg("PICTURES"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Pictures"));
    let dir = pictures.join("Screenshots");
    std::fs::create_dir_all(&dir)?;
    let stamp = out(Command::new("date").arg("+%Y-%m-%d_%H-%M-%S")).unwrap_or_else(|| "nu".into());
    let mut path = dir.join(format!("Schermafbeelding_{stamp}.png"));
    for n in 2.. {
        if !path.exists() {
            break;
        }
        path = dir.join(format!("Schermafbeelding_{stamp}_{n}.png"));
    }
    std::fs::File::create_new(&path)?.write_all(&png)?;
    Ok((path, Arc::new(png)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_scales_and_clips() {
        let screen = Size::from((3840, 2400));
        let r = |a| region(a, 2.0, screen).map(|r| (r.loc.x, r.loc.y, r.size.w, r.size.h));
        assert_eq!(r(None), Some((0, 0, 3840, 2400)));
        assert_eq!(r(Some([10, 20, 100, 50])), Some((20, 40, 200, 100)));
        assert_eq!(r(Some([1900, 1100, 500, 500])), Some((3800, 2200, 40, 200)));
        assert_eq!(r(Some([-50, -50, 60, 60])), Some((0, 0, 20, 20)));
        assert_eq!(r(Some([5000, 0, 10, 10])), None);
    }
}
