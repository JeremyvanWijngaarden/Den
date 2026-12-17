//! Compositor state and the Wayland protocol handlers.

use std::{
    ffi::OsString,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
};

use smithay::{
    delegate_compositor, delegate_data_device, delegate_dmabuf, delegate_layer_shell, delegate_output, delegate_seat,
    delegate_shm, delegate_xdg_decoration, delegate_xdg_shell,
    desktop::{
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output, LayerSurface, PopupKind,
        PopupManager, Space, Window, WindowSurfaceType,
    },
    input::{pointer::CursorImageStatus, Seat, SeatHandler, SeatState},
    output::Output,
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, LoopSignal, Mode, PostAction},
        wayland_protocols::xdg::{decoration::zv1::server::zxdg_toplevel_decoration_v1, shell::server::xdg_toplevel},
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_output::WlOutput, wl_seat, wl_surface::WlSurface},
            Client, Display, DisplayHandle, Resource,
        },
    },
    backend::allocator::dmabuf::Dmabuf,
    utils::{Logical, Point, Serial, SERIAL_COUNTER},
    wayland::{
        buffer::BufferHandler,
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        compositor::{get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler, CompositorState},
        output::{OutputHandler, OutputManagerState},
        selection::{
            data_device::{set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler},
            SelectionHandler,
        },
        shell::{
            wlr_layer::{Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState},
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

pub const WORKSPACES: usize = 4;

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
    /// Windows on other workspaces, with their workspace and position.
    pub hidden: Vec<(Window, usize, Point<i32, Logical>)>,
    pub ipc: crate::ipc::Ipc,

    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    // Kept alive so their globals stay advertised.
    pub _xdg_decoration_state: XdgDecorationState,
    pub layer_shell_state: WlrLayerShellState,
    pub shm_state: ShmState,
    pub _output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub dmabuf_state: DmabufState,
}

impl Den {
    pub fn new(event_loop: &mut EventLoop<Self>, display: Display<Self>) -> Self {
        let dh = display.handle();
        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        seat.add_keyboard(Default::default(), 200, 25).expect("keyboard");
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
                Ok(PostAction::Continue)
            })
            .expect("display source");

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
            ipc: Default::default(),
            compositor_state: CompositorState::new::<Self>(&dh),
            xdg_shell_state: XdgShellState::new::<Self>(&dh),
            _xdg_decoration_state: XdgDecorationState::new::<Self>(&dh),
            layer_shell_state: WlrLayerShellState::new::<Self>(&dh),
            shm_state: ShmState::new::<Self>(&dh, vec![]),
            _output_manager_state: OutputManagerState::new_with_xdg_output::<Self>(&dh),
            seat_state,
            data_device_state: DataDeviceState::new::<Self>(&dh),
            dmabuf_state: DmabufState::new(),
            display_handle: dh,
        }
    }

    pub fn output(&self) -> Output {
        self.space.outputs().next().expect("an output").clone()
    }

    /// The window (on any workspace) whose toplevel is `surface`.
    pub fn window_for(&self, surface: &WlSurface) -> Option<Window> {
        let is = |w: &Window| w.toplevel().is_some_and(|t| t.wl_surface() == surface);
        self.space.elements().find(|w| is(w)).or_else(|| self.hidden.iter().map(|(w, ..)| w).find(|w| is(w))).cloned()
    }

    /// Starts a client on our sockets; the thread reaps it when it exits.
    pub fn spawn(&self, cmd: &str) {
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(cmd).env("WAYLAND_DISPLAY", &self.socket_name);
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
        match cmd {
            den_ipc::Command::Focus(id) => self.activate(id),
            den_ipc::Command::Workspace(n) => self.switch_workspace(n),
        }
    }

    /// Hides the current workspace's windows and shows workspace `n`'s, keeping their stacking.
    pub fn switch_workspace(&mut self, n: usize) {
        if n == self.workspace || n >= WORKSPACES {
            return;
        }
        for w in self.space.elements().cloned().collect::<Vec<_>>() {
            let loc = self.space.element_location(&w).unwrap_or_default();
            self.space.unmap_elem(&w);
            self.hidden.push((w, self.workspace, loc));
        }
        self.workspace = n;
        let (show, keep) = std::mem::take(&mut self.hidden).into_iter().partition::<Vec<_>, _>(|(_, ws, _)| *ws == n);
        self.hidden = keep;
        for (w, _, loc) in show {
            self.space.map_element(w, loc, false);
        }
        let top = self.space.elements().last().cloned();
        self.focus(top.as_ref());
    }

    pub fn move_to_workspace(&mut self, window: &Window, n: usize) {
        if n == self.workspace || n >= WORKSPACES {
            return;
        }
        let loc = self.space.element_location(window).unwrap_or_default();
        self.space.unmap_elem(window);
        self.hidden.push((window.clone(), n, loc));
        let top = self.space.elements().last().cloned();
        self.focus(top.as_ref());
    }

    /// Brings a window forward by id, switching to its workspace first.
    pub fn activate(&mut self, id: u32) {
        let hidden_on = self.hidden.iter().find(|(w, ..)| window_id(w) == id).map(|(_, ws, _)| *ws);
        if let Some(ws) = hidden_on {
            self.switch_workspace(ws);
        }
        let window = self.space.elements().find(|w| window_id(w) == id).cloned();
        if let Some(w) = window {
            self.focus(Some(&w));
        }
    }

    /// Topmost surface under `pos`: overlay/top layers, then windows, then bottom/background layers.
    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        let output = self.space.outputs().next()?;
        let map = layer_map_for_output(output);
        let layer_hit = |layer: Layer| {
            let l = map.layer_under(layer, pos)?;
            let loc = map.layer_geometry(l)?.loc;
            l.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL).map(|(s, p)| (s, (p + loc).to_f64()))
        };
        layer_hit(Layer::Overlay)
            .or_else(|| layer_hit(Layer::Top))
            .or_else(|| {
                let (w, loc) = self.space.element_under(pos)?;
                w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL).map(|(s, p)| (s, (p + loc).to_f64()))
            })
            .or_else(|| layer_hit(Layer::Bottom))
            .or_else(|| layer_hit(Layer::Background))
    }

    /// The layer surface owning `surface`, if any (for keyboard focus on click).
    pub fn layer_for(&self, surface: &WlSurface) -> Option<LayerSurface> {
        let map = layer_map_for_output(self.space.outputs().next()?);
        map.layer_for_surface(surface, WindowSurfaceType::ALL).cloned()
    }

    pub fn focus(&mut self, window: Option<&Window>) {
        let serial = SERIAL_COUNTER.next_serial();
        if let Some(w) = window {
            self.space.raise_element(w, true);
        }
        for w in self.space.elements() {
            w.set_activated(Some(w) == window);
            w.toplevel().expect("wayland window").send_pending_configure();
        }
        let surface = window.and_then(|w| w.toplevel()).map(|t| t.wl_surface().clone());
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(self, surface, serial);
    }

    pub fn toggle_maximize(&mut self, window: &Window) {
        let toplevel = window.toplevel().expect("wayland window").clone();
        let zone = layer_map_for_output(&self.output()).non_exclusive_zone();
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
        let Some(output_geo) = self.space.output_geometry(&self.output()) else { return };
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
            }
        }

        // Initial configures for new toplevels and popups.
        if let Some(window) = self.window_for(surface) {
            let sent = with_states(surface, |s| {
                s.data_map.get::<XdgToplevelSurfaceData>().expect("toplevel data").lock().unwrap().initial_configure_sent
            });
            if !sent {
                window.toplevel().expect("wayland window").send_configure();
            }
        }
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            if !popup.is_initial_configure_sent() {
                let _ = popup.send_configure();
            }
        }

        // Layer surfaces: re-arrange and send their first configure.
        let output = self.output();
        let mut map = layer_map_for_output(&output);
        if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).cloned() {
            let sent = with_states(surface, |s| {
                s.data_map.get::<LayerSurfaceData>().expect("layer data").lock().unwrap().initial_configure_sent
            });
            map.arrange();
            if !sent {
                layer.layer_surface().send_configure();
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
        // Cascade new windows inside the area the bar and other layers leave free.
        let zone = layer_map_for_output(&self.output()).non_exclusive_zone();
        let step = (self.space.elements().count() % 8) as i32 * 40;
        let loc = (zone.loc.x + 80 + step, zone.loc.y + 40 + TITLE_H + step);
        let window = Window::new_wayland_window(surface);
        self.space.map_element(window.clone(), loc, true);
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

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.toggle_maximize(&window);
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.toggle_maximize(&window);
        }
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {}
}

/// Den draws its own title bars, so we ask every client that supports it for server-side decorations.
impl XdgDecorationHandler for Den {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        request_ssd(&toplevel);
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: zxdg_toplevel_decoration_v1::Mode) {
        request_ssd(&toplevel);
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
        let output = self.output();
        let mut map = layer_map_for_output(&output);
        let layer = map.layers().find(|l| l.layer_surface() == &surface).cloned();
        if let Some(layer) = layer {
            map.unmap_layer(&layer);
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

    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: CursorImageStatus) {}

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.display_handle.get_client(s.id()).ok());
        set_data_device_focus(&self.display_handle, seat, client);
    }
}

impl SelectionHandler for Den {
    type SelectionUserData = ();
}
impl DataDeviceHandler for Den {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
impl ClientDndGrabHandler for Den {}
impl ServerDndGrabHandler for Den {}
impl OutputHandler for Den {}

delegate_compositor!(Den);
delegate_shm!(Den);
delegate_dmabuf!(Den);
delegate_xdg_shell!(Den);
delegate_xdg_decoration!(Den);
delegate_layer_shell!(Den);
delegate_seat!(Den);
delegate_data_device!(Den);
delegate_output!(Den);
