//! The connection to the radio: USB serial, WiFi (TCP), Bluetooth or the
//! built-in demo radio. Each runs on its own thread and talks to the UI
//! through channels.

use crate::ble;
use crate::demo::DemoRadio;
use crate::protocol::{encode, encode_to_radio, FrameDecoder, FRAME_FROM_RADIO};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Serial { port: String, baud: u32 },
    Tcp { host: String, port: u16 },
    /// `id` is the Bluetooth address (Windows/Linux) or system id (macOS)
    Ble { id: String, name: String, pin: String },
    Demo,
}

impl Target {
    pub fn describe(&self) -> String {
        match self {
            Target::Serial { port, baud } => format!("USB {port} @ {baud}"),
            Target::Tcp { host, port } => format!("WiFi {host}:{port}"),
            Target::Ble { id, name, .. } if name.is_empty() => format!("Bluetooth {id}"),
            Target::Ble { name, .. } => format!("Bluetooth {name}"),
            Target::Demo => "Demo radio".to_string(),
        }
    }
}

pub enum LinkCmd {
    Send(Vec<u8>),
    Close,
}

pub enum LinkEvent {
    /// progress while connecting ("Pairing …")
    Status(String),
    Connected,
    Frame(Vec<u8>),
    Disconnected(String),
}

pub struct Link {
    tx: Sender<LinkCmd>,
    pub rx: Receiver<LinkEvent>,
}

impl Link {
    pub fn open(target: Target, ctx: eframe::egui::Context) -> Link {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        thread::Builder::new()
            .name("radio-link".into())
            .spawn(move || {
                let notify = Notifier { tx: ev_tx, ctx };
                let reason = match target {
                    Target::Serial { port, baud } => run_serial(&port, baud, &cmd_rx, &notify),
                    Target::Tcp { host, port } => run_tcp(&host, port, &cmd_rx, &notify),
                    Target::Ble { id, name, pin } => ble::run(&id, &name, &pin, &cmd_rx, &|ev| notify.send(ev)),
                    Target::Demo => run_demo(&cmd_rx, &notify),
                };
                notify.send(LinkEvent::Disconnected(reason));
            })
            .expect("spawn link thread");
        Link { tx: cmd_tx, rx: ev_rx }
    }

    pub fn send(&self, payload: Vec<u8>) {
        let _ = self.tx.send(LinkCmd::Send(payload));
    }

    pub fn close(&self) {
        let _ = self.tx.send(LinkCmd::Close);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.tx.send(LinkCmd::Close);
    }
}

struct Notifier {
    tx: Sender<LinkEvent>,
    ctx: eframe::egui::Context,
}

impl Notifier {
    fn send(&self, ev: LinkEvent) {
        let _ = self.tx.send(ev);
        self.ctx.request_repaint();
    }
}

/// List the serial ports on this computer, best guesses (USB) first.
pub fn list_ports() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(ports) = serialport::available_ports() {
        for p in ports {
            let label = match &p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let what = u
                        .product
                        .clone()
                        .or_else(|| u.manufacturer.clone())
                        .unwrap_or_else(|| format!("USB {:04x}:{:04x}", u.vid, u.pid));
                    format!("{} - {}", p.port_name, what)
                }
                serialport::SerialPortType::BluetoothPort => format!("{} - Bluetooth", p.port_name),
                _ => p.port_name.clone(),
            };
            let usb = matches!(p.port_type, serialport::SerialPortType::UsbPort(_));
            out.push((usb, p.port_name, label));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, n, l)| (n, l)).collect()
}

/// Common loop for byte streams: read, split into frames, write queued frames.
fn pump<S: Read + Write>(stream: &mut S, cmd_rx: &Receiver<LinkCmd>, notify: &Notifier) -> String {
    let mut dec = FrameDecoder::new(FRAME_FROM_RADIO);
    let mut buf = [0u8; 1024];
    let mut frames = Vec::new();
    loop {
        match stream.read(&mut buf) {
            Ok(0) => return "the radio closed the connection".into(),
            Ok(n) => {
                dec.push(&buf[..n], &mut frames);
                for f in frames.drain(..) {
                    notify.send(LinkEvent::Frame(f));
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return format!("connection lost: {e}"),
        }
        loop {
            match cmd_rx.try_recv() {
                Ok(LinkCmd::Send(p)) => {
                    let bytes = encode_to_radio(&p);
                    if let Err(e) = stream.write_all(&bytes).and_then(|_| stream.flush()) {
                        return format!("couldn't write to the radio: {e}");
                    }
                }
                Ok(LinkCmd::Close) => return "disconnected".into(),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return "disconnected".into(),
            }
        }
    }
}

fn run_serial(port: &str, baud: u32, cmd_rx: &Receiver<LinkCmd>, notify: &Notifier) -> String {
    let mut sp = match serialport::new(port, baud).timeout(Duration::from_millis(15)).open() {
        Ok(p) => p,
        Err(e) => return format!("couldn't open {port}: {e}"),
    };
    // Keep RTS released so ESP32 auto-reset circuits don't hold the chip in
    // reset; raise DTR so native-USB boards know a terminal is listening.
    let _ = sp.write_request_to_send(false);
    let _ = sp.write_data_terminal_ready(true);
    let _ = sp.clear(serialport::ClearBuffer::Input);
    notify.send(LinkEvent::Connected);
    pump(&mut sp, cmd_rx, notify)
}

fn run_tcp(host: &str, port: u16, cmd_rx: &Receiver<LinkCmd>, notify: &Notifier) -> String {
    let addrs = match (host, port).to_socket_addrs() {
        Ok(a) => a.collect::<Vec<_>>(),
        Err(e) => return format!("couldn't find {host}: {e}"),
    };
    let mut last_err = String::from("no address");
    for a in addrs {
        match TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
            Ok(mut s) => {
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(Some(Duration::from_millis(15)));
                notify.send(LinkEvent::Connected);
                return pump(&mut s, cmd_rx, notify);
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    format!("couldn't reach {host}:{port}: {last_err}")
}

fn run_demo(cmd_rx: &Receiver<LinkCmd>, notify: &Notifier) -> String {
    let mut radio = DemoRadio::new();
    let mut dec = FrameDecoder::new(FRAME_FROM_RADIO);
    let mut frames = Vec::new();
    thread::sleep(Duration::from_millis(150));
    notify.send(LinkEvent::Connected);
    let mut last_tick = Instant::now();
    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(LinkCmd::Send(p)) => {
                for resp in radio.handle(&p) {
                    // go through the real framing so the demo exercises it too
                    dec.push(&encode(FRAME_FROM_RADIO, &resp), &mut frames);
                }
            }
            Ok(LinkCmd::Close) => return "disconnected".into(),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return "disconnected".into(),
        }
        if last_tick.elapsed() >= Duration::from_millis(100) {
            last_tick = Instant::now();
            for push in radio.tick() {
                dec.push(&encode(FRAME_FROM_RADIO, &push), &mut frames);
            }
        }
        for f in frames.drain(..) {
            notify.send(LinkEvent::Frame(f));
        }
    }
}
