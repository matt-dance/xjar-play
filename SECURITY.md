# Security Policy

## Supported Versions

Security fixes are applied to the latest release built from the `main` branch.

## Reporting a Vulnerability

If you discover a security vulnerability in XJAR Play — for example, issues involving host pairing, certificate/TLS validation, RTSP/ENet/FEC packet parsing, input injection, or UWP sandbox/credential handling — **please do not open a public GitHub issue**.

Instead, please report it privately using **GitHub Private Vulnerability Reporting**:

1. Go to the repository's **Security** tab on GitHub.
2. Click **Advisories** → **Report a vulnerability**.
3. Provide:
   - A clear description of the vulnerability and its potential impact.
   - Steps to reproduce or a proof-of-concept.
   - The XJAR Play version / commit hash and host software (Sunshine, Apollo, Rubylight) involved.

If the vulnerability originates in an upstream dependency (such as [Nightjar](https://github.com/RamazanKara/nightjar), FFmpeg, Opus, or a Rust crate), we will coordinate disclosure and apply upstream fixes promptly.
