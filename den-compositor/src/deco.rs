//! Server-side title bars, styled after the design's "Venstertitelbalk".

use std::cell::RefCell;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::element::{
            memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            solid::{SolidColorBuffer, SolidColorRenderElement},
            Kind,
        },
        renderer::gles::GlesRenderer,
    },
    desktop::Window,
    reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode,
    utils::{Logical, Point, Rectangle, Scale, Transform},
};

use crate::render::DenElement;

pub const TITLE_H: i32 = 36;
const DOT: i32 = 12;
const DOT_X: [i32; 3] = [14, 34, 54];
const DOT_Y: i32 = 12;

const BAR_ACTIVE: [f32; 4] = [14.0, 19.0, 18.0, 0.9];
const BAR_INACTIVE: [f32; 4] = [26.0, 30.0, 29.0, 0.9];
/// Close, minimise, maximise.
const DOTS_ACTIVE: [[u8; 3]; 3] = [[0xff, 0x5f, 0x57], [0xfe, 0xbc, 0x2e], [0x28, 0xc8, 0x40]];
const DOT_INACTIVE: [u8; 3] = [0x4c, 0x52, 0x50];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Close,
    Minimize,
    Maximize,
    Bar,
}

/// Per-window decoration buffers; each window needs its own so damage tracking sees distinct elements.
struct Deco {
    bar: SolidColorBuffer,
    active: [MemoryRenderBuffer; 3],
    inactive: [MemoryRenderBuffer; 3],
    restore: Option<Point<i32, Logical>>,
}

impl Deco {
    fn new() -> Self {
        Self {
            bar: SolidColorBuffer::default(),
            active: DOTS_ACTIVE.map(dot),
            inactive: [DOT_INACTIVE; 3].map(dot),
            restore: None,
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
    window.toplevel().is_some_and(|t| t.current_state().decoration_mode == Some(Mode::ServerSide))
}

/// Title bar rectangle above a window whose content origin is `loc`.
pub fn bar_rect(window: &Window, loc: Point<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new((loc.x, loc.y - TITLE_H).into(), (window.geometry().size.w, TITLE_H).into())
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
pub fn elements(
    renderer: &mut GlesRenderer,
    window: &Window,
    loc: Point<i32, Logical>,
    active: bool,
    scale: Scale<f64>,
) -> Vec<DenElement> {
    let bar = bar_rect(window, loc);
    with_deco(window, |d| {
        let [r, g, b, a] = if active { BAR_ACTIVE } else { BAR_INACTIVE };
        // Premultiplied alpha.
        d.bar.update(bar.size, [r / 255.0 * a, g / 255.0 * a, b / 255.0 * a, a]);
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
        let pos = bar.loc.to_physical_precise_round(scale);
        out.push(DenElement::Solid(SolidColorRenderElement::from_buffer(&d.bar, pos, scale, 1.0, Kind::Unspecified)));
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
    fn title_bar_buttons() {
        assert_eq!(button_at((20.0, 18.0).into()), Hit::Close);
        assert_eq!(button_at((40.0, 18.0).into()), Hit::Minimize);
        assert_eq!(button_at((60.0, 18.0).into()), Hit::Maximize);
        assert_eq!(button_at((80.0, 18.0).into()), Hit::Bar);
        assert_eq!(button_at((20.0, 34.0).into()), Hit::Bar);
    }
}
