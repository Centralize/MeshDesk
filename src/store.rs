//! What the app remembers between runs: connection choices and chat history
//! (per radio, so two radios never mix their conversations).

use crate::book::BookEntry;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MsgStatus {
    Received,
    Queued,
    Sending,
    Sent,
    Delivered,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMsg {
    #[serde(default)]
    pub id: u64,
    pub outgoing: bool,
    pub sender: String,
    pub text: String,
    /// sender's clock (unix seconds)
    pub ts: u32,
    /// when it was written (sender's clock when believable, else arrival);
    /// conversations are kept sorted by this
    pub local_ts: u32,
    pub status: MsgStatus,
    pub hops: Option<u8>,
    pub snr: Option<f32>,
    #[serde(default)]
    pub attempt: u8,
    #[serde(default)]
    pub rtt_ms: Option<u32>,
    #[serde(default)]
    pub flood: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Conversation {
    pub msgs: Vec<ChatMsg>,
    #[serde(default)]
    pub unread: u32,
    /// name shown for contacts the radio no longer knows
    #[serde(default)]
    pub title: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub transport: String,
    pub serial_port: String,
    pub baud: u32,
    pub tcp_host: String,
    pub tcp_port: u16,
    /// Bluetooth radio: address (or system id on macOS), name and PIN
    pub ble_id: String,
    pub ble_name: String,
    pub ble_pin: String,
    /// keep at most `tidy_keep` repeaters on the radio, the closest by
    /// `tidy_by` (0 distance, 1 hops, 2 most recent), automatically if `tidy_auto`
    pub tidy_auto: bool,
    pub tidy_keep: u32,
    pub tidy_by: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            transport: "usb".into(),
            serial_port: String::new(),
            baud: 115200,
            tcp_host: "192.168.4.1".into(),
            tcp_port: 5000,
            ble_id: String::new(),
            ble_name: String::new(),
            ble_pin: "123456".into(),
            tidy_auto: false,
            tidy_keep: 50,
            tidy_by: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub settings: Settings,
    /// radio public key (hex) -> conversation key -> conversation
    #[serde(default)]
    pub history: HashMap<String, HashMap<String, Conversation>>,
    /// radio public key (hex) -> node public key (hex) -> what we know of it;
    /// includes nodes that are no longer stored on the radio
    #[serde(default)]
    pub book: HashMap<String, HashMap<String, BookEntry>>,
}

pub fn data_file() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MeshDesk").join("state.json")
}

pub fn load() -> Saved {
    std::fs::read_to_string(data_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(saved: &Saved) -> Result<(), String> {
    let path = data_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(saved).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_still_load() {
        // saved by the first version, before Bluetooth existed
        let old = r#"{"settings":{"transport":"usb","serial_port":"COM5","baud":115200,
            "tcp_host":"192.168.4.1","tcp_port":5000},
            "history":{"ab":{"c:cd":{"msgs":[],"unread":2,"title":"Bob"}}}}"#;
        let s: Saved = serde_json::from_str(old).expect("old file loads");
        assert_eq!(s.settings.serial_port, "COM5");
        assert_eq!(s.settings.ble_pin, "123456");
        assert!(s.settings.ble_id.is_empty());
        assert_eq!(s.settings.tidy_keep, 50);
        assert!(s.book.is_empty());
        assert_eq!(s.history["ab"]["c:cd"].unread, 2);
    }
}
