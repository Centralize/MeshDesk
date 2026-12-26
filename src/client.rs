//! The session with one radio: handshake, command queue, contacts, channels,
//! conversations and delivery tracking.

use crate::link::{Link, LinkEvent, Target};
use crate::protocol::{self as p, Frame};
use crate::store::{ChatMsg, Conversation, MsgStatus};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

pub const APP_NAME: &str = "MeshDesk";
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Handshake,
    Ready,
}

#[derive(Clone, Debug)]
pub struct Contact {
    pub key: [u8; 32],
    pub kind: u8,
    pub out_path_len: i8,
    pub name: String,
    pub last_advert: u32,
    pub lat: f64,
    pub lon: f64,
    pub lastmod: u32,
    /// our clock when we last heard of it (advert push)
    pub heard_local: u32,
}

impl Contact {
    pub fn conv_key(&self) -> String {
        format!("c:{}", p::hex(&self.key))
    }
    pub fn path_text(&self) -> String {
        match self.out_path_len {
            x if x < 0 => "Flood (no path yet)".into(),
            0 => "Direct (in range)".into(),
            1 => "1 hop".into(),
            n => format!("{n} hops"),
        }
    }
    pub fn last_heard(&self) -> u32 {
        self.last_advert.max(self.heard_local)
    }
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub idx: u8,
    pub name: String,
    pub secret: [u8; 16],
}

impl Channel {
    pub fn conv_key(&self) -> String {
        format!("ch:{}", self.idx)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogDir {
    Out,
    In,
    Info,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub time: String,
    pub dir: LogDir,
    pub name: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
enum Tag {
    None,
    Msg { conv: String, id: u64 },
    Contacts(u32),
    Note(&'static str),
}

struct Pending {
    payload: Vec<u8>,
    tag: Tag,
}

struct InFlight {
    code: u8,
    tag: Tag,
    since: Instant,
}

struct AckWait {
    ack: u32,
    conv: String,
    id: u64,
    deadline: Instant,
}

pub struct Session {
    pub target: Target,
    link: Link,
    pub phase: Phase,
    pub device: Option<p::DeviceInfo>,
    pub me: Option<p::SelfInfo>,
    pub contacts: Vec<Contact>,
    pub channels: Vec<Channel>,
    pub convs: HashMap<String, Conversation>,
    pub battery_mv: Option<u16>,
    pub storage: Option<(u32, u32)>,
    pub device_time: Option<(u32, Instant)>,
    pub last_rx: Option<(f32, i8, u32)>,
    pub rx_count: u32,
    pub log: VecDeque<LogLine>,
    pub toasts: Vec<(String, bool, Instant)>,
    pub closed: Option<String>,
    /// latest progress note while connecting
    pub status: Option<String>,
    queue: VecDeque<Pending>,
    in_flight: Option<InFlight>,
    acks: Vec<AckWait>,
    contacts_since: u32,
    pending_contacts: Vec<Contact>,
    sync_queued: bool,
    next_battery: Instant,
    pub history_dirty: bool,
    pub opened_at: Instant,
    next_id: u64,
}

/// A message's slot in a conversation, by id.
fn find_msg<'a>(convs: &'a mut HashMap<String, Conversation>, conv: &str, id: u64) -> Option<&'a mut ChatMsg> {
    convs.get_mut(conv)?.msgs.iter_mut().find(|m| m.id == id)
}

fn clock() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

impl Session {
    pub fn open(target: Target, ctx: eframe::egui::Context) -> Session {
        let link = Link::open(target.clone(), ctx);
        let mut s = Session {
            target,
            link,
            phase: Phase::Opening,
            device: None,
            me: None,
            contacts: Vec::new(),
            channels: Vec::new(),
            convs: HashMap::new(),
            battery_mv: None,
            storage: None,
            device_time: None,
            last_rx: None,
            rx_count: 0,
            log: VecDeque::new(),
            toasts: Vec::new(),
            closed: None,
            status: None,
            queue: VecDeque::new(),
            in_flight: None,
            acks: Vec::new(),
            contacts_since: 0,
            pending_contacts: Vec::new(),
            sync_queued: false,
            next_battery: Instant::now() + Duration::from_secs(60),
            history_dirty: false,
            opened_at: Instant::now(),
            next_id: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_micros() as u64)
                .unwrap_or(1),
        };
        s.info(format!("Opening {}", s.target.describe()));
        s
    }

    pub fn is_demo(&self) -> bool {
        self.target == Target::Demo
    }

    pub fn close(&mut self) {
        self.link.close();
    }

    // ------------------------------------------------------------- logging

    fn push_log(&mut self, dir: LogDir, name: String, detail: String) {
        self.log.push_back(LogLine { time: clock(), dir, name, detail });
        while self.log.len() > 800 {
            self.log.pop_front();
        }
    }

    pub fn info(&mut self, text: String) {
        self.push_log(LogDir::Info, "info".into(), text);
    }

    fn toast(&mut self, text: impl Into<String>, good: bool) {
        let t = text.into();
        if !good {
            self.push_log(LogDir::Error, "error".into(), t.clone());
        }
        self.toasts.push((t, good, Instant::now()));
    }

    // ------------------------------------------------------------- commands

    fn enqueue(&mut self, payload: Vec<u8>, tag: Tag) {
        self.queue.push_back(Pending { payload, tag });
        self.pump();
    }

    fn pump(&mut self) {
        if self.in_flight.is_some() || self.phase == Phase::Opening {
            return;
        }
        if let Some(next) = self.queue.pop_front() {
            let code = next.payload[0];
            self.push_log(
                LogDir::Out,
                p::code_name(code, true).into(),
                p::hex_spaced(&next.payload),
            );
            if let Tag::Msg { conv, id } = &next.tag {
                if let Some(m) = find_msg(&mut self.convs, conv, *id) {
                    m.status = MsgStatus::Sending;
                }
            }
            self.link.send(next.payload);
            self.in_flight = Some(InFlight { code, tag: next.tag, since: Instant::now() });
        }
    }

    fn finish_in_flight(&mut self) -> Option<InFlight> {
        let f = self.in_flight.take();
        self.pump();
        f
    }

    /// Send a raw command frame typed by hand (from the log page).
    pub fn send_raw(&mut self, payload: Vec<u8>) {
        if !payload.is_empty() {
            self.enqueue(payload, Tag::None);
        }
    }

    pub fn refresh_contacts(&mut self, full: bool) {
        if full {
            self.contacts_since = 0;
        }
        let since = self.contacts_since;
        if !self.queue.iter().any(|q| matches!(q.tag, Tag::Contacts(_))) {
            self.enqueue(p::cmd_get_contacts(since), Tag::Contacts(since));
        }
    }

    pub fn refresh_channels(&mut self) {
        let n = self.device.as_ref().map(|d| d.max_channels).filter(|&n| n > 0).unwrap_or(8);
        for i in 0..n.min(40) {
            self.enqueue(p::cmd_get_channel(i), Tag::None);
        }
    }

    pub fn request_battery(&mut self) {
        self.enqueue(p::cmd_simple(p::CMD_GET_BATT_AND_STORAGE), Tag::None);
    }

    pub fn request_time(&mut self) {
        self.enqueue(p::cmd_simple(p::CMD_GET_DEVICE_TIME), Tag::None);
    }

    pub fn sync_clock(&mut self) {
        self.enqueue(p::cmd_set_device_time(p::now_unix()), Tag::Note("Radio clock set to this computer's time"));
        self.request_time();
    }

    pub fn send_advert(&mut self, flood: bool) {
        let note = if flood { "Advert sent across the mesh" } else { "Advert sent to nodes in range" };
        self.enqueue(p::cmd_self_advert(flood), Tag::Note(note));
    }

    pub fn set_name(&mut self, name: &str) {
        self.enqueue(p::cmd_set_name(name), Tag::Note("Name saved"));
        self.enqueue(p::cmd_app_start(APP_NAME), Tag::None);
    }

    pub fn set_location(&mut self, lat: f64, lon: f64) {
        self.enqueue(p::cmd_set_latlon(lat, lon), Tag::Note("Location saved"));
        self.enqueue(p::cmd_app_start(APP_NAME), Tag::None);
    }

    pub fn set_radio(&mut self, freq: f64, bw: f64, sf: u8, cr: u8, tx: i8) {
        let repeat = self.device.as_ref().and_then(|d| if d.firmware_ver >= 9 { d.repeat } else { None });
        self.enqueue(p::cmd_set_radio(freq, bw, sf, cr, repeat), Tag::Note("Radio settings applied"));
        self.enqueue(p::cmd_set_tx_power(tx), Tag::Note("Transmit power applied"));
        self.enqueue(p::cmd_app_start(APP_NAME), Tag::None);
    }

    pub fn set_channel(&mut self, idx: u8, name: &str, secret: [u8; 16]) {
        self.enqueue(p::cmd_set_channel(idx, name, &secret), Tag::Note("Channel saved"));
        self.enqueue(p::cmd_get_channel(idx), Tag::None);
    }

    pub fn reset_path(&mut self, key: [u8; 32]) {
        self.enqueue(p::cmd_with_key(p::CMD_RESET_PATH, &key), Tag::Note("Path reset; next message will flood"));
        self.refresh_contacts(true);
    }

    pub fn share_contact(&mut self, key: [u8; 32]) {
        self.enqueue(p::cmd_with_key(p::CMD_SHARE_CONTACT, &key), Tag::Note("Contact shared with nodes in range"));
    }

    pub fn remove_contact(&mut self, key: [u8; 32]) {
        self.enqueue(p::cmd_with_key(p::CMD_REMOVE_CONTACT, &key), Tag::Note("Contact removed"));
        self.contacts.retain(|c| c.key != key);
    }

    pub fn reboot(&mut self) {
        self.enqueue(p::cmd_reboot(), Tag::None);
        self.info("Reboot requested; the radio will drop the connection".into());
    }

    fn queue_sync(&mut self) {
        if !self.sync_queued {
            self.sync_queued = true;
            self.enqueue(p::cmd_simple(p::CMD_SYNC_NEXT_MESSAGE), Tag::None);
        }
    }

    // ------------------------------------------------------------- messages

    pub fn my_name(&self) -> String {
        self.me.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| "Me".into())
    }

    pub fn send_text(&mut self, conv: &str, text: &str) {
        let text = p::truncate_utf8(text.trim(), p::MAX_TEXT_BYTES).to_string();
        if text.is_empty() {
            return;
        }
        let ts = p::now_unix();
        let me = self.my_name();
        self.next_id += 1;
        let id = self.next_id;
        let c = self.convs.entry(conv.to_string()).or_default();
        c.msgs.push(ChatMsg {
            id,
            outgoing: true,
            sender: me,
            text: text.clone(),
            ts,
            local_ts: ts,
            status: MsgStatus::Queued,
            hops: None,
            snr: None,
            attempt: 0,
            rtt_ms: None,
            flood: false,
        });
        self.history_dirty = true;
        self.dispatch(conv, id);
    }

    fn dispatch(&mut self, conv: &str, id: u64) {
        let Some(m) = find_msg(&mut self.convs, conv, id).map(|m| m.clone()) else { return };
        let payload = if let Some(ch) = conv.strip_prefix("ch:") {
            let Ok(ch) = ch.parse::<u8>() else { return };
            p::cmd_send_channel_txt(ch, m.ts, &m.text)
        } else if let Some(key) = conv.strip_prefix("c:").and_then(p::parse_hex) {
            p::cmd_send_txt(m.attempt, m.ts, &key, &m.text)
        } else {
            return;
        };
        self.enqueue(payload, Tag::Msg { conv: conv.to_string(), id });
    }

    pub fn retry(&mut self, conv: &str, id: u64) {
        if let Some(m) = find_msg(&mut self.convs, conv, id) {
            m.attempt = 0;
            m.status = MsgStatus::Queued;
            m.ts = p::now_unix();
        }
        self.dispatch(conv, id);
    }

    pub fn contact_by_prefix(&self, prefix: &[u8]) -> Option<&Contact> {
        self.contacts.iter().find(|c| c.key.starts_with(prefix))
    }

    pub fn contact(&self, key: &[u8; 32]) -> Option<&Contact> {
        self.contacts.iter().find(|c| &c.key == key)
    }

    fn add_incoming(&mut self, m: p::IncomingMsg) {
        let now = p::now_unix();
        let (conv, sender, text) = if let Some(ch) = m.channel {
            let (sender, text) = match m.text.split_once(": ") {
                Some((s, t)) if !s.is_empty() && s.len() <= 32 => (s.to_string(), t.to_string()),
                _ => ("Unknown".to_string(), m.text.clone()),
            };
            (format!("ch:{ch}"), sender, text)
        } else {
            let (conv, name) = match self.contact_by_prefix(&m.key_prefix) {
                Some(c) => (c.conv_key(), c.name.clone()),
                None => (format!("c:{}", p::hex(&m.key_prefix)), format!("Unknown {}", p::hex(&m.key_prefix))),
            };
            (conv, name, m.text.clone())
        };
        if m.txt_type == p::TXT_TYPE_CLI_DATA {
            self.info(format!("Command reply from {sender}: {text}"));
        }
        let c = self.convs.entry(conv.clone()).or_default();
        if c.title.is_empty() && !conv.starts_with("ch:") {
            c.title = sender.clone();
        }
        // a flood can deliver the same message twice
        if c.msgs.iter().rev().take(30).any(|x| !x.outgoing && x.ts == m.sender_ts && x.text == text && x.sender == sender) {
            return;
        }
        // messages held by the radio while we were away arrive late: file them
        // at the time they were written when the sender's clock looks sane
        let believable = m.sender_ts > 1_600_000_000 && m.sender_ts <= now + 300 && m.sender_ts + 30 * 86400 >= now;
        let when = if believable { m.sender_ts } else { now };
        let pos = c.msgs.iter().rposition(|x| x.local_ts <= when).map(|p| p + 1).unwrap_or(0);
        self.next_id += 1;
        c.msgs.insert(pos, ChatMsg {
            id: self.next_id,
            outgoing: false,
            sender,
            text,
            ts: m.sender_ts,
            local_ts: when,
            status: MsgStatus::Received,
            hops: m.hops,
            snr: m.snr,
            attempt: 0,
            rtt_ms: None,
            flood: m.hops.is_some(),
        });
        c.unread += 1;
        self.history_dirty = true;
    }

    // ------------------------------------------------------------- events

    pub fn poll(&mut self) {
        loop {
            match self.link.rx.try_recv() {
                Ok(LinkEvent::Status(msg)) => {
                    self.info(msg.clone());
                    self.status = Some(msg);
                }
                Ok(LinkEvent::Connected) => {
                    self.status = Some("Connected, reading the radio …".into());
                    self.phase = Phase::Handshake;
                    self.info(format!("Connected to {}", self.target.describe()));
                    self.enqueue(p::cmd_device_query(), Tag::None);
                }
                Ok(LinkEvent::Frame(f)) => self.on_frame(&f),
                Ok(LinkEvent::Disconnected(why)) => {
                    self.push_log(LogDir::Error, "link".into(), why.clone());
                    self.closed = Some(why);
                    return;
                }
                Err(_) => break,
            }
        }
        self.timers();
    }

    fn timers(&mut self) {
        let now = Instant::now();
        if let Some(f) = &self.in_flight {
            if f.since.elapsed() > RESPONSE_TIMEOUT {
                let code = f.code;
                let tag = f.tag.clone();
                self.toast(format!("The radio didn't answer {}", p::code_name(code, true)), false);
                if let Tag::Msg { conv, id } = tag {
                    self.mark(&conv, id, MsgStatus::Failed);
                }
                if code == p::CMD_SYNC_NEXT_MESSAGE {
                    self.sync_queued = false;
                }
                if code == p::CMD_DEVICE_QUERY && self.phase == Phase::Handshake {
                    // very old firmware may ignore DEVICE_QUERY; try APP_START anyway
                    self.in_flight = None;
                    self.enqueue(p::cmd_app_start(APP_NAME), Tag::None);
                } else {
                    self.finish_in_flight();
                }
            }
        }
        // delivery receipts that never came
        let expired: Vec<AckWait> = {
            let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.acks).into_iter().partition(|a| a.deadline <= now);
            self.acks = keep;
            gone
        };
        for a in expired {
            let attempt = find_msg(&mut self.convs, &a.conv, a.id).map(|m| (m.attempt, m.status));
            match attempt {
                Some((n, MsgStatus::Sent)) if n + 1 < MAX_ATTEMPTS => {
                    if let Some(m) = find_msg(&mut self.convs, &a.conv, a.id) {
                        m.attempt += 1;
                    }
                    self.info(format!("No receipt yet, sending again (try {})", n + 2));
                    self.dispatch(&a.conv, a.id);
                }
                Some((_, MsgStatus::Sent)) => self.mark(&a.conv, a.id, MsgStatus::Failed),
                _ => {}
            }
        }
        if self.phase == Phase::Ready && now >= self.next_battery {
            self.next_battery = now + Duration::from_secs(60);
            self.request_battery();
        }
        self.toasts.retain(|t| t.2.elapsed() < Duration::from_secs(5));
    }

    fn mark(&mut self, conv: &str, id: u64, st: MsgStatus) {
        if let Some(m) = find_msg(&mut self.convs, conv, id) {
            m.status = st;
            self.history_dirty = true;
        }
    }

    fn on_frame(&mut self, f: &[u8]) {
        let code = f[0];
        let name = p::code_name(code, false).to_string();
        let parsed = p::parse(f);
        let detail = match &parsed {
            Some(Frame::Message(m)) => format!("{} | {}", p::hex_spaced(&f[..f.len().min(16)]), m.text),
            _ => p::hex_spaced(&f[..f.len().min(64)]) + if f.len() > 64 { " …" } else { "" },
        };
        self.push_log(LogDir::In, name, detail);
        let Some(frame) = parsed else {
            self.push_log(LogDir::Error, "parse".into(), format!("couldn't read a {} byte frame", f.len()));
            if Frame::is_response(code) {
                self.finish_in_flight();
            }
            return;
        };
        let in_code = self.in_flight.as_ref().map(|x| x.code);
        match frame {
            Frame::DeviceInfo(d) => {
                self.device = Some(d);
                self.finish_in_flight();
                if self.phase == Phase::Handshake {
                    self.enqueue(p::cmd_app_start(APP_NAME), Tag::None);
                }
            }
            Frame::SelfInfo(me) => {
                self.me = Some(me);
                self.finish_in_flight();
                if self.phase == Phase::Handshake {
                    self.phase = Phase::Ready;
                    self.info("Handshake done".into());
                    self.enqueue(p::cmd_set_device_time(p::now_unix()), Tag::None);
                    self.request_time();
                    self.request_battery();
                    self.refresh_contacts(true);
                    self.refresh_channels();
                    self.queue_sync();
                }
            }
            Frame::ContactsStart(_) => {
                self.pending_contacts.clear();
            }
            Frame::Contact(c) => {
                self.pending_contacts.push(contact_from(c));
            }
            Frame::EndOfContacts(most_recent) => {
                let full = matches!(&self.in_flight, Some(InFlight { tag: Tag::Contacts(0), .. }));
                let fresh = std::mem::take(&mut self.pending_contacts);
                if full {
                    let old: HashMap<[u8; 32], u32> = self.contacts.iter().map(|c| (c.key, c.heard_local)).collect();
                    self.contacts = fresh;
                    for c in &mut self.contacts {
                        c.heard_local = old.get(&c.key).copied().unwrap_or(0);
                    }
                } else {
                    for mut c in fresh {
                        if let Some(existing) = self.contacts.iter_mut().find(|x| x.key == c.key) {
                            c.heard_local = existing.heard_local;
                            *existing = c;
                        } else {
                            self.contacts.push(c);
                        }
                    }
                }
                if most_recent > self.contacts_since {
                    self.contacts_since = most_recent;
                }
                self.fix_titles();
                if in_code == Some(p::CMD_GET_CONTACTS) {
                    self.finish_in_flight();
                }
            }
            Frame::Message(m) => {
                self.add_incoming(m);
                self.sync_queued = false;
                self.finish_in_flight();
                self.queue_sync();
            }
            Frame::NoMoreMessages => {
                self.sync_queued = false;
                self.finish_in_flight();
            }
            Frame::Sent { flood, ack, timeout_ms } => {
                if let Some(InFlight { tag: Tag::Msg { conv, id }, .. }) = self.finish_in_flight() {
                    if let Some(m) = find_msg(&mut self.convs, &conv, id) {
                        m.status = MsgStatus::Sent;
                        m.flood = flood;
                    }
                    let wait = Duration::from_millis((timeout_ms as u64).clamp(3000, 60000) + 2000);
                    if ack != 0 {
                        self.acks.push(AckWait { ack, conv, id, deadline: Instant::now() + wait });
                    }
                }
            }
            Frame::PushSendConfirmed { ack, round_trip_ms } => {
                if let Some(pos) = self.acks.iter().position(|a| a.ack == ack) {
                    let a = self.acks.remove(pos);
                    if let Some(m) = find_msg(&mut self.convs, &a.conv, a.id) {
                        m.status = MsgStatus::Delivered;
                        m.rtt_ms = Some(round_trip_ms);
                        self.history_dirty = true;
                    }
                }
            }
            Frame::Ok => {
                if let Some(done) = self.finish_in_flight() {
                    match done.tag {
                        Tag::Msg { conv, id } => self.mark(&conv, id, MsgStatus::Sent),
                        Tag::Note(n) => self.toast(n, true),
                        _ => {}
                    }
                }
            }
            Frame::Err(e) => {
                let done = self.finish_in_flight();
                let what = done.as_ref().map(|d| p::code_name(d.code, true)).unwrap_or("command");
                if done.as_ref().map(|d| d.code) == Some(p::CMD_GET_CHANNEL) {
                    // channel slot doesn't exist: not worth a warning
                } else if done.as_ref().map(|d| d.code) == Some(p::CMD_SET_DEVICE_TIME) {
                    // radio clock already ahead of ours: fine
                } else {
                    self.toast(format!("{what}: {}", p::err_text(e)), false);
                }
                match done.map(|d| d.tag) {
                    Some(Tag::Msg { conv, id }) => self.mark(&conv, id, MsgStatus::Failed),
                    Some(Tag::Contacts(_)) => self.pending_contacts.clear(),
                    _ => {}
                }
                if in_code == Some(p::CMD_SYNC_NEXT_MESSAGE) {
                    self.sync_queued = false;
                }
            }
            Frame::Disabled => {
                self.finish_in_flight();
                self.toast("That feature is turned off in this radio's firmware", false);
            }
            Frame::CurrTime(t) => {
                self.device_time = Some((t, Instant::now()));
                self.finish_in_flight();
            }
            Frame::Battery { millivolts, used_kb, total_kb } => {
                self.battery_mv = Some(millivolts);
                self.storage = Some((used_kb, total_kb));
                self.finish_in_flight();
            }
            Frame::ChannelInfo { idx, name, secret } => {
                self.finish_in_flight();
                self.channels.retain(|c| c.idx != idx);
                if !name.is_empty() || secret.iter().any(|&b| b != 0) {
                    self.channels.push(Channel { idx, name, secret });
                    self.channels.sort_by_key(|c| c.idx);
                }
            }
            Frame::PushMsgWaiting => self.queue_sync(),
            Frame::PushNewAdvert(c) => {
                let mut c = contact_from(c);
                c.heard_local = p::now_unix();
                let name = c.name.clone();
                self.contacts.retain(|x| x.key != c.key);
                self.contacts.push(c);
                self.fix_titles();
                self.toast(format!("New node heard: {name}"), true);
            }
            Frame::PushAdvert(key) => {
                if let Some(c) = self.contacts.iter_mut().find(|c| c.key == key) {
                    c.heard_local = p::now_unix();
                }
                self.refresh_contacts(false);
            }
            Frame::PushPathUpdated(_) => self.refresh_contacts(false),
            Frame::PushContactDeleted(key) => {
                self.contacts.retain(|c| c.key != key);
            }
            Frame::PushContactsFull => self.toast("The radio's contact list is full", false),
            Frame::PushLogRx { snr, rssi, len } => {
                self.last_rx = Some((snr, rssi, p::now_unix()));
                self.rx_count += 1;
                let _ = len;
            }
            Frame::Unknown(c) => {
                if Frame::is_response(c) {
                    self.finish_in_flight();
                }
            }
        }
    }

    fn fix_titles(&mut self) {
        for c in &self.contacts {
            if let Some(conv) = self.convs.get_mut(&c.conv_key()) {
                conv.title = c.name.clone();
            }
            // messages from a node we didn't know yet were filed under its key prefix
            let short = format!("c:{}", p::hex(&c.key[..6]));
            if let Some(orphan) = self.convs.remove(&short) {
                let target = self.convs.entry(c.conv_key()).or_default();
                target.msgs.extend(orphan.msgs);
                target.msgs.sort_by_key(|m| m.local_ts);
                target.unread += orphan.unread;
                target.title = c.name.clone();
                for m in &mut target.msgs {
                    if !m.outgoing {
                        m.sender = c.name.clone();
                    }
                }
            }
        }
    }
}

fn contact_from(c: p::ContactRec) -> Contact {
    Contact {
        key: c.pub_key,
        kind: c.kind,
        out_path_len: c.out_path_len,
        name: if c.name.is_empty() { format!("Node {}", p::hex(&c.pub_key[..4])) } else { c.name },
        last_advert: c.last_advert,
        lat: c.lat,
        lon: c.lon,
        lastmod: c.lastmod,
        heard_local: 0,
    }
}
