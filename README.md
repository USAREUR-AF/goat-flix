![GOATFLIX Logo](docs/img/logo.png)

`goat-flix` is the `USAREUR-AF` multi-project repository for **Full Motion Video (FMV)**, **NATO STANAG 4609** (ISO/IEC 13818-1 MPEG-2 Transport Stream + H.264/H.265), **MISB KLV metadata** (ST 0601, ST 0102, ST 0903 VMTI, ST 1201), and **GOAT Eclipse Zenoh 1.x** video and telemetry tools.

Instead of scattering individual video utilities, codecs, simulators, and SDKs across many separate repositories in `USAREUR-AF`, `goat-flix` houses related **Rust** and **Java** video projects in one repository under a single open license ([Apache-2.0](LICENSE)).

---

## Repository Design Principles

- **Pure Code & Zero Host-OS Runtime Dependencies:** Projects in `goat-flix` are built as self-contained **Rust** and **Java** implementations requiring no pre-installed system FFmpeg, GStreamer, OpenSSL, JNI shims, or external OS codec packages. New pure-code libraries and utilities target zero third-party dependencies using only the language standard library.
- **Per-Project Build Isolation:** Each project resides in its own top-level directory (`<project-name>/`) with an independent build manifest (`Cargo.toml` for Rust; `javac`/`jar` build scripts or stdlib `pom.xml` for Java) so Rust and Java toolchains never collide and dependency graphs never leak between sub-projects.
- **Single License & Governance:** Every project in `goat-flix` is governed by the same root [LICENSE](LICENSE) (`Apache-2.0`), [INTENT.md](INTENT.md), and [SECURITY.md](SECURITY.md).
- **Wire-Level Interoperability:** Java and Rust components implement the same byte-level STANAG 4609 / MISB KLV specifications and GOAT Zenoh 1.x mTLS topic contracts so transmitters, receivers, simulators, and processors interoperate across languages.

---

## Project Catalog

| Project | Language | Status | Description |
| :--- | :---: | :---: | :--- |
| [`goat-crust`](goat-crust/) | Rust (2021) | Built | Zero-OS-dependency Rust SDK, headless CLI, and 3-panel desktop suite (`tx`, `rx`, `loopback`, `generate-sample`) for NATO STANAG 4609 MPEG-TS + MISB ST 0601/0102/0903 KLV over mTLS Zenoh 1.x. Supports Windows x64, Linux x64, Linux ARM64 (Raspberry Pi 4/5), and macOS Apple Silicon (`aarch64-apple-darwin`). |

*(Additional pure-Rust and pure-Java STANAG 4609 / KLV / FMV simulators, muxers, validators, and stream utilities will be added as top-level directories alongside `goat-crust/`.)*

---

## Versioning & Releases

Sub-projects in `goat-flix` are versioned and tagged independently using `<project-name>/v<semver>` Git tags (for example, `goat-crust/v0.1.0`), allowing each Rust binary or Java JAR to publish standalone release artifacts without creating separate repositories.

---

## Related `USAREUR-AF` Repositories

- **[`USAREUR-AF/goat-cast`](https://github.com/USAREUR-AF/goat-cast)**: Standalone Java 17+ STANAG 4609 & MISB KLV Zenoh mTLS SDK and Swing reference suite (100% wire-compatible with `goat-crust`).
- **[`USAREUR-AF/goatcore`](https://github.com/USAREUR-AF/goatcore)**: Core GOAT Zenoh mesh, `feeds-shim`, MediaMTX edge distribution, and security architecture.

---

## License

Licensed under the **Apache License, Version 2.0** — see [LICENSE](LICENSE), [INTENT.md](INTENT.md), and [NOTICE](NOTICE).
