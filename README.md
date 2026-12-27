# Mesh Desk

Mesh Desk is a desktop app for LoRa radios (such as ESP32 boards) running **MeshCore companion firmware**. It connects to your radio over USB, WiFi or Bluetooth. From there you can chat on channels and in private messages, see who is on the mesh, and change the radio's settings.

It is built for busy meshes: when the radio's contact list fills up, Mesh Desk keeps every other node in an address book on your PC. It can also keep only the closest repeaters on the radio. A built-in demo radio lets you try everything without hardware.

---

## Getting started

### 1. What you need

- A LoRa radio flashed with MeshCore **companion** firmware (USB, WiFi or Bluetooth build).
- A PC. Windows is the main tested system; macOS and Linux should build as well.
- To build from source: [Rust](https://rustup.rs) (stable).

### 2. Build and run

Open a terminal in this folder and run:

```
cargo build --release
```

The program is created at `target/release/mesh-desk.exe` (`target/release/mesh-desk` on macOS/Linux). Double-click it to start; no terminal window opens.

### 3. Connect your radio

Choose how the radio is connected on the start screen:

| Connection | What to do |
|---|---|
| **USB cable** | Plug the radio in, pick its port from the list (use refresh if it's missing) and press **Connect**. |
| **WiFi** | Enter the radio's IP address and port (5000 by default). |
| **Bluetooth** | Press scan and pick your radio. Enter its PIN (the default is often `123456`). On Windows, pairing happens inside the app. On other systems, pair it in the system's Bluetooth settings first. |
| **Demo radio** | No hardware needed: a pretend radio with a busy mesh around it. |

After connecting, the app reads the radio, sets its clock to your PC's time, and loads contacts, channels and waiting messages.

### 4. First steps

1. Open the **Radio** page. Set your node's name and, if you like, its location. Check that the LoRa settings match your local mesh.
2. Press **Advert to whole mesh** so others can find you.
3. Go to **Chats**, open the *Public* channel (or add your group's channel) and say hello.
4. If the mesh is busy, open **Radio → Contact storage** and press **Set up for a busy mesh**.

---

## Features and functions

### Connecting
- USB serial, WiFi (TCP, port 5000 by default) and Bluetooth (Nordic UART service) connections.
- Bluetooth pairing with a PIN inside the app (Windows), plus **Forget pairing**.
- **Demo radio** for trying the app without hardware.
- Remembers your last port, address and Bluetooth device.

### Chats
- **Group channels** and **private messages** in one list, with unread counts.
- **Add or edit channels**: name, slot and 16-byte secret key, with **New random key** and **Public channel** shortcuts.
- Message status for private messages: sending, sent, delivered (with the round-trip time) or failed. Failed messages are retried automatically, up to 3 attempts, or can be retried by hand.
- Shows how many hops each message took and its signal quality (SNR) when known.
- Up to 150 bytes per message, with a counter while you type.
- Chat history is saved on your PC, separately for each radio.
- Contact panel with route, last heard, location and public key (with copy), plus **Reset route**, **Share with nodes in range**, **Star**, **Clear chat history** and **Take off the radio**.

### Nodes
- One list of every node you know: the ones **on the radio** and the ones **kept only on this PC**.
- Filters: everywhere / on the radio / only on this PC, and by type (people, repeaters, rooms, sensors). Search by name.
- Sort by last heard, closest or name.
- Columns: name, type, route (or the hops it was heard from), **last heard**, **distance** (from your location), and where it is stored.
- **Last heard** only uses clocks the app keeps in sync (your radio's and your PC's). A node's own advert time is not used, because many repeaters never set their clock. An orange dot marks nodes whose own clock is wrong.
- Actions per node: message, star (favourite), reset route, take off the radio, put on the radio, forget.
- **Advert nearby** (zero-hop) and **Advert to whole mesh** (flood).

### Radio settings
- **This node**: name, location (latitude/longitude) shared in adverts, public key with copy button.
- **LoRa settings**: frequency, bandwidth, spreading factor, coding rate and transmit power, with community presets (EU/UK, USA/Canada, Australia, New Zealand) and a speed/range hint. Presets are starting points; use what your local mesh uses.
- **Hop ID size**: 1, 2 or 3 bytes (8, 16 or 24-bit) per repeater in a route, on firmware that supports it.
- **Device**: board, firmware version, capacity (contacts and channels), battery, storage, radio clock and last packet signal, with **Sync clock**, **Read battery** and **Reboot radio**.
- **Activity**: packets heard, messages, channels and contacts.

### Contact storage (for busy meshes)
- Usage bar showing how full the radio's contact list is, plus how many more nodes are kept on this PC.
- **Address book on this PC**: nodes the radio drops, can't fit or isn't set to save are kept here, so nothing is lost. Put any of them back on the radio with one click. Sending a message to one puts it back automatically.
- **What the radio saves by itself**: every node, or only chosen types (people, repeaters, room servers, sensors), optionally only within a number of hops, and optionally replacing the oldest non-starred node when full.
- **Keep the closest repeaters**: keep N repeaters (default 50) on the radio, closest by GPS distance, hop count or most recently heard. Starred repeaters always stay, and nodes not heard for 14 days go last. A preview shows what will change. Run it with **Tidy up now** or automatically (at most once a minute).
- **Set up for a busy mesh**: one click to save people, rooms and sensors automatically, keep the closest repeaters, and tidy now.
- Repeaters pass on your messages whether or not they are on your radio's list, so tidying does not shorten your reach.

### Log
- Every frame between the app and the radio, with a filter and an option to hide radio pushes.
- Last received signal (RSSI/SNR) and packets heard.
- **Send raw frame (hex)** for testing firmware commands.

### Your data
- Settings, chat history and the address book are stored in one file: `%APPDATA%\MeshDesk\state.json` on Windows (`~/.config/MeshDesk/state.json` elsewhere).
- Nothing is sent anywhere except to your own radio. The demo radio never saves anything.

### Command-line options (for testing)

| Option | What it does |
|---|---|
| `--demo` | Start connected to the demo radio. |
| `--mode usb\|wifi\|bluetooth\|demo` | Open the start screen on that connection type. |
| `--scan` | Start a Bluetooth scan right away. |
| `--page chats\|nodes\|radio\|storage\|log` | Open that page once connected (`storage` scrolls to Contact storage). |
| `--chat <name>` / `--send <text>` | Open a chat with that contact, and send a text in it. |
| `--screenshot <file.png>` | Draw the app, save a picture and exit. |

---

## Notes

- Contact and channel limits (for example 350 contacts and 40 channels) are set by the radio's firmware build. The app shows what your radio reports.
- Some features (auto-add rules, hop ID size) need recent MeshCore firmware. On older firmware the app shows what is available.
