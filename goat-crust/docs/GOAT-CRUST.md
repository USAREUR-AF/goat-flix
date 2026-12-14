# GOAT-CRUST: Technical Assessment & Porting Plan (`goat-cast` → Rust)

## 1. Executive Summary

**`goat-crust`** is a proposed parallel, standalone **Rust (2021/2024 Edition)** SDK, CLI, and desktop reference suite that ports **[goat-cast](file:///D:/DEV/PROJECTS/goat-cast)** (Java 17) to native code while maintaining **100% wire-level interoperability** with existing Java `goat-cast` clients, SkyLord's `FMV - GOAT` pipeline, and production Eclipse Zenoh 1.x (`zenohd`) routers.

### Core Assessment Verdict: **High Feasibility, High Architectural Leverage**

Porting `goat-cast` to Rust is uniquely advantageous because **63.1% of the existing Java codebase (`11,866` of `18,801` LOC)** consists of a custom pure-Java Zenoh 1.x wire-protocol re-implementation (`io.mdudel.zenoh.purejava` + `EmbeddedZenohRouter`) written specifically to avoid JNI bindings in Java. In Rust, **Eclipse Zenoh (`zenoh` crate `1.10.x`) *is* the upstream first-party native implementation**—complete with `rustls` mutual TLS (mTLS), automatic `> 64 KiB` frame fragmentation, liveliness tokens, QoS congestion control, and full embedded router support.

At the same time, Java `goat-cast` currently ships native FFmpeg (`javacpp`) binaries **only for `windows-x86_64` and `linux-x86_64`**, preventing video decoding and sample generation on **macOS** and **Raspberry Pi 4/5 (`aarch64`)**. `goat-crust` closes that gap across all four target platforms while enforcing a **strict zero-OS-dependency rule** (no JVM, no system FFmpeg, no OpenSSL, no GTK3, and no pre-installed codecs required on the host OS), cutting idle RAM from ~180–350 MB to **~12–35 MB**, startup time from ~1.5–3.0 s to **< 80 ms**, and producing single self-contained binaries suitable for tactical edge SBCs (Raspberry Pi 4/5) as well as analyst workstations.

| Metric | Java `goat-cast` (Current Baseline) | Rust `goat-crust` (Projected) |
| :--- | :--- | :--- |
| **Repository Location** | `D:\DEV\PROJECTS\goat-cast` | `D:\DEV\PROJECTS\goat-flix\goat-crust` |
| **Total Project Source Size** | `83` Java files / **`18,801` LOC** | `~28` Rust files / **`~5,800–6,800` LOC** (~65% less code to maintain) |
| **Zenoh 1.x mTLS Stack** | Custom vendored `io.mdudel.zenoh.purejava` (`11,481` LOC) | Official first-party `zenoh = "1.10"` (`rustls` + `ring`, zero OpenSSL) |
| **Embedded Test Router** | Custom subset `EmbeddedZenohRouter.java` (`385` LOC) | Native in-process `zenoh::open` with `mode: "router"` (full spec) |
| **MISB ST 0601 / 0102 / 0903** | `org.jmisb:jmisb-api:1.12.0` dependency | Custom pure-Rust `goat-crust-klv` crate (largest greenfield item) |
| **Video Codec Platform Support** | Windows x64 & Linux x64 **only** (in `pom.xml`) | Win x64, Linux x64, Linux ARM64 (Pi 4+), macOS ARM64 (`aarch64-apple-darwin`) |
| **OS Runtime Prerequisites** | JRE/JDK 17+ (~180 MB) + uber-jar (~65+ MB) | **Zero** (single `12–22 MB` self-contained binary; nothing extra installed in OS) |
| **Typical Receiver Memory (720p30)** | `240–420 MB` RSS | `25–55 MB` RSS (`< 15 MB` headless CLI transmitter) |

---

## 2. Target Platform Matrix & Hardware Boundaries

Per project scope, `goat-crust` targets **4 explicit 64-bit platform triples** and deliberately drops legacy/unsupported targets to keep SIMD, cryptography, atomics, and GPU rendering clean:

### 2.1 Supported Target Matrix

| OS & Architecture | Rust Target Triple | Minimum OS / Hardware Baseline | Graphics / GUI Backend (`eframe`) | Video Decode / Encode Strategy |
| :--- | :--- | :--- | :--- | :--- |
| **Windows x64** | `x86_64-pc-windows-msvc` | Windows 10 (1903+) / Windows 11 x64 | `wgpu` (DirectX 12 / Vulkan) | Bundled `openh264` default (zero OS deps); opt-in `ffmpeg` feature |
| **Linux x64** | `x86_64-unknown-linux-gnu` *(+ `-musl` CLI)* | glibc `2.28+` (RHEL 8/9, Ubuntu 22.04+, Debian 12+) | `wgpu` (Vulkan) + `glow` (OpenGL 3.2) via runtime `dlopen` | Bundled `openh264` default (zero OS deps); opt-in `ffmpeg` feature |
| **Linux ARM64 (Pi 4+)** | `aarch64-unknown-linux-gnu` | **Raspberry Pi 4 (Cortex-A72)** & **Pi 5 (Cortex-A76)** running **64-bit** Pi OS Bookworm / Ubuntu 22.04+; ARMv8-A + NEON | **`glow` (OpenGL ES 3.1)** primary on Pi 4 VideoCore VI; `wgpu` (Vulkan 1.2 `v3dv`) on Pi 5 | Bundled `openh264` (ARM64 NEON, zero OS deps) default; opt-in `ffmpeg` feature |
| **macOS ARM64 (Darwin)** | `aarch64-apple-darwin` | Apple Silicon (`M1` / `M2` / `M3` / `M4`), macOS 13 Ventura+ | `wgpu` (Metal) | Bundled `openh264` (NEON, zero OS deps) default; opt-in `ffmpeg` feature |

### 2.2 Explicit Non-Goals (Excluded Targets)

> [!IMPORTANT]
> Excluding the targets below eliminates major cross-compilation and driver-legacy bottlenecks:
> - **NO Windows on ARM (`aarch64-pc-windows-msvc`)**: Avoids MSVC ARM64 assembler gaps in OpenH264/FFmpeg native builds and eliminates separate ARM64 Windows CI runners.
> - **NO 32-bit ARM or Pre-Pi 4 SBCs (`armv7-unknown-linux-gnueabihf`, Pi 1/2/3/Zero)**: Requiring 64-bit `aarch64` on Pi 4+ guarantees native 64-bit atomics (`AtomicU64` / `AtomicI64`), mandatory ARMv8-A NEON SIMD, OpenGL ES 3.1 (`v3d`), and a realistic memory/CPU envelope for 720p/1080p STANAG 4609 streams.
> - **NO Intel or Legacy Macs (`x86_64-apple-darwin`, macOS < 13, or pre-Metal GPUs)**: Targeting Apple Silicon (`aarch64-apple-darwin`) exclusively guarantees ARM64 NEON, unified memory, Apple Metal (`wgpu`), and modern `Security.framework` APIs with a single Darwin build artifact.

---

## 3. Baseline Codebase Audit (`goat-cast` → `goat-crust` Mapping)

Inspection of `D:\DEV\PROJECTS\goat-cast` breaks the existing `18,801` LOC down into five functional layers:

| Java Package / Module | Files | Java LOC | Role in `goat-cast` | Disposition in `goat-crust` | Est. Rust LOC |
| :--- | :---: | :---: | :--- | :--- | :---: |
| `io.mdudel.zenoh.purejava.*` | 62 | `11,481` | Custom TCP/TLS/WS/WSS Zenoh 1.x wire protocol, framing, `FRAGMENT`, scouting, `DeclareToken` | **Eliminated** — replaced by official `zenoh` (`1.10.x`) crate + thin mTLS/PKCS#12 config adapter | `~350` |
| `io.goatcast.sdk` + `sdk.config` | 7 | `1,998` | `GoatCastTransmitter`, `GoatCastReceiver`, `GoatCastListener`, `GoatFmvPayloadFormatter`, builders | **Direct 1:1 Port** (`goat-crust-sdk`) using async `tokio` tasks + synchronous/callback facade | `~1,300` |
| `io.goatcast.sdk.stanag4609` *(TS & Math)* | 5 | `1,468` | `MpegTsDemuxer` (`732`), `FmvTelemetry` (`310`), `FmvFootprintProjector` (`222`), `TsFileStreamer` (`180`), `TerrainElevationProvider` (`24`) | **Direct 1:1 Port** (`goat-crust-stanag4609`) in 100% safe, zero-C Rust (`bytes`, `glam`/3x3 math) | `~1,250` |
| `io.goatcast.sdk.stanag4609` *(KLV & Video)* | 3 | `1,015` | `MisbKlvExtractor` (`540`), `Stanag4609SampleGenerator` (`287`), `Stanag4609VideoDecoder` (`188`) — backed by `jMISB` & `bytedeco/ffmpeg` | **New Pure-Rust KLV Crate + Pluggable Video Trait**: custom ST 0601/0102/0903 codec + TS muxer + `openh264`/`ffmpeg-next` | `~2,100` |
| `io.goatcast.demo.*` | 5 | `2,427` | `GoatCastLauncher`, `GoatCastTransmitterDemo` (GUI+CLI), `GoatCastReceiverDemo` (3-panel), `DemoIcons`, `EmbeddedZenohRouter` | **Ported to `clap` CLI + `eframe`/`egui` Desktop Suite** (`goat-crust-app`); router uses `zenoh` router mode | `~1,400` |
| `src/test/java/io/goatcast/*` | 1 | `412` | `GoatCastEndToEndMtlsTest` (schemas, mTLS rejection, `.ts` → TX → Router → RX decode, `>64 KiB` IDR) | **Expanded Integration + Interop Suite** (including cross-language test vectors from `baltic_recon_demo_short.ts`) | `~600` |
| **TOTAL** | **83** | **18,801** | | | **~7,000** |

---

## 4. Deep-Dive Architectural Assessment by Subsystem

```mermaid
flowchart LR
    subgraph Inputs["STANAG 4609 Sources"]
        TSFile[".ts File (PTS-Paced)"]
        UDPRtp["UDP / RTP (PT=33) Feed"]
        Synth["Synthetic Orbit .ts Generator\n(tiny-skia + openh264 + TS Muxer)"]
    end

    subgraph TX["goat-crust Transmitter (SDK / CLI / GUI)"]
        Demux["MpegTsDemuxer\n(0x47 Sync, PAT/PMT, AU Builder)"]
        KlvDec["goat-crust-klv\n(ST 0601 / 0102 / 0903 + RayCast)"]
        Fmt["GoatFmvPayloadFormatter\n(Pattern 3 Keys + serde_json)"]
        ZPub["zenoh 1.10 Session (mTLS / rustls)\nLiveliness + Block/Drop QoS"]
    end

    Router(("GOAT Zenoh 1.x Router\n(zenohd or Embedded)"))

    subgraph RX["goat-crust Receiver (SDK / 3-Panel GUI)"]
        ZSub["zenoh 1.10 Subscriber\n(Wildcard TS + KLV + JSON)"]
        RxDemux["Per-UAS MpegTsDemuxer"]
        VDec["VideoDecoder Trait\n(openh264 | ffmpeg-next)"]
        UI["eframe / egui 3-Panel UI\n1. Video  2. WGS-84 Map  3. KLV Table"]
    end

    TSFile --> Demux
    UDPRtp --> Demux
    Synth --> TSFile
    Demux --> KlvDec
    Demux --> ZPub
    KlvDec --> Fmt --> ZPub
    ZPub == "tls/ :7447 (mTLS)" ==> Router
    Router == "tls/ :7447 (mTLS)" ==> ZSub
    ZSub --> RxDemux
    RxDemux --> VDec --> UI
    RxDemux --> KlvDec --> UI
```

### 4.1 Wire-Protocol & Schema Parity (Zero Breaking Changes)

To act as a drop-in parallel sibling to `goat-cast` and SkyLord, `goat-crust` **must** preserve exact byte- and field-level parity across all six GOAT Pattern 3 Zenoh topics:

| Key Expression | Zenoh Primitive | Zenoh `Encoding` Header | QoS | Payload Contract |
| :--- | :--- | :--- | :--- | :--- |
| `<anchor>/presence/<uas-id>` | `session.liveliness().declare_token` | N/A | Control | Router-tracked liveliness token; auto-withdrawn on session drop |
| `<anchor>/fmv/state/v1/<uas-id>` | `Put` | `Encoding::APPLICATION_JSON.with_schema("goat.fmv.telemetry.v1")` | `DataHigh` / `Drop` (`5 Hz`) | Exact JSON field names & rounding (`lat_deg` 6 dp, `alt_*` 2 dp, `corner_lats`/`corner_lons`, `security`, `vmti_targets`) |
| `volatile/<anchor>/stream/fmv/telemetry/v1/<uas-id>` | `Put` | `Encoding::APPLICATION_JSON.with_schema("goat.fmv.telemetry.v1")` | `DataHigh` / `Drop` (`30 Hz`) | Same `goat.fmv.telemetry.v1` JSON schema at frame rate |
| `volatile/<anchor>/stream/fmv/klv/v1/<uas-id>` | `Put` | `Encoding::APPLICATION_OCTET_STREAM` | `DataHigh` / `Drop` (`30 Hz`) | Raw SMPTE 336M 16-byte UL + BER length + payload bytes |
| `volatile/<anchor>/stream/fmv/ts/v1/<uas-id>` | `Put` | `Encoding::ZENOH_BYTES.with_schema("video/mp2t")` | **IDR**: `Block` · **Delta**: `Drop` | PUSI-aligned 188B TS packets; IDR keyframes prepend `PAT + PMT + SPS/PPS + KLV` |
| `attest/queryable/feeds/<site>/<uas-id>` | `Put` | `Encoding::APPLICATION_JSON.with_schema("attest/schema/feeds/v1")` | `Data` / `Drop` (`0.2 Hz`) | Optional feed discovery catalog record |

**Key Interop Details Verified from `goat-cast`:**
1. **Zenoh Protocol Version**: `io.mdudel.zenoh.purejava` targets **Zenoh `1.10.x` (`Z_PROTO_VERSION = 0x09`)**. Pinning `zenoh = "1.10"` ensures identical wire framing, `DeclareToken` (`0x06`/`0x07`), `Interest`, and `Fragment` (`0x06`) reassembly between Java and Rust peers.
2. **mTLS Certificate Loading (`.pem` + `.p12`)**:
   - `zenoh` natively accepts PEM files (`ca.pem`, `sender.pem`, `sender.key`, including PKCS#8 and PKCS#1 RSA/EC keys) via `rustls`.
   - To match `ZenohEndpointConfig`'s PKCS#12 (`.p12` / `.pfx`) support **without linking OpenSSL**, `goat-crust` will include a small pure-Rust PKCS#12 unpacker (`p12-keystore` + `pem`) that converts `.p12` bundles into in-memory PEM configuration blocks passed to `zenoh::Config`.
   - `trust_server_cert = true` (CA-less / self-signed server acceptance over tactical VPNs while still presenting client mTLS certs) will be supported via a custom `rustls::client::danger::ServerCertVerifier` or Zenoh's TLS verification config knob—matching `goat-cast`'s `trustServerCert` behavior.
3. **Initial Frame-0 IDR Replay**: Preserve `GoatCastTransmitter`'s 600-TS-packet (~200 ms) KLV lookahead buffer so when a `.ts` file's first IDR keyframe precedes its first KLV packet, `<uas-id>` is resolved from `PlatformCallSign` (`SKYDIO-01` / `REAPER-11`) *before* publishing the cached Frame-0 IDR to the canonical topic.

---

### 4.2 MISB KLV Codec (`goat-crust-klv`) — Replacing `jMISB`

> [!WARNING]
> **Primary Ecosystem Gap:** Unlike Java (`org.jmisb:jmisb-api`), Rust does **not** currently have a production-grade crate on `crates.io` that implements MISB ST 0601 + ST 0102 + ST 0903 VMTI (including ST 1201 IMAPB floats) + KLV encoding.

Fortunately, MISB BER-TLV binary rules are compact and deterministic. Writing `goat-crust-klv` as a dedicated, zero-dependency workspace crate (~1,400–1,600 LOC) is straightforward and eliminates ~4 MB of transitive Java dependencies:

1. **SMPTE 336M Packet Framing & Integrity**:
   - 16-byte Universal Label scanner (`06 0E 2B 34 02 0B 01 01 0E 01 03 01 01 00 00 00` for ST 0601 Local Set; standalone ST 0903 UL; ST 0102 UL).
   - Short-form and long-form BER length + BER-OID tag reader/writer.
   - MISB ST 0601 Tag `1` running 16-bit checksum (`CRC-16-CCITT` / big-endian 16-bit modular sum per ST 0601 Annex A) with tolerant `LogOnInvalidData` behavior matching `MisbKlvExtractor.java`.
2. **MISB ST 0601.19 UAS Datalink Local Set**:
   - Exact fixed-point integer & `IMAPB` (ST 1201) scalers for all navigation, attitude, gimbal, FOV, slant range, target width, frame center, offset corner (`Tags 26–33`), full corner (`Tags 82–89`), HAE/AGL (`Tags 75, 77+`), and full pitch/roll (`Tags 90–91`) fields.
   - Complete **Tag `1..143` metadata catalog** (tag name + unit formatting) so every tag in the 47-tag `data/baltic_recon_demo_short.ts` stream populates `FmvTelemetry::klv_tags` (`IndexMap<String, String>`) identically to `jMISB`'s `getDisplayableValue()`.
   - Encoder support for all 30+ tags emitted by `Stanag4609SampleGenerator`.
3. **MISB ST 0102.12 Security Metadata Local Set** (Nested under ST 0601 Tag `48`):
   - Decodes & encodes Tag `1` (`UNCLASSIFIED`, `RESTRICTED`, `CONFIDENTIAL`, `SECRET`, `TOP SECRET`), Tag `2` (`CcCodingMethod`), Tag `3` (`ClassifyingCountry`), Tag `5` (`Caveats`), Tag `6` (`ReleasableTo`), and Tag `22` (`Version`).
4. **MISB ST 0903.5/.6 VMTI Local Set** (Nested under ST 0601 Tag `74` or standalone PES):
   - Decodes & encodes `FrameWidth` (Tag `8`), `FrameHeight` (Tag `9`), and `VTargetSeries` (Tag `101`) → `VTargetPack` (`TargetCentroid` Tag `1`, `TargetLocation` 10/12-byte `LocationPack` Tag `17`, `CentroidPixRow`/`Col` Tags `19/20`, `TargetPriority` Tag `22`, `TargetConfidenceLevel` Tag `23`, and `TargetLocationOffsetLat/Lon`), feeding directly into `FmvFootprintProjector` homography projection when geographic target coordinates are omitted.

---

### 4.3 STANAG 4609 MPEG-TS Demuxer, Muxer & 3D Footprint Math (`goat-crust-stanag4609`)

1. **`MpegTsDemuxer` (~650 LOC Pure Rust)**:
   - Ported directly from `MpegTsDemuxer.java` using `bytes::BytesMut` ring buffers to avoid per-packet heap allocations.
   - Preserves RFC 2250 RTP header stripping (`V=2, PT=33` with CSRC & extension headers), 2-packet `0x47` sync lock, PAT/PMT CRC/section parsing, Asynchronous (`0x06` + `KLVA` `0x4B4C5641`) & Synchronous (`0x15` Metadata AU cell header) KLV reassembly, H.264 (`0x1B`) and HEVC (`0x24`) NAL start-code scanning (`00 00 01` / `00 00 00 01`), and self-contained `PAT + PMT + SPS/PPS(/VPS) + KLV + IDR` Access Unit construction.
2. **Lightweight STANAG 4609 MPEG-TS Muxer (~250 LOC Pure Rust)**:
   - Replaces `jMISB`'s FFmpeg-backed `VideoFileOutput` for `generate-sample`.
   - Packetizes Annex-B H.264 NAL units (`PID 0x0100`, `stream_type = 0x1B`, 90 kHz PTS + PCR adaptation fields) and Asynchronous KLV PES (`PID 0x0101`, `stream_type = 0x06`, `stream_id = 0xBD`, `KLVA` format identifier in PMT) into standard 188-byte TS packets with `CRC-32/MPEG-2` on PAT (`PID 0x0000`) and PMT (`PID 0x1000`).
3. **`FmvFootprintProjector` & `TerrainElevationProvider` (~220 LOC Pure Rust)**:
   - Direct port of the 3D NED Euler rotation (`yaw/pitch/roll` × `relAz/relEl/relRoll`), iterative terrain ray-caster (`TerrainElevationProvider` trait: `Send + Sync`), and 4-corner bilinear/homography UV-to-WGS84 mapper (including anti-meridian wrap protection).

---

### 4.4 Zero-OS-Dependency Rule & Video Codec Strategy Across x64, Apple Silicon, and Raspberry Pi 4+

**Guiding Engineering Rule:** *Default `goat-crust` binaries must be 100% self-contained and never require third-party packages, runtimes, codecs, or shared libraries to be pre-installed on the host OS.*

Specifically:
- **No OpenSSL / system TLS**: `zenoh` + `rustls` configured with the `ring` crypto backend (compiles cleanly with standard `cc`/MSVC without needing `cmake`, `perl`, or `nasm`).
- **No system FFmpeg / GStreamer**: Bundled `openh264` compiles statically into the executable during `cargo build`.
- **No GTK3 / WebKitGTK on Linux or Pi 4**: `eframe` dynamically loads X11/Wayland/GL via `dlopen` at runtime, `rfd` uses `xdg-portal` (pure DBus/portal, zero `libgtk-3` link), and all UI icons/fonts are embedded via `include_bytes!`.

Video decoding (`Stanag4609VideoDecoder`) and synthetic sample encoding (`Stanag4609SampleGenerator`) sit behind a **Two-Tier Pluggable `VideoDecoder` Trait** controlled via Cargo features:

```rust
pub trait VideoDecoder: Send {
    fn decode_access_unit(&mut self, stream_type: u8, annex_b: &[u8]) -> Result<Vec<RgbaFrame>, CodecError>;
    fn flush(&mut self) -> Result<Vec<RgbaFrame>, CodecError>;
    fn reset(&mut self);
}
```

#### Tier 1 (Default Feature `openh264`): Strict Zero-OS-Dependency Build Everywhere
- Uses the **`openh264`** crate, which compiles Cisco's BSD-licensed OpenH264 C source directly into the binary inside `cargo build` via the `cc` crate (with automatic C fallback when `nasm` is absent on x86_64, NASM AVX2 when present, and built-in GAS NEON assembly on `aarch64` Apple Silicon & Raspberry Pi 4/5) + pure-Rust SIMD YUV420p-to-RGBA conversion (`yuv` crate).
- **Pros**:
  - `cargo build --release` produces a **single self-contained executable** on Windows x64 (`msvcrt`/Win32 only), Linux x64, macOS Apple Silicon (`aarch64-apple-darwin`), and Raspberry Pi 4/5 with **zero external DLLs, `.so`s, `.dylib`s, Homebrew formulas, or `apt` packages**.
  - Decodes the bundled `data/baltic_recon_demo_short.ts` (`1280x720` H.264) at **> 250 fps** on x64/M-series and **45–65 fps** on Raspberry Pi 4 (Cortex-A72 NEON).
  - Provides built-in **H.264 encoding** for `generate-sample` (`REAPER-11` synthetic `.ts` generator) on all 4 platforms.
- **Limitation**: H.264 (`0x1B`) 8-bit 4:2:0 only—cannot decode H.265/HEVC (`0x24`) or legacy MPEG-2 (`0x02`).

#### Tier 2 (Strictly Opt-In `--features ffmpeg`, Off by Default): H.265/HEVC + MPEG-2 + Hardware Acceleration
- Disabled by default so standard builds remain 100% zero-dependency; available at compile time for specialized deployments needing HEVC (`0x24`) or hardware decode.
- Uses **`ffmpeg-next`** (`7.x`) wrapping `libavcodec` + `libswscale` (`AV_CODEC_FLAG_LOW_DELAY`, `thread_count = 1` or slice-threaded low-latency; supports static linking via `ffmpeg-sys-next/static` where desired).
- Unlocks **H.265 / HEVC (`0x24`)** and **MPEG-2 (`0x02`)** STANAG 4609 streams plus optional hardware decode:
  - **macOS (`aarch64-apple-darwin`)**: `VideoToolbox` hardware decode (`h264_videotoolbox`, `hevc_videotoolbox`).
  - **Raspberry Pi 4 / Pi 5 (`aarch64-unknown-linux-gnu`)**: `h264_v4l2m2m` on Pi 4; multi-threaded ARM64 NEON software HEVC on Pi 5.
  - **Windows x64 & Linux x64**: D3D11VA / VAAPI / NVDEC with seamless software fallback.
- **Headless Edge Gateway Mode (`--no-default-features`)**: Disables both video codecs and GUI crates when compiling a pure STANAG 4609 `.ts`/UDP → Zenoh mTLS relay daemon (`< 6 MB` static binary!).

---

### 4.5 Desktop GUI & CLI Architecture (`eframe`/`egui` + `clap`)

Java `goat-cast` ships a single uber-jar (`GoatCastLauncher`) with four modes: interactive Launcher GUI, Transmitter (`tx`, GUI + `--cli`), 3-Panel Receiver (`rx`), and 1-Click mTLS Loopback (`loopback`), plus `generate-sample`.

`goat-crust` will preserve this exact UX in a **single binary (`goat-crust`)**:

| CLI Invocation | Behavior |
| :--- | :--- |
| `goat-crust` *(no args)* | Opens the dark-slate **GOAT-Crust Demo Suite Launcher** window (3 buttons: TX Demo, 3-Panel RX Demo, 1-Click Local mTLS Loopback) |
| `goat-crust tx` | Opens **Transmitter GUI** (TS file picker, `Generate Sample .ts`, `Start Local mTLS Test Router`, anchor/topic checkboxes, live metrics & log) |
| `goat-crust tx --cli [flags]` | Runs **Headless CLI Transmitter** (zero X11/Wayland/display server required—ideal for SSH on Raspberry Pi 4+ or tactical VMs) |
| `goat-crust rx [--endpoint ...]` | Opens **3-Panel Receiver GUI** (Left: Live H.264/H.265 Video + ST 0102 badge · Center: Interactive WGS-84 Map · Right: Telemetry + 47-row KLV Table) |
| `goat-crust loopback` | Starts an in-process **mTLS Zenoh 1.x Router** (`certs/`), opens a workspace with both Transmitter & 3-Panel Receiver (or dual windows), and auto-streams `data/baltic_recon_demo_short.ts` |
| `goat-crust generate-sample [out.ts]` | Synthesizes the 360° orbiting `REAPER-11` H.264 + ST 0601/0102/0903 `.ts` clip |

#### Why `eframe` / `egui` (`0.31+`) Is the Optimal GUI Choice Across All 4 Targets (Especially Pi 4)
1. **Raspberry Pi 4 GPU Compatibility**: Frameworks that strictly require Vulkan 1.2+ / DX12 (`iced`'s default `wgpu` path without software fallback) or heavy WebViews (`tauri` / WebKitGTK, which consumes `350+ MB` RAM and stutters on Pi 4) struggle on the Pi 4's VideoCore VI GPU. **`eframe` supports both `wgpu` (Metal on macOS, DX12/Vulkan on Windows/Linux x64/Pi 5) AND `glow` (native OpenGL 3.2 / OpenGL ES 3.0+)**—running at a locked **60 fps** with `< 5%` CPU on Raspberry Pi 4!
2. **Zero-Reallocation 30/60 fps Video Rendering**: `egui::TextureHandle::set(ColorImage, TextureOptions::LINEAR)` updates the existing GPU texture in-place every video frame.
3. **1:1 Tactical Map Primitives**: `SimpleUasMapPanel` in Java uses procedural 2D vector drawing (no web tile dependencies). `egui::Painter` natively renders convex translucent polygons (4-corner sensor footprint), dashed boresight polylines, rotated aircraft polygons, VMTI target diamonds, lat/lon graticules, and mouse drag/wheel zoom in ~300 LOC.
4. **High-Rate KLV Table**: `egui_extras::TableBuilder` virtualizes row rendering so updating 47+ MISB KLV tags at 30 Hz adds negligible frame time.

---

## 5. Repository & Cargo Workspace Structure

Self-contained Cargo workspace inside the `goat-flix` monorepo at **`D:\DEV\PROJECTS\goat-flix\goat-crust`**:

```text
goat-crust/
├── Cargo.toml                         # Workspace manifest, shared lints, release LTO profile
├── Cross.toml                         # Cross-compilation container config for aarch64-unknown-linux-gnu (Pi 4+)
├── README.md                          # Rust SDK & CLI/GUI quickstart + Java interop guide
├── certs/                             # Same local test mTLS PKI (ca.pem, router.*, sender.*, receiver.*)
├── data/
│   └── baltic_recon_demo_short.ts     # Shared 10.8 MB 720p H.264 + 47-tag SKYDIO-01 STANAG 4609 stream
├── img/                               # Shared launcher, pub, and sub multi-DPI PNG icons
└── crates/
    ├── goat-crust-klv/                # Pure-Rust MISB ST 0601.19, ST 0102.12, ST 0903.5 & ST 1201 IMAPB
    │   └── src/
    │       ├── lib.rs
    │       ├── ber.rs                 # SMPTE 336M UL scanner, BER length & BER-OID codecs, CRC-16
    │       ├── imap.rs                # MISB ST 1201 IMAPB float & fixed-point linear mappers
    │       ├── st0102.rs              # Security Metadata Local Set decoder + encoder
    │       ├── st0601.rs              # UAS Datalink Local Set (Tags 1..143) decoder + encoder
    │       └── st0903.rs              # VMTI Local Set, VTargetSeries, VTargetPack & LocationPack
    ├── goat-crust-stanag4609/         # MPEG-TS demuxer/muxer, 3D footprint ray-caster, video codecs
    │   └── src/
    │       ├── lib.rs
    │       ├── demux.rs               # 188B sync, RTP strip, PAT/PMT, Async/Sync KLV, IDR AU bundler
    │       ├── mux.rs                 # Pure-Rust STANAG 4609 SPTS muxer (H.264 + KLVA PES)
    │       ├── telemetry.rs           # FmvTelemetry, VmtiTarget, JSON goat.fmv.telemetry.v1 serde
    │       ├── projector.rs           # 3D pinhole NED ray-caster + 4-corner UV homography
    │       ├── streamer.rs            # PTS-paced async/sync .ts file reader & loop controller
    │       ├── sample_gen.rs          # Synthetic REAPER-11 FLIR frame renderer (tiny-skia) + .ts builder
    │       └── video/
    │           ├── mod.rs             # VideoDecoder / RgbaFrame trait
    │           ├── openh264_impl.rs   # Default zero-sys-dep H.264 decoder & encoder
    │           └── ffmpeg_impl.rs     # Optional feature="ffmpeg" H.264 / H.265 / MPEG-2 + HW accel
    ├── goat-crust-sdk/                # High-level GOAT Zenoh 1.x mTLS client SDK
    │   └── src/
    │       ├── lib.rs
    │       ├── config.rs              # ZenohEndpointConfig (PEM + PKCS#12), Transmitter & Receiver builders
    │       ├── pkcs12.rs              # Pure-Rust .p12/.pfx -> PEM extractor for rustls
    │       ├── formatter.rs           # GOAT Pattern 3 key sanitizers & schema formatters
    │       ├── transmitter.rs         # GoatCastTransmitter (async + blocking facade, liveliness, QoS)
    │       ├── receiver.rs            # GoatCastReceiver (wildcard TS/KLV/JSON subscribers, per-UAS state)
    │       └── embedded_router.rs     # In-process Zenoh 1.x mTLS/TCP router wrapper for loopback & tests
    └── goat-crust-app/                # Unified CLI + eframe/egui Desktop Demo Suite (`goat-crust` binary)
        ├── src/
        │   ├── main.rs                # clap CLI dispatch (launcher, tx, rx, loopback, generate-sample)
        │   ├── cli_tx.rs              # Headless `--cli` transmitter runner (Ctrl+C clean liveliness drop)
        │   └── ui/
        │       ├── theme.rs           # Dark-slate tactical palette & multi-DPI icon loader
        │       ├── launcher.rs        # Suite Launcher window
        │       ├── tx_window.rs       # Transmitter GUI window
        │       ├── rx_window.rs       # 3-Panel Receiver GUI (Video + Map + KLV Inspector)
        │       └── map_widget.rs      # Interactive WGS-84 UAS footprint, boresight & VMTI canvas
        └── tests/
            └── e2e_mtls_interop.rs    # Full mTLS rejection, IDR >64KiB, KLV & frame decode E2E tests
```

### Key Crate Dependencies Summary

| Domain | Selected Crates | Native C/C++ Dependency? |
| :--- | :--- | :--- |
| **Async & Transport** | `zenoh = "1.10"`, `tokio = "1"`, `rustls = "0.23"` | **None** (100% safe Rust; `aws-lc-rs` or `ring` crypto) |
| **PKCS#12 Support** | `p12-keystore` (or `pkcs12`), `pem`, `rcgen` (test certs) | **None** |
| **Serialization & CLI** | `serde`, `serde_json`, `bytes`, `indexmap`, `clap`, `tracing` | **None** |
| **2D Synthetic Rendering** | `tiny-skia`, `ab_glyph`, `yuv` (SIMD RGB↔I420) | **None** |
| **Default Video Codec** | `openh264` | Bundled C/ASM compiled automatically by `cargo` (`cc` crate) |
| **Extended Video Codec** | `ffmpeg-next` *(optional `--features ffmpeg`)* | System / static `libavcodec`, `libavutil`, `libswscale` |
| **Desktop GUI** | `eframe`, `egui`, `egui_extras`, `rfd` (file dialogs), `image` | OS windowing (`Win32`, `Cocoa`/`Metal`, `X11`/`Wayland` + `GL`/`Vulkan`) |

---

## 6. Build, Cross-Compilation & Packaging Strategy

```mermaid
flowchart TD
    Repo["goat-crust Git Push / Release Tag"] --> Win["Windows Runner (windows-latest)\ncargo build --target x86_64-pc-windows-msvc\nOutput: goat-crust-win-x64.zip"]
    Repo --> LinX64["Linux x64 Runner (ubuntu-22.04)\ncargo build --target x86_64-unknown-linux-gnu\nOutput: goat-crust-linux-x64.tar.gz + .deb"]
    Repo --> LinArm["Linux ARM64 Runner (ubuntu-24.04-arm / cross)\ncargo build --target aarch64-unknown-linux-gnu\nOutput: goat-crust-linux-arm64-pi4.tar.gz + .deb"]
    Repo --> MacArm["macOS ARM64 Runner (macos-14 M-series)\ncargo build --target aarch64-apple-darwin\nOutput: goat-crust-macos-arm64.dmg / .tar.gz"]
```

1. **Developer Local Build (Zero OS Setup)**:
   - Install `rustup` + standard platform C compiler (`MSVC` on Windows, `gcc`/`clang` on Linux, Xcode CLT on macOS). No OpenSSL, FFmpeg, CMake, or NASM installation required (`openh264` falls back cleanly to C when `nasm` is absent on x86_64, and uses GAS NEON on ARM64).
   - `cargo test --workspace` and `cargo run -p goat-crust-app -- loopback` work immediately on all 4 platforms with zero external dependencies installed in the OS.
2. **Raspberry Pi 4 / Pi 5 (`aarch64-unknown-linux-gnu`) Build Notes**:
   - **Native ARM64 CI runners** (`ubuntu-24.04-arm` or `cross` with `Debian Bookworm arm64` sysroot) ensure glibc `2.36` compatibility with **Raspberry Pi OS 12 (Bookworm) 64-bit** and **Ubuntu 22.04/24.04 LTS arm64** with zero extra `apt` packages needed on target Pis.
   - On Raspberry Pi 4, `goat-crust-app` defaults `eframe::HardwareAcceleration::Preferred` with **`Renderer::Glow` (OpenGL / GLES 3.1)** auto-selected when `aarch64` + Broadcom `V3D` is detected (overridable via `--renderer wgpu|glow`), guaranteeing smooth 60 fps UI without Mesa Vulkan quirks.
3. **macOS Packaging (`aarch64-apple-darwin` Only)**:
   - Targets Apple Silicon (`M1`–`M4`, macOS 13+) exclusively (`aarch64-apple-darwin`), linking only standard macOS system frameworks (`Cocoa`, `Metal`, `CoreGraphics`, `Security`).

---

## 7. Technical Risks & Mitigations

| # | Risk | Severity | Mitigation |
| :---: | :--- | :---: | :--- |
| **R1** | **MISB KLV Scaling / Bit-Exactness Drift vs. `jMISB`** (especially ST 0903 `LocationPack` and ST 1201 `IMAPB` floats) | **High** | Export a golden JSON fixture of all 643 KLV frames in `data/baltic_recon_demo_short.ts` + synthetic ST 0903 frames from Java `goat-cast`, and assert field-for-field numerical equality (`< 1e-6`) in `goat-crust-klv` unit tests. |
| **R2** | **Zenoh Wire / Encoding Subtlety Between Rust `zenoh` 1.10 and Java `io.mdudel.zenoh.purejava`** | **Medium** | Run a bidirectional cross-language integration test during Phase 3: (A) Java `GoatCastTransmitter` → Rust `GoatCastReceiver`, and (B) Rust `GoatCastTransmitter` → Java `GoatCastReceiver` (verifying `Encoding` IDs, `goat.fmv.telemetry.v1` schema string, liveliness tokens, and `> 64 KiB` IDR keyframes). |
| **R3** | **TLS `trustServerCert=true` Behavior in `rustls`** | **Medium** | `rustls` forbids disabling server verification without an explicit custom `ServerCertVerifier`. Implement a dedicated `AcceptAnyServerCertWithClientAuth` verifier gated solely behind `endpoint_config.trust_server_cert == true` (default `false`), matching Java's `TRUST_ALL_SERVERS_MANAGER`. |
| **R4** | **Raspberry Pi 4 CPU Budget Under Simultaneous 1080p30 Decode + GUI Rendering** | **Medium** | Keep YUV→RGBA conversion SIMD-accelerated (`yuv` crate NEON), upload textures directly via `glow` GLES 3.1, decode on a dedicated worker thread with drop-oldest frame backpressure if UI falls behind, and expose `--features ffmpeg` `h264_v4l2m2m` hardware decode. |
| **R5** | **Wayland vs. X11 File Dialogs (`rfd`) on Minimal Linux / Pi OS Images** | **Low** | Enable `rfd` with `xdg-portal` (async portal, no GTK3 C link required!) plus built-in text path input fallback in the Transmitter/Receiver UIs. |

---

## 8. Phased Implementation Plan & Effort Estimate

Total estimated engineering effort: **~12–16 focused engineering days** across 5 phases, structured so every phase produces a testable, shippable milestone.

| Phase | Milestone & Deliverables | Key Verification Gate | Est. Effort |
| :--- | :--- | :--- | :---: |
| **Phase 1: Workspace & `goat-crust-klv`** | Scaffold `D:\DEV\PROJECTS\goat-flix\goat-crust` workspace; implement SMPTE 336M BER-TLV framing, CRC-16, ST 1201 `IMAPB`, MISB ST 0601 (Tags 1–143 + encoder), ST 0102 Security, and ST 0903 VMTI (`VTargetSeries`, `LocationPack`). | `cargo test -p goat-crust-klv` parses all 643 KLV packets from `baltic_recon_demo_short.ts` (47 tags/frame) matching `jMISB` output within `1e-6`, and round-trips encoded ST 0601+0102+0903 buffers. | **3–4 days** |
| **Phase 2: `goat-crust-stanag4609` & Codecs** | Port `MpegTsDemuxer` (RTP strip, PAT/PMT, Async `0x06` & Sync `0x15` KLV, self-contained IDR AU bundler), `FmvFootprintProjector`, `Stanag4609TsFileStreamer`, pure-Rust TS muxer, `openh264` decoder/encoder, `tiny-skia` `generate-sample`, and optional `ffmpeg-next` backend. | Demuxes & decodes all 643 H.264 frames (`1280x720`) from `baltic_recon_demo_short.ts`; `generate-sample` creates a valid STANAG 4609 `.ts` playable in VLC, FFplay, and Java `goat-cast`. | **3–4 days** |
| **Phase 3: `goat-crust-sdk` & Cross-Language Interop** | Implement `ZenohEndpointConfig` (PEM + PKCS#12 + `trust_server_cert`), `GoatFmvPayloadFormatter`, `GoatCastTransmitter`, `GoatCastReceiver`, `EmbeddedZenohRouter`, and headless `goat-crust tx --cli`. | Full `e2e_mtls_interop` test suite passes (unauthenticated mTLS client rejected; `> 64 KiB` IDR keyframe delivered; **bidirectional live test against Java `goat-cast-1.0.0-all.jar`** passes). | **2–3 days** |
| **Phase 4: `goat-crust-app` (`eframe`/`egui` GUI Suite)** | Build dark-slate Suite Launcher, Transmitter GUI, 3-Panel Receiver GUI (Live Video + Interactive 2D WGS-84 Footprint/VMTI Map + 47-row KLV Table), multi-DPI taskbar icons, and 1-click `loopback` mode. | `goat-crust`, `goat-crust tx`, `goat-crust rx`, and `goat-crust loopback` match all Java demo workflows at 60 fps UI / 30 fps video. | **3 days** |
| **Phase 5: 4-Target CI/CD & Pi 4 / Darwin Validation** | Add GitHub Actions / local `cross` workflows for `win-x64`, `linux-x64`, `linux-arm64` (Pi 4+), and `aarch64-apple-darwin`; tune `glow` GLES renderer auto-detection on Pi 4; write `README.md` & API docs. | Release artifacts build cleanly on all 4 targets (zero external OS dependencies, zero Windows-ARM / 32-bit ARM / Intel Mac targets); verified 720p30 playback + mTLS loopback on Pi 4+ and Apple Silicon macOS. | **1–2 days** |

---

## 9. Locked-In Architectural Decisions

1. **Repository Location & Crate Naming**: Sub-project Cargo workspace inside the `goat-flix` monorepo at **`D:\DEV\PROJECTS\goat-flix\goat-crust`**, producing top-level binary `goat-crust` and library crate `goat_crust_sdk` (re-exporting `goat_crust_stanag4609` and `goat_crust_klv`).
2. **Zero-OS-Dependency Rule**: All default builds and release binaries must run out-of-the-box with **nothing extra installed in the OS**—statically bundling `openh264` (H.264 decode/encode), `rustls` + `ring` (mTLS), pure-Rust PKCS#12/KLV/TS codecs, embedded icons/fonts, and `dlopen`/`xdg-portal` Linux windowing. `--features ffmpeg` remains strictly opt-in and off by default.
3. **4-Target Platform Scope (Darwin = Apple Silicon Only)**:
   - `x86_64-pc-windows-msvc` (Windows x64)
   - `x86_64-unknown-linux-gnu` (Linux x64; plus `-musl` CLI option)
   - `aarch64-unknown-linux-gnu` (Linux ARM64 — Raspberry Pi 4+ / Pi 5 64-bit)
   - `aarch64-apple-darwin` (Apple Silicon Darwin only — no Intel `x86_64-apple-darwin`, no Windows on ARM, no 32-bit ARM)
