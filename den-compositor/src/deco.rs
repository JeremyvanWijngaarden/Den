//! Server-side title bars, styled after the design's "Venstertitelbalk".

use std::cell::RefCell;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            Kind,
        },
        renderer::gles::GlesRenderer,
    },
    desktop::Window,
    reexports::wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode, shell::server::xdg_toplevel::ResizeEdge},
    utils::{Logical, Point, Rectangle, Scale, Transform},
};

use crate::{render::DenElement, ui::{Cached, Ui}};

pub const TITLE_H: i32 = 36;
const DOT: i32 = 12;
const DOT_X: [i32; 3] = [14, 34, 54];
const DOT_Y: i32 = 12;
/// How far outside a window's frame the resize border reaches.
pub const BORDER: i32 = 6;
/// Title text stays clear of the buttons on the left (and as much on the right, to stay centred).
const TITLE_INSET: i32 = 76;
const TITLE_ACTIVE: [u8; 3] = [0xb7, 0xbf, 0xbb];
const TITLE_INACTIVE: [u8; 3] = [0x7d, 0x86, 0x82];

const BAR_ACTIVE: [f32; 4] = [14.0, 19.0, 18.0, 0.9];
const BAR_INACTIVE: [f32; 4] = [26.0, 30.0, 29.0, 0.9];
/// Close, minimise, maximise.
const DOTS_ACTIVE: [[u8; 3]; 3] = [[0xff, 0x5f, 0x57], [0xfe, 0xbc, 0x2e], [0x28, 0xc8, 0x40]];
const DOT_INACTIVE: [u8; 3] = [0x4c, 0x52, 0x50];
/// How far a window's shadow reaches past its frame, and how far it drops.
const SHADOW: i32 = 24;
const SHADOW_DROP: i32 = 6;
const SHADOW_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.35];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Close,
    Minimize,
    Maximize,
    Bar,
}

/// Per-window decoration buffers; each window needs its own so damage tracking sees distinct elements.
struct Deco {
    bar: Cached,
    shadow: Cached,
    active: [MemoryRenderBuffer; 3],
    inactive: [MemoryRenderBuffer; 3],
    restore: Option<Point<i32, Logical>>,
    /// Rendered title, keyed by its text, focus state and room.
    /// (title, active, room, scale bits), the text rasterised at the screen's scale, its logical size.
    title: Option<((String, bool, i32, u64), MemoryRenderBuffer, (i32, i32), (i32, i32))>,
}

impl Deco {
    fn new() -> Self {
        Self {
            bar: None,
            shadow: None,
            active: DOTS_ACTIVE.map(dot),
            inactive: [DOT_INACTIVE; 3].map(dot),
            restore: None,
            title: None,
        }
    }
}

fn with_deco<T>(window: &Window, f: impl FnOnce(&mut Deco) -> T) -> T {
    window.user_data().insert_if_missing(|| RefCell::new(Deco::new()));
    f(&mut window.user_data().get::<RefCell<Deco>>().expect("deco").borrow_mut())
}

pub fn set_restore(window: &Window, loc: Point<i32, Logical>) {
    with_deco(window, |d| d.restore = Some(loc));
}

pub fn take_restore(window: &Window) -> Option<Point<i32, Logical>> {
    with_deco(window, |d| d.restore.take())
}

/// Clients that agreed to server-side decorations get a Den title bar; others (GTK) draw their own.
pub fn is_ssd(window: &Window) -> bool {
    match window.x11_surface() {
        // X11: unless the app turned decorations off (Motif hints), as JetBrains IDEs do.
        Some(x) => !x.is_decorated() && !x.is_override_redirect(),
        None => window.toplevel().is_some_and(|t| t.current_state().decoration_mode == Some(Mode::ServerSide)),
    }
}

/// Title bar rectangle above a window whose content origin is `loc`.
/// The title bar's colour, straight RGBA 0..=1 (for drawing it while the window animates).
pub fn bar_color(active: bool) -> [f32; 4] {
    let [r, g, b, a] = if active { BAR_ACTIVE } else { BAR_INACTIVE };
    [r / 255.0, g / 255.0, b / 255.0, a]
}

pub fn bar_rect(window: &Window, loc: Point<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new((loc.x, loc.y - TITLE_H).into(), (window.geometry().size.w, TITLE_H).into())
}

/// The window plus its title bar, if it has one.
pub fn frame_rect(window: &Window, loc: Point<i32, Logical>) -> Rectangle<i32, Logical> {
    let size = window.geometry().size;
    if is_ssd(window) {
        Rectangle::new((loc.x, loc.y - TITLE_H).into(), (size.w, size.h + TITLE_H).into())
    } else {
        Rectangle::new(loc, size)
    }
}

/// The resize edge `pos` is on: within BORDER outside `frame`, with corners reaching 16px along each side.
pub fn edge_at(frame: Rectangle<i32, Logical>, pos: Point<f64, Logical>) -> Option<ResizeEdge> {
    let (l, t) = (frame.loc.x as f64, frame.loc.y as f64);
    let (r, b) = (l + frame.size.w as f64, t + frame.size.h as f64);
    let reach = BORDER as f64;
    let outside_border = pos.x < l - reach || pos.x > r + reach || pos.y < t - reach || pos.y > b + reach;
    let inside = pos.x >= l && pos.x < r && pos.y >= t && pos.y < b;
    if outside_border || inside {
        return None;
    }
    let corner = 16.0;
    let (left, right) = (pos.x < l + corner, pos.x >= r - corner);
    let (top, bottom) = (pos.y < t + corner, pos.y >= b - corner);
    Some(match (top, bottom, left, right) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (true, _, _, true) => ResizeEdge::TopRight,
        (_, true, true, _) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Top,
        (_, true, ..) => ResizeEdge::Bottom,
        (_, _, true, _) => ResizeEdge::Left,
        _ => ResizeEdge::Right,
    })
}

/// What part of the title bar `pos` is on.
pub fn hit(window: &Window, loc: Point<i32, Logical>, pos: Point<f64, Logical>) -> Option<Hit> {
    let bar = bar_rect(window, loc);
    if !bar.to_f64().contains(pos) {
        return None;
    }
    Some(button_at(pos - bar.loc.to_f64()))
}

/// Which button a title-bar-local point is on, with 4px slop around each 12px dot.
fn button_at(local: Point<f64, Logical>) -> Hit {
    let y_ok = local.y >= (DOT_Y - 4) as f64 && local.y <= (DOT_Y + DOT + 4) as f64;
    let on = |x: i32| local.x >= (x - 4) as f64 && local.x <= (x + DOT + 4) as f64;
    let buttons = [Hit::Close, Hit::Minimize, Hit::Maximize];
    DOT_X.iter().zip(buttons).find(|(x, _)| y_ok && on(**x)).map_or(Hit::Bar, |(_, h)| h)
}

/// Render elements for one title bar, front to back (dots before the bar).
/// `radius` rounds the bar's top corners and the shadow; the content's own corners stay square.
// shortcut: client content is not clipped to the radius (needs a texture shader on every surface); GTK and most
// SSD apps draw square content anyway, so only the bar and shadow follow windows.radius. Clip once Den has that shader.
#[allow(clippy::too_many_arguments)]
pub fn elements(
    renderer: &mut GlesRenderer,
    ui: &Ui,
    window: &Window,
    loc: Point<i32, Logical>,
    active: bool,
    scale: Scale<f64>,
    title: &str,
    radius: i32,
    shadow: bool,
) -> Vec<DenElement> {
    let bar = bar_rect(window, loc);
    with_deco(window, |d| {
        let room = bar.size.w - 2 * TITLE_INSET;
        let key = (title.to_owned(), active, room, scale.x.to_bits());
        if d.title.as_ref().map(|t| &t.0) != Some(&key) {
            let color = if active { TITLE_ACTIVE } else { TITLE_INACTIVE };
            // Rasterised at the screen's own pixel size, so text stays sharp at 125% and up.
            let s = scale.x as f32;
            d.title = crate::text::render(title, 12.0 * s, color, (room as f32 * s) as i32).map(|(px, w, h)| {
                let buf = MemoryRenderBuffer::from_slice(&px, Fourcc::Argb8888, (w, h), 1, Transform::Normal, None);
                (key, buf, ((w as f32 / s).ceil() as i32, (h as f32 / s).ceil() as i32), (w, h))
            });
        }
        let dots = if active { &d.active } else { &d.inactive };
        let mut out: Vec<DenElement> = DOT_X
            .iter()
            .zip(dots)
            .filter_map(|(x, buf)| {
                let pos = (bar.loc + Point::<i32, Logical>::from((*x, DOT_Y))).to_physical_precise_round::<f64, i32>(scale).to_f64();
                MemoryRenderBufferRenderElement::from_buffer(renderer, pos, buf, None, None, None, Kind::Unspecified)
                    .ok()
                    .map(DenElement::Memory)
            })
            .collect();
        if let Some((_, buf, (w, h), px)) = &d.title {
            let at = bar.loc + Point::<i32, Logical>::from(((bar.size.w - w) / 2, (TITLE_H - h) / 2));
            let pos = at.to_physical_precise_round::<f64, i32>(scale).to_f64();
            let size = Some((*w, *h).into());
            // The whole buffer as source: without it smithay samples only `size` of it, a quarter at 200%.
            let src = Some(Rectangle::from_size(smithay::utils::Size::from((px.0 as f64, px.1 as f64))));
            if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(renderer, pos, buf, None, src, size, Kind::Unspecified) {
                out.push(DenElement::Memory(e));
            }
        }
        // Reaching `radius` down behind the content, so only its top corners show round.
        let behind = Rectangle::new(bar.loc, (bar.size.w, TITLE_H + radius).into());
        out.push(ui.rect_in(&mut d.bar, behind, bar_color(active), crate::ui::CLEAR, 0.0, radius as f32, 0.0));
        if shadow {
            let frame = frame_rect(window, loc);
            let area = Rectangle::new(
                (frame.loc.x - SHADOW, frame.loc.y - SHADOW + SHADOW_DROP).into(),
                (frame.size.w + 2 * SHADOW, frame.size.h + 2 * SHADOW).into(),
            );
            out.push(ui.rect_in(&mut d.shadow, area, SHADOW_COLOR, crate::ui::CLEAR, 0.0, (radius + SHADOW) as f32, SHADOW as f32));
        }
        out
    })
}

/// An anti-aliased filled circle, premultiplied ARGB8888 (little-endian BGRA bytes).
fn dot([r, g, b]: [u8; 3]) -> MemoryRenderBuffer {
    let mut px = Vec::with_capacity((DOT * DOT * 4) as usize);
    let c = DOT as f32 / 2.0;
    for y in 0..DOT {
        for x in 0..DOT {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let a = (c - d + 0.5).clamp(0.0, 1.0);
            let m = |v: u8| (v as f32 * a).round() as u8;
            px.extend([m(b), m(g), m(r), (a * 255.0).round() as u8]);
        }
    }
    MemoryRenderBuffer::from_slice(&px, Fourcc::Argb8888, (DOT, DOT), 1, Transform::Normal, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_edges() {
        let frame = Rectangle::new((100, 100).into(), (400, 300).into());
        let at = |x: f64, y: f64| edge_at(frame, (x, y).into());
        assert_eq!(at(97.0, 250.0), Some(ResizeEdge::Left));
        assert_eq!(at(503.0, 250.0), Some(ResizeEdge::Right));
        assert_eq!(at(300.0, 97.0), Some(ResizeEdge::Top));
        assert_eq!(at(300.0, 404.0), Some(ResizeEdge::Bottom));
        assert_eq!(at(97.0, 97.0), Some(ResizeEdge::TopLeft));
        assert_eq!(at(503.0, 395.0), Some(ResizeEdge::BottomRight));
        assert_eq!(at(300.0, 250.0), None, "inside is the window");
        assert_eq!(at(90.0, 250.0), None, "beyond the border");
    }

    #[test]
    fn title_bar_buttons() {
        assert_eq!(button_at((20.0, 18.0).into()), Hit::Close);
        assert_eq!(button_at((40.0, 18.0).into()), Hit::Minimize);
        assert_eq!(button_at((60.0, 18.0).into()), Hit::Maximize);
        assert_eq!(button_at((80.0, 18.0).into()), Hit::Bar);
        assert_eq!(button_at((20.0, 34.0).into()), Hit::Bar);
    }
}
