//! DRM/KMS backend: Den as the real session on a TTY, with libseat for device access, libinput
//! for input and GBM/EGL for rendering. Chosen when Den is not started inside another desktop.

use std::{cell::RefCell, collections::HashMap, rc::Rc, time::{Duration, Instant}};

use smithay::{
    backend::{
        allocator::{
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::{DrmCompositor, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
            DrmDevice, DrmDeviceFd, DrmEvent, DrmNode, VrrSupport,
        },
        egl::{EGLContext, EGLDisplay},
        input::InputEvent,
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{gles::GlesRenderer, ImportDma},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{self, UdevBackend, UdevEvent},
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            ping::make_ping,
            timer::{TimeoutAction, Timer},
            EventLoop, LoopHandle,
        },
        drm::control::{connector, crtc, Device as ControlDevice, Mode as DrmMode, ModeTypeFlags},
        input::{ClickMethod, Device as InputDevice, Libinput},
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::{DeviceFd, Transform},
};

use crate::{
    cursor::Cursors,
    render::{create_dmabuf_global, frame_elements, post_render, BACKGROUND},
    state::Den,
    ui::Ui,
};

type Compositor = DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

/// One lit-up connector.
struct Screen {
    connector: connector::Handle,
    compositor: Compositor,
    output: Output,
    global: GlobalId,
    /// A frame is waiting for its vblank; the next one is drawn then.
    queued: bool,
    /// A wake-up at the next expected vblank is set (see `render`).
    waiting: bool,
    last_vblank: Instant,
    /// Switched off while idle (see `Den::screens_off`).
    off: bool,
    /// Night light and VRR as last set, so they are only set again when they change.
    warm: Option<bool>,
    vrr: Option<bool>,
}

struct Gpu {
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    node: DrmNode,
    renderer: GlesRenderer,
    ui: Ui,
    cursors: Cursors,
    screens: HashMap<crtc::Handle, Screen>,
    /// False while another VT has the seat.
    active: bool,
}

type Shared = Rc<RefCell<Gpu>>;

pub fn init_udev(event_loop: &mut EventLoop<'static, Den>, state: &mut Den) -> Result<(), Box<dyn std::error::Error>> {
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| format!("no seat session (run Den from a TTY): {e}"))?;
    let seat = session.seat();
    let handle = event_loop.handle();

    let mut libinput = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
    libinput.udev_assign_seat(&seat).map_err(|()| "libinput could not take the seat")?;
    // Kept to configure them again when the settings change.
    let devices: Rc<RefCell<Vec<InputDevice>>> = Default::default();
    let devs = devices.clone();
    handle.insert_source(LibinputInputBackend::new(libinput.clone()), move |event, _, state| {
        match &event {
            InputEvent::DeviceAdded { device } => {
                let mut device = device.clone();
                configure_input(&mut device, &state.settings);
                devs.borrow_mut().push(device);
            }
            InputEvent::DeviceRemoved { device } => devs.borrow_mut().retain(|d| d != device),
            _ => {}
        }
        state.process_input_event(event)
    })?;

    // shortcut: one GPU (screens on a second GPU stay dark); add per-GPU state for hybrid/multi-GPU setups.
    let path = match udev::primary_gpu(&seat)? {
        Some(path) => path,
        None => udev::all_gpus(&seat)?.into_iter().next().ok_or("no GPU found")?,
    };
    tracing::info!("using GPU {}", path.display());
    let fd = session.open(&path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let node = DrmNode::from_file(&fd)?;
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd.clone())?;
    // SAFETY: the GBM device outlives the display: both live as long as Den.
    let egl = unsafe { EGLDisplay::new(gbm.clone())? };
    let context = EGLContext::new(&egl)?;
    // SAFETY: the context is current only on this thread.
    let mut renderer = unsafe { GlesRenderer::new(context)? };
    create_dmabuf_global(state, &renderer);

    let ui = Ui::new(&mut renderer);
    let gpu = Rc::new(RefCell::new(Gpu {
        drm,
        gbm,
        node,
        renderer,
        ui,
        cursors: Cursors::load(),
        screens: HashMap::new(),
        active: true,
    }));
    state.session = Some(session);
    scan(&gpu, state, &handle);
    if gpu.borrow().screens.is_empty() {
        return Err("no connected screen".into());
    }

    let (g, h) = (gpu.clone(), handle.clone());
    handle.insert_source(drm_notifier, move |event, _, state| match event {
        DrmEvent::VBlank(crtc) => {
            if let Some(screen) = g.borrow_mut().screens.get_mut(&crtc) {
                if let Err(e) = screen.compositor.frame_submitted() {
                    tracing::warn!("frame not submitted: {e}");
                }
                screen.queued = false;
                screen.last_vblank = Instant::now();
            }
            render(&g, crtc, state, &h, true);
        }
        DrmEvent::Error(e) => tracing::error!("DRM error: {e}"),
    })?;

    // Screens plugged in or out.
    let dev_id = node.dev_id();
    let (g, h) = (gpu.clone(), handle.clone());
    handle.insert_source(UdevBackend::new(&seat)?, move |event, _, state| {
        if let UdevEvent::Changed { device_id } = event {
            if device_id == dev_id && g.borrow().active {
                scan(&g, state, &h);
            }
        }
    })?;

    // Switching VTs pauses and resumes the devices.
    let (g, h) = (gpu.clone(), handle.clone());
    handle.insert_source(notifier, move |event, _, state| match event {
        SessionEvent::PauseSession => {
            libinput.suspend();
            let mut gpu = g.borrow_mut();
            gpu.drm.pause();
            gpu.active = false;
        }
        SessionEvent::ActivateSession => {
            if libinput.resume().is_err() {
                tracing::error!("libinput could not resume");
            }
            {
                let mut gpu = g.borrow_mut();
                if let Err(e) = gpu.drm.activate(false) {
                    tracing::error!("DRM could not resume: {e}");
                }
                for screen in gpu.screens.values_mut() {
                    screen.compositor.reset_state().ok();
                    screen.queued = false;
                }
                gpu.active = true;
            }
            // Another session may have changed the gamma meanwhile.
            for screen in g.borrow_mut().screens.values_mut() {
                screen.warm = None;
            }
            // Screens may have changed while we were away; scan renders the new ones.
            scan(&g, state, &h);
            let crtcs: Vec<_> = g.borrow().screens.keys().copied().collect();
            for crtc in crtcs {
                render(&g, crtc, state, &h, true);
            }
        }
    })?;

    // Something changed (a client commit, input, IPC): draw now on every idle screen, instead of
    // waiting for a poll, so a client's frame makes the very next vblank.
    let (ping, wake) = make_ping()?;
    let (g, h) = (gpu.clone(), handle.clone());
    handle.insert_source(wake, move |_, _, state| {
        let crtcs: Vec<_> = g.borrow().screens.keys().copied().collect();
        for crtc in crtcs {
            render(&g, crtc, state, &h, false);
        }
    })?;
    state.wake = Some(ping);

    // ReloadSettings: screen modes, VRR, night light and input devices.
    let (ping, reload) = make_ping()?;
    let g = gpu.clone();
    handle.insert_source(reload, move |_, _, state| {
        for device in devices.borrow_mut().iter_mut() {
            configure_input(device, &state.settings);
        }
        apply_settings(&g, state);
    })?;
    state.reload = Some(ping);
    // The night light turns on and off by the clock.
    let g = gpu.clone();
    handle.insert_source(Timer::from_duration(Duration::from_secs(60)), move |_, _, state| {
        apply_settings(&g, state);
        TimeoutAction::ToDuration(Duration::from_secs(60))
    })?;

    Ok(())
}

/// libinput options from `pointer.*` and `touchpad.*`, for whichever the device supports.
fn configure_input(device: &mut InputDevice, s: &den_ipc::settings::Settings) {
    if device.config_accel_is_available() {
        let _ = device.config_accel_set_speed(s.num("pointer.speed", 0.0, -1.0, 1.0));
    }
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(s.bool("pointer.natural_scroll", true));
    }
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(s.bool("touchpad.tap", true));
    }
    let method = if s.str("touchpad.right_click", "two-finger") == "corner" { ClickMethod::ButtonAreas } else { ClickMethod::Clickfinger };
    if device.config_click_methods().contains(&method) {
        let _ = device.config_click_set_method(method);
    }
}

/// Refresh in mHz from the mode's timings (vrefresh() rounds 59.94 Hz to 60).
fn mhz(mode: &DrmMode) -> i32 {
    let (_, _, htotal) = mode.hsync();
    let (_, _, vtotal) = mode.vsync();
    (mode.clock() as u64 * 1_000_000 / (htotal as u64 * vtotal as u64).max(1)) as i32
}

fn triple(mode: &DrmMode) -> [i32; 3] {
    let (w, h) = mode.size();
    [w as i32, h as i32, mhz(mode)]
}

/// Every mode the connector offers, deduped, highest first.
fn mode_list(info: &connector::Info) -> Vec<[i32; 3]> {
    let mut modes: Vec<[i32; 3]> = info.modes().iter().map(triple).collect();
    modes.sort_by(|a, b| b.cmp(a));
    modes.dedup();
    modes
}

/// `display.<connector>.mode` if the connector offers it, else its preferred mode.
fn chosen_mode(info: &connector::Info, name: &str, settings: &den_ipc::settings::Settings) -> Option<DrmMode> {
    let wanted = settings.get(&format!("display.{name}.mode")).and_then(|w| crate::display::pick_mode(w, &mode_list(info)));
    let modes = info.modes();
    wanted
        .and_then(|w| modes.iter().find(|m| triple(m) == w))
        .or_else(|| modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)))
        .or(modes.first())
        .copied()
}

fn output_mode(mode: &DrmMode) -> OutputMode {
    let (w, h) = mode.size();
    OutputMode { size: (w as i32, h as i32).into(), refresh: mhz(mode) }
}

/// Warm channel factors for the night light (about 3400 K).
const WARM: [f64; 3] = [1.0, 0.8, 0.6];

/// Applies screen settings that changed: mode, VRR, night light.
fn apply_settings(gpu: &Shared, state: &mut Den) {
    let warm = state.settings.bool("display.nightlight", false) && crate::settings::local_hour().is_some_and(crate::settings::is_night);
    let vrr = state.settings.bool("display.vrr", false);
    let mut moved = false;
    {
        let mut guard = gpu.borrow_mut();
        if !guard.active {
            return; // ActivateSession applies them
        }
        let Gpu { drm, screens, .. } = &mut *guard;
        for (crtc, screen) in screens.iter_mut() {
            let name = screen.output.name();
            let mode = drm.get_connector(screen.connector, false).ok().and_then(|info| chosen_mode(&info, &name, &state.settings));
            if let Some(mode) = mode.filter(|m| *m != screen.compositor.pending_mode()) {
                match screen.compositor.use_mode(mode) {
                    Ok(()) => {
                        screen.output.change_current_state(Some(output_mode(&mode)), None, None, None);
                        tracing::info!("screen {name} now {:?}", triple(&mode));
                        moved = true;
                    }
                    Err(e) => tracing::warn!("screen {name} keeps its mode: {e}"),
                }
            }
            if screen.vrr != Some(vrr) {
                screen.vrr = Some(vrr);
                match screen.compositor.vrr_supported(screen.connector) {
                    Ok(VrrSupport::NotSupported) | Err(_) => {}
                    Ok(_) => {
                        if let Err(e) = screen.compositor.use_vrr(vrr) {
                            tracing::warn!("screen {name}: VRR not set: {e}");
                        }
                    }
                }
            }
            if screen.warm != Some(warm) {
                screen.warm = Some(warm);
                set_gamma(drm, *crtc, if warm { WARM } else { [1.0; 3] });
            }
        }
    }
    if moved {
        state.arrange_outputs();
    }
    state.dirty = true;
}

// shortcut: the legacy gamma ioctl (the kernel turns it into GAMMA_LUT on atomic drivers); set the GAMMA_LUT blob
// in smithay's atomic commits if a driver ignores it.
fn set_gamma(drm: &DrmDevice, crtc: crtc::Handle, [r, g, b]: [f64; 3]) {
    let Ok(n) = drm.get_crtc(crtc).map(|c| c.gamma_length() as usize) else { return };
    if n < 2 {
        return;
    }
    let ramp = |f: f64| (0..n).map(|i| (i as f64 / (n - 1) as f64 * 65535.0 * f) as u16).collect::<Vec<_>>();
    if let Err(e) = drm.set_gamma(crtc, &ramp(r), &ramp(g), &ramp(b)) {
        tracing::warn!("night light: gamma not set: {e}");
    }
}

/// Brings the screens in line with what is connected: lights up new ones, drops unplugged ones,
/// and lays them out left to right, the built-in panel first (it is the primary: bar and dock).
fn scan(gpu: &Shared, state: &mut Den, handle: &LoopHandle<'static, Den>) {
    let added = {
        let mut guard = gpu.borrow_mut();
        let g = &mut *guard;
        let Ok(resources) = g.drm.resource_handles() else { return };
        let connected: Vec<connector::Info> = resources
            .connectors()
            .iter()
            .filter_map(|c| g.drm.get_connector(*c, true).ok())
            .filter(|c| c.state() == connector::State::Connected)
            .collect();

        // Unplugged, unless it is the last screen: Den needs one output to keep working.
        let gone: Vec<crtc::Handle> = g
            .screens
            .iter()
            .filter(|(_, s)| !connected.iter().any(|c| c.handle() == s.connector))
            .map(|(crtc, _)| *crtc)
            .collect();
        for crtc in gone {
            if g.screens.len() == 1 && connected.is_empty() {
                break;
            }
            let screen = g.screens.remove(&crtc).expect("listed");
            tracing::info!("screen {} unplugged", screen.output.name());
            state.space.unmap_output(&screen.output);
            state.display_handle.remove_global::<Den>(screen.global);
        }

        let mut added = Vec::new();
        let mut new: Vec<&connector::Info> =
            connected.iter().filter(|c| !g.screens.values().any(|s| s.connector == c.handle())).collect();
        new.sort_by_key(|c| !is_builtin(c));
        for info in new {
            match light_up(g, &resources, info, state) {
                Ok(crtc) => added.push(crtc),
                Err(e) => tracing::warn!("screen {}-{} stays dark: {e}", info.interface().as_str(), info.interface_id()),
            }
        }

        added
    };
    state.arrange_outputs();
    if !added.is_empty() {
        apply_settings(gpu, state);
    }
    for crtc in added {
        render(gpu, crtc, state, handle, true);
    }
}

fn is_builtin(c: &connector::Info) -> bool {
    matches!(c.interface(), connector::Interface::EmbeddedDisplayPort | connector::Interface::LVDS | connector::Interface::DSI)
}

/// A free CRTC, a DRM surface, an Output and a compositor for one connector.
fn light_up(
    g: &mut Gpu,
    resources: &smithay::reexports::drm::control::ResourceHandles,
    info: &connector::Info,
    state: &mut Den,
) -> Result<crtc::Handle, Box<dyn std::error::Error>> {
    let name = format!("{}-{}", info.interface().as_str(), info.interface_id());
    let mode = chosen_mode(info, &name, &state.settings).ok_or("no modes")?;
    let crtc = info
        .encoders()
        .iter()
        .filter_map(|e| g.drm.get_encoder(*e).ok())
        .flat_map(|encoder| resources.filter_crtcs(encoder.possible_crtcs()))
        .find(|crtc| !g.screens.contains_key(crtc))
        .ok_or("no free CRTC")?;
    let surface = g.drm.create_surface(crtc, mode, &[info.handle()])?;

    let (w, h) = mode.size();
    let physical = info.size().map(|(w, h)| (w as i32, h as i32).into()).unwrap_or_default();
    let output = Output::new(
        name,
        PhysicalProperties { size: physical, subpixel: Subpixel::Unknown, make: "Den".into(), model: "DRM".into() },
    );
    let output_mode = output_mode(&mode);
    output.user_data().insert_if_missing(|| crate::display::Modes(mode_list(info)));
    let global = output.create_global::<Den>(&state.display_handle);
    // shortcut: scale 1 everywhere (Den's own UI assumes it); add fractional scaling for HiDPI screens.
    output.change_current_state(Some(output_mode), Some(Transform::Normal), None, None);
    output.set_preferred(output_mode);
    // Placed at the far right for now; scan lays out all screens afterwards.
    let right = state.space.outputs().filter_map(|o| state.space.output_geometry(o)).map(|g| g.loc.x + g.size.w).max().unwrap_or(0);
    state.space.map_output(&output, (right, 0));
    state.apply_saved_scale(&output);
    tracing::info!("screen {} at {w}x{h}@{}", output.name(), mode.vrefresh());

    let allocator = GbmAllocator::new(g.gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let exporter = GbmFramebufferExporter::new(g.gbm.clone(), Some(g.node));
    let compositor = DrmCompositor::new(
        &output,
        surface,
        None,
        allocator,
        exporter,
        [Fourcc::Argb8888, Fourcc::Xrgb8888],
        g.renderer.dmabuf_formats(),
        g.drm.cursor_size(),
        Some(g.gbm.clone()),
    );
    let compositor = match compositor {
        Ok(c) => c,
        Err(e) => {
            state.space.unmap_output(&output);
            state.display_handle.remove_global::<Den>(global);
            return Err(e.into());
        }
    };
    g.screens.insert(crtc, Screen { connector: info.handle(), compositor, output, global, queued: false, waiting: false, last_vblank: Instant::now(), off: false, warm: None, vrr: None });
    Ok(crtc)
}

/// Draws a frame on one screen, unless one is still waiting for its vblank (then the vblank draws next).
/// `at_vblank`: called on a vblank or at the time one would have come, which is when frame callbacks
/// go out. A change between vblanks with nothing new on screen waits for the next expected vblank, so
/// clients keep the screen's rhythm and Den never spins.
fn render(gpu: &Shared, crtc: crtc::Handle, state: &mut Den, handle: &LoopHandle<'static, Den>, at_vblank: bool) {
    let mut guard = gpu.borrow_mut();
    if !guard.active {
        return; // resumed by ActivateSession
    }
    let Gpu { renderer, ui, cursors, screens, .. } = &mut *guard;
    let Some(screen) = screens.get_mut(&crtc) else { return }; // unplugged
    if state.shot.as_ref().is_some_and(|s| s.output == screen.output) {
        let shot = state.shot.take().expect("checked");
        crate::shot::take(state, renderer, ui, shot);
    }
    // Idle: off until the next input; a frame waiting for its vblank would never get one.
    if state.screens_off {
        if !screen.off {
            screen.off = true;
            screen.queued = false;
            if let Err(e) = screen.compositor.clear() {
                tracing::warn!("screen {} stays on: {e}", screen.output.name());
            }
        }
        return;
    }
    if std::mem::take(&mut screen.off) {
        screen.compositor.reset_buffers(); // draw the whole screen again
    }
    if screen.queued {
        return;
    }
    let output = screen.output.clone();
    let origin = state.space.output_geometry(&output).unwrap_or_default().loc.to_f64();
    let pointer = state.seat.get_pointer().expect("pointer").current_location();
    let mut elements = cursors.elements(renderer, state, pointer - origin, output.current_scale().fractional_scale());
    elements.extend(frame_elements(state, renderer, ui, &output));
    let (queued, failed) = match screen.compositor.render_frame(renderer, &elements, BACKGROUND, FrameFlags::DEFAULT) {
        Ok(frame) if !frame.is_empty => match screen.compositor.queue_frame(()) {
            Ok(()) => (true, false),
            Err(e) => {
                tracing::warn!("could not queue frame: {e}");
                (false, true)
            }
        },
        Ok(_) => (false, false),
        Err(e) => {
            tracing::error!("render failed: {e}");
            (false, true)
        }
    };
    screen.queued = queued;
    let wait = if failed {
        Some(Duration::from_millis(16))
    } else if !queued && !at_vblank && !screen.waiting {
        let refresh_mhz = output.current_mode().map_or(60_000, |m| m.refresh.max(1)) as u64;
        let period = Duration::from_nanos(1_000_000_000_000 / refresh_mhz);
        let since = screen.last_vblank.elapsed().as_nanos() % period.as_nanos();
        Some(period - Duration::from_nanos(since as u64))
    } else {
        None
    };
    if wait.is_some() {
        screen.waiting = true;
    }
    drop(guard);
    if queued || at_vblank {
        post_render(state, &output);
    }

    if let Some(wait) = wait {
        let (gpu, h) = (gpu.clone(), handle.clone());
        let _ = handle.insert_source(Timer::from_duration(wait), move |_, _, state| {
            if let Some(screen) = gpu.borrow_mut().screens.get_mut(&crtc) {
                screen.waiting = false;
            }
            render(&gpu, crtc, state, &h, true);
            TimeoutAction::Drop
        });
    }
}
