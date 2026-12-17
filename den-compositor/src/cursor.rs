//! Den's own cursor for the DRM backend: images from the xcursor theme, or the client's cursor
//! surface. (Nested, the host draws the cursor instead.)

use std::collections::HashMap;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                Kind,
            },
            gles::GlesRenderer,
        },
    },
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    utils::IsAlive,
    utils::{Logical, Physical, Point, Size, Transform},
    wayland::compositor::with_states,
};

use crate::{render::DenElement, state::Den};

/// The image, its hotspot and its size, both in pixels.
type Image = (MemoryRenderBuffer, Point<i32, Physical>, Size<i32, Physical>);

pub struct Cursors {
    theme: xcursor::CursorTheme,
    size: u32,
    /// By icon and pixel size (the theme size times the screen's scale).
    cache: HashMap<(CursorIcon, u32), Option<Image>>,
}

impl Cursors {
    /// The theme and size from XCURSOR_THEME / XCURSOR_SIZE, as other compositors do.
    pub fn load() -> Self {
        let name = std::env::var("XCURSOR_THEME").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "default".into());
        let size = std::env::var("XCURSOR_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(24);
        Self { theme: xcursor::CursorTheme::load(&name), size, cache: HashMap::new() }
    }

    fn image(&mut self, icon: CursorIcon, scale: f64) -> Option<&Image> {
        let theme = &self.theme;
        let size = (self.size as f64 * scale).round() as u32;
        self.cache
            .entry((icon, size))
            .or_insert_with(|| {
                let path = std::iter::once(icon.name())
                    .chain(icon.alt_names().iter().copied())
                    .chain(["default", "left_ptr"])
                    .find_map(|name| theme.load_icon(name))?;
                let data = std::fs::read(path).ok()?;
                let images = xcursor::parser::parse_xcursor(&data)?;
                // The nominal size closest to ours; the first frame of an animated cursor.
                let image = images.iter().min_by_key(|i| (i.size as i64 - size as i64).abs())?;
                let buffer = MemoryRenderBuffer::from_slice(
                    &image.pixels_rgba,
                    Fourcc::Abgr8888,
                    (image.width as i32, image.height as i32),
                    1,
                    Transform::Normal,
                    None,
                );
                Some((buffer, (image.xhot as i32, image.yhot as i32).into(), (image.width as i32, image.height as i32).into()))
            })
            .as_ref()
    }

    /// The cursor at `pos`, front-most first.
    pub fn elements(&mut self, renderer: &mut GlesRenderer, state: &Den, pos: Point<f64, Logical>, scale: f64) -> Vec<DenElement> {
        let status = match state.cursor_override {
            Some(icon) => CursorImageStatus::Named(icon),
            None => state.cursor_status.clone(),
        };
        match status {
            CursorImageStatus::Hidden => Vec::new(),
            CursorImageStatus::Surface(surface) if surface.alive() => {
                let hotspot = with_states(&surface, |s| {
                    s.data_map.get::<CursorImageSurfaceData>().map(|d| d.lock().unwrap().hotspot).unwrap_or_default()
                });
                let at = (pos - hotspot.to_f64()).to_physical(scale).to_i32_round();
                let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    render_elements_from_surface_tree(renderer, &surface, at, scale, 1.0, Kind::Cursor);
                elements.into_iter().map(DenElement::Surface).collect()
            }
            CursorImageStatus::Surface(_) => self.named(renderer, CursorIcon::Default, pos, scale),
            CursorImageStatus::Named(icon) => self.named(renderer, icon, pos, scale),
        }
    }

    fn named(&mut self, renderer: &mut GlesRenderer, icon: CursorIcon, pos: Point<f64, Logical>, scale: f64) -> Vec<DenElement> {
        let Some((buffer, hotspot, px)) = self.image(icon, scale) else { return Vec::new() };
        let at = pos.to_physical(scale) - hotspot.to_f64();
        // Drawn pixel for pixel: the image was picked for this scale.
        let size = px.to_f64().to_logical(scale).to_i32_round();
        // The whole image as source: without it smithay samples only `size` of it, a quarter at 200%.
        let src = smithay::utils::Rectangle::from_size(px.to_f64().to_logical(1.0));
        MemoryRenderBufferRenderElement::from_buffer(renderer, at, buffer, None, Some(src), Some(size), Kind::Cursor)
            .ok()
            .map(DenElement::Memory)
            .into_iter()
            .collect()
    }
}
