# Security Policy

`goat-flix` projects parse, demultiplex, mux, and transport untrusted media and telemetry byte streams—including MPEG-2 Transport Streams (ISO/IEC 13818-1), SMPTE 336M BER-TLV / MISB KLV packets, H.264/H.265 NAL units, X.509 / PKCS#12 mTLS material, and Zenoh wire frames. A parser defect (out-of-bounds read, integer overflow, infinite loop, unbounded allocation, or certificate validation bypass) is treated as a security defect.

## Reporting a Vulnerability

**Do not open a public issue or pull request to report a vulnerability.**

**[Report a vulnerability privately](https://github.com/USAREUR-AF/goat-flix/security/advisories/new)**

You can also open the reporting form from this repository's *Security* tab by selecting *Report a vulnerability*.

Reports are private and accessible only to repository administrators, organization owners, security managers, the reporter, and collaborators explicitly added to the advisory until an authorized maintainer publishes the advisory.

Please include:
- The affected sub-project directory (for example, `goat-crust/`) and commit SHA or tag;
- A description of the issue and its impact;
- Minimal reproduction steps or an input byte vector / stream snippet;
- Whether the issue has been disclosed elsewhere.

## What to Expect

| Step | Target |
|---|---|
| Acknowledgement | 3 working days |
| Triage and severity | 7 working days |
| Fix or mitigation for a confirmed high or critical issue | 30 days, with a coordinated disclosure date agreed with you |
| Public advisory | Published when the fix is released, crediting you unless you prefer otherwise |

## Scope

- **In scope:** All Rust and Java libraries, CLI tools, codecs, demultiplexers/muxers, and reference applications in this repository.
- **Out of scope:** Public standards specifications themselves (NATO STANAG 4609, MISB standards, ISO/IEC 13818-1), local test-only demonstration certificates placed under `certs/` directories (which are explicitly marked for offline loopback testing only), and operational deployments you do not own.

## Safe Harbor

If you research and report a vulnerability in good faith under this policy, we consider your research authorized and will not pursue or support legal action against you for it.

Good faith means you:
- Test only the code and release artifacts in this repository, or a local test network you run yourself;
- Stop once you have demonstrated the vulnerability, without accessing, modifying, or retaining data beyond what proves it;
- Do not degrade any operational service or test a deployment you do not own;
- Keep details private until a fix and advisory are published.

## Supported Versions

Before `1.0` releases of individual sub-projects, the latest commit on `main` is supported and receives security fixes.
