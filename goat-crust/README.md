# GOAT-Crust (`goat-crust`)

![GOAT-Crust 3-Panel Receiver Demo](img/fmv-sim-logo-v3.png)


Zero-OS-dependency **Rust** SDK, CLI, and 3-panel desktop reference suite for **NATO STANAG 4609 Full Motion Video** (MPEG-2 Transport Stream + MISB ST 0601.19 / ST 0102.12 Security / ST 0903.5/.6 VMTI KLV) over mutual-TLS (**mTLS**) **Eclipse Zenoh 1.x** (`1.10.x`).

`goat-crust` is 100% wire-compatible with Java **`goat-cast`**, SkyLord's `FMV - GOAT` pipeline, and standard `zenohd` 1.x routers, while compiling down to a single self-contained native binary with **zero external runtime dependencies** required on the host OS.

---

## Supported Target Matrix (4 Platforms, Zero OS Dependencies)

| OS & Architecture | Rust Target Triple | Hardware / OS Baseline | Default Graphics Backend | Default Video Codec |
| :--- | :--- | :--- | :--- | :--- |
| **Windows x64** | `x86_64-pc-windows-msvc` | Windows 10 (1903+) / Windows 11 x64 | `wgpu` (DirectX 12 / Vulkan) | Bundled Cisco `openh264` |
| **Linux x64** | `x86_64-unknown-linux-gnu` | glibc `2.28+` (Ubuntu 22.04+, Debian 12+, RHEL 8/9) | `wgpu` (Vulkan) + `glow` (OpenGL) | Bundled Cisco `openh264` |
| **Linux ARM64 (Pi 4+)** | `aarch64-unknown-linux-gnu` | **64-bit** Raspberry Pi 4 (Cortex-A72) & Pi 5 (Cortex-A76) | **`glow` (OpenGL ES 3.1)** auto-selected on Pi 4; `wgpu` on Pi 5 | Bundled `openh264` (ARM64 NEON) |
| **macOS ARM64 (Darwin)** | `aarch64-apple-darwin` | Apple Silicon (`M1`–`M4`), macOS 13 Ventura+ | `wgpu` (Metal) | Bundled `openh264` (ARM64 NEON) |

> **Explicit Non-Goals:** Windows on ARM (`aarch64-pc-windows-msvc`), 32-bit or pre-Pi 4 ARM (`armv7`), and Intel or legacy Macs (`x86_64-apple-darwin`) are intentionally excluded.

---

## Quick Start (Zero External Setup)

Only a standard Rust toolchain (`rustup` + platform C compiler) is required—no FFmpeg, OpenSSL, GTK3, CMake, or NASM installation is needed:

```bash
# Build release binary
cargo build --release -p goat-crust-app

# Run full workspace unit + mTLS end-to-end + cross-language interop tests
cargo test --workspace
```

### Desktop GUI & CLI Modes

| Command | Description |
| :--- | :--- |
| `cargo run --release --` *(or `./goat-crust`)* | Opens the dark-slate **GOAT-Crust Demo Suite Launcher** (Transmitter, 3-Panel Receiver, or 1-Click Local mTLS Loopback) |
| `goat-crust loopback` | Starts an in-process mTLS Zenoh 1.x Router (`certs/`), opens the **3-Panel Receiver** + **Transmitter**, and auto-streams `data/baltic_recon_demo_short.ts` |
| `goat-crust rx [--endpoint tls/127.0.0.1:7447] [--connect]` | Opens the **3-Panel Receiver GUI**: (1) **Panel 1**: Live H.264 video + ST 0102 classification badge; (2) **Panel 2**: Interactive 2D WGS-84 map (online OGC WMS 1.1.1 OSM / Tactical Gray / Topographic / Sentinel-2 Satellite / Custom WMS + offline `data/maps/*.geojson` base maps, `Borders`, `Auto-Follow`, `Center on Source`, UAS symbol, flight trail, 4-corner sensor footprint, gimbal boresight, ST 0903 VMTI targets); (3) **Panel 3**: Structured telemetry + 47-row MISB KLV tag inspector |
| `goat-crust tx` | Opens the **Transmitter GUI** (file browser, synthetic sample generator, embedded local mTLS test router toggle, GOAT lane switches, live counters & log) |
| `goat-crust tx --cli --file data/baltic_recon_demo_short.ts --endpoint tls/127.0.0.1:7447 --ca certs/ca.pem --cert certs/sender.pem --key certs/sender.key --loop` | Runs the **Headless CLI Transmitter** (ideal for SSH on Raspberry Pi 4/5 or tactical VMs; `Ctrl+C` cleanly withdraws `<anchor>/presence/<uas-id>` liveliness) |
| `goat-crust generate-sample samples/reaper11-demo.ts` | Synthesizes a 360° orbiting `REAPER-11` H.264 + MISB ST 0601 / ST 0102 / ST 0903 VMTI `.ts` clip |

> **Renderer Override:** Pass `--renderer glow` or `--renderer wgpu` (or set `GOAT_CRUST_RENDERER=glow`) to override automatic GPU backend selection.

![GOAT-Crust 3-Panel Receiver Demo](img/demo-receiver.png)

---

## Cargo Feature Flags

| Feature | Default | Description |
| :--- | :---: | :--- |
| `openh264` | **Yes** | Compiles Cisco OpenH264 from bundled source for zero-OS-dependency H.264 (`0x1B`) real-time decoding and synthetic `.ts` encoding. |
| `gui` | **Yes** | Enables the `eframe`/`egui` desktop suite (`wgpu` + `glow` backends, embedded PNG icons, `xdg-portal` file dialogs). Disable (`--no-default-features --features openh264`) for ultra-small headless edge relay binaries. |
| `ffmpeg` | No | Strictly opt-in (`--features ffmpeg`): enables `ffmpeg-next` (`libavcodec` / `libswscale`) for H.265/HEVC (`0x24`) and MPEG-2 (`0x02`) streams. |

---

## GOAT Pattern 3 Zenoh Key-Expression Contract

| Key Expression | Zenoh Primitive | Encoding & Schema | Rate / QoS |
| :--- | :--- | :--- | :--- |
| `<anchor>/presence/<uas-id>` | `LivelinessToken` | — | Session-bound presence |
| `<anchor>/fmv/state/v1/<uas-id>` | `Put` | `application/json;goat.fmv.telemetry.v1` | `5 Hz` (`Drop`) |
| `volatile/<anchor>/stream/fmv/telemetry/v1/<uas-id>` | `Put` | `application/json;goat.fmv.telemetry.v1` | `30 Hz` (`Drop`) |
| `volatile/<anchor>/stream/fmv/klv/v1/<uas-id>` | `Put` | `application/octet-stream` (SMPTE 336M BER-TLV) | `30 Hz` (`Drop`) |
| `volatile/<anchor>/stream/fmv/ts/v1/<uas-id>` | `Put` | `zenoh/bytes;video/mp2t` (188B PUSI-aligned AU) | `30 Hz` (**IDR**: `Block`, **Delta**: `Drop`) |
| `attest/queryable/feeds/<site>/<uas-id>` | `Put` | `application/json;attest/schema/feeds/v1` | `0.2 Hz` (`Drop`, optional) |

---

## Workspace Crates

- **`crates/goat-crust-klv`**: Pure-Rust MISB ST 0601.19 (Tags `1..143`), ST 0102.12 Security, ST 0903.5/.6 VMTI (`VTargetSeries`, `LocationPack`), and ST 1201 `IMAPB` decoder + encoder.
- **`crates/goat-crust-stanag4609`**: Streaming 188B MPEG-TS demultiplexer (with RFC 2250 RTP stripping and self-contained `PAT+PMT+SPS/PPS+KLV+IDR` Access Unit bundling), pure-Rust SPTS muxer, 3D pinhole NED ray-caster, PTS file streamer, synthetic `.ts` generator, and `VideoDecoder` implementations.
- **`crates/goat-crust-sdk`**: `GoatCastTransmitter`, `GoatCastReceiver`, `ZenohEndpointConfig` (`.pem` + pure-Rust `.p12`/`.pfx` + `trust_server_cert`), `formatter`, and `EmbeddedZenohRouter`.
- **`crates/goat-crust-app`**: Unified `goat-crust` CLI + 3-panel `eframe`/`egui` desktop application.

See [docs/GOAT-CRUST.md](docs/GOAT-CRUST.md) for full architecture details.

---

## License

Licensed under the **Apache License, Version 2.0** ([../LICENSE](../LICENSE)). See [../INTENT.md](../INTENT.md) for U.S. Federal Government public-domain and international licensing details.
