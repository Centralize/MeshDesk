//! MeshCore companion-radio protocol (USB serial / WiFi TCP framing).
//!
//! Frames from the app to the radio start with '<', frames from the radio
//! start with '>', both followed by a 16-bit little-endian length and the
//! payload. The first payload byte is the command / response / push code.

pub const FRAME_TO_RADIO: u8 = b'<';
pub const FRAME_FROM_RADIO: u8 = b'>';
/// MeshCore's MAX_FRAME_SIZE is 172; anything much larger is line noise.
pub const MAX_SANE_FRAME: usize = 300;

pub const APP_PROTOCOL_VER: u8 = 3;
pub const PUB_KEY_SIZE: usize = 32;
pub const MAX_PATH_SIZE: usize = 64;
/// MeshCore limits a text message to 10 cipher blocks (160 bytes), and the
/// radio drops command frames over its 172-byte frame limit (13 bytes of
/// header for a direct message), so stay a little under both.
pub const MAX_TEXT_BYTES: usize = 150;

// ---- commands (app -> radio)
pub const CMD_APP_START: u8 = 1;
pub const CMD_SEND_TXT_MSG: u8 = 2;
pub const CMD_SEND_CHANNEL_TXT_MSG: u8 = 3;
pub const CMD_GET_CONTACTS: u8 = 4;
pub const CMD_GET_DEVICE_TIME: u8 = 5;
pub const CMD_SET_DEVICE_TIME: u8 = 6;
pub const CMD_SEND_SELF_ADVERT: u8 = 7;
pub const CMD_SET_ADVERT_NAME: u8 = 8;
/// put a contact (back) on the radio, or update one
pub const CMD_ADD_UPDATE_CONTACT: u8 = 9;
pub const CMD_SYNC_NEXT_MESSAGE: u8 = 10;
pub const CMD_SET_RADIO_PARAMS: u8 = 11;
pub const CMD_SET_RADIO_TX_POWER: u8 = 12;
pub const CMD_RESET_PATH: u8 = 13;
pub const CMD_SET_ADVERT_LATLON: u8 = 14;
pub const CMD_REMOVE_CONTACT: u8 = 15;
pub const CMD_SHARE_CONTACT: u8 = 16;
pub const CMD_REBOOT: u8 = 19;
pub const CMD_GET_BATT_AND_STORAGE: u8 = 20;
pub const CMD_DEVICE_QUERY: u8 = 22;
pub const CMD_GET_CHANNEL: u8 = 31;
pub const CMD_SET_CHANNEL: u8 = 32;
/// first byte: 1 = only add the node types picked with SET_AUTOADD_CONFIG
pub const CMD_SET_OTHER_PARAMS: u8 = 38;
/// the route the last advert from a node came by (kept even for nodes
/// that are not on the radio)
pub const CMD_GET_ADVERT_PATH: u8 = 42;
pub const CMD_SET_AUTOADD_CONFIG: u8 = 58;
pub const CMD_GET_AUTOADD_CONFIG: u8 = 59;
/// firmware v10+: how many bytes identify each hop in a flood path
pub const CMD_SET_PATH_HASH_MODE: u8 = 61;

// auto-add config bits (CMD_SET_AUTOADD_CONFIG); the type bits only count
// when manual add is on, the overwrite bit always
pub const AUTO_ADD_OVERWRITE_OLDEST: u8 = 0x01;
pub const AUTO_ADD_CHAT: u8 = 0x02;
pub const AUTO_ADD_REPEATER: u8 = 0x04;
pub const AUTO_ADD_ROOM: u8 = 0x08;
pub const AUTO_ADD_SENSOR: u8 = 0x10;
/// contact flags bit 0: favourite (never overwritten when the radio is full)
pub const CONTACT_FLAG_FAVOURITE: u8 = 0x01;

// ---- responses (radio -> app, answer to a command)
pub const RESP_OK: u8 = 0;
pub const RESP_ERR: u8 = 1;
pub const RESP_CONTACTS_START: u8 = 2;
pub const RESP_CONTACT: u8 = 3;
pub const RESP_END_OF_CONTACTS: u8 = 4;
pub const RESP_SELF_INFO: u8 = 5;
pub const RESP_SENT: u8 = 6;
pub const RESP_CONTACT_MSG_RECV: u8 = 7;
pub const RESP_CHANNEL_MSG_RECV: u8 = 8;
pub const RESP_CURR_TIME: u8 = 9;
pub const RESP_NO_MORE_MESSAGES: u8 = 10;
pub const RESP_BATT_AND_STORAGE: u8 = 12;
pub const RESP_DEVICE_INFO: u8 = 13;
pub const RESP_DISABLED: u8 = 15;
pub const RESP_CONTACT_MSG_RECV_V3: u8 = 16;
pub const RESP_CHANNEL_MSG_RECV_V3: u8 = 17;
pub const RESP_CHANNEL_INFO: u8 = 18;
pub const RESP_ADVERT_PATH: u8 = 22;
pub const RESP_AUTOADD_CONFIG: u8 = 25;

// ---- pushes (radio -> app, any time)
pub const PUSH_ADVERT: u8 = 0x80;
pub const PUSH_PATH_UPDATED: u8 = 0x81;
pub const PUSH_SEND_CONFIRMED: u8 = 0x82;
pub const PUSH_MSG_WAITING: u8 = 0x83;
pub const PUSH_LOG_RX_DATA: u8 = 0x88;
pub const PUSH_NEW_ADVERT: u8 = 0x8A;
pub const PUSH_CONTACT_DELETED: u8 = 0x8F;
pub const PUSH_CONTACTS_FULL: u8 = 0x90;

pub const TXT_TYPE_PLAIN: u8 = 0;
pub const TXT_TYPE_CLI_DATA: u8 = 1;
pub const TXT_TYPE_SIGNED_PLAIN: u8 = 2;

pub const ADV_TYPE_CHAT: u8 = 1;
pub const ADV_TYPE_REPEATER: u8 = 2;
pub const ADV_TYPE_ROOM: u8 = 3;
pub const ADV_TYPE_SENSOR: u8 = 4;

// ------------------------------------------------------------------ framing

/// Wrap a payload for sending to the radio.
pub fn encode_to_radio(payload: &[u8]) -> Vec<u8> {
    encode(FRAME_TO_RADIO, payload)
}

pub fn encode(marker: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u16;
    let mut v = Vec::with_capacity(payload.len() + 3);
    v.push(marker);
    v.extend_from_slice(&len.to_le_bytes());
    v.extend_from_slice(payload);
    v
}

/// Byte-at-a-time frame decoder, mirroring the firmware's state machine.
/// Bytes outside frames (boot messages, debug prints) are skipped.
pub struct FrameDecoder {
    marker: u8,
    state: u8,
    len: usize,
    buf: Vec<u8>,
    pub skipped: usize,
}

impl FrameDecoder {
    pub fn new(marker: u8) -> Self {
        Self { marker, state: 0, len: 0, buf: Vec::new(), skipped: 0 }
    }

    pub fn push(&mut self, data: &[u8], out: &mut Vec<Vec<u8>>) {
        for &c in data {
            match self.state {
                0 => {
                    if c == self.marker {
                        self.state = 1;
                    } else {
                        self.skipped += 1;
                    }
                }
                1 => {
                    self.len = c as usize;
                    self.state = 2;
                }
                2 => {
                    self.len |= (c as usize) << 8;
                    if self.len == 0 || self.len > MAX_SANE_FRAME {
                        // not a real frame header, resync
                        self.skipped += 3;
                        self.state = 0;
                    } else {
                        self.buf.clear();
                        self.state = 3;
                    }
                }
                _ => {
                    self.buf.push(c);
                    if self.buf.len() >= self.len {
                        out.push(std::mem::take(&mut self.buf));
                        self.state = 0;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ commands

pub fn cmd_device_query() -> Vec<u8> {
    vec![CMD_DEVICE_QUERY, APP_PROTOCOL_VER]
}

pub fn cmd_app_start(app_name: &str) -> Vec<u8> {
    let mut v = vec![CMD_APP_START, APP_PROTOCOL_VER, 0, 0, 0, 0, 0, 0];
    v.extend_from_slice(app_name.as_bytes());
    v
}

pub fn cmd_get_contacts(since: u32) -> Vec<u8> {
    let mut v = vec![CMD_GET_CONTACTS];
    if since > 0 {
        v.extend_from_slice(&since.to_le_bytes());
    }
    v
}

pub fn cmd_simple(code: u8) -> Vec<u8> {
    vec![code]
}

pub fn cmd_set_device_time(unix: u32) -> Vec<u8> {
    let mut v = vec![CMD_SET_DEVICE_TIME];
    v.extend_from_slice(&unix.to_le_bytes());
    v
}

pub fn cmd_send_txt(attempt: u8, timestamp: u32, pub_key: &[u8], text: &str) -> Vec<u8> {
    let mut v = vec![CMD_SEND_TXT_MSG, TXT_TYPE_PLAIN, attempt];
    v.extend_from_slice(&timestamp.to_le_bytes());
    v.extend_from_slice(&pub_key[..6.min(pub_key.len())]);
    v.extend_from_slice(text.as_bytes());
    v
}

pub fn cmd_send_channel_txt(channel: u8, timestamp: u32, text: &str) -> Vec<u8> {
    let mut v = vec![CMD_SEND_CHANNEL_TXT_MSG, TXT_TYPE_PLAIN, channel];
    v.extend_from_slice(&timestamp.to_le_bytes());
    v.extend_from_slice(text.as_bytes());
    v
}

pub fn cmd_self_advert(flood: bool) -> Vec<u8> {
    vec![CMD_SEND_SELF_ADVERT, if flood { 1 } else { 0 }]
}

pub fn cmd_set_name(name: &str) -> Vec<u8> {
    let mut v = vec![CMD_SET_ADVERT_NAME];
    v.extend_from_slice(truncate_utf8(name, 31).as_bytes());
    v
}

/// `repeat` (firmware v9+) keeps the node's "repeat packets" setting; the
/// firmware turns repeating off when the byte is missing.
pub fn cmd_set_radio(freq_mhz: f64, bw_khz: f64, sf: u8, cr: u8, repeat: Option<bool>) -> Vec<u8> {
    let freq = (freq_mhz * 1000.0).round() as u32; // kHz
    let bw = (bw_khz * 1000.0).round() as u32; // Hz
    let mut v = vec![CMD_SET_RADIO_PARAMS];
    v.extend_from_slice(&freq.to_le_bytes());
    v.extend_from_slice(&bw.to_le_bytes());
    v.push(sf);
    v.push(cr);
    if let Some(r) = repeat {
        v.push(r as u8);
    }
    v
}

pub fn cmd_set_tx_power(dbm: i8) -> Vec<u8> {
    vec![CMD_SET_RADIO_TX_POWER, dbm as u8]
}

pub fn cmd_set_latlon(lat: f64, lon: f64) -> Vec<u8> {
    let la = (lat * 1_000_000.0).round() as i32;
    let lo = (lon * 1_000_000.0).round() as i32;
    let mut v = vec![CMD_SET_ADVERT_LATLON];
    v.extend_from_slice(&la.to_le_bytes());
    v.extend_from_slice(&lo.to_le_bytes());
    v
}

pub fn cmd_with_key(code: u8, pub_key: &[u8; 32]) -> Vec<u8> {
    let mut v = vec![code];
    v.extend_from_slice(pub_key);
    v
}

pub fn cmd_get_channel(idx: u8) -> Vec<u8> {
    vec![CMD_GET_CHANNEL, idx]
}

pub fn cmd_set_channel(idx: u8, name: &str, secret: &[u8; 16]) -> Vec<u8> {
    let mut v = vec![CMD_SET_CHANNEL, idx];
    let mut n = [0u8; 32];
    let nb = truncate_utf8(name, 31).as_bytes();
    n[..nb.len()].copy_from_slice(nb);
    v.extend_from_slice(&n);
    v.extend_from_slice(secret);
    v
}

/// Hop id size for messages this node floods: mode 0 = 1 byte (8-bit),
/// 1 = 2 bytes (16-bit), 2 = 3 bytes (24-bit). Firmware rejects 3+.
pub fn cmd_set_path_hash_mode(mode: u8) -> Vec<u8> {
    vec![CMD_SET_PATH_HASH_MODE, 0, mode.min(2)]
}

/// Turn the radio's "only add chosen node types" mode on or off. Only the
/// first parameter is sent, so telemetry and location settings stay as they are.
pub fn cmd_set_manual_add(manual: bool) -> Vec<u8> {
    vec![CMD_SET_OTHER_PARAMS, manual as u8]
}

/// `max_hops`: 0 = no limit, otherwise the radio adds new nodes only when
/// their advert came over fewer than `max_hops` hops (1 = direct only).
pub fn cmd_set_autoadd(config: u8, max_hops: u8) -> Vec<u8> {
    vec![CMD_SET_AUTOADD_CONFIG, config, max_hops.min(64)]
}

pub fn cmd_get_advert_path(pub_key: &[u8; 32]) -> Vec<u8> {
    let mut v = vec![CMD_GET_ADVERT_PATH, 0];
    v.extend_from_slice(pub_key);
    v
}

/// Earliest time we believe: MeshCore radios didn't exist before 2025, so an
/// older time means a clock that was never set.
pub const TRUSTED_SINCE: u32 = 1_735_689_600; // 2025-01-01

/// A time from a clock we keep in sync (this PC, or our radio after the app
/// set it), if it looks sane: not before 2025 and not in the future.
pub fn trusted_time(t: u32, now: u32) -> Option<u32> {
    (t >= TRUSTED_SINCE && t <= now.saturating_add(600)).then_some(t)
}

/// A node's own advert time is set by its own clock. Many repeaters never
/// set theirs, so it's only shown as a hint, never as "last heard".
pub fn clock_looks_wrong(own: u32, heard: u32, now: u32) -> bool {
    own != 0 && (trusted_time(own, now).is_none() || (heard != 0 && own.abs_diff(heard) > 86_400))
}

/// Put a contact on the radio exactly as it was read (route included).
/// A non-zero `lastmod` is sent too: the radio keeps it as "last heard"
/// (and replaces the longest-unheard first when full). Zero lets the radio
/// stamp it with its own clock.
pub fn cmd_add_update_contact(c: &ContactRec) -> Vec<u8> {
    let mut v = vec![CMD_ADD_UPDATE_CONTACT];
    v.extend_from_slice(&c.pub_key);
    v.push(c.kind);
    v.push(c.flags);
    v.push(c.path_raw);
    let mut path = [0u8; MAX_PATH_SIZE];
    let n = c.path.len().min(MAX_PATH_SIZE);
    path[..n].copy_from_slice(&c.path[..n]);
    v.extend_from_slice(&path);
    let mut name = [0u8; 32];
    let nb = truncate_utf8(&c.name, 31).as_bytes();
    name[..nb.len()].copy_from_slice(nb);
    v.extend_from_slice(&name);
    v.extend_from_slice(&c.last_advert.to_le_bytes());
    v.extend_from_slice(&((c.lat * 1e6).round() as i32).to_le_bytes());
    v.extend_from_slice(&((c.lon * 1e6).round() as i32).to_le_bytes());
    if c.lastmod != 0 {
        v.extend_from_slice(&c.lastmod.to_le_bytes());
    }
    v
}

pub fn cmd_reboot() -> Vec<u8> {
    let mut v = vec![CMD_REBOOT];
    v.extend_from_slice(b"reboot");
    v
}

// ------------------------------------------------------------------ parsing

#[derive(Clone, Debug, Default)]
pub struct SelfInfo {
    pub adv_type: u8,
    pub tx_power: i8,
    pub max_tx_power: i8,
    pub pub_key: [u8; 32],
    pub lat: f64,
    pub lon: f64,
    pub freq_mhz: f64,
    pub bw_khz: f64,
    pub sf: u8,
    pub cr: u8,
    pub name: String,
    /// bit 0 set: the radio only adds the node types chosen in its
    /// auto-add config (otherwise it adds every node it hears)
    pub manual_add: u8,
}

#[derive(Clone, Debug, Default)]
pub struct DeviceInfo {
    pub firmware_ver: u8,
    pub max_contacts: u16,
    pub max_channels: u8,
    pub build_date: String,
    pub manufacturer: String,
    pub version: String,
    /// v9+: whether the node also repeats packets for others
    pub repeat: Option<bool>,
    /// v10+: hop id size mode (0 = 1 byte, 1 = 2 bytes, 2 = 3 bytes)
    pub path_hash_mode: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct ContactRec {
    pub pub_key: [u8; 32],
    pub kind: u8,
    pub flags: u8,
    /// hops on the stored route; -1 means "no known path, messages flood"
    pub out_path_len: i8,
    /// the route as the radio stores it: raw path-length byte and its bytes
    pub path_raw: u8,
    pub path: Vec<u8>,
    pub name: String,
    pub last_advert: u32,
    pub lat: f64,
    pub lon: f64,
    pub lastmod: u32,
}

#[derive(Clone, Debug)]
pub struct IncomingMsg {
    pub channel: Option<u8>,
    pub key_prefix: [u8; 6],
    /// hops when it arrived by flood, None when direct
    pub hops: Option<u8>,
    pub txt_type: u8,
    pub sender_ts: u32,
    pub snr: Option<f32>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub enum Frame {
    Ok,
    Err(u8),
    ContactsStart(u32),
    Contact(ContactRec),
    EndOfContacts(u32),
    SelfInfo(SelfInfo),
    Sent { flood: bool, ack: u32, timeout_ms: u32 },
    Message(IncomingMsg),
    CurrTime(u32),
    NoMoreMessages,
    Battery { millivolts: u16, used_kb: u32, total_kb: u32 },
    DeviceInfo(DeviceInfo),
    Disabled,
    ChannelInfo { idx: u8, name: String, secret: [u8; 16] },
    PushAdvert([u8; 32]),
    PushPathUpdated([u8; 32]),
    PushSendConfirmed { ack: u32, round_trip_ms: u32 },
    PushMsgWaiting,
    PushLogRx { snr: f32, rssi: i8, len: usize },
    PushNewAdvert(ContactRec),
    PushContactDeleted([u8; 32]),
    PushContactsFull,
    /// which node types the radio adds by itself, and the hop limit
    AutoAddConfig { config: u8, max_hops: u8 },
    /// route of the last advert heard from the node that was asked about
    AdvertPath { recv_ts: u32, path_len: u8 },
    Unknown(u8),
}

impl Frame {
    /// True for answers to a command (as opposed to unsolicited pushes).
    pub fn is_response(code: u8) -> bool {
        code < 0x80
    }
}

struct Rd<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, i: 0 }
    }
    fn left(&self) -> usize {
        self.b.len().saturating_sub(self.i)
    }
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.left() < n {
            return None;
        }
        let s = &self.b[self.i..self.i + n];
        self.i += n;
        Some(s)
    }
    fn u16(&mut self) -> Option<u16> {
        let s = self.bytes(2)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.bytes(4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    fn key(&mut self) -> Option<[u8; 32]> {
        let s = self.bytes(32)?;
        let mut k = [0u8; 32];
        k.copy_from_slice(s);
        Some(k)
    }
    fn cstr(&mut self, n: usize) -> Option<String> {
        let s = self.bytes(n)?;
        Some(c_string(s))
    }
    fn rest_str(&mut self) -> String {
        let s = &self.b[self.i.min(self.b.len())..];
        self.i = self.b.len();
        c_string(s)
    }
}

fn c_string(s: &[u8]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).into_owned()
}

/// A MeshCore "path length" byte is not a plain count: the low 6 bits are
/// the number of hops and the top 2 bits are (bytes per hop id - 1), set
/// when the mesh uses 2- or 3-byte hop ids. 0xFF means "no path" (direct
/// message, or no route known yet).
pub const PATH_NONE: u8 = 0xFF;

/// Number of hops in a path-length byte, None for 0xFF.
pub fn path_hops(path_len: u8) -> Option<u8> {
    if path_len == PATH_NONE {
        None
    } else {
        Some(path_len & 63)
    }
}

/// Bytes per hop id (1..=3) in a path-length byte.
pub fn path_hash_size(path_len: u8) -> u8 {
    (path_len >> 6) + 1
}

fn parse_contact(r: &mut Rd) -> Option<ContactRec> {
    let pub_key = r.key()?;
    let kind = r.u8()?;
    let flags = r.u8()?;
    let path_raw = r.u8()?;
    let out_path_len = match path_hops(path_raw) {
        Some(n) => n as i8,
        None => -1,
    };
    let all = r.bytes(MAX_PATH_SIZE)?;
    let used = path_byte_len(path_raw).min(MAX_PATH_SIZE);
    let path = all[..used].to_vec();
    let name = r.cstr(32)?;
    let last_advert = r.u32()?;
    let lat = r.i32()? as f64 / 1e6;
    let lon = r.i32()? as f64 / 1e6;
    let lastmod = r.u32().unwrap_or(0);
    Some(ContactRec { pub_key, kind, flags, out_path_len, path_raw, path, name, last_advert, lat, lon, lastmod })
}

/// How many route bytes a path-length byte stands for.
pub fn path_byte_len(path_len: u8) -> usize {
    match path_hops(path_len) {
        Some(n) => n as usize * path_hash_size(path_len) as usize,
        None => 0,
    }
}

fn parse_msg(r: &mut Rd, channel_msg: bool, v3: bool) -> Option<IncomingMsg> {
    let mut snr = None;
    if v3 {
        snr = Some(r.u8()? as i8 as f32 / 4.0);
        r.bytes(2)?; // reserved
    }
    let mut key_prefix = [0u8; 6];
    let mut channel = None;
    if channel_msg {
        channel = Some(r.u8()?);
    } else {
        key_prefix.copy_from_slice(r.bytes(6)?);
    }
    let path_len = r.u8()?;
    let txt_type = r.u8()?;
    let sender_ts = r.u32()?;
    if txt_type == TXT_TYPE_SIGNED_PLAIN {
        r.bytes(4)?; // signer prefix
    }
    let text = r.rest_str();
    Some(IncomingMsg {
        channel,
        key_prefix,
        hops: path_hops(path_len),
        txt_type,
        sender_ts,
        snr,
        text,
    })
}

pub fn parse(frame: &[u8]) -> Option<Frame> {
    let mut r = Rd::new(frame);
    let code = r.u8()?;
    let f = match code {
        RESP_OK => Frame::Ok,
        RESP_ERR => Frame::Err(r.u8().unwrap_or(0)),
        RESP_CONTACTS_START => Frame::ContactsStart(r.u32().unwrap_or(0)),
        RESP_CONTACT => Frame::Contact(parse_contact(&mut r)?),
        RESP_END_OF_CONTACTS => Frame::EndOfContacts(r.u32().unwrap_or(0)),
        RESP_SELF_INFO => {
            let adv_type = r.u8()?;
            let tx_power = r.u8()? as i8;
            let max_tx_power = r.u8()? as i8;
            let pub_key = r.key()?;
            let lat = r.i32()? as f64 / 1e6;
            let lon = r.i32()? as f64 / 1e6;
            let _multi_acks = r.u8()?;
            let _loc_policy = r.u8()?;
            let _telemetry = r.u8()?;
            let manual_add = r.u8()?;
            let freq = r.u32()?;
            let bw = r.u32()?;
            let sf = r.u8()?;
            let cr = r.u8()?;
            let name = r.rest_str();
            Frame::SelfInfo(SelfInfo {
                adv_type,
                tx_power,
                max_tx_power,
                pub_key,
                lat,
                lon,
                freq_mhz: freq as f64 / 1000.0,
                bw_khz: bw as f64 / 1000.0,
                sf,
                cr,
                name,
                manual_add,
            })
        }
        RESP_AUTOADD_CONFIG => Frame::AutoAddConfig { config: r.u8()?, max_hops: r.u8().unwrap_or(0) },
        RESP_ADVERT_PATH => {
            let recv_ts = r.u32()?;
            Frame::AdvertPath { recv_ts, path_len: r.u8()? }
        }
        RESP_SENT => Frame::Sent {
            flood: r.u8()? != 0,
            ack: r.u32()?,
            timeout_ms: r.u32().unwrap_or(0),
        },
        RESP_CONTACT_MSG_RECV => Frame::Message(parse_msg(&mut r, false, false)?),
        RESP_CHANNEL_MSG_RECV => Frame::Message(parse_msg(&mut r, true, false)?),
        RESP_CONTACT_MSG_RECV_V3 => Frame::Message(parse_msg(&mut r, false, true)?),
        RESP_CHANNEL_MSG_RECV_V3 => Frame::Message(parse_msg(&mut r, true, true)?),
        RESP_CURR_TIME => Frame::CurrTime(r.u32()?),
        RESP_NO_MORE_MESSAGES => Frame::NoMoreMessages,
        RESP_BATT_AND_STORAGE => Frame::Battery {
            millivolts: r.u16()?,
            used_kb: r.u32().unwrap_or(0),
            total_kb: r.u32().unwrap_or(0),
        },
        RESP_DEVICE_INFO => {
            let firmware_ver = r.u8()?;
            let max_contacts = r.u8().map(|v| v as u16 * 2).unwrap_or(0);
            let max_channels = r.u8().unwrap_or(0);
            let _pin = r.u32();
            let build_date = r.cstr(12).unwrap_or_default();
            let manufacturer = r.cstr(40).unwrap_or_default();
            let version = r.cstr(20).unwrap_or_default();
            let repeat = r.u8().map(|v| v != 0);
            let path_hash_mode = r.u8();
            Frame::DeviceInfo(DeviceInfo {
                firmware_ver,
                max_contacts,
                max_channels,
                build_date,
                manufacturer,
                version,
                repeat,
                path_hash_mode,
            })
        }
        RESP_DISABLED => Frame::Disabled,
        RESP_CHANNEL_INFO => {
            let idx = r.u8()?;
            let name = r.cstr(32)?;
            let mut secret = [0u8; 16];
            if let Some(s) = r.bytes(16) {
                secret.copy_from_slice(s);
            }
            Frame::ChannelInfo { idx, name, secret }
        }
        PUSH_ADVERT => Frame::PushAdvert(r.key()?),
        PUSH_PATH_UPDATED => Frame::PushPathUpdated(r.key()?),
        PUSH_SEND_CONFIRMED => Frame::PushSendConfirmed { ack: r.u32()?, round_trip_ms: r.u32().unwrap_or(0) },
        PUSH_MSG_WAITING => Frame::PushMsgWaiting,
        PUSH_LOG_RX_DATA => {
            let snr = r.u8()? as i8 as f32 / 4.0;
            let rssi = r.u8()? as i8;
            Frame::PushLogRx { snr, rssi, len: r.left() }
        }
        PUSH_NEW_ADVERT => Frame::PushNewAdvert(parse_contact(&mut r)?),
        PUSH_CONTACT_DELETED => Frame::PushContactDeleted(r.key()?),
        PUSH_CONTACTS_FULL => Frame::PushContactsFull,
        other => Frame::Unknown(other),
    };
    Some(f)
}

// ------------------------------------------------------------------ helpers

pub fn code_name(code: u8, to_radio: bool) -> &'static str {
    if to_radio {
        match code {
            CMD_APP_START => "APP_START",
            CMD_SEND_TXT_MSG => "SEND_TXT_MSG",
            CMD_SEND_CHANNEL_TXT_MSG => "SEND_CHANNEL_TXT_MSG",
            CMD_GET_CONTACTS => "GET_CONTACTS",
            CMD_GET_DEVICE_TIME => "GET_DEVICE_TIME",
            CMD_SET_DEVICE_TIME => "SET_DEVICE_TIME",
            CMD_SEND_SELF_ADVERT => "SEND_SELF_ADVERT",
            CMD_SET_ADVERT_NAME => "SET_ADVERT_NAME",
            CMD_SYNC_NEXT_MESSAGE => "SYNC_NEXT_MESSAGE",
            CMD_SET_RADIO_PARAMS => "SET_RADIO_PARAMS",
            CMD_SET_RADIO_TX_POWER => "SET_RADIO_TX_POWER",
            CMD_RESET_PATH => "RESET_PATH",
            CMD_SET_ADVERT_LATLON => "SET_ADVERT_LATLON",
            CMD_REMOVE_CONTACT => "REMOVE_CONTACT",
            CMD_SHARE_CONTACT => "SHARE_CONTACT",
            CMD_REBOOT => "REBOOT",
            CMD_GET_BATT_AND_STORAGE => "GET_BATT_AND_STORAGE",
            CMD_DEVICE_QUERY => "DEVICE_QUERY",
            CMD_GET_CHANNEL => "GET_CHANNEL",
            CMD_SET_CHANNEL => "SET_CHANNEL",
            CMD_SET_PATH_HASH_MODE => "SET_PATH_HASH_MODE",
            CMD_ADD_UPDATE_CONTACT => "ADD_UPDATE_CONTACT",
            CMD_SET_OTHER_PARAMS => "SET_OTHER_PARAMS",
            CMD_GET_ADVERT_PATH => "GET_ADVERT_PATH",
            CMD_SET_AUTOADD_CONFIG => "SET_AUTOADD_CONFIG",
            CMD_GET_AUTOADD_CONFIG => "GET_AUTOADD_CONFIG",
            _ => "CMD?",
        }
    } else {
        match code {
            RESP_OK => "OK",
            RESP_ERR => "ERR",
            RESP_CONTACTS_START => "CONTACTS_START",
            RESP_CONTACT => "CONTACT",
            RESP_END_OF_CONTACTS => "END_OF_CONTACTS",
            RESP_SELF_INFO => "SELF_INFO",
            RESP_SENT => "SENT",
            RESP_CONTACT_MSG_RECV | RESP_CONTACT_MSG_RECV_V3 => "CONTACT_MSG",
            RESP_CHANNEL_MSG_RECV | RESP_CHANNEL_MSG_RECV_V3 => "CHANNEL_MSG",
            RESP_CURR_TIME => "CURR_TIME",
            RESP_NO_MORE_MESSAGES => "NO_MORE_MESSAGES",
            RESP_BATT_AND_STORAGE => "BATT_AND_STORAGE",
            RESP_DEVICE_INFO => "DEVICE_INFO",
            RESP_DISABLED => "DISABLED",
            RESP_CHANNEL_INFO => "CHANNEL_INFO",
            RESP_ADVERT_PATH => "ADVERT_PATH",
            RESP_AUTOADD_CONFIG => "AUTOADD_CONFIG",
            PUSH_ADVERT => "PUSH_ADVERT",
            PUSH_PATH_UPDATED => "PUSH_PATH_UPDATED",
            PUSH_SEND_CONFIRMED => "PUSH_SEND_CONFIRMED",
            PUSH_MSG_WAITING => "PUSH_MSG_WAITING",
            PUSH_LOG_RX_DATA => "PUSH_LOG_RX",
            PUSH_NEW_ADVERT => "PUSH_NEW_ADVERT",
            PUSH_CONTACT_DELETED => "PUSH_CONTACT_DELETED",
            PUSH_CONTACTS_FULL => "PUSH_CONTACTS_FULL",
            0x84..=0x8E => "PUSH (other)",
            _ => "RESP?",
        }
    }
}

pub fn err_text(code: u8) -> &'static str {
    match code {
        1 => "the radio doesn't support that command",
        2 => "not found on the radio",
        3 => "the radio's table is full",
        4 => "the radio is busy",
        5 => "the radio couldn't save to its storage",
        6 => "the radio rejected a value",
        _ => "the radio reported an error",
    }
}

pub fn kind_name(kind: u8) -> &'static str {
    match kind {
        ADV_TYPE_CHAT => "Companion",
        ADV_TYPE_REPEATER => "Repeater",
        ADV_TYPE_ROOM => "Room server",
        ADV_TYPE_SENSOR => "Sensor",
        _ => "Unknown",
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn hex_spaced(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

pub fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

pub fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub fn now_unix() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip_with_noise() {
        let mut dec = FrameDecoder::new(FRAME_FROM_RADIO);
        let mut data = b"boot log line\r\n".to_vec();
        data.extend(encode(FRAME_FROM_RADIO, &[RESP_OK]));
        data.extend(encode(FRAME_FROM_RADIO, &[RESP_ERR, 2]));
        let mut out = Vec::new();
        dec.push(&data[..7], &mut out);
        dec.push(&data[7..], &mut out);
        assert_eq!(out, vec![vec![0u8], vec![1u8, 2]]);
    }

    #[test]
    fn send_txt_layout() {
        let key = [7u8; 32];
        let f = cmd_send_txt(0, 0x01020304, &key, "hi");
        assert_eq!(f, vec![2, 0, 0, 4, 3, 2, 1, 7, 7, 7, 7, 7, 7, b'h', b'i']);
    }

    #[test]
    fn hop_id_size_set_and_read_back() {
        assert_eq!(cmd_set_path_hash_mode(1), vec![CMD_SET_PATH_HASH_MODE, 0, 1]);
        assert_eq!(cmd_set_path_hash_mode(9), vec![CMD_SET_PATH_HASH_MODE, 0, 2]);
        let mut radio = crate::demo::DemoRadio::new();
        let r = radio.handle(&cmd_set_path_hash_mode(2));
        assert!(matches!(parse(&r[0]), Some(Frame::Ok)));
        let r = radio.handle(&cmd_device_query());
        let Some(Frame::DeviceInfo(d)) = parse(&r[0]) else { panic!("no device info") };
        assert_eq!(d.firmware_ver, 10);
        assert_eq!(d.path_hash_mode, Some(2));
        assert_eq!(d.repeat, Some(false));
        // the radio refuses sizes above 3 bytes
        let r = radio.handle(&[CMD_SET_PATH_HASH_MODE, 0, 3]);
        assert!(matches!(parse(&r[0]), Some(Frame::Err(6))));
    }

    #[test]
    fn hop_count_ignores_hash_size_bits() {
        assert_eq!(path_hops(0xFF), None);
        assert_eq!(path_hops(3), Some(3)); // 1-byte hop ids
        assert_eq!(path_hops(0x43), Some(3)); // 2-byte hop ids
        assert_eq!(path_hops(0x82), Some(2)); // 3-byte hop ids
        assert_eq!(path_hash_size(0x43), 2);

        // channel message that came 2 hops with 2-byte hop ids
        let mut f = vec![RESP_CHANNEL_MSG_RECV_V3, 20, 0, 0, 1, 0x42, TXT_TYPE_PLAIN, 1, 2, 3, 4];
        f.extend_from_slice(b"Ann: hi");
        let Some(Frame::Message(m)) = parse(&f) else { panic!("not a message") };
        assert_eq!(m.hops, Some(2));
        assert_eq!(m.channel, Some(1));

        // direct message (no path)
        let mut f = vec![RESP_CONTACT_MSG_RECV_V3, 20, 0, 0, 1, 2, 3, 4, 5, 6, 0xFF, TXT_TYPE_PLAIN, 1, 2, 3, 4];
        f.extend_from_slice(b"hi");
        let Some(Frame::Message(m)) = parse(&f) else { panic!("not a message") };
        assert_eq!(m.hops, None);

        // contact whose route is 4 hops with 3-byte hop ids
        let mut c = vec![RESP_CONTACT];
        c.extend_from_slice(&[9u8; 32]);
        c.extend_from_slice(&[1, 0, 0x84]);
        c.extend_from_slice(&[0u8; MAX_PATH_SIZE]);
        let mut name = [0u8; 32];
        name[..3].copy_from_slice(b"Bob");
        c.extend_from_slice(&name);
        c.extend_from_slice(&[0u8; 12]);
        let Some(Frame::Contact(rec)) = parse(&c) else { panic!("not a contact") };
        assert_eq!(rec.out_path_len, 4);
        assert_eq!(rec.name, "Bob");
    }
}
