# MecoFax architecture

MecoFax is a web fax server written in pure Rust. It registers with a SIP server like an IP phone
(a FRITZ!Box, a PBX or a provider), sends faxes over T.38 or G.711, and receives faxes into a web inbox.

**Hard rules**
- Every crate has `#![forbid(unsafe_code)]`.
- No C/C++ dependencies, no FFI, no `-sys` crates. Run
  `cargo tree -e normal | grep -E -- '-sys v|ring v|aws-lc|cc v'` to check; it must print nothing
  (on Linux).
- TLS, where needed (SMTP, HTTPS webhooks), uses rustls with a pure-Rust crypto provider.

```
            ┌──────────── web/ (Svelte 5 SPA, embedded into the binary) ─────────────┐
            │ REST /api/v1 + SSE /api/v1/events  (docs/API.md)                        │
┌───────────┴─────────────────────────────────────────────────────────────────────────┐
│ crates/server  (binary "mecofax"): axum, auth, settings, SQLite (turso_core, pure   │
│   Rust), job queue/scheduler/retries, inbox, phonebook, forwarding (folder/email/    │
│   webhook), config file + env                                                        │
├───────────────────────────────┬─────────────────────────────────────────────────────┤
│ crates/render                 │ crates/engine: SIP call ↔ T.30 session glue,         │
│ PDF (hayro)/images/text →     │   20 ms media clock, G.711 ↔ T.38 switch-over        │
│ fax bitmaps, cover page,      ├──────────────┬──────────────────┬───────────────────┤
│ header line, PNG/PDF/TIFF out │ crates/sip   │ crates/t38       │ crates/t30         │
├───────────────────────────────┤ rsipstack UA │ IFP/UDPTL +      │ sans-IO T.30 + ECM │
│ crates/t4: MH/MR/MMR codec,   │ RTP, SDP,    │ T38FrontEnd      │ + AudioFrontEnd    │
│ Bitmap                        │ re-INVITE    │                  │   (uses dsp)       │
│                               │              │                  ├────────────────────┤
│                               │              │                  │ crates/dsp: G.711, │
│                               │              │                  │ tones, HDLC, V.8,  │
│                               │              │                  │ V.21, V.27ter,     │
│                               │              │                  │ V.29, V.17, V.34   │
└───────────────────────────────┴──────────────┴──────────────────┴────────────────────┘
```

The T.30 engine is *sans-IO*. It emits `Command`s (send tone, send HDLC frames, send TCF or image with
modem X, listen for Y) and consumes `Event`s (frame received, carrier up/down, TCF result, image data).
Two front-ends implement the wire side:
- `AudioFrontEnd` uses the DSP modems and drives 160-sample (20 ms) G.711 frames.
- `T38FrontEnd` sends and receives IFP packets.

That lets the same T.30 logic run over both transports, and lets two sessions be connected back to back
in tests.
