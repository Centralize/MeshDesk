//! A pretend MeshCore companion radio, so the app can be tried without
//! hardware. It answers the same commands with the same frame layouts as the
//! firmware, and now and then "hears" messages and adverts from the mesh.

use crate::protocol::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

struct DemoContact {
    key: [u8; 32],
    kind: u8,
    flags: u8,
    /// path length byte as the firmware stores it (0xFF = no path yet)
    path_raw: u8,
    path: Vec<u8>,
    name: String,
    last_advert: u32,
    lat: f64,
    lon: f64,
    lastmod: u32,
}

/// Somebody out on the mesh, whether or not the radio keeps them.
struct MeshNode {
    key: [u8; 32],
    kind: u8,
    name: String,
    lat: f64,
    lon: f64,
    /// hops their adverts take to reach us
    hops: u8,
    /// when the radio last heard their advert (0 = not since power-on)
    heard: u32,
    /// how far off their own clock is, in seconds (many never set it)
    clock: i64,
}

impl MeshNode {
    /// the time their own clock puts in an advert
    fn own_time(&self, now: u32) -> u32 {
        (now as i64 + self.clock).max(0) as u32
    }
}

/// A small contact list, so the "full radio" case is easy to see.
const DEMO_MAX_CONTACTS: usize = 60;

const PLACES: &[&str] = &[
    "North Ridge", "Cedar Hill", "Bay View", "Pine Lake", "Old Mill", "Stone Bridge", "Fern Valley", "Eagle Bluff",
    "Creekside", "Summit", "Oak Field", "Lighthouse", "Church Spire", "Grain Silo", "Windmill", "Harbor Crane",
    "Forest Edge", "Moorland", "Dune Top", "Fjord", "Island", "Old Station",
];
const SUFFIXES: &[&str] = &["Repeater", "RPT", "Relay", "Mast", "Node"];

fn fake_path(key: &[u8; 32], n: usize) -> Vec<u8> {
    (0..n).map(|i| key[(i + 3) % 32] ^ 0x5A).collect()
}

fn auto_add_bit(kind: u8) -> u8 {
    match kind {
        ADV_TYPE_CHAT => AUTO_ADD_CHAT,
        ADV_TYPE_REPEATER => AUTO_ADD_REPEATER,
        ADV_TYPE_ROOM => AUTO_ADD_ROOM,
        ADV_TYPE_SENSOR => AUTO_ADD_SENSOR,
        _ => 0,
    }
}

struct Timed {
    at: Instant,
    frame: Vec<u8>,
    queue: bool,
}

pub struct DemoRadio {
    name: String,
    key: [u8; 32],
    freq_mhz: f64,
    bw_khz: f64,
    sf: u8,
    cr: u8,
    tx_power: i8,
    lat: f64,
    lon: f64,
    contacts: Vec<DemoContact>,
    channels: Vec<(String, [u8; 16])>,
    offline: VecDeque<Vec<u8>>,
    scheduled: Vec<Timed>,
    rng: u64,
    next_chatter: Instant,
    chatter_idx: usize,
    clock_offset: i64,
    /// hop id size mode (0 = 1 byte, 1 = 2 bytes, 2 = 3 bytes)
    hash_mode: u8,
    /// everyone out there, saved on the radio or not
    mesh: Vec<MeshNode>,
    /// bit 0 set = only save the types picked in `autoadd`
    manual_add: u8,
    autoadd: u8,
    autoadd_hops: u8,
    next_advert: Instant,
    /// adverts still to come in the busy burst after power-on
    burst: usize,
}

const CHATTER: &[(&str, &str)] = &[
    ("Ridge Hiker", "Anyone hearing me from the north trail?"),
    ("Harbor Node", "Loud and clear, 2 hops via the hilltop repeater."),
    ("Ridge Hiker", "Great, battery at 70%, heading down at 4pm."),
    ("Maple Base", "Weather check: wind picking up near the coast."),
    ("Harbor Node", "Repeater on the water tower is back online."),
    ("Maple Base", "Net check-in at 19:00 tonight, see you all."),
];

fn key_from(seed: u8) -> [u8; 32] {
    let mut k = [0u8; 32];
    let mut x: u32 = 0x9E37_79B9 ^ (seed as u32).wrapping_mul(0x85EB_CA6B);
    for b in k.iter_mut() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = (x & 0xFF) as u8;
    }
    k
}

impl DemoRadio {
    pub fn new() -> Self {
        let now = now_unix();
        let (base_lat, base_lon) = (47.6097, -122.3331);
        let mk = |seed: u8, kind: u8, path: i8, name: &str, ago: u32, lat: f64, lon: f64| {
            let key = key_from(seed);
            DemoContact {
                key,
                kind,
                flags: 0,
                path_raw: if path < 0 { PATH_NONE } else { path as u8 },
                path: fake_path(&key, path.max(0) as usize),
                name: name.to_string(),
                last_advert: now.saturating_sub(ago),
                lat,
                lon,
                lastmod: now.saturating_sub(ago),
            }
        };
        let mut contacts = vec![
            mk(1, ADV_TYPE_CHAT, 1, "Ridge Hiker", 240, 47.6205, -122.3493),
            mk(2, ADV_TYPE_CHAT, 2, "Harbor Node", 1800, 47.6026, -122.3393),
            mk(3, ADV_TYPE_CHAT, -1, "Maple Base", 7200, 47.6588, -122.3130),
            mk(4, ADV_TYPE_REPEATER, 0, "Hilltop Repeater", 600, 47.6400, -122.3600),
            mk(5, ADV_TYPE_REPEATER, 1, "Water Tower RPT", 3600, 47.6100, -122.3000),
            mk(6, ADV_TYPE_ROOM, 2, "Community Room", 5400, 0.0, 0.0),
            mk(7, ADV_TYPE_SENSOR, 1, "Garden Sensor", 900, 47.6500, -122.3400),
        ];
        // the hilltop repeater is a favourite, so the radio never drops it
        contacts[3].flags = CONTACT_FLAG_FAVOURITE;
        let mut mesh: Vec<MeshNode> = contacts
            .iter()
            .zip([1u8, 2, 3, 0, 1, 2, 1])
            .map(|(c, hops)| MeshNode {
                key: c.key,
                kind: c.kind,
                name: c.name.clone(),
                lat: c.lat,
                lon: c.lon,
                hops,
                heard: 0,
                clock: 0,
            })
            .collect();
        mesh.push(MeshNode {
            key: key_from(20),
            kind: ADV_TYPE_CHAT,
            name: "Valley Wanderer".into(),
            lat: 47.58,
            lon: -122.40,
            hops: 3,
            heard: 0,
            clock: 0,
        });
        // a busy mesh: 110 repeaters spread up to ~95 km away; the first
        // ones fill the radio's list, the rest are only heard over the air
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as u32
        };
        for i in 0..PLACES.len() * SUFFIXES.len() {
            let key = key_from(30 + i as u8);
            let name = format!("{} {}", PLACES[i % PLACES.len()], SUFFIXES[i / PLACES.len()]);
            let km = 1.5 + (rnd() % 935) as f64 / 10.0;
            let bearing = (rnd() % 360) as f64 * std::f64::consts::PI / 180.0;
            let (lat, lon) = if rnd() % 12 == 0 {
                (0.0, 0.0) // never shared a location
            } else {
                (
                    base_lat + km * bearing.cos() / 111.0,
                    base_lon + km * bearing.sin() / (111.0 * base_lat.to_radians().cos()),
                )
            };
            let hops = ((km / 14.0) as u8 + (rnd() % 2) as u8).min(7);
            let ago = 600 + rnd() % (20 * 86_400);
            // like real meshes: some repeaters never set their clock (it
            // starts in 1970), some run months behind
            let clock = match i % 9 {
                3 => 5_000_000 - now as i64,
                6 => -285 * 86_400,
                _ => 0,
            };
            let mut heard = 0;
            if contacts.len() < DEMO_MAX_CONTACTS {
                let path = if rnd() % 3 == 0 { -1 } else { hops as i8 };
                let mut c = mk(30 + i as u8, ADV_TYPE_REPEATER, path, &name, ago, lat, lon);
                // the radio stamps lastmod with its own clock; the advert time is theirs
                c.last_advert = (c.last_advert as i64 + clock).max(0) as u32;
                contacts.push(c);
                if ago < 2 * 86_400 {
                    heard = now.saturating_sub(ago);
                }
            }
            mesh.push(MeshNode { key, kind: ADV_TYPE_REPEATER, name, lat, lon, hops, heard, clock });
        }
        let public_secret = [
            0x8b, 0x33, 0x87, 0xe9, 0xc5, 0xcd, 0xea, 0x6a, 0xc9, 0xe5, 0xed, 0xba, 0xa1, 0x15, 0xcd, 0x72,
        ];
        let mut r = DemoRadio {
            name: "Desk Station".into(),
            key: key_from(0),
            freq_mhz: 869.618,
            bw_khz: 62.5,
            sf: 8,
            cr: 8,
            tx_power: 22,
            lat: base_lat,
            lon: base_lon,
            contacts,
            channels: vec![
                ("Public".into(), public_secret),
                ("Hiking Club".into(), [0x42; 16]),
            ],
            offline: VecDeque::new(),
            scheduled: Vec::new(),
            rng: 0x2545_F491_4F6C_DD1D,
            next_chatter: Instant::now() + Duration::from_millis(1500),
            chatter_idx: 0,
            clock_offset: -40,
            hash_mode: 0,
            mesh,
            manual_add: 0,
            autoadd: 0,
            autoadd_hops: 0,
            next_advert: Instant::now() + Duration::from_millis(900),
            burst: 40,
        };
        // messages that arrived while no app was connected
        r.queue_contact_msg(1, "Morning! Made it to the summit, signal is great up here.", now.saturating_sub(3000), Some(1), 6.25);
        r.queue_contact_msg(1, "Can you see my position on the map?", now.saturating_sub(2900), Some(1), 5.5);
        r.queue_contact_msg(2, "Boat ramp is closed today, use the north dock.", now.saturating_sub(1500), None, 9.0);
        r.queue_channel_msg(0, "Harbor Node: Good morning mesh!", now.saturating_sub(4000), 2, 4.0);
        r.queue_channel_msg(0, "Maple Base: Morning! 3 hops from here.", now.saturating_sub(3800), 3, -2.5);
        r.queue_channel_msg(0, "Ridge Hiker: Testing from the ridge, 1 hop.", now.saturating_sub(3300), 1, 7.0);
        r.queue_channel_msg(1, "Ridge Hiker: Trail meetup Saturday 9am at the lot.", now.saturating_sub(2000), 1, 6.0);
        r
    }

    fn rand(&mut self) -> u32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 16) as u32
    }

    fn now(&self) -> u32 {
        (now_unix() as i64 + self.clock_offset) as u32
    }

    fn contact_frame(code: u8, c: &DemoContact) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(&c.key);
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
        v.extend_from_slice(&((c.lat * 1e6) as i32).to_le_bytes());
        v.extend_from_slice(&((c.lon * 1e6) as i32).to_le_bytes());
        v.extend_from_slice(&c.lastmod.to_le_bytes());
        v
    }

    fn key_frame(code: u8, key: &[u8; 32]) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(key);
        v
    }

    /// Find a free slot like the firmware does: a free one, or (if allowed)
    /// the oldest non-favourite. Some(Some(key)) = that key was dropped.
    fn make_room(&mut self) -> Option<Option<[u8; 32]>> {
        if self.contacts.len() < DEMO_MAX_CONTACTS {
            return Some(None);
        }
        if self.autoadd & AUTO_ADD_OVERWRITE_OLDEST == 0 {
            return None;
        }
        let i = self
            .contacts
            .iter()
            .enumerate()
            .filter(|(_, c)| c.flags & CONTACT_FLAG_FAVOURITE == 0)
            .min_by_key(|(_, c)| c.lastmod)
            .map(|(i, _)| i)?;
        Some(Some(self.contacts.remove(i).key))
    }

    /// One advert arrives from the mesh; answer the app the way the
    /// firmware's onAdvertRecv does.
    fn hear_advert(&mut self, idx: usize) -> Vec<Vec<u8>> {
        let now = self.now();
        let n = &mut self.mesh[idx];
        n.heard = now;
        let own = n.own_time(now);
        let (key, kind, hops) = (n.key, n.kind, n.hops);
        let (name, lat, lon) = (n.name.clone(), n.lat, n.lon);
        if let Some(c) = self.contacts.iter_mut().find(|c| c.key == key) {
            c.last_advert = own;
            c.lastmod = now;
            c.name = name;
            c.lat = lat;
            c.lon = lon;
            return vec![Self::key_frame(PUSH_ADVERT, &key)];
        }
        let fresh = DemoContact {
            key,
            kind,
            flags: 0,
            path_raw: PATH_NONE,
            path: Vec::new(),
            name,
            last_advert: own,
            lat,
            lon,
            lastmod: now,
        };
        let wanted = self.manual_add & 1 == 0 || self.autoadd & auto_add_bit(kind) != 0;
        let near = self.autoadd_hops == 0 || hops < self.autoadd_hops;
        if !wanted || !near {
            return vec![Self::contact_frame(PUSH_NEW_ADVERT, &fresh)];
        }
        match self.make_room() {
            Some(dropped) => {
                let mut out = Vec::new();
                if let Some(k) = dropped {
                    out.push(Self::key_frame(PUSH_CONTACT_DELETED, &k));
                }
                self.contacts.push(fresh);
                out.push(Self::key_frame(PUSH_ADVERT, &key));
                out
            }
            None => vec![Self::contact_frame(PUSH_NEW_ADVERT, &fresh), vec![PUSH_CONTACTS_FULL]],
        }
    }

    fn contact_msg_frame(&self, seed: u8, text: &str, ts: u32, hops: Option<u8>, snr: f32) -> Vec<u8> {
        let mut v = vec![RESP_CONTACT_MSG_RECV_V3, (snr * 4.0) as i8 as u8, 0, 0];
        v.extend_from_slice(&key_from(seed)[..6]);
        v.push(hops.unwrap_or(0xFF));
        v.push(TXT_TYPE_PLAIN);
        v.extend_from_slice(&ts.to_le_bytes());
        v.extend_from_slice(text.as_bytes());
        v
    }

    fn queue_contact_msg(&mut self, seed: u8, text: &str, ts: u32, hops: Option<u8>, snr: f32) {
        let f = self.contact_msg_frame(seed, text, ts, hops, snr);
        self.offline.push_back(f);
    }

    fn channel_msg_frame(ch: u8, text: &str, ts: u32, hops: u8, snr: f32) -> Vec<u8> {
        let mut v = vec![RESP_CHANNEL_MSG_RECV_V3, (snr * 4.0) as i8 as u8, 0, 0, ch, hops, TXT_TYPE_PLAIN];
        v.extend_from_slice(&ts.to_le_bytes());
        v.extend_from_slice(text.as_bytes());
        v
    }

    fn queue_channel_msg(&mut self, ch: u8, text: &str, ts: u32, hops: u8, snr: f32) {
        self.offline.push_back(Self::channel_msg_frame(ch, text, ts, hops, snr));
    }

    fn schedule(&mut self, after_ms: u64, frame: Vec<u8>, queue: bool) {
        self.scheduled.push(Timed { at: Instant::now() + Duration::from_millis(after_ms), frame, queue });
    }

    fn rx_log(&mut self) -> Vec<u8> {
        let snr = (self.rand() % 48) as i8 - 16; // quarter dB
        let rssi = -(60 + (self.rand() % 55) as i32) as i8;
        let mut v = vec![PUSH_LOG_RX_DATA, snr as u8, rssi as u8];
        let n = 20 + (self.rand() % 60) as usize;
        for _ in 0..n {
            let b = self.rand() as u8;
            v.push(b);
        }
        v
    }

    /// Answer one command frame.
    pub fn handle(&mut self, cmd: &[u8]) -> Vec<Vec<u8>> {
        let Some(&code) = cmd.first() else { return vec![] };
        let ok = || vec![vec![RESP_OK]];
        let err = |e: u8| vec![vec![RESP_ERR, e]];
        match code {
            CMD_DEVICE_QUERY => {
                // protocol v10: device info ends with repeat + hop id size
                let mut v = vec![RESP_DEVICE_INFO, 10, (DEMO_MAX_CONTACTS / 2) as u8, 8];
                v.extend_from_slice(&123456u32.to_le_bytes());
                let mut date = [0u8; 12];
                date[..11].copy_from_slice(b"01 Nov 2026");
                v.extend_from_slice(&date);
                let mut m = [0u8; 40];
                m[..13].copy_from_slice(b"Demo ESP32 S3");
                v.extend_from_slice(&m);
                let mut ver = [0u8; 20];
                ver[..9].copy_from_slice(b"demo-1.0 ");
                v.extend_from_slice(&ver);
                v.push(0); // not repeating
                v.push(self.hash_mode);
                vec![v]
            }
            CMD_SET_PATH_HASH_MODE if cmd.len() >= 3 && cmd[1] == 0 => {
                if cmd[2] >= 3 {
                    return err(6);
                }
                self.hash_mode = cmd[2];
                ok()
            }
            CMD_APP_START => {
                let mut v = vec![RESP_SELF_INFO, ADV_TYPE_CHAT, self.tx_power as u8, 22];
                v.extend_from_slice(&self.key);
                v.extend_from_slice(&((self.lat * 1e6) as i32).to_le_bytes());
                v.extend_from_slice(&((self.lon * 1e6) as i32).to_le_bytes());
                // multi acks, location policy, telemetry, manual add
                v.extend_from_slice(&[0, 1, 0, self.manual_add]);
                v.extend_from_slice(&((self.freq_mhz * 1000.0).round() as u32).to_le_bytes());
                v.extend_from_slice(&((self.bw_khz * 1000.0).round() as u32).to_le_bytes());
                v.push(self.sf);
                v.push(self.cr);
                v.extend_from_slice(self.name.as_bytes());
                vec![v]
            }
            CMD_GET_CONTACTS => {
                let since = if cmd.len() >= 5 { u32::from_le_bytes([cmd[1], cmd[2], cmd[3], cmd[4]]) } else { 0 };
                let mut out = vec![];
                let mut start = vec![RESP_CONTACTS_START];
                start.extend_from_slice(&(self.contacts.len() as u32).to_le_bytes());
                out.push(start);
                let mut most_recent = 0;
                for c in &self.contacts {
                    if c.lastmod > since {
                        out.push(Self::contact_frame(RESP_CONTACT, c));
                        most_recent = most_recent.max(c.lastmod);
                    }
                }
                let mut end = vec![RESP_END_OF_CONTACTS];
                end.extend_from_slice(&most_recent.to_le_bytes());
                out.push(end);
                out
            }
            CMD_GET_DEVICE_TIME => {
                let mut v = vec![RESP_CURR_TIME];
                v.extend_from_slice(&self.now().to_le_bytes());
                vec![v]
            }
            CMD_SET_DEVICE_TIME if cmd.len() >= 5 => {
                let t = u32::from_le_bytes([cmd[1], cmd[2], cmd[3], cmd[4]]);
                if t >= self.now() {
                    self.clock_offset = t as i64 - now_unix() as i64;
                    ok()
                } else {
                    err(6)
                }
            }
            CMD_SEND_SELF_ADVERT => {
                let rx = self.rx_log();
                self.schedule(600, rx, false);
                ok()
            }
            CMD_SET_ADVERT_NAME if cmd.len() >= 2 => {
                self.name = String::from_utf8_lossy(&cmd[1..]).into_owned();
                ok()
            }
            CMD_SET_ADVERT_LATLON if cmd.len() >= 9 => {
                self.lat = i32::from_le_bytes([cmd[1], cmd[2], cmd[3], cmd[4]]) as f64 / 1e6;
                self.lon = i32::from_le_bytes([cmd[5], cmd[6], cmd[7], cmd[8]]) as f64 / 1e6;
                ok()
            }
            CMD_SYNC_NEXT_MESSAGE => match self.offline.pop_front() {
                Some(f) => vec![f],
                None => vec![vec![RESP_NO_MORE_MESSAGES]],
            },
            CMD_SET_RADIO_PARAMS if cmd.len() >= 11 => {
                let f = u32::from_le_bytes([cmd[1], cmd[2], cmd[3], cmd[4]]);
                let b = u32::from_le_bytes([cmd[5], cmd[6], cmd[7], cmd[8]]);
                let sf = cmd[9];
                let cr = cmd[10];
                if (150_000..=2_500_000).contains(&f) && (5..=12).contains(&sf) && (5..=8).contains(&cr) && (7000..=500_000).contains(&b) {
                    self.freq_mhz = f as f64 / 1000.0;
                    self.bw_khz = b as f64 / 1000.0;
                    self.sf = sf;
                    self.cr = cr;
                    ok()
                } else {
                    err(6)
                }
            }
            CMD_SET_RADIO_TX_POWER if cmd.len() >= 2 => {
                let p = cmd[1] as i8;
                if (-9..=22).contains(&p) {
                    self.tx_power = p;
                    ok()
                } else {
                    err(6)
                }
            }
            CMD_RESET_PATH if cmd.len() >= 33 => {
                match self.contacts.iter_mut().find(|c| c.key[..] == cmd[1..33]) {
                    Some(c) => {
                        c.path_raw = PATH_NONE;
                        c.path.clear();
                        ok()
                    }
                    None => err(2),
                }
            }
            CMD_REMOVE_CONTACT if cmd.len() >= 33 => {
                let before = self.contacts.len();
                self.contacts.retain(|c| c.key[..] != cmd[1..33]);
                if self.contacts.len() < before { ok() } else { err(2) }
            }
            CMD_ADD_UPDATE_CONTACT if cmd.len() >= 144 => {
                let mut key = [0u8; 32];
                key.copy_from_slice(&cmd[1..33]);
                let path_raw = cmd[35];
                let plen = path_byte_len(path_raw).min(MAX_PATH_SIZE);
                let name = {
                    let s = &cmd[100..132];
                    let end = s.iter().position(|&c| c == 0).unwrap_or(32);
                    String::from_utf8_lossy(&s[..end]).into_owned()
                };
                let u32_at = |i: usize| u32::from_le_bytes([cmd[i], cmd[i + 1], cmd[i + 2], cmd[i + 3]]);
                let now = self.now();
                let rec = DemoContact {
                    key,
                    kind: cmd[33],
                    flags: cmd[34],
                    path_raw,
                    path: cmd[36..36 + plen].to_vec(),
                    name,
                    last_advert: u32_at(132),
                    lat: u32_at(136) as i32 as f64 / 1e6,
                    lon: u32_at(140) as i32 as f64 / 1e6,
                    // optional last-heard time from the app, else "now"
                    lastmod: if cmd.len() >= 148 { u32_at(144) } else { now },
                };
                if let Some(c) = self.contacts.iter_mut().find(|c| c.key == key) {
                    *c = rec;
                    return ok();
                }
                match self.make_room() {
                    Some(dropped) => {
                        self.contacts.push(rec);
                        let mut out = Vec::new();
                        if let Some(k) = dropped {
                            out.push(Self::key_frame(PUSH_CONTACT_DELETED, &k));
                        }
                        out.push(vec![RESP_OK]);
                        out
                    }
                    None => err(3), // table full
                }
            }
            CMD_SET_OTHER_PARAMS if cmd.len() >= 2 => {
                self.manual_add = cmd[1];
                ok()
            }
            CMD_SET_AUTOADD_CONFIG if cmd.len() >= 2 => {
                self.autoadd = cmd[1];
                self.autoadd_hops = cmd.get(2).copied().unwrap_or(0).min(64);
                ok()
            }
            CMD_GET_AUTOADD_CONFIG => vec![vec![RESP_AUTOADD_CONFIG, self.autoadd, self.autoadd_hops]],
            CMD_GET_ADVERT_PATH if cmd.len() >= 34 => {
                let Some(n) = self.mesh.iter().find(|n| n.heard > 0 && n.key[..] == cmd[2..34]) else {
                    return err(2);
                };
                let size = self.hash_mode as usize + 1;
                let mut v = vec![RESP_ADVERT_PATH];
                v.extend_from_slice(&n.heard.to_le_bytes());
                v.push((self.hash_mode << 6) | n.hops);
                v.extend_from_slice(&fake_path(&n.key, n.hops as usize * size));
                vec![v]
            }
            CMD_SHARE_CONTACT => ok(),
            CMD_GET_BATT_AND_STORAGE => {
                let mut v = vec![RESP_BATT_AND_STORAGE];
                let mv = 3950u16 + (self.rand() % 40) as u16;
                v.extend_from_slice(&mv.to_le_bytes());
                v.extend_from_slice(&38u32.to_le_bytes());
                v.extend_from_slice(&1408u32.to_le_bytes());
                vec![v]
            }
            CMD_GET_CHANNEL if cmd.len() >= 2 => {
                let idx = cmd[1] as usize;
                if idx >= 8 {
                    return err(2);
                }
                let (name, secret) = self.channels.get(idx).cloned().unwrap_or((String::new(), [0u8; 16]));
                let mut v = vec![RESP_CHANNEL_INFO, idx as u8];
                let mut n = [0u8; 32];
                let nb = name.as_bytes();
                n[..nb.len().min(31)].copy_from_slice(&nb[..nb.len().min(31)]);
                v.extend_from_slice(&n);
                v.extend_from_slice(&secret);
                vec![v]
            }
            CMD_SET_CHANNEL if cmd.len() >= 50 => {
                let idx = cmd[1] as usize;
                if idx >= 8 {
                    return err(2);
                }
                let name = {
                    let s = &cmd[2..34];
                    let end = s.iter().position(|&c| c == 0).unwrap_or(32);
                    String::from_utf8_lossy(&s[..end]).into_owned()
                };
                let mut secret = [0u8; 16];
                secret.copy_from_slice(&cmd[34..50]);
                while self.channels.len() <= idx {
                    self.channels.push((String::new(), [0u8; 16]));
                }
                self.channels[idx] = (name, secret);
                ok()
            }
            CMD_SEND_TXT_MSG if cmd.len() >= 14 => {
                let prefix = &cmd[7..13];
                let text = String::from_utf8_lossy(&cmd[13..]).into_owned();
                let Some(pos) = self.contacts.iter().position(|c| &c.key[..6] == prefix) else {
                    return err(2);
                };
                let flood = self.contacts[pos].path_raw == PATH_NONE;
                let ack = self.rand();
                let trip = 900 + (self.rand() % 1800) as u64;
                let mut sent = vec![RESP_SENT, flood as u8];
                sent.extend_from_slice(&ack.to_le_bytes());
                sent.extend_from_slice(&(if flood { 12000u32 } else { 6000u32 }).to_le_bytes());
                let mut confirm = vec![PUSH_SEND_CONFIRMED];
                confirm.extend_from_slice(&ack.to_le_bytes());
                confirm.extend_from_slice(&(trip as u32).to_le_bytes());
                self.schedule(trip, confirm, false);
                if flood {
                    // a flood reply teaches the radio a direct path
                    let size = self.hash_mode as usize + 1;
                    let c = &mut self.contacts[pos];
                    c.path_raw = (self.hash_mode << 6) | 2;
                    c.path = fake_path(&c.key, 2 * size);
                    let mut p = vec![PUSH_PATH_UPDATED];
                    p.extend_from_slice(&self.contacts[pos].key);
                    self.schedule(trip + 50, p, false);
                }
                if self.contacts[pos].kind == ADV_TYPE_CHAT {
                    let seed = (1..=7).find(|s| key_from(*s)[..6] == *prefix).unwrap_or(1);
                    let reply = demo_reply(&text);
                    let ts = self.now() + 3;
                    let f = self.contact_msg_frame(seed, &reply, ts, Some(1), 5.75);
                    self.schedule(trip + 2200, f, true);
                }
                vec![sent]
            }
            CMD_SEND_CHANNEL_TXT_MSG if cmd.len() >= 8 => {
                let ch = cmd[2];
                if (ch as usize) >= self.channels.len() {
                    return err(2);
                }
                let rx = self.rx_log();
                self.schedule(400, rx, false);
                ok()
            }
            CMD_REBOOT => vec![],
            _ => err(1),
        }
    }

    /// Things the mesh does by itself.
    pub fn tick(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let now = Instant::now();
        let mut due = Vec::new();
        self.scheduled.retain(|t| {
            if t.at <= now {
                due.push((t.frame.clone(), t.queue));
                false
            } else {
                true
            }
        });
        for (frame, queue) in due {
            if queue {
                self.offline.push_back(frame);
                out.push(vec![PUSH_MSG_WAITING]);
            } else {
                out.push(frame);
            }
        }
        if now >= self.next_chatter {
            self.next_chatter = now + Duration::from_millis(9000 + (self.rand() % 9000) as u64);
            let (who, text) = CHATTER[self.chatter_idx % CHATTER.len()];
            self.chatter_idx += 1;
            // path byte as real meshes with 2-byte hop ids send it:
            // top bits = id size - 1, low 6 bits = hop count
            let hops = 0x40 | (1 + (self.rand() % 3) as u8);
            let snr = (self.rand() % 40) as f32 / 4.0 - 3.0;
            let f = Self::channel_msg_frame(0, &format!("{who}: {text}"), self.now(), hops, snr);
            out.push(self.rx_log());
            self.offline.push_back(f);
            out.push(vec![PUSH_MSG_WAITING]);
            // a new person shows up after a little while
            if self.chatter_idx == 2 {
                if let Some(i) = self.mesh.iter().position(|n| n.key == key_from(20)) {
                    out.extend(self.hear_advert(i));
                }
            }
        }
        // a busy mesh: lots of adverts right after power-on, then a steady trickle
        if now >= self.next_advert && !self.mesh.is_empty() {
            let count = if self.burst > 0 { self.burst.min(4) } else { 1 };
            self.burst -= count.min(self.burst);
            let wait = if self.burst > 0 { 100 } else { 3000 + (self.rand() % 5000) as u64 };
            self.next_advert = now + Duration::from_millis(wait);
            for _ in 0..count {
                let unheard: Vec<usize> = (0..self.mesh.len()).filter(|&i| self.mesh[i].heard == 0).collect();
                let i = if !unheard.is_empty() && self.rand() % 4 != 0 {
                    unheard[self.rand() as usize % unheard.len()]
                } else {
                    self.rand() as usize % self.mesh.len()
                };
                out.extend(self.hear_advert(i));
            }
        }
        out
    }
}

fn demo_reply(text: &str) -> String {
    let t = text.to_lowercase();
    if t.contains("hello") || t.contains("hi") {
        "Hey! Hearing you fine from here.".into()
    } else if t.contains('?') {
        "Good question, I'll check and get back to you.".into()
    } else {
        format!("Got it: \"{}\"", truncate_utf8(text, 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(frames: &[Vec<u8>]) -> Vec<u8> {
        frames.iter().map(|f| f[0]).collect()
    }

    fn strangers(r: &DemoRadio) -> Vec<usize> {
        (0..r.mesh.len())
            .filter(|&i| r.mesh[i].kind == ADV_TYPE_REPEATER && !r.contacts.iter().any(|c| c.key == r.mesh[i].key))
            .collect()
    }

    #[test]
    fn full_radio_follows_the_firmware_rules() {
        let mut r = DemoRadio::new();
        assert_eq!(r.contacts.len(), DEMO_MAX_CONTACTS);
        let out = strangers(&r);
        // full and no overwrite: reported to the app, not saved
        assert_eq!(codes(&r.hear_advert(out[0])), vec![PUSH_NEW_ADVERT, PUSH_CONTACTS_FULL]);
        // adding one by hand is refused as "table full"
        let rec = ContactRec {
            pub_key: r.mesh[out[0]].key,
            kind: ADV_TYPE_REPEATER,
            path_raw: PATH_NONE,
            name: "By hand".into(),
            ..Default::default()
        };
        assert_eq!(r.handle(&cmd_add_update_contact(&rec)), vec![vec![RESP_ERR, 3]]);
        // with overwrite on, the oldest non-favourite makes room
        assert_eq!(r.handle(&cmd_set_autoadd(AUTO_ADD_OVERWRITE_OLDEST, 0)), vec![vec![RESP_OK]]);
        assert_eq!(codes(&r.hear_advert(out[1])), vec![PUSH_CONTACT_DELETED, PUSH_ADVERT]);
        assert_eq!(r.contacts.len(), DEMO_MAX_CONTACTS);
        assert!(r.contacts.iter().any(|c| c.flags & CONTACT_FLAG_FAVOURITE != 0), "favourite stays");
        // remove one, then adding by hand works and comes back in the list
        let gone = r.contacts.iter().find(|c| c.kind == ADV_TYPE_REPEATER && c.flags == 0).unwrap().key;
        let mut rm = vec![CMD_REMOVE_CONTACT];
        rm.extend_from_slice(&gone);
        assert_eq!(r.handle(&rm), vec![vec![RESP_OK]]);
        assert_eq!(r.handle(&cmd_add_update_contact(&rec)), vec![vec![RESP_OK]]);
        assert!(r.contacts.iter().any(|c| c.name == "By hand"));
        // only people are saved now, and only within 2 hops
        r.handle(&cmd_set_manual_add(true));
        r.handle(&cmd_set_autoadd(AUTO_ADD_CHAT, 2));
        assert_eq!(r.handle(&[CMD_GET_AUTOADD_CONFIG]), vec![vec![RESP_AUTOADD_CONFIG, AUTO_ADD_CHAT, 2]]);
        let next = strangers(&r)[0];
        assert_eq!(codes(&r.hear_advert(next)), vec![PUSH_NEW_ADVERT]);
        // and the radio remembers how that advert travelled
        let key = r.mesh[next].key;
        let resp = r.handle(&cmd_get_advert_path(&key));
        assert_eq!(resp[0][0], RESP_ADVERT_PATH);
        assert_eq!(path_hops(resp[0][5]), Some(r.mesh[next].hops));
        // never-heard nodes have no advert path
        let quiet = strangers(&r).into_iter().find(|&i| r.mesh[i].heard == 0).unwrap();
        let key = r.mesh[quiet].key;
        assert_eq!(r.handle(&cmd_get_advert_path(&key)), vec![vec![RESP_ERR, 2]]);
    }
}
