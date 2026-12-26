//! A pretend MeshCore companion radio, so the app can be tried without
//! hardware. It answers the same commands with the same frame layouts as the
//! firmware, and now and then "hears" messages and adverts from the mesh.

use crate::protocol::*;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

struct DemoContact {
    key: [u8; 32],
    kind: u8,
    path_len: i8,
    name: String,
    last_advert: u32,
    lat: f64,
    lon: f64,
    lastmod: u32,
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
        let mk = |seed: u8, kind: u8, path: i8, name: &str, ago: u32, lat: f64, lon: f64| DemoContact {
            key: key_from(seed),
            kind,
            path_len: path,
            name: name.to_string(),
            last_advert: now.saturating_sub(ago),
            lat,
            lon,
            lastmod: now.saturating_sub(ago),
        };
        let contacts = vec![
            mk(1, ADV_TYPE_CHAT, 1, "Ridge Hiker", 240, 47.6205, -122.3493),
            mk(2, ADV_TYPE_CHAT, 2, "Harbor Node", 1800, 47.6026, -122.3393),
            mk(3, ADV_TYPE_CHAT, -1, "Maple Base", 7200, 47.6588, -122.3130),
            mk(4, ADV_TYPE_REPEATER, 0, "Hilltop Repeater", 600, 47.6400, -122.3600),
            mk(5, ADV_TYPE_REPEATER, 1, "Water Tower RPT", 3600, 47.6100, -122.3000),
            mk(6, ADV_TYPE_ROOM, 2, "Community Room", 5400, 0.0, 0.0),
            mk(7, ADV_TYPE_SENSOR, 1, "Garden Sensor", 900, 47.6500, -122.3400),
        ];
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
            lat: 47.6097,
            lon: -122.3331,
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
        v.push(0); // flags
        v.push(c.path_len as u8);
        v.extend_from_slice(&[0u8; MAX_PATH_SIZE]);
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
                let mut v = vec![RESP_DEVICE_INFO, 8, 175, 8];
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
                v.push(0);
                v.push(0);
                vec![v]
            }
            CMD_APP_START => {
                let mut v = vec![RESP_SELF_INFO, ADV_TYPE_CHAT, self.tx_power as u8, 22];
                v.extend_from_slice(&self.key);
                v.extend_from_slice(&((self.lat * 1e6) as i32).to_le_bytes());
                v.extend_from_slice(&((self.lon * 1e6) as i32).to_le_bytes());
                v.extend_from_slice(&[0, 1, 0, 0]);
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
                        c.path_len = -1;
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
                let flood = self.contacts[pos].path_len < 0;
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
                    self.contacts[pos].path_len = 2;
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
            let hops = 1 + (self.rand() % 3) as u8;
            let snr = (self.rand() % 40) as f32 / 4.0 - 3.0;
            let f = Self::channel_msg_frame(0, &format!("{who}: {text}"), self.now(), hops, snr);
            out.push(self.rx_log());
            self.offline.push_back(f);
            out.push(vec![PUSH_MSG_WAITING]);
            // every few rounds someone new shows up, or an old friend re-adverts
            if self.chatter_idx == 2 && self.contacts.len() < 12 {
                let c = DemoContact {
                    key: key_from(20),
                    kind: ADV_TYPE_CHAT,
                    path_len: 3,
                    name: "Valley Wanderer".into(),
                    last_advert: self.now(),
                    lat: 47.58,
                    lon: -122.40,
                    lastmod: self.now(),
                };
                out.push(Self::contact_frame(PUSH_NEW_ADVERT, &c));
                self.contacts.push(c);
            } else if self.chatter_idx % 3 == 0 {
                let i = (self.rand() as usize) % self.contacts.len();
                let t = self.now();
                self.contacts[i].last_advert = t;
                self.contacts[i].lastmod = t;
                let mut v = vec![PUSH_ADVERT];
                v.extend_from_slice(&self.contacts[i].key);
                out.push(v);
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
