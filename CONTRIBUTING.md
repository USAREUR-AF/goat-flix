# Contributing to `goat-flix`

`goat-flix` is a multi-project repository for video, NATO STANAG 4609, MISB KLV telemetry, and GOAT Zenoh media tools written in **Rust** and **Java** under a single open license ([Apache-2.0](LICENSE)).

## Core Repository Rules

1. **Single License Across All Projects:** Every sub-project in this repository is released under `Apache-2.0` (with U.S. Federal public-domain provisions in [INTENT.md](INTENT.md)). Do not commit proprietary headers, copyleft code, or datasets/schemas with restrictive field-of-use licenses.
2. **Self-Contained Sub-Projects:** Each project lives in its own top-level directory (`<project-name>/`) with its own build manifest (`Cargo.toml` for Rust; `build.sh`/`build.ps1` or stdlib `pom.xml` for Java) and its own `README.md`.
3. **Pure Code & Zero External OS Dependencies:**
   - New sub-projects must use pure code with no third-party library dependencies unless explicitly documented and approved for that sub-project.
   - Built artifacts must run without requiring external native libraries, system codecs, OpenSSL, or FFmpeg packages pre-installed on the host OS.
4. **Public Standards & Synthetic/Cleared Data Only:** Never commit operational network addresses, non-public hostnames, real PKI material, or un-cleared recordings. Local mTLS test keys in `certs/` must be freshly generated offline test fixtures clearly labeled for loopback testing only.

## Adding a New Project

1. Create `<project-name>/` at the repository root.
   - **Rust project:** Include `<project-name>/Cargo.toml` with `license = "Apache-2.0"` and `repository = "https://github.com/USAREUR-AF/goat-flix"`.
   - **Java project:** Target JDK 17+ (`--release 17` or `--release 21`) with zero external Maven dependencies (`javac` + `jar --create` script or minimal stdlib-only `pom.xml`).
2. Add `<project-name>/README.md` documenting build commands, CLI flags/API usage, wire topics (if applicable), and test commands.
3. Add a row for `<project-name>` to the Project Catalog table in the root [README.md](README.md).
4. Add or update a path-filtered workflow under `.github/workflows/` so CI runs only when files in `<project-name>/**` (or shared test vectors) change.

## Pull Requests, Commits, and Releases

- **Branches:** Branch from `main` using `feat/<project>-<topic>`, `fix/<project>-<topic>`, or `docs/<topic>`.
- **Conventional Commits + DCO Sign-Off:** Scope commits by sub-project name and sign off with `-s`:
  ```bash
  git commit -s -m "feat(goat-crust): add ST 0903 VMTI target projection test"
  ```
- **Verification Before Opening a PR:**
  - Rust sub-project: `cargo test --workspace` and `cargo clippy --workspace --all-targets` inside `<project-name>/`.
  - Java sub-project: run `./build.sh` / `./build.ps1` (or `mvn test`) inside `<project-name>/`.
- **Per-Project Release Tags:** Individual tools release independently from `main` using namespaced tags:
  ```text
  <project-name>/v<major>.<minor>.<patch>   (example: goat-crust/v0.1.0)
  ```
