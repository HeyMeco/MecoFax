<img src="assets/icon.svg" width="64" height="64" alt="">

# MecoFax

**A web fax server written in pure Rust.** MecoFax registers with your phone system like an IP phone
(for example a FRITZ!Box, a PBX or a SIP provider). It sends faxes from PDFs, images and text, and receives
faxes into a web inbox. It was inspired by scanserv.js and FRITZ!Fax.

![Dashboard](web/screenshots/dashboard-light.png)

- **Pure Rust, no `unsafe`, no C.** Every crate has `#![forbid(unsafe_code)]`. The fax modems (V.8, V.21,
  V.27ter, V.29, V.17, V.34), T.30 with ECM and Annex F, T.4/T.6 coding, T.38/UDPTL (v0–v3), SIP, PDF rendering
  and the database (SQLite file format via `turso_core`) are all Rust. The Docker build sets `CC=/bin/false`,
  so it would fail if anything tried to compile C.
- **G.711 and T.38**, in both directions, with automatic switching (re-INVITE) and fallback.
  Speeds go up to V.34 (Super G3) 33 600 bit/s over both G.711 and T.38 v3, with automatic fallback to
  V.17 14 400 bit/s and T.38 v0, ECM, and MH/MR/MMR compression.
- **Several lines and numbers.** Multiple SIP accounts, each with any number of fax numbers. Per number you
  can set receive/send, caller ID, a dial prefix, a station ID and forwarding rules.
- **Web UI in German and English.** A setup wizard with a FRITZ!Box guide and live line status, then:
  - **Composer:** drag & drop or type plain text right in the browser, previews of the actual 1-bit fax rendering, page reordering and rotation, cover
    page, scheduled sending.
  - **Inbox:** page viewer, PDF/TIFF download, forwarding.
  - **Other screens:** outbox with live progress and transmission reports, journal, phonebook (vCard, CSV and
    FRITZ!Box XML import), light and dark themes.
- **Receiving:** inbox with forwarding rules to a folder or mounted share, email (SMTP) or webhook. You can
  block numbers and set retention.
- **REST API** with API tokens, plus a one-call `POST /api/v1/send`. See [docs/API.md](docs/API.md).
- **Configuration** is possible both ways: everything in the web UI, or in `mecofax.toml` and `MECOFAX_*`
  environment variables. Values set in the file or environment show as read-only in the UI.

## Quick start (Docker Compose)

```sh
mkdir -p data faxes && sudo chown 65532:65532 data faxes   # the container runs as non-root uid 65532
docker compose up -d        # builds the image (linux/amd64 + linux/arm64) and starts it
open http://<host>:8080      # the setup wizard guides you through the rest
```

The [docker-compose.yml](docker-compose.yml) uses host networking, which is the most reliable option for
SIP and RTP on a LAN. Data lives in `./data`. Folder forwarding writes into `./faxes`, which is mounted at
`/mnt/faxes`; you can mount other shares under `/mnt` too.

Prebuilt multi-arch images are published to GitHub Container Registry: `ghcr.io/heymeco/mecofax:edge`
tracks `main`, and release tags `vX.Y.Z` publish `:X.Y.Z` and `:latest`. To use one, set
`image: ghcr.io/heymeco/mecofax:edge` in the compose file and remove the `build: .` line.

To build a multi-arch image yourself:

```sh
docker buildx build --platform linux/amd64,linux/arm64 -t mecofax:latest .
```

### FRITZ!Box

1. Go to **Telefonie → Telefoniegeräte → Neues Gerät einrichten**. Choose **Telefon (mit und ohne
   Anrufbeantworter)**, then **LAN/WLAN (IP-Telefon)**.
2. Set a username and password, then assign the fax number(s) for outgoing calls and for answering.
3. In MecoFax, pick the **FRITZ!Box** preset and enter the same username and password. The registrar is `fritz.box`.

## Configuration

Every option is documented in [config/mecofax.example.toml](config/mecofax.example.toml).

- **Precedence:** environment variables override the config file, which overrides values set in the UI.
- **Environment variable names:** any setting can be set as `MECOFAX_<SECTION>_<KEY>`, for example
  `MECOFAX_FAX_ECM=false`.
- **Common startup variables:**
  - `MECOFAX_LISTEN`
  - `MECOFAX_DATA_DIR`
  - `MECOFAX_SIP_BIND`
  - `MECOFAX_PUBLIC_IP`
  - `MECOFAX_ADMIN_PASSWORD`
  - `MECOFAX_LOG`
  - `MECOFAX_FORWARD_ROOTS`
- **SIP accounts** can also be defined in the file with `[[sip.accounts]]`.

CLI:

```
mecofax [--config FILE] [--data-dir DIR] [--listen ADDR] [--simulate]
mecofax reset-password <user>
mecofax version
```

`--simulate` runs the full UI and API with simulated telephony, for demos and UI work.

## API example

```sh
curl -H "Authorization: Bearer mfx_…" \
     -F to=+49301234567 -F file=@invoice.pdf -F cover=true -F subject="Rechnung 4711" \
     http://mecofax:8080/api/v1/send
```

## Architecture

| Crate | Purpose |
|---|---|
| `crates/dsp` | G.711, tones, HDLC, V.8, V.21, V.27ter, V.29, V.17, V.34 (Super G3, 4D Wei TCM / shell mapping) modems |
| `crates/t4` | MH/MR/MMR (T.4/T.6) codec |
| `crates/t30` | Sans-IO T.30 engine with ECM & Annex F (V.34), plus the G.711 audio front-end |
| `crates/t38` | T.38 IFP (ASN.1 PER, v0–3), UDPTL with redundancy and FEC, T.38 front-end |
| `crates/sip` | SIP user agent on `rsipstack`: registration, calls, RTP, jitter buffer, STUN, T.38 re-INVITE |
| `crates/render` | PDF (hayro), image and text rasterizing, cover page, header line, PNG/PDF/TIFF output |
| `crates/engine` | Connects SIP calls to T.30 sessions over G.711 or T.38 |
| `crates/server` | `mecofax` binary: axum REST/SSE API, auth, jobs, inbox, phonebook, forwarding |
| `web/` | Svelte 5 single-page app, embedded in the binary |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Testing

```sh
cargo test --workspace                      # unit, loopback and end-to-end tests (two engines over SIP, G.711 + T.38)
cd web && npm ci && npm run check && npm test
docker build -t mecofax-interop-asterisk -f tests/interop/Dockerfile.asterisk tests/interop
tests/interop/matrix.sh <linux-binary>      # interop against Asterisk + spandsp (known-good reference)
```

The interop bench in [tests/interop](tests/interop) runs MecoFax against **Asterisk with spandsp**
(`res_fax_spandsp`) in Docker. spandsp is the established fax implementation used by Asterisk and
FreeSWITCH. The bench covers sending and receiving over G.711 and T.38, with and without ECM, at V.17,
V.29 and V.27ter. spandsp is only used as the test peer and is not part of MecoFax.

## Development

```sh
cd web && npm ci && npm run dev:mock        # UI with an in-memory mock API
cargo run -p mecofax -- --simulate          # real backend with simulated telephony (http://localhost:8080)
cd web && npm run dev                        # UI dev server proxying /api to :8080
```

## License

MIT. Bundled fonts (Inter, JetBrains Mono) are under the SIL Open Font License; see
`crates/render/assets/fonts/`.
