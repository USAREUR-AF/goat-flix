# GOAT-Crust: Zero-OS-Dependency Rust STANAG 4609 Video & KLV SDK for GOAT Zenoh (mTLS)

![GOAT-Crust Logo](img/fmv-sim-logo-v3.png)

`goat-crust` is a native **Rust (2021 Edition)** client SDK, headless CLI, and 3-panel desktop reference suite for publishing and subscribing to **NATO STANAG 4609** Full Motion Video (ISO/IEC 13818-1 MPEG-2 Transport Stream + H.264/H.265 video + MISB ST 0601.19, ST 0102.12, ST 0903.5/.6 VMTI, and ST 1201 IMAPB KLV metadata) over **Eclipse Zenoh 1.x** (`1.10.x`) using **mutual TLS (mTLS)**.

`goat-crust` is **100% wire-compatible** with Java **[`goat-cast`](https://github.com/USAREUR-AF/goat-cast)**, SkyLord's `FMV - GOAT` pipeline, and standard `zenohd` 1.x routers, while compiling down to a single self-contained native binary with **zero external runtime dependencies** required on the host OS (no JVM, no system FFmpeg, no OpenSSL, and no GTK3).

---

## Key Capabilities

- **First-Party Native Rust Zenoh 1.x Transport (`tls/`, `wss/`, `tcp/`, `ws/`, `quic/`)**:
  - Native `rustls` + `ring` mutual TLS (mTLS) supporting unencrypted PEM pairs (`.pem`/`.crt` + `.key`) and pure-Rust in-memory PKCS#12 keystore unpacking (`.p12`/`.pfx`), with zero OpenSSL dependency.
  - Automatic Zenoh 1.x `> 64 KiB` outbound fragmentation and inbound reassembly so HD/Full-HD H.264 and H.265 IDR keyframes traverse Zenoh frame batch limits cleanly.
  - Automatic reconnect recovery and session-bound `LivelinessToken` presence declaration and withdrawal.
- **Full NATO STANAG 4609 Demultiplexing, Muxing & MISB Telemetry**:
  - 188-byte MPEG-TS resynchronization (`0x47`), PAT/PMT parsing, pure-Rust SPTS muxing, and RFC 2250 RTP header stripping.
  - Self-contained IDR keyframe packaging (`PAT + PMT + SPS + PPS + KLV + IDR`) with `CongestionControl::Block` QoS on keyframes and `CongestionControl::Drop` on delta frames.
  - Both **Asynchronous KLV** (`stream_type = 0x06`, `KLVA` registration descriptor, headerless `0xBF` and header-bearing `0xBD`/`0xFC` PES) and **Synchronous Metadata AU** (`stream_type = 0x15`).
  - Pure-Rust **MISB ST 0601.19** UAS Datalink (Tags `1..143`: ownship lat/lon/alt, heading/pitch/roll, gimbal azimuth/elevation/roll, HFOV/VFOV, slant range, frame center, and 4 ground corners), **MISB ST 0102.12** Security Classification, **MISB ST 0903.5/.6** VMTI moving target homography projection, and **ST 1201** `IMAPB` floating-point mapping.
  - **3D Pinhole Camera Ray-Cast Fallback**: Computes the 4-corner ground footprint and frame center automatically when upstream encoders omit ST 0601 corner tags (`82-89` / `26-33`).
- **Unified Reference Suite Included (`goat-crust` binary)**:
  1. **Transmitter (`goat-crust tx` GUI + `goat-crust tx --cli` headless)**: Reads a STANAG 4609 `.ts` file (or generates a synthetic `REAPER-11` orbit `.ts` clip on demand) and publishes to GOAT Zenoh over mTLS.
  2. **3-Panel Receiver (`goat-crust rx`)**: Subscribes to GOAT Zenoh over mTLS and displays **(1) Live Decoded Video**, **(2) Interactive 2D UAS & Sensor Footprint Map** (online WMS + offline GeoJSON base maps), and **(3) Real-Time Platform/Sensor Telemetry & MISB KLV Tag Table**.

---

## Supported Target Matrix (4 Platforms, Zero OS Dependencies)

| OS & Architecture | Rust Target Triple | Hardware / OS Baseline | Default Graphics Backend | Default Video Codec |
| :--- | :--- | :--- | :--- | :--- |
| **Windows x64** | `x86_64-pc-windows-msvc` | Windows 10 (1903+) / Windows 11 x64 | `wgpu` (DirectX 12 / Vulkan) | Bundled Cisco `openh264` |
| **Linux x64** | `x86_64-unknown-linux-gnu` | glibc `2.28+` (Ubuntu 22.04+, Debian 12+, RHEL 8/9) | `wgpu` (Vulkan) + `glow` (OpenGL) | Bundled Cisco `openh264` |
| **Linux ARM64 (Pi 4+)** | `aarch64-unknown-linux-gnu` | **64-bit** Raspberry Pi 4 (Cortex-A72) & Pi 5 (Cortex-A76) | **`glow` (OpenGL ES 3.1)** auto-selected on Pi 4; `wgpu` on Pi 5 | Bundled `openh264` (ARM64 NEON) |
| **macOS ARM64 (Darwin)** | `aarch64-apple-darwin` | Apple Silicon (`M1`–`M4`), macOS 13 Ventura+ | `wgpu` (Metal) | Bundled `openh264` (ARM64 NEON) |

> **Explicit Non-Goals:** Windows on ARM (`aarch64-pc-windows-msvc`), 32-bit or pre-Pi 4 ARM (`armv7`), and Intel or legacy Macs (`x86_64-apple-darwin`) are intentionally excluded.

### Cargo Feature Flags

| Feature | Default | Description |
| :--- | :---: | :--- |
| `openh264` | **Yes** | Compiles Cisco OpenH264 from bundled source for zero-OS-dependency H.264 (`0x1B`) real-time decoding and synthetic `.ts` encoding. |
| `gui` | **Yes** | Enables the `eframe`/`egui` desktop suite (`wgpu` + `glow` backends, embedded PNG icons, `xdg-portal` file dialogs). Disable (`--no-default-features --features openh264`) for small headless edge relay binaries. |
| `ffmpeg` | No | Strictly opt-in (`--features ffmpeg`): enables `ffmpeg-next` (`libavcodec` / `libswscale`) for H.265/HEVC (`0x24`) and MPEG-2 (`0x02`) streams. |

---

## Project Structure

```text
goat-crust/
├── Cargo.toml                                   # Rust workspace manifest (4 crates + LTO release profile)
├── Cross.toml                                   # Cross-compilation config for aarch64-unknown-linux-gnu (Pi 4+)
├── certs/                                       # Pre-generated local test mTLS certs (CA, router, sender, receiver)
├── data/
│   ├── baltic_recon_demo_short.ts               # Bundled 1280x720 HD STANAG 4609 test stream (SKYDIO-01, 47 KLV tags)
│   └── maps/                                    # Offline world, Europe, and country boundary GeoJSON base maps
├── docs/
│   └── GOAT-CRUST.md                            # Architecture & cross-language Java/Rust interoperability design
├── img/
│   ├── fmv-sim-logo-v3.png                      # Project README logo
│   ├── goat-crust-dataflow.png                  # Architecture & Zenoh mTLS topic data-flow diagram
│   ├── icon.png                                 # Suite launcher icon (200x200)
│   ├── icon_pub_32px.png / 96px / 200px.png     # Transmitter / Publisher multi-DPI window & taskbar icons
│   ├── icon_sub_32px.png / 96px / 200px.png     # Receiver / Subscriber multi-DPI window & taskbar icons
│   ├── demo-launcher.png                        # Screenshot: Interactive Demo Suite Launcher
│   ├── demo-transmitter.png                     # Screenshot: Transmitter / Publisher GUI streaming SKYDIO-01
│   └── demo-receiver.png                        # Screenshot: 3-Panel Receiver GUI (Video + Map + MISB KLV)
└── crates/
    ├── goat-crust-klv/                          # Pure-Rust MISB ST 0601 / ST 0102 / ST 0903 / ST 1201 KLV codec
    │   └── src/
    │       ├── lib.rs                           # High-level KLV packet decoder & encoder API
    │       ├── ber.rs                           # SMPTE 336M BER-TLV framing & CRC-16 validation
    │       ├── imap.rs                          # MISB ST 1201 IMAPB floating-point linear mapper
    │       ├── st0601.rs                        # MISB ST 0601.19 UAS Datalink Local Set (Tags 1..143)
    │       ├── st0102.rs                        # MISB ST 0102.12 Security Metadata nested Local Set
    │       └── st0903.rs                        # MISB ST 0903.5/.6 VMTI VTargetSeries & LocationPack
    ├── goat-crust-stanag4609/                   # Pure-Rust MPEG-TS demuxer/muxer, ray-caster & video codec
    │   └── src/
    │       ├── demux.rs                         # Streaming 188B MPEG-TS demuxer & self-contained IDR AU builder
    │       ├── mux.rs                           # Pure-Rust Single-Program Transport Stream (SPTS) muxer
    │       ├── telemetry.rs                     # Immutable FmvTelemetry, 4-corner footprint & VMTI model
    │       ├── projector.rs                     # 3D pinhole camera NED ray-caster & homography mapper
    │       ├── streamer.rs                      # PTS-paced .ts file reader & loop helper
    │       ├── sample_gen.rs                    # Synthetic STANAG 4609 orbit .ts generator (REAPER-11)
    │       └── video/                           # VideoDecoder trait + bundled openh264 & opt-in ffmpeg backends
    ├── goat-crust-sdk/                          # High-level GOAT Zenoh 1.x mTLS Transmitter & Receiver SDK
    │   └── src/
    │       ├── config.rs                        # ZenohEndpointConfig, GoatTransmitterConfig & GoatReceiverConfig
    │       ├── pkcs12.rs                        # Pure-Rust .p12 / .pfx client identity & CA PEM extractor
    │       ├── formatter.rs                     # GOAT Pattern 3 key expressions & JSON wire schemas
    │       ├── transmitter.rs                   # GoatCastTransmitter (STANAG 4609 -> Zenoh mTLS publisher)
    │       ├── receiver.rs                      # GoatCastReceiver & GoatCastListener (Zenoh -> STANAG 4609)
    │       └── embedded_router.rs               # In-process mTLS/TCP Zenoh 1.x router for loopback & tests
    └── goat-crust-app/                          # Unified CLI + 3-panel eframe/egui desktop demo application
        ├── src/
        │   ├── main.rs                          # CLI subcommands (tx, rx, loopback, generate-sample) & GPU init
        │   ├── cli_tx.rs                        # Headless CLI transmitter with Ctrl+C liveliness withdrawal
        │   └── ui/                              # Launcher, Transmitter GUI, 3-Panel Receiver & WMS/GeoJSON map
        └── tests/
            └── e2e_interop.rs                   # Cross-crate mTLS E2E & baltic_recon_demo_short.ts interop tests
```

---

## GOAT Zenoh Topic Hierarchy & Wire Schemas

![GOAT-Crust Zenoh Data Flow](img/goat-crust-dataflow.png)

`GoatCastTransmitter` and `GoatCastReceiver` implement the GOAT Split Hierarchical Key convention (Pattern 3):

| Topic Key Expression | Wire Mechanism & Encoding | Rate | Description |
| :--- | :--- | :--- | :--- |
| `<anchor>/presence/<uas-id>` | `LivelinessToken` (`declare_token` / `undeclare`) | Liveliness | Router-tracked liveliness token withdrawn automatically on disconnect or stop |
| `<anchor>/fmv/state/v1/<uas-id>` | `Put` (`application/json`, schema `goat.fmv.telemetry.v1`) | `5 Hz` (default) | Persisted COP ownship position, attitude, gimbal angles, and 4-corner footprint |
| `volatile/<anchor>/stream/fmv/telemetry/v1/<uas-id>` | `Put` (`application/json`, schema `goat.fmv.telemetry.v1`) | `30 Hz` (default) | High-rate non-persisted platform, gimbal, footprint, and VMTI telemetry |
| `volatile/<anchor>/stream/fmv/klv/v1/<uas-id>` | `Put` (`application/octet-stream`) | `30 Hz` | Verbatim MISB ST 0601 / ST 0102 / ST 0903 BER-TLV KLV bytes |
| `volatile/<anchor>/stream/fmv/ts/v1/<uas-id>` | `Put` (`zenoh/bytes;video/mp2t`) | `30 Hz` (or `1 Hz` IDR-only) | PUSI-delimited MPEG-TS Video Access Units; IDR keyframes include `PAT+PMT+SPS/PPS+KLV+IDR` (`CongestionControl::Block` on IDR, `Drop` on delta) |
| `attest/queryable/feeds/<site>/<uas-id>` | `Put` (`application/json`, schema `attest/schema/feeds/v1`) | `0.2 Hz` (optional) | Optional feed discovery catalog advertisement |

Default `<anchor>` is `usareur-af/g6`. Unless overridden via `GoatTransmitterConfigBuilder::uas_id_override`, `<uas-id>` is resolved automatically from the stream's MISB ST 0601 `PlatformCallSign` (falling back to `PlatformTailNumber`, `MissionId`, or `stream_id`).

---

## Building the Project

Prerequisites: **Rust stable toolchain (`rustup`)** and the standard platform C toolchain (`MSVC` Build Tools on Windows, `build-essential` on Linux, Xcode Command Line Tools on macOS)—no external FFmpeg, OpenSSL, GTK3, CMake, or NASM installation is needed.

```bash
git clone https://github.com/USAREUR-AF/goat-flix.git
cd goat-flix/goat-crust
cargo build --release -p goat-crust-app
```

Build outputs:
- `target/release/goat-crust` (`goat-crust.exe` on Windows): Single self-contained executable containing the SDK, bundled OpenH264 codec, CLI tools, embedded mTLS router, and all desktop demo applications.
- Headless minimal edge binary (without GUI dependencies):
  ```bash
  cargo build --release -p goat-crust-app --no-default-features --features openh264
  ```

To embed the SDK into another Rust project via `Cargo.toml`:

```toml
[dependencies]
goat-crust-sdk = { git = "https://github.com/USAREUR-AF/goat-flix.git", package = "goat-crust-sdk" }
```

---

## Developer Guide: Using `goat-crust-sdk` in Third-Party Rust Code

### 1. Configuring Zenoh mTLS (`ZenohEndpointConfig`)

Both the transmitter and receiver share `ZenohEndpointConfig`. You can authenticate with PEM files (`.pem`/`.crt` + unencrypted PKCS#8 or PKCS#1 `.key`) or a PKCS#12 keystore (`.p12`/`.pfx`):

```rust
use goat_crust_sdk::ZenohEndpointConfig;

let zenoh_mtls = ZenohEndpointConfig::builder()
    .endpoint("tls/goat-router.example.mil:7447") // also supports wss/, tcp/, ws/, quic/
    .root_ca_cert_path("/etc/goat/certs/ca.pem")
    .client_cert_path("/etc/goat/certs/client.pem")
    .client_key_path("/etc/goat/certs/client.key")
    .verify_hostname(true)
    .trust_server_cert(false)
    .handshake_timeout_ms(15_000)
    .lease_ms(30_000)
    .build();
```

### 2. Publishing STANAG 4609 Video & Telemetry (`GoatCastTransmitter`)

#### Option A: Stream a `.ts` File or Live MPEG-TS Byte Feed

Feed raw STANAG 4609 MPEG-TS bytes (from a file, UDP multicast socket, or hardware encoder) into `GoatCastTransmitter`. It automatically demultiplexes PAT/PMT, KLV, and H.264/H.265 Access Units, extracts `<uas-id>`, declares the presence liveliness token, and publishes all enabled GOAT Zenoh topics:

```rust
use goat_crust_sdk::{GoatCastTransmitter, GoatTransmitterConfig};
use std::path::Path;

let tx_config = GoatTransmitterConfig::builder()
    .zenoh(zenoh_mtls)
    .anchor("your-long-awful-uid/g6")
    .site("edge-node-01")
    .publish_presence(true)
    .publish_cop_state(true)
    .state_rate_hz(5.0)
    .publish_volatile_telemetry(true)
    .telemetry_rate_hz(30.0)
    .publish_volatile_raw_klv(true)
    .publish_volatile_raw_ts(true) // true = full 30 Hz video; or set publish_volatile_ts_idr(true) for ~1 Hz IDR-only
    .build();

let transmitter = GoatCastTransmitter::new(tx_config);
transmitter.set_log_listener(|msg| println!("{msg}"));
transmitter.start()?;

// Stream the bundled Baltic Recon STANAG 4609 .ts clip at 1.0x real-time PTS rate:
transmitter.stream_file(
    Path::new("data/baltic_recon_demo_short.ts"),
    Some("FALLBACK-UAS-01"),
    1.0,          // 1.0x real-time pacing
    false,        // loop_forever = false
    || false,     // stop_signal
    |status| println!("{status}"),
)?;

transmitter.stop();
```

If you are reading live bytes from your own `UdpSocket` or reader, call `feed_ts_bytes` directly:

```rust
let mut udp_buf = [0u8; 1316]; // 7 x 188-byte TS packets (RTP headers are auto-stripped if present)
while running {
    let (len, _src) = udp_socket.recv_from(&mut udp_buf)?;
    transmitter.feed_ts_bytes("UAS-LIVE-1", &udp_buf[..len]);
}
transmitter.flush_stream("UAS-LIVE-1");
```

#### Option B: Low-Bandwidth Keyframe-Only Mode (`publish_volatile_ts_idr`)

On constrained tactical links where full-rate 30 fps video is undesirable, set `.publish_volatile_raw_ts(false).publish_volatile_ts_idr(true)`. `GoatCastTransmitter` will still publish 30 Hz telemetry and KLV while sending only self-contained `PAT+PMT+SPS/PPS+IDR` keyframes (~1 Hz) on the `.../ts/v1/<uas-id>` topic.

### 3. Subscribing to Video & Telemetry (`GoatCastReceiver`)

`GoatCastReceiver` subscribes to a single-UAS key (`.../ts/v1/REAPER-11`) or a multi-UAS wildcard (`volatile/your-long-awful-uid/g6/stream/fmv/ts/v1/*`) plus optional companion KLV (`.../klv/v1/*`). Setting `.decode_video_frames(true)` decodes H.264 Access Units directly into in-memory `RgbaFrame` buffers:

```rust
use goat_crust_sdk::stanag4609::{ConstantTerrainMsl, FmvTelemetry, RgbaFrame};
use goat_crust_sdk::{GoatCastListener, GoatCastReceiver, GoatReceiverConfig};
use std::sync::Arc;

struct MyFmvListener;

impl GoatCastListener for MyFmvListener {
    fn on_telemetry(&self, uas_id: &str, tel: &FmvTelemetry) {
        println!(
            "UAS {} @ ({:.5}, {:.5}, {:.0}m MSL) hdg={:.1} slant={:.0}m tags={}",
            uas_id,
            tel.sensor_lat,
            tel.sensor_lon,
            tel.effective_alt_m(),
            tel.heading_deg,
            tel.slant_range_m,
            tel.klv_tags.len()
        );

        if let (Some(lats), Some(lons)) = (&tel.corner_lats, &tel.corner_lons) {
            // lats[0..4], lons[0..4] (TL, TR, BR, BL)
            let _ = (lats, lons);
        }
        for target in &tel.vmti_targets {
            println!(
                "  VMTI target #{} projected to ({:.5}, {:.5})",
                target.target_id, target.lat, target.lon
            );
        }
    }

    fn on_video_frame(
        &self,
        _uas_id: &str,
        frame: &RgbaFrame,
        _pts_90k: i64,
        _latest_telemetry: Option<&FmvTelemetry>,
    ) {
        // Render `frame.rgba` (`frame.width` x `frame.height`) in egui/wgpu or pass to an ML detector
        let _ = (frame.width, frame.height);
    }

    fn on_raw_ts_packets(&self, _uas_id: &str, ts_bytes: &[u8]) {
        // Optional: write raw 188-byte MPEG-TS packets to disk or forward over UDP to VLC/ATAK
        let _ = ts_bytes.len();
    }
}

let rx_config = GoatReceiverConfig::builder()
    .zenoh(zenoh_mtls)
    .video_key_expr("volatile/your-long-awful-uid/g6/stream/fmv/ts/v1/*")
    .subscribe_companion_klv(true)
    .klv_key_expr("volatile/your-long-awful-uid/g6/stream/fmv/klv/v1/*")
    .terrain_ray_cast_fallback(true) // 3D ray-cast corners if encoder omits ST 0601 corner tags
    .decode_video_frames(true)       // decode H.264 into RgbaFrame buffers for UI or CV pipelines
    .build();

let receiver = GoatCastReceiver::new(rx_config);

// Optional: plug in your own DTED / SRTM elevation model (defaults to sea level)
receiver.set_terrain_elevation_provider(Arc::new(ConstantTerrainMsl(415.0)));

receiver.add_listener(Arc::new(MyFmvListener));
receiver.start()?;
```

---

## Bundled STANAG 4609 Test Video (`data/baltic_recon_demo_short.ts`)

- **Primary Test Video Source (`data/baltic_recon_demo_short.ts`)**:
  - `10.8 MB` NATO STANAG 4609 MPEG-2 Transport Stream (`57,746` TS packets, `643` Video Access Units, `22` IDR keyframes).
  - **Video**: `1280x720` HD H.264 (`stream_type = 0x1B`) tactical FPV OSD recon footage.
  - **Embedded KLV**: `643` Asynchronous MISB ST 0601 / ST 0102 KLV frames (`47` tags per frame) for UAS callsign **`SKYDIO-01`** (`FMV-SIM-BALTIC-01`, `Tactical Recon Quad (FPV OSD)`, `EO-HD Gimbal`, `UNCLASSIFIED`) operating near `57.0756 N, 24.3295 E` at `440 m MSL` with explicit 4-corner ground footprints.
  - Both `goat-crust tx` (GUI and `--cli`) and `goat-crust loopback` automatically locate and default to `data/baltic_recon_demo_short.ts` when present.

---

## Running the Demo Applications

> The private keys in `certs/` are public. Use them only for loopback tests. For external connections, use credentials issued by your deployment and exclude the demo CA from its trust store.

### Quickest Start: 1-Click Local mTLS Loopback Demo

If you do not have an external GOAT `zenohd` router running yet, run the built-in loopback mode. It starts `EmbeddedZenohRouter` in-process with real mutual TLS using the test certificates in `certs/`, opens the **3-Panel Receiver Demo**, and starts the **Transmitter Demo** streaming **`data/baltic_recon_demo_short.ts`** (`SKYDIO-01` 720p HD recon feed) into it:

```bash
cargo run --release -p goat-crust-app -- loopback
```

Or run with no arguments to open the interactive Demo Suite Launcher:

```bash
cargo run --release -p goat-crust-app
```

![GOAT-Crust Demo Suite Launcher](img/demo-launcher.png)

> **Renderer Override:** Pass `--renderer glow` or `--renderer wgpu` (or set `GOAT_CRUST_RENDERER=glow`) to override automatic GPU backend selection (useful on Raspberry Pi 4 or headless VMs).

### Demo 1: Transmitter Demo (`goat-crust tx`)

#### GUI Mode

```bash
cargo run --release -p goat-crust-app -- tx
```

![GOAT-Crust Transmitter Demo](img/demo-transmitter.png)

1. By default, **TS File Path** points to `data/baltic_recon_demo_short.ts` (`SKYDIO-01`, 1280x720 H.264 + 47 MISB KLV tags). You can also browse to any other STANAG 4609 `.ts` file, or click **Generate Sample .ts** to synthesize an orbiting `REAPER-11` clip (`samples/reaper11-demo.ts`).
2. Enter your GOAT Zenoh router mTLS endpoint (e.g. `tls/127.0.0.1:7447`), `Root CA`, `Client Cert`, and `Client Key` (or click **Start Local mTLS Test Router (:7447)** for local testing).
3. Choose your `Anchor` (`usareur-af/g6`) and topic lanes, then click **Start Transmitting to GOAT Zenoh**.

#### Headless CLI Mode

```bash
goat-crust tx --cli \
  --file data/baltic_recon_demo_short.ts \
  --endpoint tls/127.0.0.1:7447 \
  --ca certs/ca.pem \
  --cert certs/sender.pem \
  --key certs/sender.key \
  --anchor usareur-af/g6 \
  --speed 1.0 \
  --loop
```

Add `--idr-only` to publish only ~1 Hz self-contained IDR keyframes on the TS topic while maintaining 30 Hz telemetry and KLV. Pressing `Ctrl+C` cleanly withdraws the `<anchor>/presence/<uas-id>` liveliness token before exit.

### Demo 2: 3-Panel Receiver Demo (`goat-crust rx`)

```bash
cargo run --release -p goat-crust-app -- rx
```

![GOAT-Crust 3-Panel Receiver Demo](img/demo-receiver.png)

Configure the Zenoh mTLS endpoint, video key expression (`volatile/usareur-af/g6/stream/fmv/ts/v1/*`), companion KLV key (`volatile/usareur-af/g6/stream/fmv/klv/v1/*`), and client certificates (`certs/ca.pem`, `certs/receiver.pem`, `certs/receiver.key`), then click **Connect & Subscribe**:

- **Panel 1 (Left - Live STANAG 4609 Video Stream)**: Displays the live decoded H.264 video stream with UAS callsign, color-coded MISB ST 0102 classification badge, resolution, live FPS, and frame count.
- **Panel 2 (Center - UAS Presentation & Sensor Footprint Map)**: Interactive 2D WGS-84 map (`drag` to pan, cursor-anchored `mouse wheel` to zoom, `Base:` online OGC WMS 1.1.1 OpenStreetMap / Tactical Gray / Topographic / Sentinel-2 Satellite / Custom WMS + offline `data/maps/*.geojson` base maps, `Borders`, `Auto-Follow`, and `Center on Source`) showing the rotated UAS aircraft icon, flight trail, translucent 4-corner ground sensor footprint, dashed boresight line, frame-center stare reticle, and projected ST 0903 VMTI targets.
- **Panel 3 (Right - Stream Telemetry & MISB KLV Data)**: Displays structured platform/sensor/footprint metrics at the top and a live scrollable table of all decoded MISB ST 0601 / ST 0102 / ST 0903 KLV tags underneath.

---

## Running the Automated Test Suite

```bash
cargo test --workspace
```

The workspace test suite (`goat-crust-klv`, `goat-crust-stanag4609`, `goat-crust-sdk`, and `e2e_interop`) verifies MISB ST 0601/0102/0903/1201 KLV round-tripping, GOAT key-expression and JSON schema formatting, PKCS#12 identity extraction, strict mTLS client-certificate enforcement, full `.ts` -> `GoatCastTransmitter` -> mTLS Zenoh -> `GoatCastReceiver` H.264 frame decoding + 47-tag `SKYDIO-01` KLV extraction, liveliness token withdrawal, and multi-batch `> 64 KiB` fragmented IDR keyframe delivery.

See [docs/GOAT-CRUST.md](docs/GOAT-CRUST.md) for full architecture and cross-language design details.

---

## License

Licensed under the **Apache License, Version 2.0** ([../LICENSE](../LICENSE)). See [../INTENT.md](../INTENT.md) for U.S. Federal Government public-domain and international licensing details.
