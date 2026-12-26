//! The window: connect screen, chats, nodes, radio settings and the log.

use crate::ble::{self, BleDevice, BleNote};
use crate::client::{Contact, LogDir, Phase, Session};
use crate::link::{self, Target};
use crate::protocol as p;
use crate::store::{self, MsgStatus, Saved};
use crate::theme::*;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, Layout, Margin, RichText, ScrollArea, Sense, Stroke,
    TextEdit, Ui, Vec2,
};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Chats,
    Nodes,
    Radio,
    Log,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnMode {
    Usb,
    Wifi,
    Ble,
    Demo,
}

const BANDWIDTHS: [f64; 10] = [7.8, 10.4, 15.6, 20.8, 31.25, 41.7, 62.5, 125.0, 250.0, 500.0];

/// Community presets (estimates; local meshes may differ).
const PRESETS: [(&str, f64, f64, u8, u8); 5] = [
    ("EU/UK (narrow)", 869.618, 62.5, 8, 8),
    ("EU/UK (classic long range)", 869.525, 250.0, 11, 5),
    ("USA/Canada", 910.525, 62.5, 7, 5),
    ("Australia", 915.800, 250.0, 10, 5),
    ("New Zealand", 917.375, 250.0, 11, 5),
];

/// Well-known secret of the default "Public" channel (estimate from the
/// MeshCore apps; check against your mesh).
const PUBLIC_SECRET: [u8; 16] = [
    0x8b, 0x33, 0x87, 0xe9, 0xc5, 0xcd, 0xea, 0x6a, 0xc9, 0xe5, 0xed, 0xba, 0xa1, 0x15, 0xcd, 0x72,
];

#[derive(Default)]
struct RadioForm {
    dirty: bool,
    name: String,
    lat: String,
    lon: String,
    freq: f64,
    bw: f64,
    sf: u8,
    cr: u8,
    tx: i32,
}

struct ChannelDialog {
    idx: u8,
    name: String,
    secret: String,
    editing: bool,
    error: Option<String>,
}

enum Action {
    Connect,
    Disconnect,
    RefreshPorts,
    ScanBle,
    ForgetBle,
    Select(String),
    OpenChat(String),
    SendText(String, String),
    Retry(String, u64),
    RefreshContacts,
    Advert(bool),
    SyncClock,
    Battery,
    Reboot,
    SetName(String),
    SetLocation(f64, f64),
    SetRadio(f64, f64, u8, u8, i8),
    ResetPath([u8; 32]),
    ShareContact([u8; 32]),
    RemoveContact([u8; 32]),
    SetChannel(u8, String, [u8; 16]),
    ClearHistory(String),
    SendRaw(Vec<u8>),
}

struct Shot {
    path: PathBuf,
    frames: u32,
    requested: bool,
}

pub struct Options {
    pub screenshot: Option<PathBuf>,
    pub demo: bool,
    /// connect-screen tab: usb, wifi, bluetooth or demo
    pub mode: Option<String>,
    /// start a Bluetooth scan right away (also during screenshot runs)
    pub scan: bool,
    pub page: Option<Page>,
    /// open the chat with this contact (by name) once connected
    pub chat: Option<String>,
    /// send this text in the open chat once connected (for checks)
    pub send: Option<String>,
}

pub struct MeshApp {
    saved: Saved,
    session: Option<Session>,
    page: Page,
    selected: Option<String>,
    composer: String,
    search: String,
    mode: ConnMode,
    ports: Vec<(String, String)>,
    last_error: Option<String>,
    show_info: bool,
    form: RadioForm,
    preset: usize,
    channel_dlg: Option<ChannelDialog>,
    confirm_remove: Option<[u8; 32]>,
    confirm_reboot: bool,
    log_filter: String,
    log_pushes: bool,
    raw_input: String,
    node_filter: u8,
    history_loaded: bool,
    last_save: Instant,
    shot: Option<Shot>,
    initial_page: Option<Page>,
    focus_composer: bool,
    want_chat: Option<String>,
    pending_send: Option<String>,
    ble_devices: Vec<BleDevice>,
    ble_rx: Option<Receiver<BleNote>>,
    ble_scanning: bool,
    ble_scanned: bool,
    ble_show_all: bool,
    ble_note: Option<(String, bool)>,
}

fn parse_mode(s: &str) -> Option<ConnMode> {
    match s.to_ascii_lowercase().as_str() {
        "usb" | "serial" => Some(ConnMode::Usb),
        "wifi" | "tcp" => Some(ConnMode::Wifi),
        "ble" | "bluetooth" => Some(ConnMode::Ble),
        "demo" => Some(ConnMode::Demo),
        _ => None,
    }
}

fn pin_ok(pin: &str) -> bool {
    let pin = pin.trim();
    pin.len() == 6 && pin.chars().all(|c| c.is_ascii_digit())
}

impl MeshApp {
    pub fn new(cc: &eframe::CreationContext<'_>, opts: Options) -> Self {
        apply(&cc.egui_ctx);
        let saved = store::load();
        let mode = opts
            .mode
            .as_deref()
            .and_then(parse_mode)
            .or_else(|| parse_mode(&saved.settings.transport))
            .unwrap_or(ConnMode::Usb);
        let mut app = MeshApp {
            saved,
            session: None,
            page: Page::Chats,
            selected: None,
            composer: String::new(),
            search: String::new(),
            mode,
            ports: link::list_ports(),
            last_error: None,
            show_info: true,
            form: RadioForm::default(),
            preset: 0,
            channel_dlg: None,
            confirm_remove: None,
            confirm_reboot: false,
            log_filter: String::new(),
            log_pushes: true,
            raw_input: String::new(),
            node_filter: 0,
            history_loaded: false,
            last_save: Instant::now(),
            shot: opts.screenshot.map(|path| Shot { path, frames: 0, requested: false }),
            initial_page: opts.page,
            focus_composer: false,
            want_chat: opts.chat,
            pending_send: opts.send,
            ble_devices: Vec::new(),
            ble_rx: None,
            ble_scanning: false,
            ble_scanned: false,
            ble_show_all: false,
            ble_note: None,
        };
        if app.saved.settings.serial_port.is_empty() {
            if let Some((name, _)) = app.ports.first() {
                app.saved.settings.serial_port = name.clone();
            }
        }
        if opts.demo {
            app.mode = ConnMode::Demo;
            app.connect(&cc.egui_ctx);
        } else if opts.scan {
            app.mode = ConnMode::Ble;
            app.run(Action::ScanBle, &cc.egui_ctx);
        }
        app
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let target = match self.mode {
            ConnMode::Usb => {
                if self.saved.settings.serial_port.is_empty() {
                    self.last_error = Some("Pick the radio's port first (plug it in, then press Refresh).".into());
                    return;
                }
                self.saved.settings.transport = "usb".into();
                Target::Serial { port: self.saved.settings.serial_port.clone(), baud: self.saved.settings.baud }
            }
            ConnMode::Wifi => {
                if self.saved.settings.tcp_host.trim().is_empty() {
                    self.last_error = Some("Type the radio's network address first.".into());
                    return;
                }
                self.saved.settings.transport = "wifi".into();
                Target::Tcp { host: self.saved.settings.tcp_host.trim().to_string(), port: self.saved.settings.tcp_port }
            }
            ConnMode::Ble => {
                let st = &mut self.saved.settings;
                if st.ble_id.is_empty() {
                    self.last_error = Some("Pick your radio in the list first (press Scan if it isn't there).".into());
                    return;
                }
                if !pin_ok(&st.ble_pin) {
                    self.last_error =
                        Some("The Bluetooth PIN must be 6 digits: the one on the radio's screen, or 123456.".into());
                    return;
                }
                st.ble_pin = st.ble_pin.trim().to_string();
                st.transport = "ble".into();
                Target::Ble { id: st.ble_id.clone(), name: st.ble_name.clone(), pin: st.ble_pin.clone() }
            }
            ConnMode::Demo => {
                self.saved.settings.transport = "demo".into();
                Target::Demo
            }
        };
        if self.shot.is_none() {
            let _ = store::save(&self.saved);
        }
        self.last_error = None;
        self.history_loaded = false;
        self.selected = None;
        self.form = RadioForm::default();
        self.session = Some(Session::open(target, ctx.clone()));
    }

    fn save_history(&mut self, force: bool) {
        let Some(s) = &mut self.session else { return };
        if s.is_demo() || self.shot.is_some() || !self.history_loaded {
            return;
        }
        if !(s.history_dirty && (force || self.last_save.elapsed() > Duration::from_secs(2))) {
            return;
        }
        let Some(me) = &s.me else { return };
        self.saved.history.insert(p::hex(&me.pub_key), s.convs.clone());
        s.history_dirty = false;
        self.last_save = Instant::now();
        if let Err(e) = store::save(&self.saved) {
            s.info(format!("Couldn't save chat history: {e}"));
        }
    }

    fn run(&mut self, act: Action, ctx: &egui::Context) {
        match act {
            Action::Connect => self.connect(ctx),
            Action::Disconnect => {
                self.save_history(true);
                if let Some(s) = &mut self.session {
                    s.close();
                }
                self.session = None;
            }
            Action::RefreshPorts => {
                self.ports = link::list_ports();
                if !self.ports.iter().any(|(n, _)| *n == self.saved.settings.serial_port) {
                    self.saved.settings.serial_port = self.ports.first().map(|p| p.0.clone()).unwrap_or_default();
                }
            }
            Action::ScanBle => {
                if self.ble_rx.is_none() {
                    self.ble_devices.clear();
                    self.ble_note = None;
                    self.ble_scanning = true;
                    self.ble_scanned = true;
                    self.ble_rx = Some(ble::scan(ctx.clone(), 8));
                }
            }
            Action::ForgetBle => {
                let id = self.saved.settings.ble_id.clone();
                if self.ble_rx.is_none() && !id.is_empty() {
                    self.ble_note = Some(("Forgetting the pairing …".into(), false));
                    self.ble_rx = Some(ble::forget(ctx.clone(), id));
                }
            }
            Action::Select(k) => {
                self.selected = Some(k);
                self.focus_composer = true;
            }
            Action::OpenChat(k) => {
                self.selected = Some(k);
                self.page = Page::Chats;
                self.focus_composer = true;
            }
            act => {
                let Some(s) = &mut self.session else { return };
                match act {
                    Action::SendText(conv, text) => s.send_text(&conv, &text),
                    Action::Retry(conv, id) => s.retry(&conv, id),
                    Action::RefreshContacts => s.refresh_contacts(true),
                    Action::Advert(f) => s.send_advert(f),
                    Action::SyncClock => s.sync_clock(),
                    Action::Battery => s.request_battery(),
                    Action::Reboot => s.reboot(),
                    Action::SetName(n) => s.set_name(&n),
                    Action::SetLocation(a, b) => s.set_location(a, b),
                    Action::SetRadio(f, b, sf, cr, tx) => s.set_radio(f, b, sf, cr, tx),
                    Action::ResetPath(k) => s.reset_path(k),
                    Action::ShareContact(k) => s.share_contact(k),
                    Action::RemoveContact(k) => {
                        s.remove_contact(k);
                        if self.selected.as_deref() == Some(&format!("c:{}", p::hex(&k))) {
                            self.selected = None;
                        }
                    }
                    Action::SetChannel(i, n, sec) => s.set_channel(i, &n, sec),
                    Action::ClearHistory(k) => {
                        s.convs.remove(&k);
                        s.history_dirty = true;
                    }
                    Action::SendRaw(b) => s.send_raw(b),
                    _ => {}
                }
            }
        }
    }
}

impl eframe::App for MeshApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // ---- Bluetooth scan / forget results
        let mut notes = Vec::new();
        let mut worker_gone = false;
        if let Some(rx) = &self.ble_rx {
            loop {
                match rx.try_recv() {
                    Ok(n) => notes.push(n),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        worker_gone = true;
                        break;
                    }
                }
            }
        }
        if worker_gone && notes.is_empty() {
            self.ble_rx = None;
            self.ble_scanning = false;
        }
        for n in notes {
            match n {
                BleNote::Found(d) => {
                    if let Some(x) = self.ble_devices.iter_mut().find(|x| x.id == d.id) {
                        *x = d;
                    } else {
                        // first radio found becomes the pick when nothing was chosen yet
                        if self.saved.settings.ble_id.is_empty() && d.is_radio() {
                            self.saved.settings.ble_id = d.id.clone();
                            self.saved.settings.ble_name = d.name.clone();
                        }
                        self.ble_devices.push(d);
                    }
                }
                BleNote::ScanDone(err) => {
                    self.ble_rx = None;
                    self.ble_scanning = false;
                    if let Some(e) = err {
                        self.ble_note = Some((e, true));
                    }
                }
                BleNote::Forgot(r) => {
                    self.ble_rx = None;
                    self.ble_note = Some(match r {
                        Ok(m) => (m, false),
                        Err(e) => (e, true),
                    });
                }
            }
        }

        // ---- radio events
        if let Some(s) = &mut self.session {
            s.poll();
            if let Some(why) = s.closed.clone() {
                let was_ready = s.phase == Phase::Ready;
                self.save_history(true);
                self.last_error = Some(if was_ready { format!("The radio disconnected: {why}") } else { why });
                self.session = None;
            }
        }
        if let Some(s) = &mut self.session {
            if s.phase == Phase::Ready && !self.history_loaded {
                if let Some(me) = &s.me {
                    if !s.is_demo() {
                        if let Some(h) = self.saved.history.get(&p::hex(&me.pub_key)) {
                            for (k, conv) in h {
                                let e = s.convs.entry(k.clone()).or_default();
                                let mut merged = conv.msgs.clone();
                                merged.extend(e.msgs.drain(..));
                                for m in &mut merged {
                                    if matches!(m.status, MsgStatus::Queued | MsgStatus::Sending) {
                                        m.status = MsgStatus::Failed;
                                    }
                                }
                                merged.sort_by_key(|m| m.local_ts);
                                e.msgs = merged;
                                e.unread += conv.unread;
                                if e.title.is_empty() {
                                    e.title = conv.title.clone();
                                }
                            }
                        }
                    }
                    self.history_loaded = true;
                    if let Some(pg) = self.initial_page.take() {
                        self.page = pg;
                    }
                }
            }
            if self.selected.is_none() && s.phase == Phase::Ready {
                if let Some(ch) = s.channels.first() {
                    self.selected = Some(ch.conv_key());
                }
            }
            if !self.form.dirty {
                if let Some(me) = &s.me {
                    self.form.name = me.name.clone();
                    self.form.lat = format!("{:.6}", me.lat);
                    self.form.lon = format!("{:.6}", me.lon);
                    self.form.freq = me.freq_mhz;
                    self.form.bw = me.bw_khz;
                    self.form.sf = me.sf;
                    self.form.cr = me.cr;
                    self.form.tx = me.tx_power as i32;
                }
            }
        }
        self.save_history(false);

        // ---- start-up options
        let mut acts = Vec::new();
        if let Some(s) = &self.session {
            if s.phase == Phase::Ready {
                if let Some(name) = &self.want_chat {
                    if let Some(c) = s.contacts.iter().find(|c| c.name.eq_ignore_ascii_case(name)) {
                        self.selected = Some(c.conv_key());
                        self.want_chat = None;
                    } else if s.opened_at.elapsed() > Duration::from_secs(5) {
                        self.want_chat = None;
                    }
                }
                if self.want_chat.is_none() {
                    if let (Some(sel), true) = (&self.selected, self.pending_send.is_some()) {
                        acts.push(Action::SendText(sel.clone(), self.pending_send.take().unwrap_or_default()));
                    }
                }
            }
        }

        // ---- draw
        self.top_bar(ctx, &mut acts);
        let ready = self.session.as_ref().is_some_and(|s| s.phase == Phase::Ready);
        if ready {
            match self.page {
                Page::Chats => self.chats_page(ctx, &mut acts),
                Page::Nodes => self.nodes_page(ctx, &mut acts),
                Page::Radio => self.radio_page(ctx, &mut acts),
                Page::Log => self.log_page(ctx, &mut acts),
            }
        } else if self.session.is_some() && self.page == Page::Log {
            self.log_page(ctx, &mut acts);
        } else {
            self.connect_page(ctx, &mut acts);
        }
        self.dialogs(ctx, &mut acts);
        self.toasts(ctx);
        for a in acts {
            self.run(a, ctx);
        }
        if self.page == Page::Chats {
            if let (Some(s), Some(sel)) = (&mut self.session, &self.selected) {
                if let Some(c) = s.convs.get_mut(sel) {
                    if c.unread > 0 {
                        c.unread = 0;
                        s.history_dirty = true;
                    }
                }
            }
        }

        if self.session.is_some() {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        self.screenshot(ctx);
    }
}

// ============================================================ screenshot
impl MeshApp {
    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        shot.frames += 1;
        ctx.request_repaint();
        let mut image = None;
        ctx.input(|i| {
            for e in &i.raw.events {
                if let egui::Event::Screenshot { image: img, .. } = e {
                    image = Some(img.clone());
                }
            }
        });
        if let Some(img) = image {
            let [w, h] = img.size;
            let mut rgba = Vec::with_capacity(w * h * 4);
            for c in &img.pixels {
                rgba.extend_from_slice(&c.to_srgba_unmultiplied());
            }
            if let Some(dir) = shot.path.parent() {
                if !dir.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(dir);
                }
            }
            match image::save_buffer(&shot.path, &rgba, w as u32, h as u32, image::ColorType::Rgba8) {
                Ok(()) => println!("saved screenshot {} ({w}x{h})", shot.path.display()),
                Err(e) => eprintln!("couldn't save screenshot: {e}"),
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if shot.frames >= 120 && !shot.requested {
            shot.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        if shot.frames > 1200 {
            eprintln!("screenshot never arrived");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

// ============================================================ top bar
impl MeshApp {
    fn top_bar(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        egui::TopBottomPanel::top("top")
            .exact_height(56.0)
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(16, 0)).stroke(Stroke::new(1.0_f32,BORDER)))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    // brand mark
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                    let c = r.center();
                    ui.painter().circle_filled(c, 15.0, ACCENT_DIM);
                    for (rad, w) in [(10.0_f32, 2.0_f32), (5.5, 2.0)] {
                        ui.painter().circle_stroke(c, rad, Stroke::new(w, ACCENT));
                    }
                    ui.painter().circle_filled(c, 2.2, ACCENT);
                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.add_space(9.0);
                        ui.label(RichText::new("Mesh Desk").size(17.0).strong());
                        ui.label(RichText::new("MeshCore LoRa companion").size(11.0).color(WEAK));
                    });
                    ui.add_space(24.0);
                    let ready = self.session.as_ref().is_some_and(|s| s.phase == Phase::Ready);
                    let unread: u32 = self.session.as_ref().map(|s| s.convs.values().map(|c| c.unread).sum()).unwrap_or(0);
                    for (pg, label) in [(Page::Chats, "Chats"), (Page::Nodes, "Nodes"), (Page::Radio, "Radio"), (Page::Log, "Log")] {
                        let enabled = ready || (pg == Page::Log && self.session.is_some());
                        let badge = if pg == Page::Chats && unread > 0 { Some(unread) } else { None };
                        if nav_tab(ui, label, self.page == pg && enabled, enabled, badge).clicked() {
                            self.page = pg;
                        }
                    }
                    let right = Vec2::new(ui.available_width(), 30.0);
                    ui.allocate_ui_with_layout(right, Layout::right_to_left(Align::Center), |ui| {
                        match &self.session {
                            None => {
                                pill(ui, "Not connected", WEAK, CARD2);
                            }
                            Some(s) => {
                                if plain_button(ui, "Disconnect").clicked() {
                                    acts.push(Action::Disconnect);
                                }
                                ui.add_space(4.0);
                                if let Some(mv) = s.battery_mv {
                                    let v = mv as f32 / 1000.0;
                                    let col = if v < 3.5 { BAD } else if v < 3.7 { WARN } else { ACCENT };
                                    let pct = (((v - 3.3) / (4.2 - 3.3)) * 100.0).clamp(0.0, 100.0);
                                    pill(ui, &format!("Battery {v:.2} V · {pct:.0}%"), col, CARD2);
                                }
                                let (txt, col) = match s.phase {
                                    Phase::Opening => ("Opening…".to_string(), WARN),
                                    Phase::Handshake => ("Talking to radio…".to_string(), WARN),
                                    Phase::Ready => (s.target.describe(), ACCENT),
                                };
                                egui::Frame::new()
                                    .fill(CARD2)
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(10, 4))
                                    .show(ui, |ui| {
                                        // right-to-left: added from the right edge inwards
                                        if let Some(me) = &s.me {
                                            ui.label(RichText::new(&me.name).size(12.5).strong());
                                            ui.label(RichText::new("·").size(12.5).color(WEAK));
                                        }
                                        ui.label(RichText::new(txt).size(12.5));
                                        status_dot(ui, col);
                                    });
                            }
                        }
                    });
                });
            });
    }
}

fn nav_tab(ui: &mut Ui, text: &str, selected: bool, enabled: bool, badge: Option<u32>) -> egui::Response {
    let font = FontId::proportional(14.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font.clone(), TEXT);
    let extra = if badge.is_some() { 26.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 28.0 + extra, 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let col = if !enabled {
        WEAK.gamma_multiply(0.5)
    } else if selected || resp.hovered() {
        TEXT
    } else {
        WEAK
    };
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(8), CARD2);
        let line = egui::Rect::from_min_size(egui::pos2(rect.left() + 12.0, rect.bottom() - 3.0), Vec2::new(rect.width() - 24.0, 3.0));
        ui.painter().rect_filled(line, CornerRadius::same(2), ACCENT);
    } else if resp.hovered() && enabled {
        ui.painter().rect_filled(rect, CornerRadius::same(8), CARD);
    }
    ui.painter().text(egui::pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, text, font, col);
    if let Some(n) = badge {
        let c = egui::pos2(rect.right() - 20.0, rect.center().y);
        ui.painter().circle_filled(c, 9.0, ACCENT);
        ui.painter().text(c, Align2::CENTER_CENTER, n.min(99).to_string(), FontId::proportional(11.0), Color32::from_rgb(8, 30, 24));
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

// ============================================================ connect page
impl MeshApp {
    fn connect_page(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(24))).show(ctx, |ui| {
            let connecting = self.session.is_some();
            ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.add_space((ui.available_height() * 0.06).max(8.0));
                let width = 880.0_f32.min(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Connect your LoRa radio").size(28.0).strong());
                    ui.label(
                        RichText::new("Talk to the mesh through an ESP32 running MeshCore companion firmware.")
                            .size(15.0)
                            .color(WEAK),
                    );
                    ui.add_space(20.0);
                });
                ui.horizontal_top(|ui| {
                    let side = (ui.available_width() - width).max(0.0) / 2.0;
                    ui.add_space(side);
                    let left_w = (width * 0.56).max(360.0).min(width);
                    ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        card().show(ui, |ui| {
                            ui.set_width(left_w - 34.0);
                            caps(ui, "How is it connected?");
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let tile_w = (ui.available_width() - 3.0 * ui.spacing().item_spacing.x) / 4.0;
                                for (m, title, sub) in [
                                    (ConnMode::Usb, "USB cable", "Serial port"),
                                    (ConnMode::Wifi, "WiFi", "TCP, port 5000"),
                                    (ConnMode::Ble, "Bluetooth", "Pair with PIN"),
                                    (ConnMode::Demo, "Demo radio", "No hardware"),
                                ] {
                                    if mode_tile(ui, title, sub, self.mode == m, tile_w).clicked() {
                                        self.mode = m;
                                    }
                                }
                            });
                            if self.mode == ConnMode::Ble && !self.ble_scanned && self.shot.is_none() && !connecting {
                                acts.push(Action::ScanBle);
                                self.ble_scanned = true;
                            }
                            ui.add_space(12.0);
                            match self.mode {
                                ConnMode::Usb => {
                                    caps(ui, "Port");
                                    ui.horizontal(|ui| {
                                        let current = self
                                            .ports
                                            .iter()
                                            .find(|(n, _)| *n == self.saved.settings.serial_port)
                                            .map(|(_, l)| l.clone())
                                            .unwrap_or_else(|| {
                                                if self.saved.settings.serial_port.is_empty() {
                                                    "No ports found".into()
                                                } else {
                                                    self.saved.settings.serial_port.clone()
                                                }
                                            });
                                        egui::ComboBox::from_id_salt("port")
                                            .width(left_w - 160.0)
                                            .selected_text(current)
                                            .show_ui(ui, |ui| {
                                                for (name, label) in &self.ports {
                                                    ui.selectable_value(&mut self.saved.settings.serial_port, name.clone(), label);
                                                }
                                            });
                                        if plain_button(ui, "Refresh").clicked() {
                                            acts.push(Action::RefreshPorts);
                                        }
                                    });
                                    ui.add_space(6.0);
                                    caps(ui, "Speed");
                                    egui::ComboBox::from_id_salt("baud")
                                        .selected_text(format!("{} baud", self.saved.settings.baud))
                                        .show_ui(ui, |ui| {
                                            for b in [115200u32, 57600, 230400, 460800, 921600, 9600] {
                                                ui.selectable_value(&mut self.saved.settings.baud, b, format!("{b} baud"));
                                            }
                                        });
                                }
                                ConnMode::Wifi => {
                                    caps(ui, "Radio address");
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            TextEdit::singleline(&mut self.saved.settings.tcp_host)
                                                .hint_text("192.168.1.50")
                                                .desired_width(left_w - 150.0),
                                        );
                                        ui.label(RichText::new("port").color(WEAK));
                                        ui.add(egui::DragValue::new(&mut self.saved.settings.tcp_port).range(1..=65535));
                                    });
                                    ui.label(
                                        RichText::new("Needs the WiFi companion firmware, on the same network as this PC.")
                                            .size(12.0)
                                            .color(WEAK),
                                    );
                                }
                                ConnMode::Ble => self.ble_section(ui, connecting, acts),
                                ConnMode::Demo => {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Try the app with a pretend radio: a few nodes, two channels and some chatter. Nothing is sent over the air.",
                                            )
                                            .color(WEAK),
                                        )
                                        .wrap(),
                                    );
                                }
                            }
                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                let label = if connecting { "Connecting…" } else { "Connect" };
                                if accent_button(ui, &format!("  {label}  "), !connecting).clicked() {
                                    acts.push(Action::Connect);
                                }
                                if connecting {
                                    ui.spinner();
                                    if plain_button(ui, "Cancel").clicked() {
                                        acts.push(Action::Disconnect);
                                    }
                                }
                            });
                            if let Some(st) = self.session.as_ref().and_then(|s| s.status.clone()) {
                                ui.add_space(4.0);
                                ui.label(RichText::new(st).size(12.5).color(WEAK));
                            }
                            if let Some(e) = &self.last_error {
                                ui.add_space(8.0);
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(52, 30, 34))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(egui::Label::new(RichText::new(e).color(Color32::from_rgb(255, 170, 170))).wrap());
                                    });
                            }
                        });
                    });
                    ui.add_space(16.0);
                    let right_w = (width - left_w - 16.0).max(200.0);
                    ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        card().fill(PANEL).show(ui, |ui| {
                            ui.set_width(right_w - 34.0);
                            caps(ui, "Getting started");
                            ui.add_space(4.0);
                            for (n, t) in [
                                ("1", "Flash MeshCore \"Companion\" firmware (USB, WiFi or Bluetooth) onto your ESP32 LoRa board."),
                                ("2", "Plug it in with a data USB cable, join it to your WiFi, or turn on Bluetooth on this PC."),
                                ("3", "Pick it here and press Connect. Your contacts and channels load from the radio."),
                            ] {
                                ui.horizontal_top(|ui| {
                                    avatar(ui, 24.0, n, ACCENT_DIM);
                                    ui.add(egui::Label::new(RichText::new(t).color(TEXT)).wrap());
                                });
                                ui.add_space(4.0);
                            }
                            ui.add_space(8.0);
                            caps(ui, "What you can do");
                            for t in [
                                "Chat privately with other nodes",
                                "Talk on group channels",
                                "See which nodes and repeaters are around",
                                "Change name, location and LoRa settings",
                                "Watch the raw radio traffic",
                            ] {
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                    ui.painter().circle_filled(r.center(), 3.0, ACCENT);
                                    ui.label(RichText::new(t).color(WEAK));
                                });
                            }
                        });
                    });
                });
            });
        });
    }
}

fn mode_tile(ui: &mut Ui, title: &str, sub: &str, selected: bool, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w.max(90.0), 58.0), Sense::click());
    let fill = if selected { ACCENT_DIM } else if resp.hovered() { CARD2 } else { PANEL };
    let stroke = if selected { Stroke::new(1.5_f32,ACCENT) } else { Stroke::new(1.0_f32,BORDER) };
    ui.painter().rect(rect, CornerRadius::same(10), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().text(rect.left_top() + Vec2::new(12.0, 12.0), Align2::LEFT_TOP, title, FontId::proportional(14.5), TEXT);
    ui.painter().text(rect.left_top() + Vec2::new(12.0, 33.0), Align2::LEFT_TOP, sub, FontId::proportional(12.0), if selected { TEXT } else { WEAK });
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl MeshApp {
    /// Bluetooth part of the connect card: nearby radios, PIN, forget pairing.
    fn ble_section(&mut self, ui: &mut Ui, connecting: bool, acts: &mut Vec<Action>) {
        let busy = self.ble_rx.is_some();
        ui.horizontal(|ui| {
            caps(ui, "Nearby radios");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.ble_scanning {
                    ui.label(RichText::new("Scanning …").size(12.0).color(WEAK));
                    ui.spinner();
                } else if ui
                    .add_enabled(!busy && !connecting, egui::Button::new(if self.ble_scanned { "Scan again" } else { "Scan" }))
                    .clicked()
                {
                    acts.push(Action::ScanBle);
                }
                ui.checkbox(&mut self.ble_show_all, RichText::new("Show all devices").size(12.0).color(WEAK));
            });
        });

        // radios first, strongest signal first; keep the saved pick visible
        let mut list: Vec<BleDevice> =
            self.ble_devices.iter().filter(|d| self.ble_show_all || d.is_radio()).cloned().collect();
        let st = &self.saved.settings;
        if !st.ble_id.is_empty() && !list.iter().any(|d| d.id == st.ble_id) {
            list.insert(0, BleDevice { id: st.ble_id.clone(), name: st.ble_name.clone(), rssi: None, uart: true });
        }
        list.sort_by(|a, b| {
            b.is_radio().cmp(&a.is_radio()).then(b.rssi.unwrap_or(-200).cmp(&a.rssi.unwrap_or(-200)))
        });
        let hidden = self.ble_devices.len() - self.ble_devices.iter().filter(|d| d.is_radio()).count();

        let mut pick: Option<BleDevice> = None;
        egui::Frame::new()
            .fill(PANEL)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical().id_salt("ble_list").max_height(178.0).auto_shrink([false, true]).show(ui, |ui| {
                    if list.is_empty() {
                        let msg = if self.ble_scanning {
                            "Looking for radios …"
                        } else if !self.ble_scanned {
                            "Press Scan to look for radios nearby."
                        } else {
                            "No radios found. Switch the radio on, keep it close, and make sure no phone is connected to it."
                        };
                        ui.add_space(10.0);
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Label::new(RichText::new(msg).color(WEAK)).wrap());
                        });
                        ui.add_space(10.0);
                    }
                    for d in &list {
                        let selected = d.id == self.saved.settings.ble_id;
                        if ble_row(ui, d, selected, !connecting).clicked() {
                            pick = Some(d.clone());
                        }
                    }
                });
            });
        if let Some(d) = pick {
            self.saved.settings.ble_id = d.id;
            self.saved.settings.ble_name = d.name;
            self.ble_note = None;
        }
        if !self.ble_show_all && hidden > 0 {
            ui.label(
                RichText::new(format!("{hidden} other Bluetooth device(s) hidden")).size(11.5).color(WEAK),
            );
        }

        ui.add_space(8.0);
        caps(ui, "Bluetooth PIN");
        ui.horizontal(|ui| {
            let ok = pin_ok(&self.saved.settings.ble_pin);
            ui.add_enabled(
                !connecting,
                TextEdit::singleline(&mut self.saved.settings.ble_pin)
                    .char_limit(6)
                    .desired_width(84.0)
                    .font(FontId::monospace(15.0))
                    .text_color(if ok { TEXT } else { WARN }),
            );
            ui.add(
                egui::Label::new(
                    RichText::new("The number on the radio's screen; radios without a screen use 123456.")
                        .size(12.0)
                        .color(WEAK),
                )
                .wrap(),
            );
        });
        if cfg!(windows) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let can = !busy && !connecting && !self.saved.settings.ble_id.is_empty();
                if ui
                    .add_enabled(can, egui::Button::new("Forget pairing"))
                    .on_hover_text("Use this if the radio was re-flashed or its PIN changed")
                    .clicked()
                {
                    acts.push(Action::ForgetBle);
                }
                ui.label(RichText::new("This PC pairs with the radio the first time you connect.").size(12.0).color(WEAK));
            });
        }
        if let Some((msg, bad)) = &self.ble_note {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(RichText::new(msg).size(12.5).color(if *bad { WARN } else { ACCENT })).wrap(),
            );
        }
    }
}

fn ble_row(ui: &mut Ui, d: &BleDevice, selected: bool, enabled: bool) -> egui::Response {
    let w = ui.available_width();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 44.0), sense);
    let painter = ui.painter();
    let fill = if selected {
        ACCENT_DIM
    } else if resp.hovered() && enabled {
        CARD2
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, CornerRadius::same(6), fill);
    if selected {
        painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, ACCENT), egui::StrokeKind::Inside);
    }
    let name = if d.name.trim().is_empty() { "(no name)" } else { d.name.as_str() };
    let x = rect.left() + 12.0;
    painter.text(egui::pos2(x, rect.top() + 7.0), Align2::LEFT_TOP, name, FontId::proportional(14.0), TEXT);
    let mut sub = d.id.clone();
    if d.is_radio() {
        sub.push_str("  ·  MeshCore radio");
    }
    if d.rssi.is_none() {
        sub.push_str("  ·  last used");
    }
    painter.text(
        egui::pos2(x, rect.top() + 26.0),
        Align2::LEFT_TOP,
        sub,
        FontId::proportional(11.5),
        if selected { TEXT } else { WEAK },
    );
    // signal bars
    if let Some(rssi) = d.rssi {
        let level = match rssi {
            r if r >= -60 => 4,
            r if r >= -72 => 3,
            r if r >= -84 => 2,
            r if r >= -94 => 1,
            _ => 0,
        };
        let right = rect.right() - 12.0;
        painter.text(
            egui::pos2(right, rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{rssi} dBm"),
            FontId::proportional(11.5),
            WEAK,
        );
        let base = egui::pos2(right - 62.0, rect.center().y + 7.0);
        for i in 0..4 {
            let h = 4.0 + i as f32 * 3.5;
            let r = egui::Rect::from_min_max(
                egui::pos2(base.x + i as f32 * 6.0, base.y - h),
                egui::pos2(base.x + i as f32 * 6.0 + 4.0, base.y),
            );
            painter.rect_filled(r, CornerRadius::same(1), if i < level { ACCENT } else { BORDER });
        }
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

// ============================================================ chats page
struct Row {
    key: String,
    title: String,
    preview: String,
    time: u32,
    unread: u32,
    badge: String,
    color: Color32,
}

impl MeshApp {
    fn chats_page(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(s) = self.session.as_ref() else { return };
        let q = self.search.to_lowercase();
        let preview = |key: &str| -> (String, u32, u32) {
            match s.convs.get(key) {
                Some(c) => {
                    let last = c.msgs.last();
                    (
                        last.map(|m| {
                            if m.outgoing {
                                format!("You: {}", m.text)
                            } else if key.starts_with("ch:") {
                                format!("{}: {}", m.sender, m.text)
                            } else {
                                m.text.clone()
                            }
                        })
                        .unwrap_or_default(),
                        last.map(|m| m.local_ts).unwrap_or(0),
                        c.unread,
                    )
                }
                None => (String::new(), 0, 0),
            }
        };
        let mut channel_rows: Vec<Row> = s
            .channels
            .iter()
            .filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q))
            .map(|c| {
                let (pv, t, u) = preview(&c.conv_key());
                Row {
                    key: c.conv_key(),
                    title: if c.name.is_empty() { format!("Channel {}", c.idx) } else { c.name.clone() },
                    preview: if pv.is_empty() { "No messages yet".into() } else { pv },
                    time: t,
                    unread: u,
                    badge: "#".into(),
                    color: color_for(&[c.idx, 7]),
                }
            })
            .collect();
        channel_rows.sort_by_key(|r| r.key.clone());
        let mut direct_rows: Vec<Row> = s
            .contacts
            .iter()
            .filter(|c| c.kind == p::ADV_TYPE_CHAT || c.kind == p::ADV_TYPE_ROOM || s.convs.contains_key(&c.conv_key()))
            .filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q))
            .map(|c| {
                let (pv, t, u) = preview(&c.conv_key());
                Row {
                    key: c.conv_key(),
                    title: c.name.clone(),
                    preview: if pv.is_empty() { format!("{} · heard {}", p::kind_name(c.kind), ago(c.last_heard())) } else { pv },
                    time: t.max(c.last_heard()),
                    unread: u,
                    badge: initials(&c.name),
                    color: color_for(&c.key),
                }
            })
            .collect();
        // conversations with nodes the radio no longer lists
        for (k, conv) in &s.convs {
            if k.starts_with("c:") && !s.contacts.iter().any(|c| &c.conv_key() == k) {
                let title = if conv.title.is_empty() { "Unknown node".to_string() } else { conv.title.clone() };
                if q.is_empty() || title.to_lowercase().contains(&q) {
                    let (pv, t, u) = preview(k);
                    direct_rows.push(Row { key: k.clone(), badge: initials(&title), title, preview: pv, time: t, unread: u, color: WEAK });
                }
            }
        }
        direct_rows.sort_by(|a, b| b.time.cmp(&a.time).then(a.title.cmp(&b.title)));

        egui::SidePanel::left("convs")
            .resizable(true)
            .default_width(300.0)
            .width_range(240.0..=420.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(8, 10)))
            .show(ctx, |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("Search chats and nodes")
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 7)),
                );
                ui.add_space(6.0);
                ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        caps(ui, "Channels");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(egui::Button::new(RichText::new("+ Add").size(12.0)).small())
                                .on_hover_text("Add or join a channel")
                                .clicked()
                            {
                                let used: Vec<u8> = s.channels.iter().map(|c| c.idx).collect();
                                let max = s.device.as_ref().map(|d| d.max_channels).filter(|&m| m > 0).unwrap_or(8);
                                let idx = (0..max).find(|i| !used.contains(i)).unwrap_or(max.saturating_sub(1));
                                self.channel_dlg = Some(ChannelDialog { idx, name: String::new(), secret: String::new(), editing: false, error: None });
                            }
                        });
                    });
                    if channel_rows.is_empty() {
                        ui.label(RichText::new("   No channels on this radio").color(WEAK).size(12.5));
                    }
                    for r in &channel_rows {
                        if conv_row(ui, r, self.selected.as_deref() == Some(&r.key)).clicked() {
                            acts.push(Action::Select(r.key.clone()));
                        }
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        caps(ui, "Direct messages");
                    });
                    if direct_rows.is_empty() {
                        ui.label(RichText::new("   No contacts yet. Send an advert so others can find you.").color(WEAK).size(12.5));
                    }
                    for r in &direct_rows {
                        if conv_row(ui, r, self.selected.as_deref() == Some(&r.key)).clicked() {
                            acts.push(Action::Select(r.key.clone()));
                        }
                    }
                });
            });

        let sel = self.selected.clone();
        let contact = sel
            .as_deref()
            .and_then(|k| k.strip_prefix("c:"))
            .and_then(p::parse_hex)
            .and_then(|k| {
                let k: [u8; 32] = k.try_into().ok()?;
                s.contact(&k).cloned()
            });
        let channel = sel
            .as_deref()
            .and_then(|k| k.strip_prefix("ch:"))
            .and_then(|i| i.parse::<u8>().ok())
            .and_then(|i| s.channels.iter().find(|c| c.idx == i).cloned());

        if self.show_info && (contact.is_some() || channel.is_some()) {
            egui::SidePanel::right("info")
                .resizable(false)
                .exact_width(280.0)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::same(14)))
                .show(ctx, |ui| {
                    ScrollArea::vertical().show(ui, |ui| {
                        if let Some(c) = &contact {
                            contact_info(ui, c, acts, &mut self.confirm_remove);
                        } else if let Some(ch) = &channel {
                            ui.vertical_centered(|ui| {
                                avatar(ui, 64.0, "#", color_for(&[ch.idx, 7]));
                                ui.add_space(6.0);
                                ui.label(RichText::new(&ch.name).size(18.0).strong());
                                ui.label(RichText::new(format!("Channel slot {}", ch.idx)).color(WEAK));
                            });
                            ui.add_space(12.0);
                            caps(ui, "Secret key");
                            ui.add(egui::Label::new(RichText::new(p::hex(&ch.secret)).monospace().color(TEXT)).wrap());
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Anyone with this key can read and write the channel. Share it only with people you trust.")
                                        .size(12.0)
                                        .color(WEAK),
                                )
                                .wrap(),
                            );
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if plain_button(ui, "Copy key").clicked() {
                                    ui.ctx().copy_text(p::hex(&ch.secret));
                                }
                                if plain_button(ui, "Edit").clicked() {
                                    self.channel_dlg = Some(ChannelDialog {
                                        idx: ch.idx,
                                        name: ch.name.clone(),
                                        secret: p::hex(&ch.secret),
                                        editing: true,
                                        error: None,
                                    });
                                }
                            });
                            ui.add_space(10.0);
                            if plain_button(ui, "Clear chat history").clicked() {
                                acts.push(Action::ClearHistory(ch.conv_key()));
                            }
                            if danger_button(ui, "Remove channel").clicked() {
                                acts.push(Action::SetChannel(ch.idx, String::new(), [0u8; 16]));
                                self.selected = None;
                            }
                        }
                    });
                });
        }

        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG)).show(ctx, |ui| {
            let Some(key) = sel else {
                ui.centered_and_justified(|ui| {
                    ui.label(RichText::new("Pick a channel or a contact to start chatting").color(WEAK).size(16.0));
                });
                return;
            };
            let conv = s.convs.get(&key);
            let (title, subtitle, color, badge) = if let Some(c) = &contact {
                (
                    c.name.clone(),
                    format!("{} · {} · heard {}", p::kind_name(c.kind), c.path_text(), ago(c.last_heard())),
                    color_for(&c.key),
                    initials(&c.name),
                )
            } else if let Some(ch) = &channel {
                (ch.name.clone(), format!("Group channel · slot {}", ch.idx), color_for(&[ch.idx, 7]), "#".to_string())
            } else {
                let t = conv.map(|c| c.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Unknown node".into());
                (t.clone(), "Not in the radio's contact list".to_string(), WEAK, initials(&t))
            };
            // header
            egui::TopBottomPanel::top("conv_head")
                .exact_height(60.0)
                .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(18, 0)).stroke(Stroke::new(1.0_f32,BORDER)))
                .show_inside(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        avatar(ui, 38.0, &badge, color);
                        ui.vertical(|ui| {
                            ui.add_space(10.0);
                            ui.label(RichText::new(&title).size(16.0).strong());
                            ui.label(RichText::new(&subtitle).size(12.0).color(WEAK));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let t = if self.show_info { "Hide details" } else { "Details" };
                            if plain_button(ui, t).clicked() {
                                self.show_info = !self.show_info;
                            }
                        });
                    });
                });
            // composer
            let can_send = channel.is_some() || contact.is_some();
            egui::TopBottomPanel::bottom("composer")
                .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(18, 12)).stroke(Stroke::new(1.0_f32,BORDER)))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        let used = self.composer.len();
                        let w = ui.available_width() - 150.0;
                        let hint = if can_send { format!("Message {title}") } else { "This node isn't in the radio's contacts".into() };
                        let resp = ui.add_enabled(
                            can_send,
                            TextEdit::singleline(&mut self.composer)
                                .hint_text(hint)
                                .desired_width(w)
                                .char_limit(p::MAX_TEXT_BYTES)
                                .margin(Margin::symmetric(12, 9)),
                        );
                        if self.focus_composer && can_send && self.shot.is_none() {
                            resp.request_focus();
                            self.focus_composer = false;
                        }
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        let col = if used > p::MAX_TEXT_BYTES - 20 { WARN } else { WEAK };
                        ui.label(RichText::new(format!("{used}/{}", p::MAX_TEXT_BYTES)).size(11.5).color(col));
                        let send = accent_button(ui, "Send", can_send && !self.composer.trim().is_empty()).clicked();
                        if (send || enter) && can_send && !self.composer.trim().is_empty() {
                            acts.push(Action::SendText(key.clone(), std::mem::take(&mut self.composer)));
                            self.focus_composer = true;
                        }
                    });
                });
            // messages
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(18, 8)))
                .show_inside(ui, |ui| {
                    let Some(conv) = conv.filter(|c| !c.msgs.is_empty()) else {
                        ui.centered_and_justified(|ui| {
                            ui.label(RichText::new("No messages yet. Say hello!").color(WEAK).size(15.0));
                        });
                        return;
                    };
                    let is_channel = key.starts_with("ch:");
                    ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
                        ui.add_space(6.0);
                        let mut last_day = String::new();
                        let mut prev_sender: Option<(bool, String)> = None;
                        for m in conv.msgs.iter() {
                            let day = day_label(m.local_ts);
                            if day != last_day {
                                ui.add_space(6.0);
                                ui.vertical_centered(|ui| {
                                    pill(ui, &day, WEAK, CARD);
                                });
                                ui.add_space(4.0);
                                last_day = day;
                                prev_sender = None;
                            }
                            let grouped = prev_sender.as_ref() == Some(&(m.outgoing, m.sender.clone()));
                            prev_sender = Some((m.outgoing, m.sender.clone()));
                            if !grouped {
                                ui.add_space(4.0);
                            }
                            message_bubble(ui, m, is_channel, grouped, &key, acts);
                        }
                        ui.add_space(8.0);
                    });
                });
        });
    }
}

fn conv_row(ui: &mut Ui, r: &Row, selected: bool) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 56.0), Sense::click());
    let bg = if selected {
        CARD2
    } else if resp.hovered() {
        CARD
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect.shrink2(Vec2::new(2.0, 1.0)), CornerRadius::same(10), bg);
    if selected {
        let bar = egui::Rect::from_min_size(rect.left_top() + Vec2::new(2.0, 14.0), Vec2::new(3.0, 28.0));
        ui.painter().rect_filled(bar, CornerRadius::same(2), ACCENT);
    }
    paint_avatar(ui, egui::pos2(rect.left() + 30.0, rect.center().y), 18.0, &r.badge, r.color);
    let tx = rect.left() + 58.0;
    let right_w = 64.0;
    let time = if r.time > 0 { short_time(r.time) } else { String::new() };
    paint_elided(ui, egui::pos2(tx, rect.top() + 10.0), &r.title, FontId::proportional(14.5), TEXT, w - 58.0 - right_w);
    paint_elided(
        ui,
        egui::pos2(tx, rect.top() + 31.0),
        &r.preview,
        FontId::proportional(12.5),
        if r.unread > 0 { TEXT } else { WEAK },
        w - 58.0 - 40.0,
    );
    ui.painter().text(egui::pos2(rect.right() - 10.0, rect.top() + 12.0), Align2::RIGHT_TOP, time, FontId::proportional(11.0), WEAK);
    if r.unread > 0 {
        let c = egui::pos2(rect.right() - 20.0, rect.top() + 38.0);
        ui.painter().circle_filled(c, 9.5, ACCENT);
        ui.painter().text(c, Align2::CENTER_CENTER, r.unread.min(99).to_string(), FontId::proportional(11.0), Color32::from_rgb(8, 30, 24));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn short_time(ts: u32) -> String {
    if day_label(ts) == "Today" {
        local_time(ts, "%H:%M")
    } else {
        local_time(ts, "%d %b")
    }
}

fn message_bubble(
    ui: &mut Ui,
    m: &crate::store::ChatMsg,
    is_channel: bool,
    grouped: bool,
    conv: &str,
    acts: &mut Vec<Action>,
) {
    let max_w = (ui.available_width() * 0.66).clamp(220.0, 620.0);
    let layout = if m.outgoing { Layout::right_to_left(Align::Min) } else { Layout::left_to_right(Align::Min) };
    ui.with_layout(layout, |ui| {
        if !m.outgoing && is_channel {
            if grouped {
                ui.add_space(30.0);
            } else {
                avatar(ui, 30.0, &initials(&m.sender), color_for(m.sender.as_bytes()));
            }
        }
        let fill = if m.outgoing { OWN_BUBBLE } else { OTHER_BUBBLE };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius {
                nw: 14,
                ne: 14,
                sw: if m.outgoing { 14 } else { 4 },
                se: if m.outgoing { 4 } else { 14 },
            })
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                // own messages hug the right edge, others the left
                let inner = if m.outgoing { Align::Max } else { Align::Min };
                ui.with_layout(Layout::top_down(inner), |ui| {
                    if !m.outgoing && is_channel && !grouped {
                        ui.label(RichText::new(&m.sender).size(12.5).strong().color(color_for(m.sender.as_bytes())));
                    }
                    ui.add(egui::Label::new(RichText::new(&m.text).size(14.5).color(TEXT)).wrap());
                    {
                        let mut meta = local_time(m.local_ts, "%H:%M");
                        if !m.outgoing {
                            match m.hops {
                                Some(0) => meta.push_str(" · flood, 0 hops"),
                                Some(1) => meta.push_str(" · 1 hop"),
                                Some(h) => meta.push_str(&format!(" · {h} hops")),
                                None => meta.push_str(" · direct"),
                            }
                            if let Some(snr) = m.snr {
                                meta.push_str(&format!(" · SNR {snr:.1} dB"));
                            }
                        }
                        let fmt = |color: Color32| egui::TextFormat { font_id: FontId::proportional(11.0), color, ..Default::default() };
                        let mut job = egui::text::LayoutJob::default();
                        job.append(&meta, 0.0, fmt(WEAK));
                        if !m.outgoing {
                            ui.label(job);
                        } else {
                            let (txt, col, tip) = match m.status {
                                MsgStatus::Queued => ("waiting".to_string(), WEAK, "Waiting for the radio".to_string()),
                                MsgStatus::Sending => ("sending…".to_string(), WEAK, "Handing it to the radio".to_string()),
                                MsgStatus::Sent if is_channel => (
                                    "sent".to_string(),
                                    ACCENT,
                                    "Sent to the channel (channels have no delivery receipts)".to_string(),
                                ),
                                MsgStatus::Sent => (
                                    if m.attempt > 0 { format!("sent · try {}", m.attempt + 1) } else { "sent".to_string() },
                                    WEAK,
                                    if m.flood { "Sent by flood, waiting for a receipt".into() } else { "Sent, waiting for a receipt".into() },
                                ),
                                MsgStatus::Delivered => (
                                    "delivered".to_string(),
                                    ACCENT,
                                    m.rtt_ms.map(|r| format!("Receipt came back after {:.1} s", r as f32 / 1000.0)).unwrap_or_default(),
                                ),
                                MsgStatus::Failed => ("not delivered".to_string(), BAD, "No receipt came back".to_string()),
                                MsgStatus::Received => (String::new(), WEAK, String::new()),
                            };
                            job.append(&txt, 8.0, fmt(col));
                            let r = ui.label(job);
                            if !tip.is_empty() {
                                r.on_hover_text(tip);
                            }
                            if m.status == MsgStatus::Failed && ui.add(egui::Button::new(RichText::new("Retry").size(11.0)).small()).clicked() {
                                acts.push(Action::Retry(conv.to_string(), m.id));
                            }
                        }
                    }
                });
            });
    });
    ui.add_space(2.0);
}

fn contact_info(ui: &mut Ui, c: &Contact, acts: &mut Vec<Action>, confirm: &mut Option<[u8; 32]>) {
    ui.vertical_centered(|ui| {
        avatar(ui, 64.0, &initials(&c.name), color_for(&c.key));
        ui.add_space(6.0);
        ui.label(RichText::new(&c.name).size(18.0).strong());
        pill(ui, p::kind_name(c.kind), TEXT, CARD2);
    });
    ui.add_space(12.0);
    kv(ui, "Route", c.path_text());
    kv(ui, "Last heard", ago(c.last_heard()));
    if c.lat != 0.0 || c.lon != 0.0 {
        kv(ui, "Location", format!("{:.4}, {:.4}", c.lat, c.lon));
    } else {
        kv(ui, "Location", "not shared");
    }
    ui.add_space(8.0);
    caps(ui, "Public key");
    ui.add(egui::Label::new(RichText::new(p::hex(&c.key)).monospace().size(11.5).color(TEXT)).wrap());
    if ui.add(egui::Button::new(RichText::new("Copy key").size(12.0)).small()).clicked() {
        ui.ctx().copy_text(p::hex(&c.key));
    }
    ui.add_space(12.0);
    caps(ui, "Actions");
    ui.add_space(2.0);
    if plain_button(ui, "Reset route")
        .on_hover_text("Forget the saved path; the next message floods and finds a new one")
        .clicked()
    {
        acts.push(Action::ResetPath(c.key));
    }
    if plain_button(ui, "Share with nodes in range").clicked() {
        acts.push(Action::ShareContact(c.key));
    }
    if plain_button(ui, "Clear chat history").clicked() {
        acts.push(Action::ClearHistory(c.conv_key()));
    }
    if *confirm == Some(c.key) {
        ui.label(RichText::new("Remove this contact from the radio?").color(WARN));
        ui.horizontal(|ui| {
            if danger_button(ui, "Yes, remove").clicked() {
                acts.push(Action::RemoveContact(c.key));
                *confirm = None;
            }
            if plain_button(ui, "Keep").clicked() {
                *confirm = None;
            }
        });
    } else if danger_button(ui, "Remove contact").clicked() {
        *confirm = Some(c.key);
    }
}

// ============================================================ nodes page
impl MeshApp {
    fn nodes_page(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(s) = self.session.as_ref() else { return };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(20))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Nodes").size(22.0).strong());
                ui.label(RichText::new(format!("{} known to the radio", s.contacts.len())).color(WEAK));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if accent_button(ui, "Advert to whole mesh", true).on_hover_text("Flood an advert so every node can find you").clicked() {
                        acts.push(Action::Advert(true));
                    }
                    if plain_button(ui, "Advert nearby").on_hover_text("Zero-hop advert, only nodes in direct range").clicked() {
                        acts.push(Action::Advert(false));
                    }
                    if plain_button(ui, "Refresh").clicked() {
                        acts.push(Action::RefreshContacts);
                    }
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut self.search).hint_text("Search by name").desired_width(260.0).margin(Margin::symmetric(10, 6)));
                for (k, label) in [
                    (0u8, "All"),
                    (p::ADV_TYPE_CHAT, "Companions"),
                    (p::ADV_TYPE_REPEATER, "Repeaters"),
                    (p::ADV_TYPE_ROOM, "Rooms"),
                    (p::ADV_TYPE_SENSOR, "Sensors"),
                ] {
                    let n = s.contacts.iter().filter(|c| k == 0 || c.kind == k).count();
                    if ui.selectable_label(self.node_filter == k, format!("{label} ({n})")).clicked() {
                        self.node_filter = k;
                    }
                }
            });
            ui.add_space(10.0);
            let q = self.search.to_lowercase();
            let mut list: Vec<&Contact> = s
                .contacts
                .iter()
                .filter(|c| self.node_filter == 0 || c.kind == self.node_filter)
                .filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q))
                .collect();
            list.sort_by(|a, b| b.last_heard().cmp(&a.last_heard()));
            card().inner_margin(Margin::same(6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // fixed columns: avatar, name, type, route, last heard, location, actions
                let widths = [48.0_f32, 210.0, 130.0, 150.0, 110.0, 170.0];
                let row = |ui: &mut Ui, h: f32, stripe: bool| -> Vec<egui::Rect> {
                    let w = ui.available_width();
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                    if stripe {
                        ui.painter().rect_filled(rect, CornerRadius::same(8), Color32::from_rgb(31, 37, 48));
                    }
                    let mut x = rect.left() + 8.0;
                    let mut cols = Vec::new();
                    for cw in widths {
                        cols.push(egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(x + cw, rect.bottom())));
                        x += cw + 8.0;
                    }
                    cols.push(egui::Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(rect.right() - 8.0, rect.bottom())));
                    cols
                };
                let cell = |ui: &mut Ui, r: egui::Rect| ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)));
                let head = row(ui, 30.0, false);
                for (i, h) in ["", "Name", "Type", "Route", "Last heard", "Location", ""].iter().enumerate() {
                    cell(ui, head[i]).label(RichText::new(*h).size(12.0).color(WEAK).strong());
                }
                ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    for (n, c) in list.iter().enumerate() {
                        let cols = row(ui, 52.0, n % 2 == 0);
                        avatar(&mut cell(ui, cols[0]), 30.0, &initials(&c.name), color_for(&c.key));
                        {
                            let mut u = ui.new_child(egui::UiBuilder::new().max_rect(cols[1].shrink2(Vec2::new(0.0, 8.0))).layout(Layout::top_down(Align::Min)));
                            u.add(egui::Label::new(RichText::new(&c.name).strong()).truncate());
                            u.label(RichText::new(p::hex(&c.key[..6])).monospace().size(11.0).color(WEAK));
                        }
                        let kc = match c.kind {
                            p::ADV_TYPE_REPEATER => BLUE,
                            p::ADV_TYPE_ROOM => Color32::from_rgb(180, 130, 240),
                            p::ADV_TYPE_SENSOR => WARN,
                            _ => ACCENT,
                        };
                        pill(&mut cell(ui, cols[2]), p::kind_name(c.kind), kc, CARD2);
                        cell(ui, cols[3]).label(c.path_text());
                        cell(ui, cols[4]).label(ago(c.last_heard()));
                        let loc = if c.lat != 0.0 || c.lon != 0.0 { format!("{:.4}, {:.4}", c.lat, c.lon) } else { "-".into() };
                        cell(ui, cols[5]).label(RichText::new(loc).color(WEAK));
                        let mut u = cell(ui, cols[6]);
                        if (c.kind == p::ADV_TYPE_CHAT || c.kind == p::ADV_TYPE_ROOM)
                            && u.add(egui::Button::new(RichText::new("Message").size(12.0)).small()).clicked()
                        {
                            acts.push(Action::OpenChat(c.conv_key()));
                        }
                        if u.add(egui::Button::new(RichText::new("Reset route").size(12.0)).small()).clicked() {
                            acts.push(Action::ResetPath(c.key));
                        }
                        if self.confirm_remove == Some(c.key) {
                            if u.add(egui::Button::new(RichText::new("Confirm remove").size(12.0).color(BAD)).small()).clicked() {
                                acts.push(Action::RemoveContact(c.key));
                                self.confirm_remove = None;
                            }
                        } else if u.add(egui::Button::new(RichText::new("Remove").size(12.0)).small()).clicked() {
                            self.confirm_remove = Some(c.key);
                        }
                    }
                    if list.is_empty() {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("No nodes match. Send an advert and wait for others to answer.").color(WEAK));
                        });
                        ui.add_space(20.0);
                    }
                });
            });
        });
    }
}

// ============================================================ radio page
impl MeshApp {
    fn radio_page(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(20))).show(ctx, |ui| {
            let Some(s) = self.session.as_ref() else { return };
            let Some(me) = s.me.clone() else { return };
            ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.label(RichText::new("Radio").size(22.0).strong());
                ui.label(RichText::new("Settings are stored on the ESP32 itself.").color(WEAK));
                ui.add_space(12.0);
                let total = ui.available_width();
                let colw = ((total - 16.0) / 2.0).max(300.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(Vec2::new(colw, 0.0), Layout::top_down(Align::Min), |ui| {
                        // ---- identity
                        card().show(ui, |ui| {
                            ui.set_width(colw - 34.0);
                            section_title(ui, "This node");
                            ui.horizontal(|ui| {
                                avatar(ui, 46.0, &initials(&me.name), color_for(&me.pub_key));
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&me.name).size(16.0).strong());
                                    ui.label(
                                        RichText::new(format!("{} · key {}…", p::kind_name(me.adv_type), p::hex(&me.pub_key[..8])))
                                            .color(WEAK)
                                            .size(12.0),
                                    );
                                });
                            });
                            ui.add_space(8.0);
                            caps(ui, "Name others see");
                            ui.horizontal(|ui| {
                                if ui.add(TextEdit::singleline(&mut self.form.name).char_limit(31).desired_width(colw - 150.0)).changed() {
                                    self.form.dirty = true;
                                }
                                if plain_button(ui, "Save name").clicked() && !self.form.name.trim().is_empty() {
                                    acts.push(Action::SetName(self.form.name.trim().to_string()));
                                    self.form.dirty = false;
                                }
                            });
                            ui.add_space(6.0);
                            caps(ui, "Location shared in adverts (latitude, longitude)");
                            ui.horizontal(|ui| {
                                let w = (colw - 170.0) / 2.0;
                                if ui.add(TextEdit::singleline(&mut self.form.lat).desired_width(w)).changed() {
                                    self.form.dirty = true;
                                }
                                if ui.add(TextEdit::singleline(&mut self.form.lon).desired_width(w)).changed() {
                                    self.form.dirty = true;
                                }
                                if plain_button(ui, "Save").clicked() {
                                    match (self.form.lat.trim().parse::<f64>(), self.form.lon.trim().parse::<f64>()) {
                                        (Ok(a), Ok(b)) if (-90.0..=90.0).contains(&a) && (-180.0..=180.0).contains(&b) => {
                                            acts.push(Action::SetLocation(a, b));
                                            self.form.dirty = false;
                                        }
                                        _ => self.last_error = Some("Location needs two numbers, like 47.6097 and -122.3331".into()),
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            caps(ui, "Public key");
                            ui.add(egui::Label::new(RichText::new(p::hex(&me.pub_key)).monospace().size(11.5)).wrap());
                            if ui.add(egui::Button::new(RichText::new("Copy key").size(12.0)).small()).clicked() {
                                ui.ctx().copy_text(p::hex(&me.pub_key));
                            }
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if accent_button(ui, "Advert to whole mesh", true).clicked() {
                                    acts.push(Action::Advert(true));
                                }
                                if plain_button(ui, "Advert nearby").clicked() {
                                    acts.push(Action::Advert(false));
                                }
                            });
                        });
                        ui.add_space(14.0);
                        // ---- device
                        card().show(ui, |ui| {
                            ui.set_width(colw - 34.0);
                            section_title(ui, "Device");
                            if let Some(d) = &s.device {
                                kv(ui, "Board", if d.manufacturer.is_empty() { "-".to_string() } else { d.manufacturer.clone() });
                                kv(
                                    ui,
                                    "Firmware",
                                    format!("{} (protocol v{})", if d.version.is_empty() { "?" } else { d.version.trim() }, d.firmware_ver),
                                );
                                kv(ui, "Built", d.build_date.clone());
                                kv(ui, "Capacity", format!("{} contacts · {} channels", d.max_contacts, d.max_channels));
                            } else {
                                kv(ui, "Firmware", "older firmware (no device query)");
                            }
                            if let Some(mv) = s.battery_mv {
                                kv(ui, "Battery", format!("{:.2} V", mv as f32 / 1000.0));
                            }
                            if let Some((used, total)) = s.storage {
                                if total > 0 {
                                    kv(ui, "Storage", format!("{used} of {total} KB used"));
                                }
                            }
                            if let Some((t, at)) = s.device_time {
                                let now = t + at.elapsed().as_secs() as u32;
                                let drift = now as i64 - p::now_unix() as i64;
                                let d = if drift.abs() < 3 { "in sync".to_string() } else { format!("{drift:+} s off") };
                                kv(ui, "Radio clock", format!("{} ({d})", local_time(now, "%Y-%m-%d %H:%M:%S")));
                            }
                            if let Some((snr, rssi, at)) = s.last_rx {
                                kv(ui, "Last packet", format!("RSSI {rssi} dBm · SNR {snr:.1} dB · {}", ago(at)));
                            }
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                if plain_button(ui, "Sync clock").clicked() {
                                    acts.push(Action::SyncClock);
                                }
                                if plain_button(ui, "Read battery").clicked() {
                                    acts.push(Action::Battery);
                                }
                                if self.confirm_reboot {
                                    if danger_button(ui, "Confirm reboot").clicked() {
                                        acts.push(Action::Reboot);
                                        self.confirm_reboot = false;
                                    }
                                    if plain_button(ui, "Cancel").clicked() {
                                        self.confirm_reboot = false;
                                    }
                                } else if danger_button(ui, "Reboot radio").clicked() {
                                    self.confirm_reboot = true;
                                }
                            });
                        });
                    });
                    ui.add_space(16.0);
                    ui.allocate_ui_with_layout(Vec2::new(colw, 0.0), Layout::top_down(Align::Min), |ui| {
                        // ---- LoRa
                        card().show(ui, |ui| {
                            ui.set_width(colw - 34.0);
                            section_title(ui, "LoRa settings");
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Every node in your mesh must use the same frequency, bandwidth, spreading factor and coding rate.")
                                        .size(12.5)
                                        .color(WEAK),
                                )
                                .wrap(),
                            );
                            ui.add_space(8.0);
                            caps(ui, "Preset");
                            ui.horizontal(|ui| {
                                egui::ComboBox::from_id_salt("preset")
                                    .width(colw - 150.0)
                                    .selected_text(PRESETS[self.preset].0)
                                    .show_ui(ui, |ui| {
                                        for (i, pr) in PRESETS.iter().enumerate() {
                                            ui.selectable_value(
                                                &mut self.preset,
                                                i,
                                                format!("{}  ({:.3} MHz, {} kHz, SF{}, CR{})", pr.0, pr.1, pr.2, pr.3, pr.4),
                                            );
                                        }
                                    });
                                if plain_button(ui, "Use").clicked() {
                                    let pr = PRESETS[self.preset];
                                    self.form.freq = pr.1;
                                    self.form.bw = pr.2;
                                    self.form.sf = pr.3;
                                    self.form.cr = pr.4;
                                    self.form.dirty = true;
                                }
                            });
                            ui.add_space(8.0);
                            egui::Grid::new("lora").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                                ui.label(RichText::new("Frequency").color(WEAK));
                                if ui
                                    .add(egui::DragValue::new(&mut self.form.freq).speed(0.005).range(150.0..=2500.0).fixed_decimals(3).suffix(" MHz"))
                                    .changed()
                                {
                                    self.form.dirty = true;
                                }
                                ui.end_row();
                                ui.label(RichText::new("Bandwidth").color(WEAK));
                                egui::ComboBox::from_id_salt("bw").selected_text(format!("{} kHz", self.form.bw)).show_ui(ui, |ui| {
                                    for b in BANDWIDTHS {
                                        if ui.selectable_value(&mut self.form.bw, b, format!("{b} kHz")).changed() {
                                            self.form.dirty = true;
                                        }
                                    }
                                });
                                ui.end_row();
                                ui.label(RichText::new("Spreading factor").color(WEAK));
                                egui::ComboBox::from_id_salt("sf").selected_text(format!("SF{}", self.form.sf)).show_ui(ui, |ui| {
                                    for v in 5u8..=12 {
                                        if ui.selectable_value(&mut self.form.sf, v, format!("SF{v}")).changed() {
                                            self.form.dirty = true;
                                        }
                                    }
                                });
                                ui.end_row();
                                ui.label(RichText::new("Coding rate").color(WEAK));
                                egui::ComboBox::from_id_salt("cr").selected_text(format!("4/{}", self.form.cr)).show_ui(ui, |ui| {
                                    for v in 5u8..=8 {
                                        if ui.selectable_value(&mut self.form.cr, v, format!("4/{v}")).changed() {
                                            self.form.dirty = true;
                                        }
                                    }
                                });
                                ui.end_row();
                                ui.label(RichText::new("Transmit power").color(WEAK));
                                let max = me.max_tx_power.max(1) as i32;
                                if ui.add(egui::Slider::new(&mut self.form.tx, -9..=max).suffix(" dBm")).changed() {
                                    self.form.dirty = true;
                                }
                                ui.end_row();
                            });
                            ui.add_space(6.0);
                            ui.label(RichText::new(airtime_hint(self.form.bw, self.form.sf)).size(12.0).color(WEAK));
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                if accent_button(ui, "Apply to radio", self.form.dirty).clicked() {
                                    acts.push(Action::SetRadio(self.form.freq, self.form.bw, self.form.sf, self.form.cr, self.form.tx as i8));
                                    self.form.dirty = false;
                                }
                                if self.form.dirty && plain_button(ui, "Undo changes").clicked() {
                                    self.form.dirty = false;
                                }
                            });
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!(
                                    "Now on the radio: {:.3} MHz · {} kHz · SF{} · CR 4/{} · {} dBm",
                                    me.freq_mhz, me.bw_khz, me.sf, me.cr, me.tx_power
                                ))
                                .size(12.0)
                                .color(WEAK),
                            );
                        });
                        ui.add_space(14.0);
                        card().show(ui, |ui| {
                            ui.set_width(colw - 34.0);
                            section_title(ui, "Activity");
                            kv(ui, "Packets heard", s.rx_count.to_string());
                            let msgs: usize = s.convs.values().map(|c| c.msgs.len()).sum();
                            kv(ui, "Messages", msgs.to_string());
                            kv(ui, "Channels", s.channels.len().to_string());
                            kv(ui, "Contacts", s.contacts.len().to_string());
                        });
                    });
                });
            });
        });
    }
}

fn airtime_hint(bw_khz: f64, sf: u8) -> String {
    // LoRa symbol time = 2^SF / BW
    let sym_ms = 2f64.powi(sf as i32) / bw_khz.max(1.0);
    let speed = if sym_ms < 2.0 {
        "faster, shorter range"
    } else if sym_ms < 8.0 {
        "balanced speed and range"
    } else {
        "slower, longer range"
    };
    format!("Symbol time about {sym_ms:.1} ms: {speed}.")
}

// ============================================================ log page
impl MeshApp {
    fn log_page(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let Some(s) = self.session.as_ref() else { return };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::same(20))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Log").size(22.0).strong());
                ui.label(RichText::new("Every frame between this app and the radio").color(WEAK));
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut self.log_filter).hint_text("Filter").desired_width(220.0).margin(Margin::symmetric(10, 6)));
                ui.checkbox(&mut self.log_pushes, "Show radio pushes");
                ui.add_space(10.0);
                if let Some((snr, rssi, at)) = s.last_rx {
                    pill(ui, &format!("Last RX: RSSI {rssi} dBm, SNR {snr:.1} dB, {}", ago(at)), TEXT, CARD2);
                }
                pill(ui, &format!("Packets heard: {}", s.rx_count), TEXT, CARD2);
            });
            ui.add_space(8.0);
            egui::TopBottomPanel::bottom("raw")
                .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(0, 10)))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Send raw frame (hex)").color(WEAK));
                        ui.add(
                            TextEdit::singleline(&mut self.raw_input)
                                .hint_text("e.g. 14  (battery)")
                                .font(egui::TextStyle::Monospace)
                                .desired_width(320.0),
                        );
                        if plain_button(ui, "Send").clicked() {
                            match p::parse_hex(&self.raw_input) {
                                Some(b) if !b.is_empty() => {
                                    acts.push(Action::SendRaw(b));
                                    self.raw_input.clear();
                                }
                                _ => self.last_error = Some("Raw frames are hex bytes, like 14 or 07 01".into()),
                            }
                        }
                    });
                });
            card().inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(ui.available_height());
                let f = self.log_filter.to_lowercase();
                ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false; 2]).show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 16.0;
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for l in s.log.iter() {
                        if !self.log_pushes && l.dir == LogDir::In && l.name.starts_with("PUSH") {
                            continue;
                        }
                        if !f.is_empty() && !l.name.to_lowercase().contains(&f) && !l.detail.to_lowercase().contains(&f) {
                            continue;
                        }
                        let (arrow, col) = match l.dir {
                            LogDir::Out => ("->", BLUE),
                            LogDir::In => ("<-", ACCENT),
                            LogDir::Info => (" *", WEAK),
                            LogDir::Error => (" !", BAD),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&l.time).monospace().color(WEAK));
                            ui.label(RichText::new(arrow).monospace().color(col));
                            ui.allocate_ui_with_layout(Vec2::new(170.0, 16.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.set_min_width(170.0);
                                ui.label(RichText::new(&l.name).monospace().color(col));
                            });
                            ui.add(
                                egui::Label::new(RichText::new(&l.detail).monospace().color(if l.dir == LogDir::Info { TEXT } else { WEAK }))
                                    .truncate(),
                            );
                        });
                    }
                });
            });
        });
    }
}

// ============================================================ dialogs + toasts
impl MeshApp {
    fn dialogs(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let mut close = false;
        let max = self
            .session
            .as_ref()
            .and_then(|s| s.device.as_ref())
            .map(|d| d.max_channels)
            .filter(|&m| m > 0)
            .unwrap_or(8);
        if let Some(d) = &mut self.channel_dlg {
            let mut open = true;
            egui::Window::new(if d.editing { "Edit channel" } else { "Add a channel" })
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(420.0)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new("Everyone on a channel shares its name and secret key.").color(WEAK));
                    ui.add_space(8.0);
                    egui::Grid::new("chdlg").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                        ui.label("Slot");
                        ui.add_enabled(!d.editing, egui::DragValue::new(&mut d.idx).range(0..=max.saturating_sub(1)));
                        ui.end_row();
                        ui.label("Name");
                        ui.add(TextEdit::singleline(&mut d.name).hint_text("Hiking Club").char_limit(31).desired_width(300.0));
                        ui.end_row();
                        ui.label("Secret key");
                        ui.add(
                            TextEdit::singleline(&mut d.secret)
                                .hint_text("32 hex characters")
                                .font(egui::TextStyle::Monospace)
                                .desired_width(300.0),
                        );
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        if ui.button("New random key").clicked() {
                            let mut k = [0u8; 16];
                            if getrandom::fill(&mut k).is_ok() {
                                d.secret = p::hex(&k);
                            }
                        }
                        if ui
                            .button("Public channel")
                            .on_hover_text("The shared default channel (key is an estimate, check with your mesh)")
                            .clicked()
                        {
                            d.name = "Public".into();
                            d.secret = p::hex(&PUBLIC_SECRET);
                        }
                    });
                    if let Some(e) = &d.error {
                        ui.label(RichText::new(e).color(BAD));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if accent_button(ui, "Save to radio", true).clicked() {
                            let key = p::parse_hex(&d.secret).and_then(|v| <[u8; 16]>::try_from(v).ok());
                            if d.name.trim().is_empty() {
                                d.error = Some("Give the channel a name.".into());
                            } else if let Some(k) = key {
                                acts.push(Action::SetChannel(d.idx, d.name.trim().to_string(), k));
                                acts.push(Action::Select(format!("ch:{}", d.idx)));
                                close = true;
                            } else {
                                d.error = Some("The key must be exactly 32 hex characters (0-9, a-f).".into());
                            }
                        }
                        if plain_button(ui, "Cancel").clicked() {
                            close = true;
                        }
                    });
                });
            if !open {
                close = true;
            }
        }
        if close {
            self.channel_dlg = None;
        }
    }

    fn toasts(&mut self, ctx: &egui::Context) {
        let mut items: Vec<(String, bool)> = Vec::new();
        if let Some(s) = &mut self.session {
            // problems noticed while connected show briefly, like the radio's own notes
            if let Some(e) = self.last_error.take() {
                s.toasts.push((e, false, Instant::now()));
            }
            items.extend(s.toasts.iter().map(|t| (t.0.clone(), t.1)));
        }
        if items.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, [-18.0, -90.0])
            .interactable(false)
            .show(ctx, |ui| {
                ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                    for (t, good) in items.iter().rev().take(4) {
                        egui::Frame::new()
                            .fill(if *good { Color32::from_rgb(22, 60, 50) } else { Color32::from_rgb(70, 32, 36) })
                            .stroke(Stroke::new(1.0_f32,if *good { ACCENT_DIM } else { Color32::from_rgb(110, 50, 54) }))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(14, 9))
                            .show(ui, |ui| {
                                ui.label(RichText::new(t).color(TEXT));
                            });
                    }
                });
            });
    }
}
