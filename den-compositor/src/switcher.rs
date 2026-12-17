//! Alt+Tab window switcher, after the design's "Vensterwisselaar".

use smithay::{
    backend::renderer::gles::GlesRenderer,
    desktop::Window,
    utils::{Logical, Rectangle},
};

use crate::{
    render::DenElement,
    state::{window_id, Den},
    ui::{rgba, Ui, CLEAR, FG},
    windows::toplevel_info,
};

const CARD_W: i32 = 132;
const CARD_H: i32 = 134;
const CARD_GAP: i32 = 12;
const PAD_X: i32 = 20;
const PAD_Y: i32 = 18;
const THUMB: (i32, i32) = (112, 80);

pub struct Switcher {
    ids: Vec<u32>,
    selected: usize,
}

impl Den {
    /// Every window, most recently focused first.
    fn windows_by_recency(&self) -> Vec<Window> {
        let mut all: Vec<Window> = self.space.elements().cloned().chain(self.hidden.iter().map(|h| h.window.clone())).collect();
        let rank = |w: &Window| self.recent.iter().position(|id| *id == window_id(w)).unwrap_or(usize::MAX);
        all.sort_by_key(rank);
        all
    }

    /// Opens the switcher on the previous window, or steps it when already open.
    pub fn switcher_step(&mut self, backwards: bool) {
        match &mut self.switcher {
            Some(s) => {
                let n = s.ids.len();
                s.selected = if backwards { (s.selected + n - 1) % n } else { (s.selected + 1) % n };
            }
            None => {
                let ids: Vec<u32> = self.windows_by_recency().iter().map(window_id).collect();
                if !ids.is_empty() {
                    let selected = if backwards { ids.len() - 1 } else { 1 % ids.len() };
                    self.switcher = Some(Switcher { ids, selected });
                }
            }
        }
    }

    pub fn switcher_finish(&mut self) {
        if let Some(s) = self.switcher.take() {
            self.activate(s.ids[s.selected]);
        }
    }

    pub fn switcher_cancel(&mut self) {
        self.switcher = None;
    }
}

/// The switcher panel, front to back, centred on an output of `screen` size.
pub fn elements(state: &Den, renderer: &mut GlesRenderer, ui: &Ui, screen: Rectangle<i32, Logical>) -> Vec<DenElement> {
    let Some(s) = &state.switcher else { return Vec::new() };
    let windows = state.windows_by_recency();
    // shortcut: more windows than fit on one row are cut off at the edges; scroll around the selection if that gets common.
    let fit = ((screen.size.w - 2 * PAD_X + CARD_GAP) / (CARD_W + CARD_GAP)).max(1) as usize;
    let first = s.selected.saturating_sub(fit - 1).min(s.ids.len().saturating_sub(fit));
    let shown: Vec<(usize, &Window)> = s
        .ids
        .iter()
        .enumerate()
        .skip(first)
        .take(fit)
        .filter_map(|(i, id)| windows.iter().find(|w| window_id(w) == *id).map(|w| (i, w)))
        .collect();
    let n = shown.len() as i32;
    let panel_w = 2 * PAD_X + n * CARD_W + (n - 1).max(0) * CARD_GAP;
    let panel_h = 2 * PAD_Y + CARD_H;
    let panel = Rectangle::<i32, Logical>::new(
        (screen.loc.x + (screen.size.w - panel_w) / 2, screen.loc.y + (screen.size.h - panel_h) / 2).into(),
        (panel_w, panel_h).into(),
    );

    let mut out = Vec::new();
    for (slot, (i, window)) in shown.iter().enumerate() {
        let card = Rectangle::<i32, Logical>::new(
            (panel.loc.x + PAD_X + slot as i32 * (CARD_W + CARD_GAP), panel.loc.y + PAD_Y).into(),
            (CARD_W, CARD_H).into(),
        );
        let thumb = Rectangle::<i32, Logical>::new((card.loc.x + 10, card.loc.y + 10).into(), THUMB.into());

        let name = toplevel_info(window).map(|(app_id, _)| den_ipc::app_name(&app_id)).unwrap_or_default();
        if let Some(l) = ui.label(&name, 12.0, FG, CARD_W - 20) {
            let at = (card.loc.x + (CARD_W - l.size.w) / 2, thumb.loc.y + THUMB.1 + 10 + (22 - l.size.h) / 2).into();
            out.extend(ui.draw_label(renderer, &l, at));
        }

        out.push(ui.rect(thumb, CLEAR, rgba(255, 255, 255, 0.1), 1.0, 7.0));
        let size = window.geometry().size;
        let scale = (THUMB.0 as f64 / size.w.max(1) as f64).min(THUMB.1 as f64 / size.h.max(1) as f64);
        let (w, h) = ((size.w as f64 * scale) as i32, (size.h as f64 * scale) as i32);
        let at = (thumb.loc.x + (THUMB.0 - w) / 2, thumb.loc.y + (THUMB.1 - h) / 2).into();
        out.extend(ui.thumbnail(renderer, window, at, scale, Some(thumb)));
        out.push(ui.rect(thumb, rgba(0x0e, 0x13, 0x12, 1.0), CLEAR, 0.0, 7.0));

        if *i == s.selected {
            out.push(ui.rect(card, rgba(255, 255, 255, 0.12), state.accent(), 2.0, 14.0));
        }
    }
    // shortcut: the design blurs what is behind the panel; without blur a near-opaque fill keeps it readable. Add a blur pass when Den gets effects.
    out.push(ui.rect(panel, rgba(30, 38, 36, 0.95), rgba(255, 255, 255, 0.14), 1.0, 24.0));
    out
}
