//! The session with one radio: handshake, command queue, contacts, channels,
//! conversations and delivery tracking.

use crate::book::{self, BookEntry, Closest, TidyPlan};
use crate::link::{Link, LinkEvent, Target};
use crate::protocol::{self as p, Frame};
use crate::store::{ChatMsg, Conversation, MsgStatus};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub const APP_NAME: &str = "MeshDesk";
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_ATTEMPTS: u8 = 3;
/// automatic tidy-ups run at most this often
const AUTO_TIDY_EVERY: Duration = Duration::from_secs(60);
/// ask a node's advert route again only after this long
const ADVERT_PATH_EVERY: Duration = Duration::from_secs(600);

/// How the repeater tidy-up should choose.
#[derive(Clone, Copy, Debug)]
pub struct TidyCfg {
    pub keep: usize,
    pub by: Closest,
}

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
    pub flags: u8,
    pub out_path_len: i8,
    /// stored route as the radio keeps it (to put it back unchanged)
    pub path_raw: u8,
    pub path: Vec<u8>,
    pub name: String,
    /// the node's own clock in its last advert (may be unset or wrong)
    pub last_advert: u32,
    pub lat: f64,
    pub lon: f64,
    /// the radio's clock when it last heard from it (or the app changed it)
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
    /// When it was last heard, by this PC or by the radio (whose clock the
    /// app sets). Never the node's own advert time: its clock may be unset.
    /// 0 = not known.
    pub fn last_heard(&self) -> u32 {
        let now = p::now_unix();
        let radio = p::trusted_time(self.lastmod, now).unwrap_or(0);
        p::trusted_time(self.heard_local, now).unwrap_or(0).max(radio)
    }
    pub fn favourite(&self) -> bool {
        self.flags & p::CONTACT_FLAG_FAVOURITE != 0
    }
    pub fn to_rec(&self) -> p::ContactRec {
        p::ContactRec {
            pub_key: self.key,
            kind: self.kind,
            flags: self.flags,
            out_path_len: self.out_path_len,
            path_raw: self.path_raw,
            path: self.path.clone(),
            name: self.name.clone(),
            last_advert: self.last_advert,
            lat: self.lat,
            lon: self.lon,
            lastmod: self.lastmod,
        }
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
    /// putting this node on the radio
    Added([u8; 32]),
    /// asking the route of this node's last advert
    AdvertPath([u8; 32]),
    /// housekeeping: errors go to the log, not a pop-up
    Quiet,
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
    /// every node we know of (hex key), on the radio or not
    pub book: HashMap<String, BookEntry>,
    pub book_dirty: bool,
    /// radio's auto-add config and hop limit, when its firmware has them
    pub autoadd: Option<(u8, u8)>,
    pub autoadd_supported: Option<bool>,
    advert_asked: HashMap<[u8; 32], Instant>,
    tidy_due: bool,
    last_tidy: Option<Instant>,
    pub tidy_result: Option<String>,
    full_toast_at: Option<Instant>,
    new_toast_at: Option<Instant>,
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
            book: HashMap::new(),
            book_dirty: false,
            autoadd: None,
            autoadd_supported: None,
            advert_asked: HashMap::new(),
            tidy_due: false,
            last_tidy: None,
            tidy_result: None,
            full_toast_at: None,
            new_toast_at: None,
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

    /// "Radio is full" warnings: a pop-up at most every 5 minutes, else the log.
    fn toast_full(&mut self, text: &str) {
        let recent = self.full_toast_at.map(|t| t.elapsed() < Duration::from_secs(300)).unwrap_or(false);
        if recent {
            self.push_log(LogDir::Error, "full".into(), text.to_string());
        } else {
            self.full_toast_at = Some(Instant::now());
            self.toast(text.to_string(), false);
        }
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

    /// How many bytes name each hop in messages this radio floods
    /// (0 = 1 byte, 1 = 2 bytes, 2 = 3 bytes). Re-reads device info after.
    pub fn set_path_hash_mode(&mut self, mode: u8) {
        self.enqueue(p::cmd_set_path_hash_mode(mode), Tag::Note("Hop ID size saved"));
        self.enqueue(p::cmd_device_query(), Tag::None);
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

    /// Take a node off the radio. It stays in this PC's address book and
    /// can be put back any time.
    pub fn remove_contact(&mut self, key: [u8; 32]) {
        self.book_from_radio(&key);
        self.enqueue(p::cmd_with_key(p::CMD_REMOVE_CONTACT, &key), Tag::Note("Taken off the radio (kept on this PC)"));
        self.contacts.retain(|c| c.key != key);
    }

    // ------------------------------------------------------- address book

    /// Fold saved address-book entries into this session's.
    pub fn merge_saved_book(&mut self, saved: &HashMap<String, BookEntry>) {
        for (k, e) in saved {
            match self.book.get_mut(k) {
                Some(mine) => mine.merge(e),
                None => {
                    self.book.insert(k.clone(), e.clone());
                }
            }
        }
    }

    /// Record (or refresh) a node in the address book; true if it was new.
    fn book_upsert(&mut self, rec: &p::ContactRec, heard: u32) -> bool {
        let k = p::hex(&rec.pub_key);
        self.book_dirty = true;
        match self.book.get_mut(&k) {
            Some(e) => {
                e.update(rec);
                e.heard = e.heard.max(heard);
                false
            }
            None => {
                let mut e = BookEntry::from_rec(rec);
                e.heard = heard;
                self.book.insert(k, e);
                true
            }
        }
    }

    /// Copy what the radio has for this contact into the book.
    fn book_from_radio(&mut self, key: &[u8; 32]) {
        if let Some(c) = self.contacts.iter().find(|c| &c.key == key) {
            let rec = c.to_rec();
            let heard = c.last_heard();
            self.book_upsert(&rec, heard);
        }
    }

    /// A contact as kept in the address book (for nodes not on the radio).
    pub fn book_contact(&self, key: &[u8; 32]) -> Option<Contact> {
        let e = self.book.get(&p::hex(key))?;
        let mut c = contact_from(e.to_rec(*key));
        c.heard_local = e.heard;
        Some(c)
    }

    pub fn on_radio(&self, key: &[u8; 32]) -> bool {
        self.contacts.iter().any(|c| &c.key == key)
    }

    /// How many contacts the radio can hold (0 when it didn't say).
    pub fn capacity(&self) -> usize {
        self.device.as_ref().map(|d| d.max_contacts as usize).unwrap_or(0)
    }

    pub fn free_slots(&self) -> usize {
        match self.capacity() {
            0 => 0,
            cap => cap.saturating_sub(self.contacts.len()),
        }
    }

    /// Put a node from the address book (back) on the radio.
    pub fn put_on_radio(&mut self, key: [u8; 32]) {
        if self.on_radio(&key) {
            return;
        }
        let Some(e) = self.book.get(&p::hex(&key)) else { return };
        let rec = e.to_rec(key);
        self.enqueue(p::cmd_add_update_contact(&rec), Tag::Added(key));
    }

    /// Forget a node that is only in this PC's address book.
    pub fn forget(&mut self, key: [u8; 32]) {
        if !self.on_radio(&key) && self.book.remove(&p::hex(&key)).is_some() {
            self.book_dirty = true;
        }
    }

    /// Star a node: the radio never replaces starred nodes when it is full,
    /// and the tidy-up never takes them off.
    pub fn set_favourite(&mut self, key: [u8; 32], on: bool) {
        let Some(c) = self.contacts.iter_mut().find(|c| c.key == key) else { return };
        if on {
            c.flags |= p::CONTACT_FLAG_FAVOURITE;
        } else {
            c.flags &= !p::CONTACT_FLAG_FAVOURITE;
        }
        // keep the radio's "last heard" as it was (not "just now")
        if c.lastmod == 0 {
            c.lastmod = 1;
        }
        let rec = c.to_rec();
        let heard = c.last_heard();
        let note = if on { "Starred: it stays on the radio" } else { "Star removed" };
        self.enqueue(p::cmd_add_update_contact(&rec), Tag::Note(note));
        self.book_upsert(&rec, heard);
    }

    fn ask_advert_path(&mut self, key: [u8; 32]) {
        if self.queue.len() > 24 {
            return; // busy; not important
        }
        if let Some(t) = self.advert_asked.get(&key) {
            if t.elapsed() < ADVERT_PATH_EVERY {
                return;
            }
        }
        self.advert_asked.insert(key, Instant::now());
        self.enqueue(p::cmd_get_advert_path(&key), Tag::AdvertPath(key));
    }

    pub fn request_autoadd(&mut self) {
        self.enqueue(p::cmd_simple(p::CMD_GET_AUTOADD_CONFIG), Tag::None);
    }

    /// Choose what the radio saves by itself. `manual` = only the types in
    /// `config`; `max_hops` 0 = any distance.
    pub fn set_auto_add(&mut self, manual: bool, config: u8, max_hops: u8) {
        self.enqueue(p::cmd_set_manual_add(manual), Tag::Note("Saving rules updated"));
        if self.autoadd_supported != Some(false) {
            self.enqueue(p::cmd_set_autoadd(config, max_hops), Tag::Quiet);
            self.request_autoadd();
        }
        self.enqueue(p::cmd_app_start(APP_NAME), Tag::None);
    }

    /// Which repeaters the tidy-up would take off and put on right now.
    pub fn tidy_plan(&self, cfg: TidyCfg) -> TidyPlan {
        let on: HashSet<String> = self.contacts.iter().map(|c| p::hex(&c.key)).collect();
        let me = self.me.as_ref().filter(|m| m.lat != 0.0 || m.lon != 0.0).map(|m| (m.lat, m.lon));
        let now = p::now_unix();
        if on.iter().all(|k| self.book.contains_key(k)) {
            return book::plan_tidy(&self.book, &on, cfg.keep, cfg.by, me, self.free_slots(), now);
        }
        // radio contacts not yet in the book still count
        let mut book = self.book.clone();
        for c in &self.contacts {
            book.entry(p::hex(&c.key)).or_insert_with(|| {
                let mut e = BookEntry::from_rec(&c.to_rec());
                e.heard = c.heard_local;
                e
            });
        }
        book::plan_tidy(&book, &on, cfg.keep, cfg.by, me, self.free_slots(), now)
    }

    /// Take far repeaters off the radio and put close ones on.
    pub fn tidy(&mut self, cfg: TidyCfg, auto: bool) {
        self.last_tidy = Some(Instant::now());
        self.tidy_due = false;
        let plan = self.tidy_plan(cfg);
        if plan.is_empty() {
            if !auto {
                self.toast("Nothing to change: the radio already has the closest repeaters", true);
            }
            return;
        }
        for k in &plan.remove {
            self.book_from_radio(k);
            self.enqueue(p::cmd_with_key(p::CMD_REMOVE_CONTACT, k), Tag::Quiet);
            self.contacts.retain(|c| &c.key != k);
        }
        for k in plan.add.clone() {
            self.put_on_radio(k);
        }
        let msg = format!(
            "Tidy-up: took {} repeater(s) off the radio and put {} on; {} repeaters now on the radio",
            plan.remove.len(),
            plan.add.len(),
            plan.kept
        );
        self.info(msg.clone());
        self.tidy_result = Some(format!("{} · {}", chrono::Local::now().format("%H:%M"), msg));
        if !auto {
            self.toast(msg, true);
        }
    }

    /// Run the tidy-up when something changed, at most once a minute.
    pub fn auto_tidy(&mut self, cfg: TidyCfg) {
        if self.phase != Phase::Ready || !self.tidy_due || self.busy_with_contacts() {
            return;
        }
        if self.last_tidy.map(|t| t.elapsed() < AUTO_TIDY_EVERY).unwrap_or(false) {
            return;
        }
        self.tidy(cfg, true);
    }

    /// Still loading contacts or working through earlier changes?
    fn busy_with_contacts(&self) -> bool {
        let busy = |t: &Tag| matches!(t, Tag::Contacts(_) | Tag::Added(_) | Tag::Quiet);
        self.queue.iter().any(|q| busy(&q.tag)) || self.in_flight.as_ref().map(|f| busy(&f.tag)).unwrap_or(false)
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
            // someone kept only on this PC: put them back on the radio first
            if let Ok(k) = <[u8; 32]>::try_from(key.as_slice()) {
                if !self.on_radio(&k) && self.book.contains_key(&p::hex(&k)) {
                    self.info("Putting this contact back on the radio before sending".into());
                    self.put_on_radio(k);
                }
            }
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
                    self.request_autoadd();
                }
            }
            Frame::AutoAddConfig { config, max_hops } => {
                self.autoadd = Some((config, max_hops));
                self.autoadd_supported = Some(true);
                self.finish_in_flight();
            }
            Frame::AdvertPath { path_len, .. } => {
                if let Some(InFlight { tag: Tag::AdvertPath(key), .. }) = self.finish_in_flight() {
                    if let Some(e) = self.book.get_mut(&p::hex(&key)) {
                        e.advert_hops = p::path_hops(path_len);
                        self.book_dirty = true;
                    }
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
                // everything on the radio is in the address book too
                let recs: Vec<(p::ContactRec, u32)> = self.contacts.iter().map(|c| (c.to_rec(), c.last_heard())).collect();
                for (rec, heard) in recs {
                    self.book_upsert(&rec, heard);
                }
                self.tidy_due = true;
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
                        Tag::Added(key) => {
                            if !self.on_radio(&key) {
                                if let Some(e) = self.book.get(&p::hex(&key)) {
                                    let mut c = contact_from(e.to_rec(key));
                                    c.heard_local = e.heard;
                                    self.contacts.push(c);
                                    self.fix_titles();
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Frame::Err(e) => {
                let done = self.finish_in_flight();
                let what = done.as_ref().map(|d| p::code_name(d.code, true)).unwrap_or("command");
                let code = done.as_ref().map(|d| d.code);
                let quiet = matches!(done.as_ref().map(|d| &d.tag), Some(Tag::Quiet | Tag::AdvertPath(_) | Tag::Added(_)));
                if code == Some(p::CMD_GET_CHANNEL) || code == Some(p::CMD_GET_ADVERT_PATH) {
                    // empty channel slot / no recent advert: not worth a warning
                } else if code == Some(p::CMD_SET_DEVICE_TIME) {
                    // radio clock already ahead of ours: fine
                } else if code == Some(p::CMD_GET_AUTOADD_CONFIG) {
                    // older firmware: only "save every node: on/off" is offered
                    self.autoadd_supported = Some(false);
                } else if quiet {
                    self.push_log(LogDir::Error, "error".into(), format!("{what}: {}", p::err_text(e)));
                } else {
                    self.toast(format!("{what}: {}", p::err_text(e)), false);
                }
                match done.map(|d| d.tag) {
                    Some(Tag::Msg { conv, id }) => self.mark(&conv, id, MsgStatus::Failed),
                    Some(Tag::Contacts(_)) => self.pending_contacts.clear(),
                    Some(Tag::Added(key)) => {
                        let name = self.book.get(&p::hex(&key)).map(|e| e.name.clone()).unwrap_or_default();
                        if e == 3 {
                            self.toast_full(&format!("The radio is full, so {name} couldn't be put on it"));
                        } else {
                            self.toast(format!("Couldn't put {name} on the radio: {}", p::err_text(e)), false);
                        }
                    }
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
            Frame::PushNewAdvert(rec) => {
                // heard, but the radio didn't save it (its rules, or it's
                // full): keep it in this PC's address book
                let key = rec.pub_key;
                let kind = rec.kind;
                let name = if rec.name.is_empty() { format!("Node {}", p::hex(&key[..4])) } else { rec.name.clone() };
                let new = self.book_upsert(&rec, p::now_unix());
                self.ask_advert_path(key);
                if kind == p::ADV_TYPE_REPEATER {
                    self.tidy_due = true;
                }
                if new {
                    let quiet = self.new_toast_at.map(|t| t.elapsed() < Duration::from_secs(10)).unwrap_or(false);
                    if quiet {
                        self.info(format!("New node heard: {name} (saved on this PC)"));
                    } else {
                        self.new_toast_at = Some(Instant::now());
                        self.toast(format!("New node heard: {name} (saved on this PC)"), true);
                    }
                }
            }
            Frame::PushAdvert(key) => {
                let now = p::now_unix();
                let mut repeater = false;
                if let Some(c) = self.contacts.iter_mut().find(|c| c.key == key) {
                    c.heard_local = now;
                    repeater = c.kind == p::ADV_TYPE_REPEATER;
                }
                if let Some(e) = self.book.get_mut(&p::hex(&key)) {
                    e.heard = now;
                    repeater |= e.kind == p::ADV_TYPE_REPEATER;
                    self.book_dirty = true;
                }
                if repeater {
                    self.ask_advert_path(key);
                }
                self.refresh_contacts(false);
            }
            Frame::PushPathUpdated(_) => self.refresh_contacts(false),
            Frame::PushContactDeleted(key) => {
                // the radio made room by dropping its oldest node
                self.book_from_radio(&key);
                self.contacts.retain(|c| c.key != key);
                self.tidy_due = true;
            }
            Frame::PushContactsFull => {
                self.tidy_due = true;
                self.toast_full("The radio's contact list is full. New nodes are kept on this PC instead.");
            }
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
        flags: c.flags,
        out_path_len: c.out_path_len,
        path_raw: c.path_raw,
        path: c.path,
        name: if c.name.is_empty() { format!("Node {}", p::hex(&c.pub_key[..4])) } else { c.name },
        last_advert: c.last_advert,
        lat: c.lat,
        lon: c.lon,
        lastmod: c.lastmod,
        heard_local: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(s: &Session) -> bool {
        s.queue.is_empty() && s.in_flight.is_none()
    }

    fn wait_for(s: &mut Session, secs: u64, done: impl Fn(&Session) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            s.poll();
            if done(s) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// The whole loop against the demo radio: a full radio, a burst of new
    /// repeaters kept on the PC, then a tidy down to the closest 30.
    #[test]
    fn busy_demo_mesh_tidies_down_to_the_closest_repeaters() {
        let mut s = Session::open(Target::Demo, eframe::egui::Context::default());
        assert!(wait_for(&mut s, 15, |s| s.phase == Phase::Ready && settled(s)), "never got ready");
        assert_eq!(s.capacity(), 60);
        assert_eq!(s.contacts.len(), 60, "demo radio starts full");
        // new repeaters are heard but the radio has no room: they land on the PC
        assert!(wait_for(&mut s, 20, |s| s.book.len() >= 70 && settled(s)), "book only has {}", s.book.len());
        // stop the radio saving repeaters by itself, then tidy
        s.set_auto_add(true, p::AUTO_ADD_CHAT, 0);
        assert!(wait_for(&mut s, 10, |s| s.autoadd == Some((p::AUTO_ADD_CHAT, 0)) && settled(s)));
        let cfg = TidyCfg { keep: 30, by: Closest::Distance };
        assert!(!s.tidy_plan(cfg).is_empty());
        s.tidy(cfg, false);
        assert!(wait_for(&mut s, 20, |s| settled(s)), "tidy never finished");
        let reps: Vec<&Contact> = s.contacts.iter().filter(|c| c.kind == p::ADV_TYPE_REPEATER).collect();
        assert_eq!(reps.len(), 30, "{:?}", s.tidy_result);
        assert!(reps.iter().any(|c| c.name == "Hilltop Repeater" && c.favourite()), "favourite kept");
        // nothing that was taken off is forgotten
        assert!(s.book.len() >= 70);
        // repeaters with broken clocks (1970, or months behind) don't leak
        // into "last heard": the demo radio has been on for at most 20 days
        let now = p::now_unix();
        assert!(s.book.values().any(|e| p::clock_looks_wrong(e.last_advert, e.heard, now)), "demo has bad clocks");
        for (k, e) in &s.book {
            let t = e.seen(now);
            assert!(t == 0 || now - t <= 21 * 86_400, "{} {k}: heard {} days ago", e.name, (now - t) / 86_400);
        }
        for c in &s.contacts {
            let t = c.last_heard();
            assert!(t == 0 || now - t <= 21 * 86_400, "{}: heard {} days ago", c.name, (now - t) / 86_400);
        }
        assert!(s.contacts.len() <= 60);
        s.close();
    }
}
