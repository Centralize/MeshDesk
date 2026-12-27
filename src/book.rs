//! The address book kept on this PC: every node the radio has told us
//! about, whether or not it is still stored on the radio. A busy mesh has
//! more nodes than the radio can hold, so the radio keeps the useful ones
//! (people you talk to, the closest repeaters) and the rest wait here until
//! they're needed.
//!
//! Repeaters forward messages whether or not they are on your contact list,
//! so taking far-away repeaters off the radio doesn't shorten your reach.

use crate::protocol as p;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Nodes not heard for this long are treated as gone when tidying.
pub const STALE_SECS: u32 = 14 * 86400;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BookEntry {
    pub kind: u8,
    pub flags: u8,
    /// stored route: raw path-length byte (0xFF = none) and its bytes (hex)
    pub path_raw: u8,
    pub path: String,
    pub name: String,
    /// the node's own clock in its last advert; often wrong (many repeaters
    /// never set their clock), so only shown as a hint
    pub last_advert: u32,
    pub lat: f64,
    pub lon: f64,
    /// when your radio or this PC last heard it (clocks the app keeps in
    /// sync); 0 = not known
    pub heard: u32,
    /// hops of the last advert heard from it
    pub advert_hops: Option<u8>,
}

impl Default for BookEntry {
    fn default() -> Self {
        BookEntry {
            kind: 0,
            flags: 0,
            path_raw: p::PATH_NONE,
            path: String::new(),
            name: String::new(),
            last_advert: 0,
            lat: 0.0,
            lon: 0.0,
            heard: 0,
            advert_hops: None,
        }
    }
}

impl BookEntry {
    pub fn from_rec(rec: &p::ContactRec) -> Self {
        let mut e = BookEntry::default();
        e.update(rec);
        e
    }

    /// Take the radio's latest copy of the node (route, name, place).
    pub fn update(&mut self, rec: &p::ContactRec) {
        self.kind = rec.kind;
        self.flags = rec.flags;
        self.path_raw = rec.path_raw;
        self.path = p::hex(&rec.path);
        if !rec.name.is_empty() {
            self.name = rec.name.clone();
        }
        self.last_advert = self.last_advert.max(rec.last_advert);
        if rec.lat != 0.0 || rec.lon != 0.0 {
            self.lat = rec.lat;
            self.lon = rec.lon;
        }
    }

    /// Fold in another copy (e.g. one saved earlier), keeping the newest facts.
    pub fn merge(&mut self, other: &BookEntry) {
        if other.heard > self.heard {
            self.heard = other.heard;
        }
        if self.advert_hops.is_none() {
            self.advert_hops = other.advert_hops;
        }
        if self.name.is_empty() {
            self.name = other.name.clone();
        }
        if self.lat == 0.0 && self.lon == 0.0 {
            self.lat = other.lat;
            self.lon = other.lon;
        }
        self.last_advert = self.last_advert.max(other.last_advert);
    }

    pub fn to_rec(&self, key: [u8; 32]) -> p::ContactRec {
        p::ContactRec {
            pub_key: key,
            kind: self.kind,
            flags: self.flags,
            out_path_len: p::path_hops(self.path_raw).map(|h| h as i8).unwrap_or(-1),
            path_raw: self.path_raw,
            path: p::parse_hex(&self.path).unwrap_or_default(),
            name: self.name.clone(),
            last_advert: self.last_advert,
            lat: self.lat,
            lon: self.lon,
            // tell the radio when it was really last heard; 1 = "long ago"
            // (0 would make the radio stamp it as heard just now)
            lastmod: p::trusted_time(self.heard, p::now_unix()).unwrap_or(1),
        }
    }

    pub fn favourite(&self) -> bool {
        self.flags & p::CONTACT_FLAG_FAVOURITE != 0
    }

    pub fn has_location(&self) -> bool {
        self.lat != 0.0 || self.lon != 0.0
    }

    /// Hops away: from its last advert, else from the stored route.
    pub fn hops(&self) -> Option<u8> {
        self.advert_hops.or_else(|| p::path_hops(self.path_raw))
    }

    /// When it was last heard, by our own clocks only (0 = not known).
    /// The node's own advert time is never used: its clock may be unset.
    pub fn seen(&self, now: u32) -> u32 {
        p::trusted_time(self.heard, now).unwrap_or(0)
    }
}

pub fn key_from_hex(s: &str) -> Option<[u8; 32]> {
    let v = p::parse_hex(s)?;
    v.try_into().ok()
}

/// Great-circle distance in km.
pub fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, lo1, la2, lo2) = (a.0.to_radians(), a.1.to_radians(), b.0.to_radians(), b.1.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powi(2) + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

/// What "closest" means when choosing repeaters to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closest {
    /// by GPS distance from this radio's location
    Distance,
    /// by how many hops away their adverts came from
    Hops,
    /// the ones heard most recently
    Recent,
}

impl Closest {
    pub fn from_u8(v: u8) -> Closest {
        match v {
            1 => Closest::Hops,
            2 => Closest::Recent,
            _ => Closest::Distance,
        }
    }
    pub fn as_u8(self) -> u8 {
        match self {
            Closest::Distance => 0,
            Closest::Hops => 1,
            Closest::Recent => 2,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Closest::Distance => "Distance (GPS)",
            Closest::Hops => "Fewest hops",
            Closest::Recent => "Heard most recently",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TidyPlan {
    /// repeaters to take off the radio (they stay in the book)
    pub remove: Vec<[u8; 32]>,
    /// repeaters to put on the radio
    pub add: Vec<[u8; 32]>,
    /// how many repeaters would be on the radio afterwards
    pub kept: usize,
    /// how many repeaters this PC knows in total
    pub known: usize,
    /// e.g. "no location set, so using hops"
    pub note: Option<String>,
}

impl TidyPlan {
    pub fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.add.is_empty()
    }
}

/// Choose which repeaters belong on the radio: favourites always, then the
/// closest ones up to `keep` in total. `free` is how many empty slots the
/// radio has now.
pub fn plan_tidy(
    book: &HashMap<String, BookEntry>,
    on_radio: &HashSet<String>,
    keep: usize,
    by: Closest,
    me: Option<(f64, f64)>,
    free: usize,
    now: u32,
) -> TidyPlan {
    let mut plan = TidyPlan::default();
    let by = if by == Closest::Distance && me.is_none() {
        plan.note = Some("This radio has no location set, so \"closest\" uses hop count instead.".into());
        Closest::Hops
    } else {
        by
    };
    let repeaters: Vec<(&String, &BookEntry)> = book.iter().filter(|(_, e)| e.kind == p::ADV_TYPE_REPEATER).collect();
    plan.known = repeaters.len();

    let favourites: Vec<&String> =
        repeaters.iter().filter(|(k, e)| e.favourite() && on_radio.contains(*k)).map(|(k, _)| *k).collect();
    let mut rest: Vec<(&String, &BookEntry, bool, Option<f64>)> = repeaters
        .iter()
        .filter(|(k, e)| !(e.favourite() && on_radio.contains(*k)))
        .map(|(k, e)| {
            let stale = now.saturating_sub(e.seen(now)) > STALE_SECS;
            let metric = match by {
                Closest::Distance => match me {
                    Some(m) if e.has_location() => Some(distance_km(m, (e.lat, e.lon))),
                    _ => None,
                },
                Closest::Hops => e.hops().map(|h| h as f64),
                Closest::Recent => None,
            };
            (*k, *e, stale, metric)
        })
        .collect();
    // fresh before stale, measured before unknown, smaller first, then newest
    rest.sort_by(|a, b| {
        a.2.cmp(&b.2)
            .then(a.3.is_none().cmp(&b.3.is_none()))
            .then(a.3.unwrap_or(0.0).partial_cmp(&b.3.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal))
            .then(b.1.seen(now).cmp(&a.1.seen(now)))
            .then(a.0.cmp(b.0))
    });

    let room = keep.saturating_sub(favourites.len());
    let chosen: HashSet<&String> = favourites.iter().copied().chain(rest.iter().take(room).map(|r| r.0)).collect();

    for (k, _) in &repeaters {
        if on_radio.contains(*k) && !chosen.contains(k) {
            if let Some(key) = key_from_hex(k) {
                plan.remove.push(key);
            }
        }
    }
    let mut slots = free + plan.remove.len();
    for r in rest.iter().take(room) {
        if slots == 0 {
            break;
        }
        if !on_radio.contains(r.0) {
            if let Some(key) = key_from_hex(r.0) {
                plan.add.push(key);
                slots -= 1;
            }
        }
    }
    let on_now = repeaters.iter().filter(|(k, _)| on_radio.contains(*k)).count();
    plan.kept = on_now - plan.remove.len() + plan.add.len();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rep(i: u8, lat: f64, hops: Option<u8>, heard: u32) -> (String, BookEntry) {
        let mut key = [0u8; 32];
        key[0] = i;
        let e = BookEntry {
            kind: p::ADV_TYPE_REPEATER,
            name: format!("R{i}"),
            lat,
            lon: 10.0,
            heard,
            advert_hops: hops,
            ..Default::default()
        };
        (p::hex(&key), e)
    }

    #[test]
    fn keeps_the_closest_repeaters() {
        let now = 2_000_000_000;
        let me = Some((55.0, 10.0));
        // R1..R6 at growing distance north of us
        let book: HashMap<String, BookEntry> =
            (1..=6).map(|i| rep(i, 55.0 + i as f64 * 0.1, Some(i), now - 60)).collect();
        // on the radio now: the far ones R4, R5, R6
        let on: HashSet<String> = [4u8, 5, 6].iter().map(|&i| rep(i, 0.0, None, 0).0).collect();
        let plan = plan_tidy(&book, &on, 3, Closest::Distance, me, 0, now);
        let ids = |v: &Vec<[u8; 32]>| -> Vec<u8> {
            let mut x: Vec<u8> = v.iter().map(|k| k[0]).collect();
            x.sort();
            x
        };
        assert_eq!(ids(&plan.remove), vec![4, 5, 6]);
        assert_eq!(ids(&plan.add), vec![1, 2, 3]);
        assert_eq!(plan.kept, 3);
    }

    #[test]
    fn favourites_stay_and_no_room_means_no_adds() {
        let now = 2_000_000_000;
        let mut book: HashMap<String, BookEntry> =
            (1..=4).map(|i| rep(i, 55.0 + i as f64 * 0.1, None, now - 60)).collect();
        // R4 is far but starred
        let k4 = rep(4, 0.0, None, 0).0;
        book.get_mut(&k4).unwrap().flags = p::CONTACT_FLAG_FAVOURITE;
        let on: HashSet<String> = [k4.clone()].into_iter().collect();
        // keep 2: R4 (favourite) + the closest (R1); radio has no free slot
        let plan = plan_tidy(&book, &on, 2, Closest::Distance, Some((55.0, 10.0)), 0, now);
        assert!(plan.remove.is_empty());
        assert!(plan.add.is_empty());
        // one free slot: R1 goes on
        let plan = plan_tidy(&book, &on, 2, Closest::Distance, Some((55.0, 10.0)), 1, now);
        assert_eq!(plan.add.iter().map(|k| k[0]).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn stale_and_unknown_go_last() {
        let now = 2_000_000_000;
        let mut book = HashMap::new();
        let (k1, e1) = rep(1, 55.0, Some(1), now - STALE_SECS - 10); // close but gone
        let (k2, e2) = rep(2, 0.0, None, now - 60); // no hops known
        let (k3, e3) = rep(3, 0.0, Some(5), now - 60);
        book.insert(k1, e1);
        book.insert(k2, e2);
        book.insert(k3, e3);
        // no location: distance falls back to hops
        let plan = plan_tidy(&book, &HashSet::new(), 1, Closest::Distance, None, 10, now);
        assert!(plan.note.is_some());
        assert_eq!(plan.add.iter().map(|k| k[0]).collect::<Vec<_>>(), vec![3]);
    }

    #[test]
    fn distance_is_sane() {
        // Copenhagen to Aarhus is about 157 km
        let d = distance_km((55.6761, 12.5683), (56.1629, 10.2039));
        assert!((150.0..165.0).contains(&d), "{d}");
    }

    #[test]
    fn entry_round_trips_to_a_contact_record() {
        let rec = p::ContactRec {
            pub_key: [3u8; 32],
            kind: p::ADV_TYPE_REPEATER,
            flags: 1,
            out_path_len: 2,
            path_raw: 0x42,
            path: vec![1, 2, 3, 4],
            name: "Hill".into(),
            last_advert: 1234,
            lat: 55.5,
            lon: 9.25,
            lastmod: 0,
        };
        let e = BookEntry::from_rec(&rec);
        let back = e.to_rec([3u8; 32]);
        assert_eq!(back.path_raw, 0x42);
        assert_eq!(back.path, vec![1, 2, 3, 4]);
        assert_eq!(back.out_path_len, 2);
        let cmd = p::cmd_add_update_contact(&back);
        // never heard by us: sent as "long ago", so the radio doesn't call it fresh
        assert_eq!(cmd.len(), 1 + 32 + 3 + 64 + 32 + 4 + 8 + 4);
        assert_eq!(cmd[0], p::CMD_ADD_UPDATE_CONTACT);
        assert_eq!(cmd[35], 0x42);
        assert_eq!(&cmd[36..40], &[1, 2, 3, 4]);
        assert_eq!(&cmd[144..148], &1u32.to_le_bytes());
    }

    #[test]
    fn a_nodes_own_clock_never_counts_as_last_heard() {
        let now = p::now_unix();
        // a repeater whose clock was never set (adverts say early 1970)
        let mut e = BookEntry { kind: p::ADV_TYPE_REPEATER, last_advert: 5_000_000, ..Default::default() };
        assert_eq!(e.seen(now), 0, "unknown, not 20 000 days ago");
        assert!(p::clock_looks_wrong(e.last_advert, e.heard, now));
        // one whose clock runs 285 days behind; we heard it a minute ago
        e.heard = now - 60;
        e.last_advert = now - 285 * 86_400;
        assert_eq!(e.seen(now), now - 60);
        assert!(p::clock_looks_wrong(e.last_advert, e.heard, now));
        // a correct clock is fine; a future one isn't trusted
        assert!(!p::clock_looks_wrong(now - 70, now - 60, now));
        assert_eq!(p::trusted_time(now + 86_400, now), None);
        // what we send back to the radio is our own time, not the node's
        let key = [9u8; 32];
        assert_eq!(e.to_rec(key).lastmod, now - 60);
        assert_eq!(&p::cmd_add_update_contact(&e.to_rec(key))[144..148], &(now - 60).to_le_bytes());
    }
}
