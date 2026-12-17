//! Winit backend (Den runs nested in a window for now) and frame assembly.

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
    utils::{Rectangle, Transform},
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
    // The overview covers the whole screen, bar and dock included.
    if primary && state.overview_open() {
        return overview::elements(state, renderer, ui);
    }
    let scale = output.current_scale().fractional_scale().into();
    let map = layer_map_for_output(output);
    let screen = state.space.output_geometry(output).unwrap_or_default();
    let origin = screen.loc;
    let mut out = if primary { switcher::elements(state, renderer, ui, screen) } else { Vec::new() };
    let push_layers = |out: &mut Vec<DenElement>, renderer: &mut GlesRenderer, layers: [Layer; 2]| {
        for layer in layers.into_iter().flat_map(|l| map.layers_on(l).rev()) {
            let Some(geo) = map.layer_geometry(layer) else { continue };
            let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                layer.render_elements(renderer, geo.loc.to_physical_precise_round(scale), scale, 1.0);
            out.extend(elems.into_iter().map(DenElement::Surface));
        }
    };

    push_layers(&mut out, renderer, [Layer::Overlay, Layer::Top]);

    let focused = state.seat.get_keyboard().and_then(|k| k.current_focus());
    for window in state.space.elements().rev() {
        let Some(loc) = state.space.element_location(window) else { continue };
        let loc = loc - origin; // drawn relative to this screen
        let active = is_focused(window, focused.as_ref());
        let render_loc = (loc - window.geometry().loc).to_physical_precise_round(scale);
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = window.render_elements(renderer, render_loc, scale, 1.0);
        out.extend(elems.into_iter().map(DenElement::Surface));
        if deco::is_ssd(window) {
            // The bar sits above the window, so draw order inside this window doesn't matter.
            let title = crate::windows::toplevel_info(window).map(|(_, t)| t).unwrap_or_default();
            out.extend(deco::elements(renderer, window, loc, active, scale, &title));
        }
    }

    push_layers(&mut out, renderer, [Layer::Bottom, Layer::Background]);
    out
}

fn is_focused(window: &Window, focused: Option<&smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>) -> bool {
    window.toplevel().is_some_and(|t| Some(t.wl_surface()) == focused)
}
