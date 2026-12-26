//! Bluetooth Low Energy link to a MeshCore companion radio.
//!
//! The radio offers the Nordic UART service: the app writes one command per
//! write to the RX characteristic and gets one reply per notification on the
//! TX characteristic. Unlike USB/WiFi there is no '<' / '>' framing - each
//! BLE packet is exactly one frame. The radio only talks to bonded
//! (PIN-paired) devices, so on Windows we pair from inside the app with the
//! PIN the person types (other systems show their own PIN prompt).

use crate::link::{LinkCmd, LinkEvent};
use btleplug::api::{Central, CentralEvent, CentralState, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures::StreamExt;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};
use tokio::time::timeout;
use uuid::Uuid;

pub const NUS_SERVICE: Uuid = Uuid::from_u128(0x6e400001_b5a3_f393_e0a9_e50e24dcca9e);
/// app -> radio (write)
pub const NUS_RX: Uuid = Uuid::from_u128(0x6e400002_b5a3_f393_e0a9_e50e24dcca9e);
/// radio -> app (notify)
pub const NUS_TX: Uuid = Uuid::from_u128(0x6e400003_b5a3_f393_e0a9_e50e24dcca9e);

pub const DEFAULT_PIN: &str = "123456";

/// A device seen while scanning.
#[derive(Clone, Debug, PartialEq)]
pub struct BleDevice {
    pub id: String,
    pub name: String,
    pub rssi: Option<i16>,
    /// advertises the UART service MeshCore radios use
    pub uart: bool,
}

impl BleDevice {
    /// Looks like a MeshCore companion radio.
    pub fn is_radio(&self) -> bool {
        self.uart || self.name.to_ascii_lowercase().starts_with("meshcore")
    }
}

pub enum BleNote {
    Found(BleDevice),
    ScanDone(Option<String>),
    Forgot(Result<String, String>),
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|e| format!("couldn't start Bluetooth worker: {e}"))
}

fn spawn_worker<F>(name: &str, ctx: eframe::egui::Context, job: F) -> Receiver<BleNote>
where
    F: FnOnce(&Sender<BleNote>, &eframe::egui::Context) + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let ctx2 = ctx.clone();
    let spawned = thread::Builder::new().name(name.into()).spawn(move || {
        job(&tx, &ctx2);
        ctx2.request_repaint();
    });
    if spawned.is_err() {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(BleNote::ScanDone(Some("couldn't start Bluetooth worker".into())));
        ctx.request_repaint();
        return rx;
    }
    rx
}

/// Look for nearby Bluetooth devices for `secs` seconds. Devices arrive as
/// `Found` (repeated when their signal changes), then one `ScanDone`.
pub fn scan(ctx: eframe::egui::Context, secs: u64) -> Receiver<BleNote> {
    spawn_worker("ble-scan", ctx, move |tx, ctx| {
        let result = match runtime() {
            Ok(rt) => rt.block_on(scan_async(secs, tx, ctx)),
            Err(e) => Err(e),
        };
        let _ = tx.send(BleNote::ScanDone(result.err()));
    })
}

/// Remove this PC's pairing with a radio, so the next connect pairs afresh
/// (needed after the radio is re-flashed or its PIN changes).
pub fn forget(ctx: eframe::egui::Context, id: String) -> Receiver<BleNote> {
    spawn_worker("ble-forget", ctx, move |tx, _| {
        let result = match runtime() {
            Ok(rt) => rt.block_on(forget_async(&id)),
            Err(e) => Err(e),
        };
        let _ = tx.send(BleNote::Forgot(result));
    })
}

async fn adapter() -> Result<(Manager, Adapter), String> {
    let manager = Manager::new().await.map_err(|e| format!("Bluetooth isn't available on this PC ({e})."))?;
    let adapters = manager.adapters().await.map_err(|e| format!("Bluetooth isn't available on this PC ({e})."))?;
    let Some(adapter) = adapters.into_iter().next() else {
        return Err("No Bluetooth adapter found on this PC.".into());
    };
    if let Ok(CentralState::PoweredOff) = adapter.adapter_state().await {
        return Err("Bluetooth is turned off. Turn it on in the system settings and try again.".into());
    }
    Ok((manager, adapter))
}

async fn describe(p: &Peripheral) -> Option<BleDevice> {
    let props = p.properties().await.ok()??;
    let name = props.local_name.clone().unwrap_or_default();
    let uart = props.services.contains(&NUS_SERVICE);
    if name.trim().is_empty() && !uart {
        return None;
    }
    Some(BleDevice { id: p.id().to_string(), name, rssi: props.rssi, uart })
}

async fn scan_async(secs: u64, tx: &Sender<BleNote>, ctx: &eframe::egui::Context) -> Result<(), String> {
    let (_manager, adapter) = adapter().await?;
    adapter
        .start_scan(ScanFilter::default())
        .await
        .map_err(|e| format!("couldn't start scanning: {e}"))?;
    let end = Instant::now() + Duration::from_secs(secs);
    let mut seen: HashMap<String, BleDevice> = HashMap::new();
    while Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(400)).await;
        for p in adapter.peripherals().await.unwrap_or_default() {
            let Some(d) = describe(&p).await else { continue };
            // only report real changes (signal moves in 4 dB steps)
            let changed = match seen.get(&d.id) {
                None => true,
                Some(old) => {
                    old.name != d.name
                        || old.uart != d.uart
                        || (old.rssi.unwrap_or(0) - d.rssi.unwrap_or(0)).abs() >= 4
                }
            };
            if changed {
                seen.insert(d.id.clone(), d.clone());
                if tx.send(BleNote::Found(d)).is_err() {
                    let _ = adapter.stop_scan().await;
                    return Ok(());
                }
                ctx.request_repaint();
            }
        }
    }
    let _ = adapter.stop_scan().await;
    Ok(())
}

async fn forget_async(id: &str) -> Result<String, String> {
    #[cfg(windows)]
    {
        let addr: btleplug::api::BDAddr = id.parse().map_err(|_| format!("'{id}' isn't a Bluetooth address"))?;
        win::unpair(u64::from(addr)).await
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        Err("Remove the radio in your system's Bluetooth settings.".into())
    }
}

/// Is the person cancelling? (Close while we're still connecting.)
fn cancelled(cmd_rx: &Receiver<LinkCmd>) -> bool {
    loop {
        match cmd_rx.try_recv() {
            Ok(LinkCmd::Close) | Err(TryRecvError::Disconnected) => return true,
            Ok(LinkCmd::Send(_)) => continue,
            Err(TryRecvError::Empty) => return false,
        }
    }
}

async fn find(
    adapter: &Adapter,
    id: &str,
    name: &str,
    cmd_rx: &Receiver<LinkCmd>,
    wait: Duration,
) -> Result<Peripheral, String> {
    adapter
        .start_scan(ScanFilter::default())
        .await
        .map_err(|e| format!("couldn't start scanning: {e}"))?;
    let end = Instant::now() + wait;
    let mut by_name = None;
    loop {
        for p in adapter.peripherals().await.unwrap_or_default() {
            if p.id().to_string().eq_ignore_ascii_case(id) {
                let _ = adapter.stop_scan().await;
                return Ok(p);
            }
            if by_name.is_none() && !name.is_empty() {
                if let Ok(Some(props)) = p.properties().await {
                    if props.local_name.as_deref() == Some(name) {
                        by_name = Some(p.clone());
                    }
                }
            }
        }
        if cancelled(cmd_rx) {
            let _ = adapter.stop_scan().await;
            return Err("disconnected".into());
        }
        if Instant::now() >= end {
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let _ = adapter.stop_scan().await;
    if let Some(p) = by_name {
        return Ok(p);
    }
    // A radio this PC is already paired with can be reached by its address
    // even if we missed its advert.
    #[cfg(windows)]
    {
        if let Ok(addr) = id.parse::<btleplug::api::BDAddr>() {
            if let Ok(p) = adapter.add_peripheral(&addr.into()).await {
                return Ok(p);
            }
        }
    }
    let who = if name.is_empty() { "the radio" } else { name };
    Err(format!(
        "Couldn't find {who} over Bluetooth. Check it's switched on, close by, and not connected to a phone or another PC."
    ))
}

fn link_hint(what: &str, e: impl std::fmt::Display) -> String {
    format!(
        "{what}: {e}. If the PIN was wrong or the radio was re-flashed, press \"Forget pairing\" and connect again."
    )
}

/// Run a Bluetooth link until it closes; returns why it closed.
pub fn run(id: &str, name: &str, pin: &str, cmd_rx: &Receiver<LinkCmd>, emit: &dyn Fn(LinkEvent)) -> String {
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return e,
    };
    match rt.block_on(session(id, name, pin, cmd_rx, emit)) {
        Ok(reason) | Err(reason) => reason,
    }
}

async fn session(
    id: &str,
    name: &str,
    pin: &str,
    cmd_rx: &Receiver<LinkCmd>,
    emit: &dyn Fn(LinkEvent),
) -> Result<String, String> {
    let status = |s: String| emit(LinkEvent::Status(s));
    let (_manager, adapter) = adapter().await?;
    status(format!("Looking for {} …", if name.is_empty() { id } else { name }));
    let periph = find(&adapter, id, name, cmd_rx, Duration::from_secs(15)).await?;

    #[cfg(windows)]
    {
        let addr = u64::from(periph.address());
        if !win::is_paired(addr).await {
            status("Pairing with the radio (PIN) …".into());
            win::pair(addr, pin).await?;
            status("Paired.".into());
        }
    }
    #[cfg(not(windows))]
    let _ = pin;
    if cancelled(cmd_rx) {
        return Err("disconnected".into());
    }

    status("Connecting over Bluetooth …".into());
    match timeout(Duration::from_secs(25), periph.connect()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(format!("couldn't connect over Bluetooth: {e}")),
        Err(_) => return Err("the radio didn't answer over Bluetooth (timed out).".into()),
    }
    let result = talk(&adapter, &periph, cmd_rx, emit).await;
    let _ = timeout(Duration::from_secs(3), periph.disconnect()).await;
    result
}

async fn talk(
    adapter: &Adapter,
    periph: &Peripheral,
    cmd_rx: &Receiver<LinkCmd>,
    emit: &dyn Fn(LinkEvent),
) -> Result<String, String> {
    match timeout(Duration::from_secs(20), periph.discover_services()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(format!("couldn't read the radio's Bluetooth services: {e}")),
        Err(_) => return Err("reading the radio's Bluetooth services timed out.".into()),
    }
    let chars = periph.characteristics();
    let rx_char = chars.iter().find(|c| c.uuid == NUS_RX).cloned();
    let tx_char = chars.iter().find(|c| c.uuid == NUS_TX).cloned();
    let (Some(rx_char), Some(tx_char)) = (rx_char, tx_char) else {
        return Err("That device isn't a MeshCore companion radio (it has no serial-over-Bluetooth service).".into());
    };

    let mut notes = periph
        .notifications()
        .await
        .map_err(|e| format!("couldn't listen to the radio: {e}"))?;
    match timeout(Duration::from_secs(20), periph.subscribe(&tx_char)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(link_hint("The radio refused to talk", e)),
        Err(_) => return Err("The radio didn't accept the connection (timed out).".into()),
    }
    // Reading the protected characteristic makes sure the link is encrypted
    // with the pairing keys before we start; the radio ignores us until then.
    match timeout(Duration::from_secs(25), periph.read(&tx_char)).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return Err(link_hint("The radio didn't accept this PC", e)),
        Err(_) => return Err("Pairing with the radio timed out.".into()),
    }

    let mut events = adapter
        .events()
        .await
        .map_err(|e| format!("couldn't watch the Bluetooth link: {e}"))?;
    let me = periph.id();
    #[cfg(windows)]
    let _keep = win::keep_alive(u64::from(periph.address())).await;
    emit(LinkEvent::Connected);

    let mut tick = tokio::time::interval(Duration::from_millis(15));
    let mut next_check = Instant::now() + Duration::from_secs(3);
    let mut misses = 0;
    loop {
        let mut stop: Option<String> = None;
        tokio::select! {
            n = notes.next() => match n {
                Some(v) => {
                    if v.uuid == NUS_TX && !v.value.is_empty() {
                        emit(LinkEvent::Frame(v.value));
                    }
                }
                None => stop = Some("the Bluetooth link closed".into()),
            },
            ev = events.next() => {
                if let Some(CentralEvent::DeviceDisconnected(who)) = ev {
                    if who == me {
                        stop = Some("the radio dropped the Bluetooth link".into());
                    }
                }
            }
            _ = tick.tick() => {
                loop {
                    match cmd_rx.try_recv() {
                        Ok(LinkCmd::Send(payload)) => {
                            match timeout(Duration::from_secs(10), periph.write(&rx_char, &payload, WriteType::WithResponse)).await {
                                Ok(Ok(())) => {}
                                Ok(Err(e)) => { stop = Some(format!("couldn't write to the radio: {e}")); break; }
                                Err(_) => { stop = Some("writing to the radio timed out".into()); break; }
                            }
                        }
                        Ok(LinkCmd::Close) | Err(TryRecvError::Disconnected) => { stop = Some("disconnected".into()); break; }
                        Err(TryRecvError::Empty) => break,
                    }
                }
                if stop.is_none() && Instant::now() >= next_check {
                    next_check = Instant::now() + Duration::from_secs(3);
                    if periph.is_connected().await.unwrap_or(true) {
                        misses = 0;
                    } else {
                        misses += 1;
                        if misses >= 2 {
                            stop = Some("the radio is out of Bluetooth range".into());
                        }
                    }
                }
            }
        }
        if let Some(r) = stop {
            return Ok(r);
        }
    }
}

#[cfg(windows)]
mod win {
    //! Pairing with a PIN from inside the app (Windows only).
    use windows::core::HSTRING;
    use windows::Devices::Bluetooth::BluetoothLEDevice;
    use windows::Devices::Bluetooth::GenericAttributeProfile::GattSession;
    use windows::Devices::Enumeration::{
        DeviceInformationCustomPairing, DeviceInformationPairing, DevicePairingKinds, DevicePairingProtectionLevel,
        DevicePairingRequestedEventArgs, DevicePairingResultStatus, DeviceUnpairingResultStatus,
    };
    use windows::Foundation::TypedEventHandler;

    async fn pairing(addr: u64) -> Result<DeviceInformationPairing, String> {
        let not_seen = "Windows can't see the radio right now. Check it's switched on and close by.";
        let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)
            .map_err(|_| not_seen.to_string())?
            .await
            .map_err(|_| not_seen.to_string())?;
        dev.DeviceInformation()
            .and_then(|i| i.Pairing())
            .map_err(|e| format!("couldn't read the pairing state: {}", e.message()))
    }

    /// Ask Windows to hold the connection open (and re-open it if it drops)
    /// for as long as the returned objects live.
    pub async fn keep_alive(addr: u64) -> Option<KeepAlive> {
        let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr).ok()?.await.ok()?;
        let id = dev.BluetoothDeviceId().ok()?;
        let session = GattSession::FromDeviceIdAsync(&id).ok()?.await.ok()?;
        session.SetMaintainConnection(true).ok()?;
        Some(KeepAlive { dev, session })
    }

    pub struct KeepAlive {
        dev: BluetoothLEDevice,
        session: GattSession,
    }

    impl Drop for KeepAlive {
        fn drop(&mut self) {
            let _ = self.session.SetMaintainConnection(false);
            let _ = self.session.Close();
            let _ = self.dev.Close();
        }
    }

    pub async fn is_paired(addr: u64) -> bool {
        match pairing(addr).await {
            Ok(p) => p.IsPaired().unwrap_or(false),
            Err(_) => false,
        }
    }

    pub async fn pair(addr: u64, pin: &str) -> Result<(), String> {
        let pin = pin.trim();
        if pin.len() != 6 || !pin.chars().all(|c| c.is_ascii_digit()) {
            return Err("The Bluetooth PIN must be 6 digits (123456 unless your radio shows another one).".into());
        }
        let p = pairing(addr).await?;
        let custom = p.Custom().map_err(|e| format!("pairing isn't available: {}", e.message()))?;
        let pin_h = HSTRING::from(pin);
        let handler = TypedEventHandler::<DeviceInformationCustomPairing, DevicePairingRequestedEventArgs>::new(
            move |_, args| {
                if let Some(a) = args.as_ref() {
                    if a.PairingKind()? == DevicePairingKinds::ProvidePin {
                        a.AcceptWithPin(&pin_h)?;
                    } else {
                        a.Accept()?;
                    }
                }
                Ok(())
            },
        );
        let token = custom
            .PairingRequested(&handler)
            .map_err(|e| format!("pairing isn't available: {}", e.message()))?;
        let kinds = DevicePairingKinds(
            DevicePairingKinds::ConfirmOnly.0
                | DevicePairingKinds::ProvidePin.0
                | DevicePairingKinds::ConfirmPinMatch.0
                | DevicePairingKinds::DisplayPin.0,
        );
        let op = custom.PairWithProtectionLevelAsync(kinds, DevicePairingProtectionLevel::EncryptionAndAuthentication);
        let result = match op {
            Ok(op) => match tokio::time::timeout(std::time::Duration::from_secs(45), op).await {
                Ok(r) => r.and_then(|r| r.Status()).map_err(|e| e.message().to_string()),
                Err(_) => Err("pairing timed out".into()),
            },
            Err(e) => Err(e.message().to_string()),
        };
        let _ = custom.RemovePairingRequested(token);
        let status = result.map_err(|e| format!("Pairing with the radio failed: {e}"))?;
        if status == DevicePairingResultStatus::Paired || status == DevicePairingResultStatus::AlreadyPaired {
            return Ok(());
        }
        let why = if status == DevicePairingResultStatus::AuthenticationFailure
            || status == DevicePairingResultStatus::RejectedByHandler
            || status == DevicePairingResultStatus::InvalidCeremonyData
        {
            "the PIN was not accepted. Check the PIN on the radio's screen (123456 on radios without a screen)."
        } else if status == DevicePairingResultStatus::AuthenticationTimeout {
            "the radio didn't answer in time. Bring it closer and try again."
        } else if status == DevicePairingResultStatus::ConnectionRejected
            || status == DevicePairingResultStatus::TooManyConnections
        {
            "the radio is busy. Disconnect it from your phone or other PC first."
        } else if status == DevicePairingResultStatus::NotReadyToPair {
            "the radio isn't ready. Check it's switched on and close by."
        } else if status == DevicePairingResultStatus::PairingCanceled {
            "pairing was cancelled."
        } else {
            "Windows refused to pair."
        };
        Err(format!("Pairing with the radio failed: {why} (code {})", status.0))
    }

    pub async fn unpair(addr: u64) -> Result<String, String> {
        let p = pairing(addr).await?;
        if !p.IsPaired().unwrap_or(false) {
            return Ok("This PC wasn't paired with that radio.".into());
        }
        let op = p.UnpairAsync().map_err(|e| e.message().to_string())?;
        let status = op
            .await
            .and_then(|r| r.Status())
            .map_err(|e| format!("couldn't forget the pairing: {}", e.message()))?;
        if status == DeviceUnpairingResultStatus::Unpaired || status == DeviceUnpairingResultStatus::AlreadyUnpaired {
            Ok("Pairing forgotten. The next connect will ask the radio for the PIN again.".into())
        } else {
            Err(format!("Windows couldn't forget the pairing (code {}).", status.0))
        }
    }
}
