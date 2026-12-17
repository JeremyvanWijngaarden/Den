//! Compositor state and the Wayland protocol handlers.

use smithay::wayland::seat::WaylandFocus;
use std::{
    collections::HashMap,
    ffi::OsString,
    time::Duration,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};

use smithay::{
    delegate_compositor, delegate_cursor_shape, delegate_data_device, delegate_dmabuf, delegate_layer_shell, delegate_output, delegate_seat,
    delegate_shm, delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output, LayerSurface, PopupKind,
        PopupManager, Space, Window, WindowSurfaceType,
    },
    input::{
        pointer::{CursorIcon, CursorImageStatus},
        Seat, SeatHandler, SeatState,
    },
    output::Output,
    reexports::{
        calloop::{generic::Generic, timer::{TimeoutAction, Timer}, EventLoop, Interest, LoopSignal, Mode, PostAction},
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1, shell::server::xdg_toplevel},
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
            Client, Display, DisplayHandle, Resource,
        },
    },
    backend::allocator::dmabuf::Dmabuf,
    utils::{Logical, Point, Rectangle, Serial, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        cursor_shape::CursorShapeManagerState,
        session_lock::SessionLockManagerState,
        tablet_manager::TabletSeatHandler,
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        compositor::{get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState},
        output::{OutputHandler, OutputManagerState},
        selection::{
            data_device::{set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler},
            SelectionHandler,
        },
        shell::{
            wlr_layer::{KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState},
            xdg::{
                decoration::{XdgDecorationHandler, XdgDecorationState},
                PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
            },
        },
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
    },
};

use crate::deco::{self, TITLE_H};

pub struct Den {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub space: Space<Window>,
    pub loop_signal: LoopSignal,
    pub popups: PopupManager,
    pub seat: Seat<Self>,
    /// Window being dragged, and where the pointer grabbed it relative to its origin.
    pub moving: Option<(Window, Point<f64, Logical>)>,
    /// Active workspace; its windows are mapped in `space`.
    pub workspace: usize,
    /// Windows on other workspaces or minimised.
    pub hidden: Vec<crate::windows::Hidden>,
    pub resizing: Option<crate::windows::Resize>,
    /// Cursor the focused client asked for, and ours while over title bars and borders.
    pub cursor_status: CursorImageStatus,
    pub cursor_override: Option<CursorIcon>,
    pub ipc: crate::ipc::Ipc,
    /// Window ids, most recently focused first (Alt+Tab order).
    pub recent: Vec<u32>,
    pub switcher: Option<crate::switcher::Switcher>,
    pub overview: Option<crate::overview::Overview>,
    /// Some while the session is locked.
    pub lock: Option<crate::lock::Lock>,
    /// The seat session when Den runs on a TTY (DRM backend); None when nested.
    pub session: Option<smithay::backend::session::libseat::LibSeatSession>,
    pub anims: Vec<crate::anim::WindowAnim>,
    pub slide: Option<crate::anim::Slide>,
    pub zoom: crate::anim::Zoom,
    /// A screenshot waiting for its screen's next frame; `capturing` while it is drawn.
    pub shot: Option<crate::shot::Shot>,
    pub capturing: bool,
    /// From the shell: app_id -> x of its dock icon from the dock's centre.
    pub dock_icons: HashMap<String, i32>,
    /// Den's Xwayland: its window manager, display number, and X menus/tooltips on top (see xwayland.rs).
    pub xwm: Option<smithay::xwayland::X11Wm>,
    pub xdisplay: Option<u32>,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    pub x_overlays: Vec<smithay::xwayland::X11Surface>,
    pub loop_handle: smithay::reexports::calloop::LoopHandle<'static, Den>,
    pub shot_done: Option<smithay::reexports::calloop::channel::Sender<std::sync::Arc<Vec<u8>>>>,
    /// Something may look different: the DRM backend draws on the next loop pass (see `wake`).
    pub dirty: bool,
    pub wake: Option<smithay::reexports::calloop::ping::Ping>,
    pub reduce_motion: bool,
    /// Open menus that close when the pointer clicks outside them.
    pub grabbed: Vec<PopupSurface>,
    /// Layout name shown on the lock screen.
    pub layout_name: String,
    /// settings.conf as of start-up or the last ReloadSettings.
    pub settings: den_ipc::settings::Settings,
    /// The DRM backend applies screen and input settings when this rings (see `reload_settings`).
    pub reload: Option<smithay::reexports::calloop::ping::Ping>,
    pub last_input: std::time::Instant,
    /// Idle: the DRM backend switches the screens off while this is set.
    pub screens_off: bool,
    /// Surfaces (video players) that keep the screens on.
    pub inhibitors: Vec<WlSurface>,
    /// The screen corner the pointer is in, so it fires once per visit.
    pub hot_corner: Option<&'static str>,
    pub gesture: Option<crate::settings::Gesture>,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    // Kept alive so their globals stay advertised.
    pub _xdg_decoration_state: XdgDecorationState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub _output_manager_state: OutputManagerState,
    pub _cursor_shape_state: CursorShapeManagerState,
    pub session_lock_state: SessionLockManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub dmabuf_state: DmabufState,
    pub _fractional_scale_state: smithay::wayland::fractional_scale::FractionalScaleManagerState,
    pub _viewporter_state: smithay::wayland::viewporter::ViewporterState,
    pub _idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
}

impl Den {
    pub fn new(event_loop: &mut EventLoop<'static, Self>, display: Display<Self>) -> Self {
        let dh = display.handle();
        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        let settings = den_ipc::settings::Settings::load();
        let (rate, delay) = crate::settings::repeat(&settings);
        let mut layout = crate::keyboard::Layout::load();
        tracing::info!("keyboard layout {layout:?}");
        if let Err(e) = seat.add_keyboard(layout.xkb(), delay, rate) {
            // A typo in keyboard.conf must not leave Den without a keyboard.
            tracing::warn!("keyboard layout {layout:?} does not load ({e:?}), using US");
            seat.add_keyboard(Default::default(), delay, rate).expect("keyboard");
            layout = crate::keyboard::Layout { layout: "us".into(), ..Default::default() };
        }
        seat.add_pointer();

        let listener = ListeningSocketSource::new_auto().expect("wayland socket");
        let socket_name = listener.socket_name().to_os_string();
        let handle = event_loop.handle();
        handle
            .insert_source(listener, |stream, _, state| {
                if let Err(e) = state.display_handle.insert_client(stream, Arc::new(ClientState::default())) {
                    tracing::warn!("client rejected: {e}");
                }
            })
            .expect("socket source");
        handle
            .insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, state| {
                // SAFETY: the display is never dropped while the loop runs.
                unsafe { display.get_mut().dispatch_clients(state).expect("dispatch clients") };
                state.dirty = true;
                Ok(PostAction::Continue)
            })
            .expect("display source");
        handle
            .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, state| {
                state.idle_tick();
                TimeoutAction::ToDuration(Duration::from_secs(1))
            })
            .expect("idle timer");

        Self {
            start_time: std::time::Instant::now(),
            socket_name,
            space: Space::default(),
            loop_signal: event_loop.get_signal(),
            popups: PopupManager::default(),
            seat,
            moving: None,
            workspace: 0,
            hidden: Vec::new(),
            resizing: None,
            cursor_status: CursorImageStatus::default_named(),
            cursor_override: None,
            _cursor_shape_state: CursorShapeManagerState::new::<Self>(&dh),
            ipc: Default::default(),
            recent: Vec::new(),
            switcher: None,
            overview: None,
            lock: None,
            session: None,
            anims: Vec::new(),
            slide: None,
            zoom: Default::default(),
            shot: None,
            capturing: false,
            dock_icons: HashMap::new(),
            xwm: None,
            xdisplay: None,
            xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(&dh),
            x_overlays: Vec::new(),
            loop_handle: event_loop.handle(),
            shot_done: None,
            dirty: false,
            wake: None,
            reduce_motion: crate::anim::saved_reduce_motion(),
            grabbed: Vec::new(),
            layout_name: layout.name(),
            settings,
            reload: None,
            last_input: std::time::Instant::now(),
            screens_off: false,
            inhibitors: Vec::new(),
            hot_corner: None,
            gesture: None,
            _idle_inhibit_state: smithay::wayland::idle_inhibit::IdleInhibitManagerState::new::<Self>(&dh),
            // Only the lock screen Den starts itself may lock or unlock.
            session_lock_state: SessionLockManagerState::new::<Self, _>(&dh, |client| {
                client.get_data::<ClientState>().is_some_and(|c| c.locker)
            }),
            compositor_state: CompositorState::new::<Self>(&dh),
            xdg_shell_state: XdgShellState::new::<Self>(&dh),
            _xdg_decoration_state: XdgDecorationState::new::<Self>(&dh),
            layer_shell_state: WlrLayerShellState::new::<Self>(&dh),
            shm_state: ShmState::new::<Self>(&dh, vec![]),
            _output_manager_state: OutputManagerState::new_with_xdg_output::<Self>(&dh),
            seat_state,
            data_device_state: DataDeviceState::new::<Self>(&dh),
            dmabuf_state: DmabufState::new(),
            _fractional_scale_state: smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Self>(&dh),
            _viewporter_state: smithay::wayland::viewporter::ViewporterState::new::<Self>(&dh),
            display_handle: dh,
        }
    }

    /// The primary output: bar, dock, overview and Alt+Tab live here.
    pub fn output(&self) -> Output {
        self.space.outputs().next().expect("an output").clone()
    }

    pub fn output_at(&self, pos: Point<f64, Logical>) -> Option<Output> {
        self.space.outputs().find(|o| self.space.output_geometry(o).is_some_and(|g| g.to_f64().contains(pos))).cloned()
    }

    /// The output showing most of `window` (its centre), else the primary one.
    pub fn output_for_window(&self, window: &Window) -> Output {
        let centre = |g: Rectangle<i32, Logical>| g.loc.to_f64() + g.size.to_f64().downscale(2.0).to_point();
        self.space.element_geometry(window).and_then(|g| self.output_at(centre(g))).unwrap_or_else(|| self.output())
    }

    /// The output under the pointer, else the primary one.
    pub fn pointer_output(&self) -> Output {
        let pos = self.seat.get_pointer().expect("pointer").current_location();
        self.output_at(pos).unwrap_or_else(|| self.output())
    }

    /// Room for windows on `output` in global coordinates: the output minus exclusive layers (the bar).
    pub fn zone(&self, output: &Output) -> Rectangle<i32, Logical> {
        let mut zone = layer_map_for_output(output).non_exclusive_zone();
        zone.loc += self.space.output_geometry(output).map(|g| g.loc).unwrap_or_default();
        zone
    }

    /// The window (on any workspace) whose toplevel is `surface`.
    pub fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        let is = |w: &Window| w.wl_surface().is_some_and(|s| *s == *surface);
        self.space.elements().find(|w| is(w)).or_else(|| self.hidden.iter().map(|h| &h.window).find(|w| is(w))).cloned()
    }

    /// Starts a client on our sockets; the thread reaps it when it exits.
    pub fn spawn(&self, cmd: &str) {
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(cmd).env("WAYLAND_DISPLAY", &self.socket_name);
        if let Some(n) = self.xdisplay {
            command.env("DISPLAY", format!(":{n}"));
        }
        // Den's own programs (den-shell, den-settings) sit next to the compositor, installed or not.
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_owned())) {
            let path = std::env::var_os("PATH").unwrap_or_default();
            command.env("PATH", std::env::join_paths(std::iter::once(dir).chain(std::env::split_paths(&path))).unwrap_or(path));
        }
        if let Some(path) = &self.ipc.path {
            command.env(den_ipc::SOCKET_ENV, path);
        }
        match command.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => tracing::warn!("could not start {cmd}: {e}"),
        }
    }

    pub fn run_command(&mut self, cmd: den_ipc::Command) {
        self.dirty = true;
        match cmd {
            den_ipc::Command::Lock => self.lock_session(),
            den_ipc::Command::ReloadSettings => self.reload_settings(),
            _ if self.is_locked() => {}
            den_ipc::Command::Focus(id) => self.activate(id),
            den_ipc::Command::Workspace(n) => self.switch_workspace(n),
            den_ipc::Command::Quit => self.loop_signal.stop(),
            den_ipc::Command::Overview => self.toggle_overview(),
            den_ipc::Command::SetReduceMotion(on) => self.set_reduce_motion(on),
            den_ipc::Command::DockIcons(icons) => self.dock_icons = icons.into_iter().collect(),
            den_ipc::Command::Ctrl(key) => self.press_ctrl(key),
            cmd @ (den_ipc::Command::Minimize | den_ipc::Command::Maximize | den_ipc::Command::Close | den_ipc::Command::MoveTo(_)) => {
                let Some(w) = self.target_window() else { return };
                match cmd {
                    den_ipc::Command::Minimize => self.minimize(&w),
                    den_ipc::Command::Maximize => self.toggle_maximize(&w),
                    den_ipc::Command::Close => self.close_window(&w),
                    den_ipc::Command::MoveTo(n) => self.move_to_workspace(&w, n),
                    _ => unreachable!("matched above"),
                }
            }
            den_ipc::Command::SetScale { screen, scale } => self.set_scale(&screen, scale),
            den_ipc::Command::Screenshot(area) => self.screenshot(area),
        }
    }

    /// Screenshot of `area` on the screen with the shell's selection overlay, else of the screen under the pointer.
    pub fn screenshot(&mut self, area: Option<[i32; 4]>) {
        let pointer = self.seat.get_pointer().expect("pointer").current_location();
        let overlay = self.space.outputs().find(|o| layer_map_for_output(o).layers().any(|l| l.namespace() == "den-shot")).cloned();
        let output = overlay.or_else(|| self.space.output_under(pointer).next().cloned()).unwrap_or_else(|| self.output());
        self.shot = Some(crate::shot::Shot { output, area });
        self.dirty = true;
    }

    /// Puts a PNG on the clipboard, offered by Den itself.
    pub fn offer_png(&mut self, png: std::sync::Arc<Vec<u8>>) {
        smithay::wayland::selection::data_device::set_data_device_selection(&self.display_handle, &self.seat, vec!["image/png".into()], Selection::Png(png));
    }

    /// Topmost surface under `pos`: overlay/top layers, then windows, then bottom/background layers.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.output_at(pos)?;
        let origin = self.space.output_geometry(&output)?.loc;
        if self.is_locked() {
            return self.lock_surface_on(&output).map(|s| (s.wl_surface().clone(), origin.to_f64()));
        }
        // Layer positions are relative to their output.
        let map = layer_map_for_output(&output);
        let local = pos - origin.to_f64();
        let layer_hit = |layer: Layer| {
            let l = map.layer_under(layer, local)?;
            let loc = map.layer_geometry(l)?.loc + origin;
            l.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL).map(|(s, p)| (s, (p + loc).to_f64()))
        };
        layer_hit(Layer::Overlay)
            .or_else(|| layer_hit(Layer::Top))
            .or_else(|| {
                self.x_overlays().find_map(|x| {
                    let geo = x.geometry();
                    let s = x.wl_surface()?;
                    geo.to_f64().contains(pos).then(|| (s, geo.loc.to_f64()))
                })
            })
            .or_else(|| {
                let (w, loc) = self.space.element_under(pos)?;
                w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL).map(|(s, p)| (s, (p + loc).to_f64()))
            })
            .or_else(|| layer_hit(Layer::Bottom))
            .or_else(|| layer_hit(Layer::Background))
    }

    /// The layer surface owning `surface`, if any (for keyboard focus on click).
    pub fn layer_for(&self, surface: &WlSurface) -> Option<LayerSurface> {
        self.space.outputs().find_map(|o| layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::ALL).cloned())
    }

    pub fn focus(&mut self, window: Option<&Window>) {
        if self.is_locked() {
            return;
        }
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(w) = window {
            self.space.raise_element(w, true);
            let id = window_id(w);
            self.recent.retain(|r| *r != id);
            self.recent.insert(0, id);
        }
        for w in self.space.elements() {
            w.set_activated(Some(w) == window);
            if let Some(t) = w.toplevel() {
                t.send_pending_configure();
            }
        }
        let surface = window.and_then(|w| w.wl_surface()).map(|s| s.into_owned());
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(self, surface, serial);
        if let Some(x) = window.and_then(|w| w.x11_surface()).cloned() {
            self.focus_x11(&x);
        }
    }

    pub fn toggle_maximize(&mut self, window: &Window) {
        if let Some(x) = window.x11_surface() {
            let zone = self.zone(&self.output_for_window(window));
            let bar = if deco::is_ssd(window) { TITLE_H } else { 0 };
            let geo = if x.is_maximized() {
                let loc = deco::take_restore(window).unwrap_or(zone.loc);
                let size = with_restore_size(window).unwrap_or(x.geometry().size);
                Rectangle::new(loc, size)
            } else {
                deco::set_restore(window, self.space.element_location(window).unwrap_or_default());
                set_restore_size(window, x.geometry().size);
                Rectangle::new((zone.loc.x, zone.loc.y + bar).into(), (zone.size.w, zone.size.h - bar).into())
            };
            let _ = x.set_maximized(!x.is_maximized());
            let _ = x.configure(geo);
            self.space.map_element(window.clone(), geo.loc, true);
            return;
        }
        let toplevel = window.toplevel().expect("wayland window").clone();
        let zone = self.zone(&self.output_for_window(window));
        let maximized = toplevel.current_state().states.contains(xdg_toplevel::State::Maximized);
        let ssd = deco::is_ssd(window);
        let new_loc = if maximized {
            toplevel.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Maximized);
                s.size = None;
            });
            deco::take_restore(window).unwrap_or(zone.loc)
        } else {
            deco::set_restore(window, self.space.element_location(window).unwrap_or_default());
            let bar = if ssd { TITLE_H } else { 0 };
            toplevel.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Maximized);
                s.size = Some((zone.size.w, zone.size.h - bar).into());
            });
            (zone.loc.x, zone.loc.y + bar).into()
        };
        toplevel.send_pending_configure();
        self.space.map_element(window.clone(), new_loc, true);
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else { return };
        let Some(window) = self.window_for(&root) else { return };
        let Some(output_geo) = self.space.output_geometry(&self.output_for_window(&window)) else { return };
        let Some(window_geo) = self.space.element_geometry(&window) else { return };
        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;
        popup.with_pending_state(|s| s.geometry = s.positioner.get_unconstrained_geometry(target));
    }
}

struct WindowId(u32);

/// Stable id for a window, handed out on first use.
pub fn window_id(window: &Window) -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    window.user_data().insert_if_missing(|| WindowId(NEXT.fetch_add(1, Ordering::Relaxed)));
    window.user_data().get::<WindowId>().expect("window id").0
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Den's own lock screen connection; the only client that sees ext-session-lock.
    pub locker: bool,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

impl CompositorHandler for Den {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().expect("client state").compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self.window_for(&root) {
                window.on_commit();
                self.place_new(&window);
                self.resize_commit(&window);
                self.fix_bar_overlap(&window);
            }
        }

        // Initial configures for new toplevels and popups.
        if let Some(window) = self.window_for(surface) {
            let sent = with_states(surface, |s| {
                s.data_map.get::<XdgToplevelSurfaceData>().is_none_or(|d| d.lock().unwrap().initial_configure_sent)
            });
            if let Some(t) = window.toplevel().filter(|_| !sent) {
                t.send_configure();
            }
        }
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                let _ = popup.send_configure();
            }
        }

        // Layer surfaces: re-arrange and send their first configure.
        let output = self.space.outputs().find(|o| layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).is_some()).cloned();
        let Some(output) = output else { return };
        let mut map = layer_map_for_output(&output);
        if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).cloned() {
            let sent = with_states(surface, |s| {
                s.data_map.get::<LayerSurfaceData>().expect("layer data").lock().unwrap().initial_configure_sent
            });
            map.arrange();
            if !sent {
                layer.layer_surface().send_configure();
            }
            drop(map);
            // Launcher, power menu: a panel that asks for the keyboard gets it straight away.
            let exclusive = layer.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive
                && matches!(layer.layer(), Layer::Top | Layer::Overlay);
            let keyboard = self.seat.get_keyboard().expect("keyboard");
            if exclusive && !self.is_locked() && keyboard.current_focus().as_ref() != Some(surface) {
                keyboard.set_focus(self, Some(surface.clone()), SERIAL_COUNTER.next_serial());
            }
        }
    }
}

impl BufferHandler for Den {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

/// GPU clients (GTK's Vulkan renderer, Mesa EGL) hand us their buffers as dmabufs.
impl DmabufHandler for Den {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, _dmabuf: Dmabuf, notifier: ImportNotifier) {
        // shortcut: accepted without a test import (the renderer lives in the winit closure); a bad buffer just won't draw. Validate once the renderer moves into state.
        let _ = notifier.successful::<Den>();
    }
}

impl ShmHandler for Den {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for Den {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // Bounds tell the client how much room there is; `place_new` centres it once it has a size.
        let zone = self.zone(&self.pointer_output());
        surface.with_pending_state(|s| s.bounds = Some((zone.size.w, zone.size.h - TITLE_H).into()));
        let window = Window::new_wayland_window(surface);
        self.space.map_element(window.clone(), zone.loc, true);
        self.focus(Some(&window));
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|s| {
            s.geometry = positioner.get_geometry();
            s.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        // Client-side decorated apps (GTK) ask us to move them when their header bar is dragged.
        let Some(window) = self.window_for(surface.wl_surface()) else { return };
        let pointer = self.seat.get_pointer().expect("pointer");
        let loc = self.space.element_location(&window).unwrap_or_default();
        self.moving = Some((window, pointer.current_location() - loc.to_f64()));
    }

    fn resize_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, _serial: Serial, edges: xdg_toplevel::ResizeEdge) {
        let Some(window) = self.window_for(surface.wl_surface()) else { return };
        let pos = self.seat.get_pointer().expect("pointer").current_location();
        self.start_resize(&window, edges, pos);
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.minimize(&window);
        }
    }

    // Set and unset, not toggle: XWayland apps repeat a request for the state they are already in.
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        let maximized = surface.current_state().states.contains(xdg_toplevel::State::Maximized);
        match self.window_for(surface.wl_surface()) {
            Some(window) if !maximized => self.toggle_maximize(&window),
            // Still answer, as the protocol asks, so the app's button doesn't wait for one.
            _ => {
                surface.send_configure();
            }
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        let maximized = surface.current_state().states.contains(xdg_toplevel::State::Maximized);
        match self.window_for(surface.wl_surface()) {
            Some(window) if maximized => self.toggle_maximize(&window),
            _ => {
                surface.send_configure();
            }
        }
    }

    /// Menus (GTK popovers) ask for a grab; Den closes them on a click elsewhere (see `dismiss_popups`).
    // shortcut: no keyboard grab, so arrow keys reach a menu only while its app has focus; use smithay's PopupKeyboardGrab if that matters.
    fn grab(&mut self, surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        self.grabbed.retain(|p| p.alive());
        self.grabbed.push(surface);
    }
}

/// Den draws its own title bars, so we ask every client that supports it for server-side decorations.
impl XdgDecorationHandler for Den {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        request_ssd(&toplevel);
    }
    /// An app that draws its own title bar (JetBrains IDEs, Chrome without the system bar) asks for
    /// client side; Den then draws none, so there is never a second bar.
    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: zxdg_toplevel_decoration_v1::Mode) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(mode));
        // A window maximized before it asked (XWayland apps do) keeps the title bar's room: refit it.
        let window = self.window_for(toplevel.wl_surface());
        if let Some(window) = window.filter(|_| toplevel.current_state().states.contains(xdg_toplevel::State::Maximized)) {
            let zone = self.zone(&self.output_for_window(&window));
            let bar = if mode == zxdg_toplevel_decoration_v1::Mode::ServerSide { TITLE_H } else { 0 };
            toplevel.with_pending_state(|s| s.size = Some((zone.size.w, zone.size.h - bar).into()));
            self.space.map_element(window, (zone.loc.x, zone.loc.y + bar), false);
        }
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        request_ssd(&toplevel);
    }
}

fn request_ssd(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|s| s.decoration_mode = Some(zxdg_toplevel_decoration_v1::Mode::ServerSide));
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

impl WlrLayerShellHandler for Den {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(&mut self, surface: WlrLayerSurface, output: Option<WlOutput>, _layer: Layer, namespace: String) {
        let output = output.as_ref().and_then(Output::from_resource).unwrap_or_else(|| self.output());
        let mut map = layer_map_for_output(&output);
        if let Err(e) = map.map_layer(&LayerSurface::new(surface, namespace)) {
            tracing::warn!("could not map layer surface: {e}");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        for output in self.space.outputs() {
            let mut map = layer_map_for_output(output);
            let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(layer) = layer {
                map.unmap_layer(&layer);
            }
        }
        // A closed panel hands the keyboard back to the topmost window.
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        if keyboard.current_focus().is_none_or(|f| !f.is_alive() || &f == surface.wl_surface()) {
            self.focus_top();
        }
    }
}

impl SeatHandler for Den {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.display_handle.get_client(s.id()).ok());
        set_data_device_focus(&self.display_handle, seat, client);
    }
}

/// What Den itself offers on the clipboard: a screenshot, or what an X11 app copied.
#[derive(Clone)]
pub enum Selection {
    Png(std::sync::Arc<Vec<u8>>),
    X11,
}

impl SelectionHandler for Den {
    type SelectionUserData = Selection;

    /// A Wayland app copied: X11 apps can paste it too.
    fn new_selection(&mut self, target: smithay::wayland::selection::SelectionTarget, source: Option<smithay::wayland::selection::SelectionSource>, _: Seat<Self>) {
        if let Some(wm) = self.xwm.as_mut() {
            if let Err(e) = wm.new_selection(target, source.map(|s| s.mime_types())) {
                tracing::debug!("clipboard not passed to X: {e}");
            }
        }
    }

    fn send_selection(
        &mut self,
        target: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
        _: Seat<Self>,
        data: &Self::SelectionUserData,
    ) {
        match data {
            Selection::Png(png) if mime_type == "image/png" => {
                let png = png.clone();
                std::thread::spawn(move || {
                    use std::io::Write;
                    let _ = std::fs::File::from(fd).write_all(&png);
                });
            }
            Selection::Png(_) => {}
            Selection::X11 => {
                let handle = self.loop_handle.clone();
                if let Some(wm) = self.xwm.as_mut() {
                    if let Err(e) = wm.send_selection(target, mime_type, fd, handle) {
                        tracing::debug!("X clipboard not read: {e}");
                    }
                }
            }
        }
    }
}
impl DataDeviceHandler for Den {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
impl ClientDndGrabHandler for Den {}
impl ServerDndGrabHandler for Den {}
impl OutputHandler for Den {}
impl TabletSeatHandler for Den {}

delegate_compositor!(Den);
delegate_shm!(Den);
delegate_dmabuf!(Den);
delegate_xdg_shell!(Den);
delegate_xdg_decoration!(Den);
delegate_layer_shell!(Den);
delegate_seat!(Den);
delegate_data_device!(Den);
delegate_output!(Den);
delegate_cursor_shape!(Den);

impl smithay::wayland::fractional_scale::FractionalScaleHandler for Den {}
smithay::delegate_fractional_scale!(Den);
smithay::delegate_viewporter!(Den);

impl smithay::wayland::idle_inhibit::IdleInhibitHandler for Den {
    fn inhibit(&mut self, surface: WlSurface) {
        self.inhibitors.push(surface);
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.retain(|s| *s != surface);
    }
}
smithay::delegate_idle_inhibit!(Den);

/// The size an X11 window had before it was maximised (Wayland apps remember their own).
struct RestoreSize(std::cell::Cell<Option<smithay::utils::Size<i32, Logical>>>);

fn set_restore_size(window: &Window, size: smithay::utils::Size<i32, Logical>) {
    window.user_data().insert_if_missing(|| RestoreSize(Default::default()));
    window.user_data().get::<RestoreSize>().expect("inserted").0.set(Some(size));
}

fn with_restore_size(window: &Window) -> Option<smithay::utils::Size<i32, Logical>> {
    window.user_data().get::<RestoreSize>().and_then(|r| r.0.take())
}
