//! Workspace overview, after the design's "Overzicht werkruimtes": a strip of all workspaces at
//! the top, the current workspace's windows laid out below. Click a window to go to it, drag it
//! onto a workspace to move it there, click a workspace to switch.

use smithay::{
    backend::renderer::gles::GlesRenderer,
    desktop::Window,
    utils::{Logical, Point, Rectangle, Size, SERIAL_COUNTER},
};

use crate::{
    render::DenElement,
    state::{window_id, Den},
    ui::{grow, rgba, Ui, CLEAR, DARK, FG},
    windows::toplevel_info,
};

const BACKGROUND: [f32; 4] = rgba(0x0b, 0x1c, 0x18, 1.0);
const STRIP_TOP: i32 = 40;
const THUMB_W: i32 = 200;
const STRIP_GAP: i32 = 20;
const GAP_X: i32 = 48;
const GAP_Y: i32 = 24;
/// Room under each window for its name pill.
const PILL_ROOM: i32 = 44;
const MAX_SCALE: f64 = 0.75;
const CLOSE: i32 = 28;
/// Pointer travel before a press on a window becomes a drag.
const DRAG_START: f64 = 6.0;
const OPEN_MS: f64 = 260.0;

pub struct Overview {
    /// The window that had focus when the overview opened, to restore on cancel.
    focused: Option<u32>,
    pointer: Point<f64, Logical>,
    drag: Option<Drag>,
    /// Opening: windows move to their places, the rest fades in.
    opened: crate::anim::Timer,
}

struct Drag {
    id: u32,
    start: Point<f64, Logical>,
    /// Pointer offset inside the thumbnail when grabbed.
    grab: Point<f64, Logical>,
}

struct Layout {
    workspaces: Vec<Rectangle<i32, Logical>>,
    /// Current workspace's windows with their thumbnail rect and scale.
    windows: Vec<(Window, Rectangle<i32, Logical>, f64)>,
}

enum Target {
    Close(Window),
    Window(Window, Rectangle<i32, Logical>),
    Workspace(usize),
}

/// Lays `sizes` out in a centred grid inside `area`, leaving PILL_ROOM under each.
fn grid(area: Rectangle<i32, Logical>, sizes: &[Size<i32, Logical>]) -> Vec<(Rectangle<i32, Logical>, f64)> {
    let n = sizes.len() as i32;
    if n == 0 {
        return Vec::new();
    }
    let cols = (n as f64).sqrt().ceil() as i32;
    let rows = (n + cols - 1) / cols;
    let cell_w = (area.size.w - (cols - 1) * GAP_X) / cols;
    let cell_h = (area.size.h - (rows - 1) * GAP_Y) / rows - PILL_ROOM;
    sizes
        .iter()
        .enumerate()
        .map(|(i, size)| {
            let (row, col) = (i as i32 / cols, i as i32 % cols);
            let in_row = if row == rows - 1 { n - row * cols } else { cols };
            let row_x = area.loc.x + (area.size.w - (in_row * cell_w + (in_row - 1) * GAP_X)) / 2;
            let scale = (cell_w as f64 / size.w.max(1) as f64).min(cell_h as f64 / size.h.max(1) as f64).min(MAX_SCALE);
            let (w, h) = ((size.w as f64 * scale) as i32, (size.h as f64 * scale) as i32);
            let x = row_x + col * (cell_w + GAP_X) + (cell_w - w) / 2;
            let y = area.loc.y + row * (cell_h + PILL_ROOM + GAP_Y) + (cell_h - h) / 2;
            (Rectangle::new((x, y).into(), (w, h).into()), scale)
        })
        .collect()
}

fn close_button(thumb: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    Rectangle::new((thumb.loc.x - CLOSE / 2 + 2, thumb.loc.y - CLOSE / 2 + 2).into(), (CLOSE, CLOSE).into())
}

impl Den {
    fn screen(&self) -> Rectangle<i32, Logical> {
        self.space.output_geometry(&self.output()).unwrap_or_default()
    }

    fn overview_layout(&self) -> Layout {
        let screen = self.screen();
        let n = self.workspaces() as i32;
        // Up to nine workspaces: narrower miniatures when they would not fit side by side.
        let thumb_w = THUMB_W.min((screen.size.w - 2 * STRIP_GAP - (n - 1) * STRIP_GAP) / n);
        let thumb_h = thumb_w * screen.size.h / screen.size.w.max(1);
        let x0 = screen.loc.x + (screen.size.w - (n * thumb_w + (n - 1) * STRIP_GAP)) / 2;
        let workspaces = (0..n)
            .map(|i| Rectangle::new((x0 + i * (thumb_w + STRIP_GAP), screen.loc.y + STRIP_TOP).into(), (thumb_w, thumb_h).into()))
            .collect();
        let top = STRIP_TOP + thumb_h + 90;
        let area = Rectangle::new((screen.loc.x + 100, screen.loc.y + top).into(), (screen.size.w - 200, screen.size.h - top - 50).into());
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        let sizes: Vec<_> = windows.iter().map(|w| w.geometry().size).collect();
        let windows = windows.into_iter().zip(grid(area, &sizes)).map(|(w, (r, s))| (w, r, s)).collect();
        Layout { workspaces, windows }
    }

    /// The overview item under `pos`; the close button belongs to the hovered window.
    fn overview_target(&self, layout: &Layout, pos: Point<f64, Logical>) -> Option<Target> {
        let hovered = layout.windows.iter().find(|(_, r, _)| grow(*r, CLOSE / 2).to_f64().contains(pos));
        if let Some((w, r, _)) = hovered {
            if close_button(*r).to_f64().contains(pos) {
                return Some(Target::Close(w.clone()));
            }
            if r.to_f64().contains(pos) {
                return Some(Target::Window(w.clone(), *r));
            }
        }
        layout.workspaces.iter().position(|r| r.to_f64().contains(pos)).map(Target::Workspace)
    }

    pub fn overview_open(&self) -> bool {
        self.overview.is_some()
    }

    pub fn overview_opening(&self) -> bool {
        self.overview.as_ref().is_some_and(|o| !o.opened.done())
    }

    pub fn toggle_overview(&mut self) {
        if self.overview.is_some() {
            self.close_overview(None);
            return;
        }
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        let focused = keyboard.current_focus().and_then(|s| self.window_for(&s)).map(|w| window_id(&w));
        let pointer = self.seat.get_pointer().expect("pointer").current_location();
        self.moving = None;
        self.end_resize();
        self.switcher = None;
        // No client gets keys while the overview is up; Den handles Escape itself.
        keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        self.overview = Some(Overview { focused, pointer, drag: None, opened: crate::anim::Timer::new(if self.animations() { OPEN_MS } else { 0.0 }) });
    }

    /// Closes the overview and focuses `pick`, or what had focus before.
    fn close_overview(&mut self, pick: Option<u32>) {
        let Some(ov) = self.overview.take() else { return };
        match pick.or(ov.focused) {
            Some(id) if self.window_by_id(id).is_some() => self.activate(id),
            _ => {
                let top = self.space.elements().last().cloned();
                self.focus(top.as_ref());
            }
        }
    }

    fn window_by_id(&self, id: u32) -> Option<Window> {
        self.space.elements().chain(self.hidden.iter().map(|h| &h.window)).find(|w| window_id(w) == id).cloned()
    }

    pub fn overview_motion(&mut self, pos: Point<f64, Logical>) {
        if let Some(ov) = &mut self.overview {
            ov.pointer = pos;
        }
    }

    pub fn overview_press(&mut self, pos: Point<f64, Logical>) {
        let layout = self.overview_layout();
        match self.overview_target(&layout, pos) {
            Some(Target::Close(w)) => crate::windows::close(&w),
            Some(Target::Window(w, rect)) => {
                if let Some(ov) = &mut self.overview {
                    ov.drag = Some(Drag { id: window_id(&w), start: pos, grab: pos - rect.loc.to_f64() });
                }
            }
            Some(Target::Workspace(n)) => {
                self.switch_workspace(n);
                // switch_workspace focuses its top window; keep keys away from clients while open.
                let keyboard = self.seat.get_keyboard().expect("keyboard");
                keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
            }
            None => self.close_overview(None),
        }
    }

    pub fn overview_release(&mut self, pos: Point<f64, Logical>) {
        let Some(drag) = self.overview.as_mut().and_then(|ov| ov.drag.take()) else { return };
        let moved = (pos - drag.start).x.hypot((pos - drag.start).y) >= DRAG_START;
        if !moved {
            self.close_overview(Some(drag.id));
            return;
        }
        let layout = self.overview_layout();
        let target = layout.workspaces.iter().position(|r| r.to_f64().contains(pos));
        if let (Some(n), Some(w)) = (target, self.window_by_id(drag.id)) {
            self.move_to_workspace(&w, n);
            let keyboard = self.seat.get_keyboard().expect("keyboard");
            keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
    }
}

/// The whole overview screen, front to back.
pub fn elements(state: &Den, renderer: &mut GlesRenderer, ui: &Ui) -> Vec<DenElement> {
    let Some(ov) = &state.overview else { return Vec::new() };
    // Windows move from where they are to their slot; everything else fades in.
    let (e, fade) = if !state.animations() {
        (1.0, 1.0)
    } else if state.reduce_motion {
        (1.0, crate::anim::EASE_OUT.at(ov.opened.within(140.0)))
    } else {
        (crate::anim::OPEN.at(ov.opened.t()), crate::anim::EASE_OUT.at(ov.opened.t()))
    };
    let (windows_ui, ui) = (ui, &ui.with_alpha(fade as f32));
    let layout = state.overview_layout();
    let screen = state.screen();
    let accent = state.accent();
    let mut out = Vec::new();

    // The dragged window follows the pointer, above everything.
    let dragging = ov.drag.as_ref().filter(|d| (ov.pointer - d.start).x.hypot((ov.pointer - d.start).y) >= DRAG_START);
    if let Some(d) = dragging {
        if let Some((w, _, scale)) = layout.windows.iter().find(|(w, ..)| window_id(w) == d.id) {
            out.extend(windows_ui.thumbnail(renderer, w, (ov.pointer - d.grab).to_i32_round(), *scale, None));
        }
    }

    let hovered = layout.windows.iter().find(|(_, r, _)| grow(*r, CLOSE / 2).to_f64().contains(ov.pointer)).map(|(w, ..)| window_id(w));
    for (window, rect, scale) in &layout.windows {
        let id = window_id(window);
        if dragging.is_some_and(|d| d.id == id) {
            continue;
        }
        let focused = ov.focused == Some(id);

        if hovered == Some(id) {
            let close = close_button(*rect);
            if let Some(l) = ui.label("✕", 13.0, FG, CLOSE) {
                let at = (close.loc.x + (CLOSE - l.size.w) / 2, close.loc.y + (CLOSE - l.size.h) / 2).into();
                out.extend(ui.draw_label(renderer, &l, at));
            }
            out.push(ui.rect(close, rgba(0x2a, 0x30, 0x2e, 1.0), rgba(255, 255, 255, 0.2), 1.0, CLOSE as f32 / 2.0));
        }

        let name = toplevel_info(window).map(|(app_id, _)| den_ipc::app_name(&app_id)).unwrap_or_default();
        let text = if focused { DARK } else { FG };
        if let Some(l) = ui.label(&name, 13.0, text, rect.size.w.max(120)) {
            let pill_w = l.size.w + 24;
            let pill = Rectangle::new((rect.loc.x + (rect.size.w - pill_w) / 2, rect.loc.y + rect.size.h + 12).into(), (pill_w, l.size.h + 10).into());
            out.extend(ui.draw_label(renderer, &l, (pill.loc.x + 12, pill.loc.y + 5).into()));
            let fill = if focused { accent } else { rgba(20, 26, 24, 0.75) };
            out.push(ui.rect(pill, fill, CLEAR, 0.0, pill.size.h as f32 / 2.0));
        }

        if focused {
            out.push(ui.rect(grow(*rect, 3), CLEAR, accent, 3.0, 12.0));
            out.push(ui.rect(grow(*rect, 9), CLEAR, [accent[0], accent[1], accent[2], 0.2], 6.0, 18.0));
        } else {
            out.push(ui.rect(grow(*rect, 1), CLEAR, rgba(255, 255, 255, 0.12), 1.0, 12.0));
        }
        let real = state.space.element_geometry(window).unwrap_or(*rect);
        let lerp = |a: i32, b: i32| a as f64 + (b - a) as f64 * e;
        let at = Point::from((lerp(real.loc.x, rect.loc.x), lerp(real.loc.y, rect.loc.y))).to_i32_round();
        out.extend(windows_ui.thumbnail(renderer, window, at, 1.0 + (*scale - 1.0) * e, None));
    }

    // Workspace strip: live miniatures of every workspace.
    let strip_scale = layout.workspaces.first().map_or(0.0, |ws| ws.size.w as f64 / screen.size.w.max(1) as f64);
    for (n, ws) in layout.workspaces.iter().enumerate() {
        let current = n == state.workspace;
        if let Some(l) = ui.label(&format!("Werkruimte {}", n + 1), 13.0, FG, ws.size.w) {
            out.extend(ui.draw_label(renderer, &l, (ws.loc.x + (ws.size.w - l.size.w) / 2, ws.loc.y + ws.size.h + 8).into()));
        }
        let ring = if current { accent } else { rgba(255, 255, 255, 0.12) };
        out.push(ui.rect(*ws, CLEAR, ring, 2.0, 12.0));
        let mini = |w: &Window, loc: Point<i32, Logical>| {
            let at = ws.loc + (loc - screen.loc).to_f64().upscale(strip_scale).to_i32_round();
            (w.clone(), at)
        };
        let windows: Vec<(Window, Point<i32, Logical>)> = if current {
            state.space.elements().rev().filter_map(|w| state.space.element_location(w).map(|l| mini(w, l))).collect()
        } else {
            state.hidden.iter().rev().filter(|h| h.workspace == n && !h.minimized).map(|h| mini(&h.window, h.loc)).collect()
        };
        for (w, at) in windows {
            out.extend(ui.thumbnail(renderer, &w, at, strip_scale, Some(*ws)));
        }
        out.push(ui.rect(*ws, rgba(0x17, 0x35, 0x2d, 1.0), CLEAR, 0.0, 12.0));
    }

    // The wallpaper (the shell's background layer, drawn behind this) shows through, dimmed.
    // shortcut: a heavy dim stands in for blur; add a real blur pass when Den gets one (effects.blur).
    let blur = state.settings.bool("effects.blur", true) && state.settings.bool("wallpaper.overview_blur", true);
    let [r, g, b, _] = BACKGROUND;
    out.push(ui.rect(screen, [r, g, b, if blur { 0.9 } else { 0.55 }], CLEAR, 0.0, 0.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_fits_area_without_overlap() {
        let area = Rectangle::new((100, 300).into(), (1240, 680).into());
        for n in 1..=7 {
            let sizes: Vec<Size<i32, Logical>> = (0..n).map(|i| (800 + i * 50, 600 - i * 20).into()).collect();
            let cells = grid(area, &sizes);
            assert_eq!(cells.len(), n as usize);
            for (i, (a, s)) in cells.iter().enumerate() {
                assert!(*s <= MAX_SCALE);
                assert!(area.contains_rect(*a), "{n} windows: cell {i} {a:?} outside {area:?}");
                for (b, _) in &cells[i + 1..] {
                    assert!(!a.overlaps(*b), "{n} windows: {a:?} overlaps {b:?}");
                }
            }
        }
    }
}
