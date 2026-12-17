//! Winit backend (Den runs nested in a window for now) and frame assembly.

use smithay::wayland::seat::WaylandFocus;
use std::time::Duration;

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{
            damage::OutputDamageTracker,
            element::{
                memory::MemoryRenderBufferRenderElement, solid::SolidColorRenderElement,
                surface::WaylandSurfaceRenderElement,
                utils::{CropRenderElement, RescaleRenderElement},
                AsRenderElements, Kind,
            },
            gles::{element::PixelShaderElement, GlesRenderer},
            ImportDma,
        },
        winit::{self, WinitEvent},
    },
    desktop::{layer_map_for_output, utils::send_frames_surface_tree, Window},
    input::pointer::{CursorIcon, CursorImageStatus},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    render_elements,
    utils::{IsAlive, Logical, Point, Rectangle, Scale, Size, Transform},
    wayland::{dmabuf::DmabufFeedbackBuilder, shell::wlr_layer::Layer},
};

use crate::{deco, overview, state::Den, switcher, ui::Ui};

/// Wallpaper base colour from the design (#0d211d).
pub const BACKGROUND: [f32; 4] = [0x0d as f32 / 255.0, 0x21 as f32 / 255.0, 0x1d as f32 / 255.0, 1.0];

render_elements! {
    pub DenElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
    Shader=PixelShaderElement,
    Thumb=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Crop=CropRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    Zoom=RescaleRenderElement<Flat>,
}

render_elements! {
    /// DenElement without `Zoom`, so a zoomed desktop can hold any of the others.
    pub Flat<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
    Shader=PixelShaderElement,
    Thumb=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Crop=CropRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
}

/// Scales the desktop elements around the screen's middle.
fn zoomed(elements: Vec<DenElement>, centre: Point<i32, smithay::utils::Physical>, zoom: f64) -> impl Iterator<Item = DenElement> {
    elements.into_iter().filter_map(move |e| {
        let flat = match e {
            DenElement::Surface(e) => Flat::Surface(e),
            DenElement::Solid(e) => Flat::Solid(e),
            DenElement::Memory(e) => Flat::Memory(e),
            DenElement::Shader(e) => Flat::Shader(e),
            DenElement::Thumb(e) => Flat::Thumb(e),
            DenElement::Crop(e) => Flat::Crop(e),
            _ => return None, // nothing here is zoomed twice
        };
        Some(DenElement::Zoom(RescaleRenderElement::from_element(flat, centre, zoom)))
    })
}

pub fn init_winit(event_loop: &mut EventLoop<Den>, state: &mut Den) -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, winit) = winit::init::<GlesRenderer>()?;
    let mode = Mode { size: backend.window_size(), refresh: 60_000 };
    let output = Output::new(
        "den-winit".into(),
        PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "Den".into(), model: "Winit".into() },
    );
    let _global = output.create_global::<Den>(&state.display_handle);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);
    state.space.map_output(&output, (0, 0));
    state.apply_saved_scale(&output);
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    let ui = Ui::new(backend.renderer());

    create_dmabuf_global(state, backend.renderer());

    let mut shown_cursor = Some(CursorIcon::Default);
    event_loop.handle().insert_source(winit, move |event, _, state| match event {
        WinitEvent::Resized { size, .. } => {
            output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
            state.arrange_outputs();
        }
        WinitEvent::Input(event) => state.process_input_event(event),
        WinitEvent::Redraw => {
            let size = backend.window_size();
            {
                if let Some(shot) = state.shot.take() {
                    crate::shot::take(state, backend.renderer(), &ui, shot);
                }
                let (renderer, mut framebuffer) = backend.bind().expect("bind winit framebuffer");
                let elements = frame_elements(state, renderer, &ui, &output);
                if let Err(e) = damage_tracker.render_output(renderer, &mut framebuffer, 0, &elements, BACKGROUND) {
                    tracing::error!("render failed: {e:?}");
                }
            }
            let _ = backend.submit(Some(&[Rectangle::from_size(size)]));
            // Nested, so the host draws the cursor; we only tell it which one.
            let wanted = state.cursor_override.or(match &state.cursor_status {
                CursorImageStatus::Named(icon) => Some(*icon),
                // shortcut: nested, custom cursor images show the arrow; the DRM backend draws them for real.
                CursorImageStatus::Surface(_) => Some(CursorIcon::Default),
                CursorImageStatus::Hidden => None,
            });
            if wanted != shown_cursor {
                match wanted {
                    Some(icon) => {
                        backend.window().set_cursor_visible(true);
                        backend.window().set_cursor(icon);
                    }
                    None => backend.window().set_cursor_visible(false),
                }
                shown_cursor = wanted;
            }

            post_render(state, &output);
            backend.window().request_redraw();
        }
        WinitEvent::CloseRequested => state.loop_signal.stop(),
        _ => {}
    })?;
    Ok(())
}

/// linux-dmabuf for clients rendering with `renderer`'s GPU.
pub fn create_dmabuf_global(state: &mut Den, renderer: &GlesRenderer) {
    // linux-dmabuf with default feedback: Mesa's Vulkan/EGL WSI needs it to know which GPU to render on.
    let formats = renderer.dmabuf_formats();
    let render_node = EGLDevice::device_for_display(renderer.egl_context().display())
        .and_then(|device| device.try_get_render_node());
    let feedback = match render_node {
        Ok(Some(node)) => DmabufFeedbackBuilder::new(node.dev_id(), formats.clone()).build().ok(),
        _ => None,
    };
    match feedback {
        Some(feedback) => state.dmabuf_state.create_global_with_default_feedback::<Den>(&state.display_handle, &feedback),
        None => state.dmabuf_state.create_global::<Den>(&state.display_handle, formats),
    };
}

/// After a frame is on screen: frame callbacks, cleanup, and confirming a pending lock.
pub fn post_render(state: &mut Den, output: &Output) {
    state.confirm_lock();
    state.tick_anims();
    let time = state.start_time.elapsed();
    // Each screen's vblank paces the windows on it.
    for window in state.space.elements().filter(|w| state.space.outputs_for_element(w).contains(output)) {
        window.with_surfaces(|s, d| crate::display::send_scale(s, d, output));
        window.send_frame(&output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
    }
    if let Some(surface) = state.lock_surface_on(output) {
        smithay::desktop::utils::with_surfaces_surface_tree(surface.wl_surface(), |s, d| crate::display::send_scale(s, d, output));
        send_frames_surface_tree(surface.wl_surface(), &output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
        // shortcut: GTK's lock surface sometimes requests a frame without committing it and then waits for it
        // forever (frozen screen, no password dots). Answer those too; drop once GTK/gtk4-layer-shell fixes it.
        smithay::wayland::compositor::with_states(surface.wl_surface(), |st| {
            for cb in st.cached_state.get::<smithay::wayland::compositor::SurfaceAttributes>().pending().frame_callbacks.drain(..) {
                cb.done(time.as_millis() as u32);
            }
        });
    }
    if let CursorImageStatus::Surface(surface) = &state.cursor_status {
        send_frames_surface_tree(surface, output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
    }
    for surface in state.x_overlays.iter().filter_map(|x| x.wl_surface()) {
        send_frames_surface_tree(&surface, output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
    }
    for layer in layer_map_for_output(&output).layers() {
        layer.with_surfaces(|s, d| crate::display::send_scale(s, d, output));
        layer.send_frame(&output, time, Some(Duration::ZERO), |_, _| Some(output.clone()));
    }
    state.space.refresh();
    state.popups.cleanup();
    layer_map_for_output(&output).cleanup();
    let _ = state.display_handle.flush_clients();
}

/// Everything on screen, front to back: overlay/top layers, windows with their title bars, bottom/background layers.
pub fn frame_elements(state: &Den, renderer: &mut GlesRenderer, ui: &Ui, output: &Output) -> Vec<DenElement> {
    // Locked: the lock screen and nothing else, not even when it is missing.
    if state.is_locked() {
        let Some(surface) = state.lock_surface_on(output) else { return Vec::new() };
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = smithay::backend::renderer::element::surface::render_elements_from_surface_tree(
            renderer,
            surface.wl_surface(),
            (0, 0),
            output.current_scale().fractional_scale(),
            1.0,
            Kind::Unspecified,
        );
        return elems.into_iter().map(DenElement::Surface).collect();
    }
    // Overview and Alt+Tab live on the primary screen, at (0, 0), so their global positions are local ones.
    let primary = *output == state.output();
    let ui = &ui.at_scale(output.current_scale().fractional_scale());
    let scale = output.current_scale().fractional_scale().into();
    let screen = state.space.output_geometry(output).unwrap_or_default();
    let origin = screen.loc;
    // Before `map` below: dock_centre locks the same layer map, and its lock is not re-entrant.
    let dock = state.dock_centre() - origin.to_f64();
    // A window grows from and shrinks into its own app's icon when the dock has one.
    let icon = |w: &Window| {
        let x = crate::windows::toplevel_info(w).and_then(|(app, _)| state.dock_icons.get(&app).copied()).unwrap_or(0);
        dock + Point::from((x as f64, 0.0))
    };
    let map = layer_map_for_output(output);
    let push_layers = |out: &mut Vec<DenElement>, renderer: &mut GlesRenderer, layers: &[Layer]| {
        for layer in layers.iter().flat_map(|l| map.layers_on(*l).rev()) {
            if state.capturing && layer.namespace() == "den-shot" {
                continue;
            }
            let Some(geo) = map.layer_geometry(layer) else { continue };
            let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                layer.render_elements(renderer, geo.loc.to_physical_precise_round(scale), scale, 1.0);
            out.extend(elems.into_iter().map(DenElement::Surface));
        }
    };

    // The overview covers the whole screen, bar and dock included; while it opens the desktop shows through.
    if primary && state.overview_open() {
        let mut out = overview::elements(state, renderer, ui);
        if state.overview_opening() {
            push_layers(&mut out, renderer, &[Layer::Overlay, Layer::Top, Layer::Bottom]);
        }
        push_layers(&mut out, renderer, &[Layer::Background]);
        return out;
    }
    let mut out = if primary { switcher::elements(state, renderer, ui, screen) } else { Vec::new() };

    // Above the desktop: dock and panels (Overlay) and the app launcher, which never zoom.
    let (launcher, bar): (Vec<_>, Vec<_>) = map.layers_on(Layer::Top).rev().partition(|l| l.namespace() == "den-apps");
    let mut push = |out: &mut Vec<DenElement>, layers: Vec<&smithay::desktop::LayerSurface>| {
        for layer in layers {
            if state.capturing && layer.namespace() == "den-shot" {
                continue;
            }
            let Some(geo) = map.layer_geometry(layer) else { continue };
            let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                layer.render_elements(renderer, geo.loc.to_physical_precise_round(scale), scale, 1.0);
            out.extend(elems.into_iter().map(DenElement::Surface));
        }
    };
    push(&mut out, map.layers_on(Layer::Overlay).rev().collect());
    push(&mut out, launcher);
    let zoom = if state.zoom.output.as_ref() == Some(output) { state.zoom.value() } else { 1.0 };
    let above = std::mem::take(&mut out);
    push(&mut out, bar);

    // X11 menus and tooltips, above every window, where X put them.
    for x in state.x_overlays() {
        let Some(surface) = x.wl_surface() else { continue };
        let at = (x.geometry().loc - origin).to_physical_precise_round(scale);
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            smithay::backend::renderer::element::surface::render_elements_from_surface_tree(renderer, &surface, at, scale, 1.0, Kind::Unspecified);
        out.extend(elems.into_iter().map(DenElement::Surface));
    }
    let focused = state.seat.get_keyboard().and_then(|k| k.current_focus());
    let fx = (state.settings.num("windows.radius", 12.0, 0.0, 24.0) as i32, state.settings.bool("effects.shadows", true));
    let slide_x = state.slide.as_ref().map_or(0.0, |s| s.offset());
    for window in state.space.elements().rev() {
        let Some(loc) = state.space.element_location(window) else { continue };
        // Drawn relative to this screen, sliding in during a workspace switch.
        let loc = loc - origin + Point::from((slide_x.round() as i32, 0));
        let active = is_focused(window, focused.as_ref());
        out.extend(window_elements(renderer, ui, window, loc, scale, active, state.anim_for(window), icon(window), fx));
    }
    if let Some(slide) = &state.slide {
        let dx = (slide_x - slide.dir * slide.width).round() as i32;
        for (window, loc) in slide.outgoing.iter().filter(|(w, _)| w.alive()) {
            out.extend(window_elements(renderer, ui, window, *loc - origin + Point::from((dx, 0)), scale, false, None, dock, fx));
        }
    }

    push_layers(&mut out, renderer, &[Layer::Bottom, Layer::Background]);
    if (zoom - 1.0).abs() < 1e-4 {
        return above.into_iter().chain(out).collect();
    }
    let centre = screen.size.to_f64().downscale(2.0).to_point().to_physical(scale).to_i32_round();
    above.into_iter().chain(zoomed(out, centre, zoom)).collect()
}

/// One window with its title bar at `loc` (screen-local), or as its animation has it right now.
#[allow(clippy::too_many_arguments)]
fn window_elements(
    renderer: &mut GlesRenderer,
    ui: &Ui,
    window: &Window,
    loc: Point<i32, Logical>,
    scale: Scale<f64>,
    active: bool,
    anim: Option<&crate::anim::WindowAnim>,
    dock: Point<f64, Logical>,
    (radius, shadow): (i32, bool),
) -> Vec<DenElement> {
    let ssd = deco::is_ssd(window);
    let Some(anim) = anim else {
        let render_loc = (loc - window.geometry().loc).to_physical_precise_round(scale);
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = window.render_elements(renderer, render_loc, scale, 1.0);
        let mut out: Vec<DenElement> = elems.into_iter().map(DenElement::Surface).collect();
        if ssd {
            // The bar sits above the window, so draw order inside this window doesn't matter.
            let title = crate::windows::toplevel_info(window).map(|(_, t)| t).unwrap_or_default();
            out.extend(deco::elements(renderer, ui, window, loc, active, scale, &title, radius, shadow));
        }
        return out;
    };
    // Animating: the whole frame (title bar + content) scaled around its centre.
    let bar = if ssd { deco::TITLE_H } else { 0 };
    let size = window.geometry().size;
    let frame = Rectangle::new((loc.x, loc.y - bar).into(), (size.w, size.h + bar).into());
    let look = anim.look(frame, dock);
    let ui = ui.with_alpha(look.alpha);
    let frame_size = frame.size.to_f64().upscale(look.scale);
    let top_left = look.centre - frame_size.downscale(2.0).to_point();
    let content = (top_left + Point::from((0.0, bar as f64 * look.scale))).to_i32_round();
    let mut out = ui.thumbnail(renderer, window, content, look.scale, None);
    if ssd {
        // shortcut: the title text and dots are left out for these few hundred ms; draw them scaled if it shows.
        let r = radius as f64 * look.scale;
        let bar_rect = Rectangle::new(top_left.to_i32_round(), Size::from((frame_size.w, bar as f64 * look.scale + r)).to_i32_round());
        out.push(ui.rect(bar_rect, deco::bar_color(active), crate::ui::CLEAR, 0.0, r as f32));
    }
    out
}

fn is_focused(window: &Window, focused: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>) -> bool {
    window.wl_surface().is_some_and(|s| Some(&*s) == focused)
}
