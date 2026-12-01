# MecoFax REST API (v1)

This is the contract between the server (`crates/server`) and the web UI (`web/`).
Everything is JSON (UTF-8) unless stated. Base path: `/api/v1`.

## Conventions

- **Auth.** A session cookie `mecofax_session` (HttpOnly, SameSite=Lax) set by `POST /auth/login`, or
  `Authorization: Bearer <token>` with an API token. When login is disabled
  (`settings.security.require_login = false`), all requests are treated as the admin user.
- **IDs** are strings (UUID v4) unless stated.
- **Timestamps** are RFC 3339 strings in UTC, e.g. `"2026-11-30T14:05:00Z"`. The UI formats them in the
  browser's time zone.
- **Errors** use HTTP status codes and the body `{"error": {"code": "string_code", "message": "English text", "details": {...}?}}`.
  The UI translates by `code`. Common codes: `unauthorized` (401), `forbidden` (403), `not_found` (404),
  `validation` (422, with `details.fields: {field: code}`), `conflict` (409), `payload_too_large` (413),
  `unsupported_file` (415), `internal` (500). Some fields are **managed by the config file**: writing one
  returns 409 `managed_by_config`.
- **Lists** return `{"items": [...], "total": n}`. They take `?limit=` (default 50, max 500), `?offset=`,
  and filters as noted.
- **Language.** The UI handles i18n itself. Server-generated text (cover page labels, header line,
  emails) uses `settings.general.language`.

## Auth & users

| Method | Path | Body / Notes | Response |
|---|---|---|---|
| GET | `/auth/state` | public | `{"setup_required": bool, "require_login": bool, "authenticated": bool, "user": User?, "version": "0.1.0"}` |
| POST | `/auth/setup` | first run only (409 otherwise): `{"username", "password"?, "require_login": bool, "language": "de"\|"en"}` | `User` + session cookie |
| POST | `/auth/login` | `{"username", "password", "remember": bool}` | `User` + cookie. 401 `invalid_credentials`. Rate limited: 429 `too_many_attempts` |
| POST | `/auth/logout` | | 204 |
| GET | `/auth/me` | | `User` |
| PUT | `/auth/me` | `{"display_name"?, "email"?, "language"?}` | `User` |
| POST | `/auth/me/password` | `{"current_password", "new_password"}` | 204 |
| GET | `/users` | admin | list of `User` |
| POST | `/users` | admin: `{"username","password","display_name"?,"email"?,"role":"admin"\|"user"}` | `User` |
| PUT | `/users/{id}` | admin: same fields, password optional | `User` |
| DELETE | `/users/{id}` | admin. You cannot delete the last admin (409 `last_admin`) | 204 |
| GET | `/tokens` | your API tokens | list of `ApiToken` (no secret) |
| POST | `/tokens` | `{"name", "expires_at"?: ts}` | `ApiToken` + `"token": "mfx_..."` (secret shown once) |
| DELETE | `/tokens/{id}` | | 204 |

```jsonc
User = {"id", "username", "display_name": string|null, "email": string|null, "role": "admin"|"user",
        "language": "de"|"en"|null, "created_at"}
ApiToken = {"id", "name", "prefix": "mfx_ab12", "created_at", "last_used_at": ts|null, "expires_at": ts|null}
```

## Settings

`GET /settings` returns the full `Settings`. `PATCH /settings` takes a partial deep merge of `Settings` and
returns the full `Settings`. `GET /settings/managed` returns `{"paths": ["sip.bind", ...]}`, the dotted paths
fixed by the config file or environment. The UI shows those fields read-only with a "set in config file"
badge.

```jsonc
Settings = {
  "general": {
    "language": "de" | "en",           // server-generated text, default UI language
    "station_name": "MecoFax",          // name in header line / cover page "from"
    "station_id": "+49 30 1234567",     // TSI/CSID, max 20 chars [0-9+ ]
    "company": "", "email": "",          // cover page sender info
    "date_format": "dd.MM.yyyy HH:mm",   // header line date format (tokens dd MM yyyy HH mm)
    "time_zone": "Europe/Berlin"         // IANA tz used for header line and filenames
  },
  "fax": {
    "ecm": true,
    "max_speed": "v34_33600" | "v34_31200" | "v34_28800" | "v34_26400" | "v34_24000" | "v34_21600" | "v34_19200" | "v34_16800" | "v34_14400" | "v17_14400" | "v17_12000" | "v29_9600" | "v29_7200" | "v27ter4800" | "v27ter2400",
    "allow_2d_compression": true,
    "default_resolution": "standard" | "fine" | "super_fine",
    "header_enabled": true,
    "header_template": "{date}  {station_name}  {station_id}|{subject}|{page_label} {page}/{pages}",
       // three parts separated by '|' → left|center|right. Placeholders: {date} {station_name}
       // {station_id} {recipient} {recipient_number} {subject} {page} {pages} {page_label} (translated "Seite"/"Page")
    "cover_page_default": false,
    "cover_logo": boolean,              // whether a logo is uploaded (POST/DELETE /settings/cover-logo, GET returns image)
    "retries": 3,                       // additional attempts after the first
    "retry_interval_minutes": 5,
    "retry_on": ["busy", "no_answer", "fax_error", "network"],
    "ring_timeout_seconds": 60,
    "max_concurrent_sends": 1,
    "default_dither": "threshold" | "floyd_steinberg" | "ordered",
    "default_threshold": 160,
    "default_fit": "contain" | "width" | "actual",
    "default_auto_rotate": true
  },
  "receive": {
    "enabled": true,
    "answer_delay_seconds": 0,          // let it ring before answering
    "answer_tone": false,               // play CED before the handshake (leave off behind a FRITZ!Box)
    "reject_anonymous": false,
    "blocked_numbers": ["0301234*"],    // '*' suffix wildcard
    "retention_days": 0,                // auto-delete received faxes after N days (0 = keep)
    "mark_read_on_open": true
  },
  "sip": {
    "bind": "0.0.0.0:5060",
    "rtp_port_min": 40000, "rtp_port_max": 40100,
    "public_ip": null, "stun_server": null, "use_rport": true, "keepalive_secs": 30
  },
  "smtp": {                             // used by email forwarding + notifications
    "host": "", "port": 587, "security": "starttls" | "tls" | "none",
    "username": "", "password_set": bool,   // write with "password": "..." (never returned)
    "from": "MecoFax <fax@example.com>"
  },
  "notifications": {
    "email_on_send_failure": "",        // address or empty
    "email_on_send_success": "",
    "browser_notifications": true       // UI hint
  },
  "security": {
    "require_login": false,
    "session_days": 30
  },
  "storage": {
    "keep_sent_documents_days": 0       // delete sent job documents after N days (0 = keep)
  },
  "ui": {
    "theme": "system" | "light" | "dark"
  }
}
```

`POST /settings/smtp/test` with body `{"to": "address"}` returns `{"ok": bool, "message": string}`.

## SIP accounts & numbers

```jsonc
SipAccount = {
  "id", "name": "FRITZ!Box",            // label
  "enabled": true,
  "registrar": "fritz.box", "outbound_proxy": null, "transport": "udp"|"tcp",
  "username": "620", "auth_username": null, "password_set": true,  // write "password"
  "domain": null, "register": true, "register_expires": 300,
  "codecs": ["pcma", "pcmu"], "t38": "off" | "accept" | "initiate",
  "numbers": [Number],
  "managed": false                      // true = defined in config file, read-only
}
Number = {
  "id", "number": "4930123456",         // as delivered by the SIP server in To/Request-URI
  "label": "Büro",
  "receive": true,                      // accept incoming faxes for this number
  "send": true,                         // can be chosen as sender
  "default_send": false,                // the default sender number across all accounts (exactly one)
  "outgoing_caller_id": null, "dial_prefix": null,
  "station_id": null,                   // override general.station_id for this number
  "inbox_label": null,                  // optional tag applied to received faxes
  "forward_rule_ids": []                // forwarding rules applied to faxes received on this number (in addition to global rules)
}
AccountStatus = {"account_id", "registration": {"state": "disabled"|"registering"|"registered"|"failed",
                 "expires_in_secs"?, "reason"?, "status_code"?}, "contact": string|null}
```

| Method | Path | Notes |
|---|---|---|
| GET | `/sip/accounts` | list of `SipAccount` |
| POST | `/sip/accounts` | create (numbers inline, ids optional) |
| GET/PUT/DELETE | `/sip/accounts/{id}` | PUT replaces, including numbers |
| GET | `/sip/status` | `[AccountStatus]` |
| GET | `/sip/presets` | provider presets: `[{"id":"fritzbox","name":"FRITZ!Box (IP-Telefon)","registrar":"fritz.box","transport":"udp","t38":"accept","hint_de","hint_en"}, {"id":"telekom",...}, {"id":"sipgate",...}, {"id":"easybell",...}, {"id":"generic",...}]` |
| GET | `/numbers` | all numbers across accounts: `[{"account_id","account_name", ...Number}]` (sender picker) |

## Documents (uploads) and drafts

An upload is converted right away. The server keeps the original file and rasterizes on demand with the
draft's options.

```jsonc
Upload = {"id", "filename", "kind": "pdf"|"image"|"text", "size": bytes, "source_pages": n, "created_at"}
Draft = {
  "id", "created_at", "updated_at",
  "recipients": [Recipient],            // 1..n; one job per recipient on send
  "from_number_id": null,               // null = default send number
  "subject": "",
  "cover": {"enabled": bool, "message": ""},
  "items": [DraftItem],                 // ordered pages to send
  "options": {"resolution": "fine", "dither": "threshold", "threshold": 160,
              "brightness": 0, "contrast": 0, "fit": "contain", "auto_rotate": true,
              "ecm": null, "max_speed": null, "header": null},   // null = use settings
  "schedule_at": null                   // ts for delayed sending
}
Recipient = {"number": "+49301234", "name": "", "company": "", "contact_id": null}
DraftItem = {"upload_id", "source_page": 0, "rotation": "0"|"90"|"180"|"270"}
```

| Method | Path | Notes |
|---|---|---|
| POST | `/uploads` | multipart, field `file` (repeatable). Max 50 MB per file. Returns `[Upload]`. 415 `unsupported_file`, 422 `encrypted_document`, 422 `invalid_document` |
| GET | `/uploads/{id}` | `Upload` |
| GET | `/uploads/{id}/pages/{n}/preview.png?w=300&resolution=fine&dither=...&threshold=...&rotation=...` | 1-bit fax rendering preview of a source page |
| GET | `/uploads/{id}/original` | original file |
| POST | `/drafts` | create (body optional partial Draft) → `Draft` |
| GET | `/drafts` | list of unsent drafts |
| GET/PUT/DELETE | `/drafts/{id}` | PUT replaces |
| POST | `/drafts/{id}/uploads` | multipart upload into a draft: appends all pages of each file to `items`, returns `Draft` |
| GET | `/drafts/{id}/render` | final page list as sent: `{"pages": [{"index", "kind": "cover"\|"page", "item_index"?: n, "preview_url": "/api/v1/drafts/{id}/pages/{i}/preview.png"}], "page_count": n}`. Uses the first recipient for cover/header |
| GET | `/drafts/{id}/pages/{i}/preview.png?w=` | preview of final page i (with cover and header line) |
| GET | `/drafts/{id}/pdf` | final document as PDF (exactly what is faxed) |
| POST | `/drafts/{id}/send` | validates (≥1 recipient with a valid number, ≥1 page) → `{"jobs": [Job]}`. The draft is deleted |

## Jobs (outgoing faxes)

```jsonc
Job = {
  "id", "created_at", "updated_at", "created_by": user_id,
  "recipient": Recipient, "from_number_id", "subject",
  "pages": n,
  "status": "scheduled" | "queued" | "sending" | "retry_wait" | "sent" | "failed" | "cancelled",
  "scheduled_at": ts|null, "next_attempt_at": ts|null,
  "attempts": [Attempt],
  "progress": Progress|null,          // while sending
  "pages_sent": n,
  "completed_at": ts|null
}
Attempt = {"number": 1, "started_at", "ended_at"|null, "result": "success"|"busy"|"no_answer"|"rejected"
           |"not_registered"|"network"|"fax_error"|"hung_up"|"cancelled"|null,
           "detail": {"sip_code"?, "fax_error"?: string_code, "message"?},
           "info": TransmissionInfo,
           "pages_sent": n, "duration_secs": n}
TransmissionInfo = {
  "remote_id", "bit_rate", "ecm", "compression", "resolution", "transport": "g711"|"t38",
  // The fields below are omitted when unknown (e.g. older records):
  "modulation"?: "V.17 14400"|"V.34 33600"|...,
  "codec"?: "PCMA"|"PCMU",
  "t38"?: {"version": n, "max_bit_rate": n, "rate_management": "transferredTCF"|"localTCF",
           "error_correction": "none"|"redundancy"|"fec", "remote_initiated": bool},
  "remote_caps"?: {"modulations": ["V.17","V.29","V.27ter"], "v8": bool, "ecm": bool,
                   "compressions": ["MR","MMR"], "resolutions": ["fine","superfine","300dpi","ultrafine"],
                   "text": "decoded DIS"},        // sending: the receiver's DIS
  "v34"?: "used"|"disabled"|"ecm_off"|"t38_version"|"answer_tone_off"|"remote_no_v8"|"no_ansam"
          |"no_cm"|"remote_no_v34"|"v8_failed"|"training_failed",   // Super G3, or why not
  "fallbacks"?: ["V.17 12000", ...],    // slower modulations after failed training / V.34 step-downs
  "pages"?: [{"number": 1, "width", "height", "bad_rows"}],          // receiving
  "log"?: [{"t_ms": n, "warn"?: true, "text": "<< DCS V.17 14400 ..."}]  // protocol log
}
// "pages" and "log" are only returned by GET /faxes/{id}; lists, jobs, the journal and live
// progress carry the rest.
Progress = {"phase": "dialing"|"ringing"|"connected"|"negotiating"|"transferring"|"finishing",
            "page": n?, "total_pages": n?, "info": {...}}
```

| Method | Path | Notes |
|---|---|---|
| GET | `/jobs?status=queued,sending&q=&from=&to=` | `q` searches recipient number, name and subject |
| GET | `/jobs/{id}` | `Job` |
| POST | `/jobs/{id}/cancel` | for scheduled, queued, retry_wait or sending → `Job` |
| POST | `/jobs/{id}/retry` | for failed or cancelled: requeue now → `Job` |
| POST | `/jobs/{id}/resend` | create a new draft from this job (same pages) → `Draft` |
| DELETE | `/jobs/{id}` | only when not active |
| GET | `/jobs/{id}/pdf` | the sent document |
| GET | `/jobs/{id}/pages/{i}/preview.png?w=` | |
| GET | `/jobs/{id}/report.pdf` | transmission report (confirmation page with a first-page thumbnail, like a fax machine report) |

### Simple send (API convenience)

`POST /send` (multipart). Fields: `to` (repeatable, number), `file` (repeatable), `text`, and optionally
`subject`, `cover` ("true"), `cover_message`, `from_number_id`, `resolution`, `schedule_at`. Returns `{"jobs": [Job]}`.
`text` is plain text typeset on A4 pages (monospace, word wrap, form feed = new page) and sent before any files,
so a fax needs no attachment at all. At least one of `file`, `text` or `cover` is required.
A JSON alternative: `{"to": [..], "text": "...", "files": [{"filename", "content_base64"}], ...}`.

## Inbox (received faxes)

```jsonc
Fax = {
  "id", "received_at", "account_id", "number_id": id|null, "called_number",
  "caller_number", "caller_name": string|null, "contact": {"id","name","company"}|null,
  "remote_id": string|null, "pages": n, "status": "ok" | "partial" | "failed",
  "failure": {"code","message"}|null, "info": TransmissionInfo,
  "duration_secs", "read": bool, "archived": bool, "starred": bool, "label": string|null,
  "note": "", "forwarding": [{"rule_id","rule_name","status":"ok"|"failed"|"pending","message"?,"at"}]
}
```

| Method | Path | Notes |
|---|---|---|
| GET | `/faxes?folder=inbox\|archive\|all&unread=true&starred=true&number_id=&q=&from=&to=` | `q` searches caller number/name, remote id and note. The list also returns `"unread_count"` |
| GET | `/faxes/{id}` | `Fax` (marks read if `settings.receive.mark_read_on_open`, unless `?peek=1`) |
| PATCH | `/faxes/{id}` | `{"read"?, "archived"?, "starred"?, "label"?, "note"?}` |
| POST | `/faxes/bulk` | `{"ids": [...], "action": "read"\|"unread"\|"archive"\|"unarchive"\|"delete"}` |
| DELETE | `/faxes/{id}` | |
| GET | `/faxes/{id}/pdf` | `?download=1` sets Content-Disposition attachment with the templated filename |
| GET | `/faxes/{id}/tiff` | |
| GET | `/faxes/{id}/pages/{i}/preview.png?w=` | |
| POST | `/faxes/{id}/forward` | `{"rule_id"}` (run a rule now) or `{"email": "a@b"}` → `{"ok", "message"}` |
| POST | `/faxes/{id}/reply` | create a draft addressed to the caller → `Draft` |

## Phonebook

```jsonc
Contact = {"id", "name", "company", "fax_numbers": [{"label": "Büro", "number": "+4930..."}],
           "phone": "", "email": "", "notes": "", "favorite": bool, "created_at", "updated_at",
           "last_used_at": ts|null}
```

| Method | Path | Notes |
|---|---|---|
| GET | `/contacts?q=&favorite=` | sorted favorites first, then by name |
| POST | `/contacts` | |
| GET/PUT/DELETE | `/contacts/{id}` | |
| GET | `/contacts/lookup?number=` | `{"contact": Contact\|null}`, matching normalized numbers |
| GET | `/contacts/search?q=` | autocomplete for recipient fields: `[{"contact_id","name","company","label","number"}]`, max 10 |
| POST | `/contacts/import` | multipart `file` (vCard 3/4 .vcf, CSV with header, FRITZ!Box phonebook XML), `mode=merge\|replace` → `{"imported", "updated", "skipped"}` |
| GET | `/contacts/export?format=vcf\|csv` | file download |

## Forwarding rules (received faxes)

```jsonc
ForwardRule = {
  "id", "name", "enabled": true,
  "applies_to": "all" | "numbers",      // "numbers": only faxes received on number_ids
  "number_ids": [],
  "only_successful": false,             // skip failed or partial receptions
  "action": {
    "type": "folder",  "path": "/mnt/faxes", "filename_template": "{date:yyyy-MM-dd_HH-mm}_{caller}_{pages}p",
    "format": "pdf" | "tiff" | "both", "create_subdirs": "{date:yyyy}/{date:MM}" | ""
  } | {
    "type": "email", "to": ["a@b.de"], "subject_template": "Fax von {caller_display} ({pages} Seiten)",
    "attach": "pdf" | "tiff" | "none", "include_preview": true
  } | {
    "type": "webhook", "url": "http://...", "method": "POST", "include_document": "none" | "base64" | "multipart",
    "headers": {"X-Key": "..."}
  },
  "delete_after_forward": false,        // remove from inbox once forwarded successfully
  "mark_read": false
}
```

Template placeholders: `{date:FORMAT}`, `{caller}` (number), `{caller_name}`, `{caller_display}` (contact name, else
caller name, else number), `{called}`, `{number_label}`, `{remote_id}`, `{pages}`, `{id}`. Filenames are
sanitized.

| Method | Path | Notes |
|---|---|---|
| GET/POST | `/forwarding` | |
| GET/PUT/DELETE | `/forwarding/{id}` | |
| POST | `/forwarding/{id}/test` | runs the rule against a generated sample fax → `{"ok", "message"}` |
| GET | `/forwarding/folders` | mount points the container can write to: `[{"path","writable","free_bytes"}]`. These are directories under `MECOFAX_FORWARD_ROOTS` (default `/mnt`) |

## Journal

`GET /journal?direction=in|out&result=ok|failed&from=&to=&q=` returns entries for every call, including
rejected or blocked incoming calls and every send attempt:
`{"id", "at", "direction": "in"|"out", "number", "name", "contact_id", "local_number", "pages",
"duration_secs", "result": "ok"|"failed"|"rejected"|"blocked"|"partial", "detail": "string_code",
"info": {...}, "job_id"?, "fax_id"?}`. `GET /journal/export.csv` exports the same data.

## Dashboard & system

| Method | Path | Response |
|---|---|---|
| GET | `/dashboard` | `{"unread": n, "inbox_today": n, "sent_today": n, "failed_today": n, "active": [Job progress...], "queued": n, "registrations": [AccountStatus], "recent_faxes": [Fax x5], "recent_jobs": [Job x5], "stats_30d": [{"date","received","sent","failed"}]}` |
| GET | `/system` | `{"version", "uptime_secs", "data_dir", "disk_free_bytes", "db_size_bytes", "active_calls", "config_file": path|null}` |
| GET | `/system/logs?level=info&limit=500` | recent log lines from an in-memory ring buffer: `[{"at","level","target","message"}]` |
| POST | `/system/test-call` | `{"account_id", "number"}`: dials and reports whether a fax answered → `{"ok", "message", "info"}` |
| GET | `/health` | outside the API base path at `/health` → `{"status":"ok"}` (for docker healthcheck) |

## Live events (Server-Sent Events)

`GET /events` returns `text/event-stream`, authenticated like any other request. The server sends a comment
keep-alive every 15 s. Event names and data:

- `job` → `Job` (on any status/progress change)
- `job_progress` → `{"job_id", "progress": Progress}` (frequent, lightweight)
- `fax_receiving` → `{"call_id", "caller_number", "caller_name", "called_number", "progress": Progress}`
- `fax_received` → `Fax`
- `fax_updated` → `Fax` (read/archive etc.)
- `registration` → `[AccountStatus]`
- `counts` → `{"unread": n, "queued": n, "active": n}`

## Implementation notes (server, v0.1)

These clarify or extend the contract above; the server implements them as described.

### Requests & responses
- **CSRF.** Requests other than GET/HEAD/OPTIONS that do not use `Authorization: Bearer` (i.e. cookie
  sessions and `require_login = false`) must send `Content-Type: application/json` **or** the header
  `X-MecoFax: 1` — otherwise 403 `csrf`. Multipart uploads and body-less POSTs (logout, cancel, retry,
  send, …) send `X-MecoFax: 1`.
- Before first-run setup every authenticated endpoint returns 401 `setup_required`.
- Creating endpoints (`POST /users`, `/tokens`, `/sip/accounts`, `/drafts`, `/contacts`, `/forwarding`)
  return **201**; deletes return 204.
- Plain JSON arrays (not `{"items","total"}`): `POST /uploads`, `GET /sip/status`, `/sip/presets`, `/numbers`,
  `/contacts/search`, `/forwarding/folders`, `/system/logs`. All other lists use `{"items","total"}`
  (`/users`, `/tokens`, `/sip/accounts`, `/drafts`, `/jobs`, `/faxes`, `/contacts`, `/forwarding`, `/journal`).
- `from`/`to` filters accept RFC 3339 timestamps or `YYYY-MM-DD` (a date in `to` is inclusive).
- PDF endpoints (`/drafts/{id}/pdf`, `/jobs/{id}/pdf`, `/jobs/{id}/report.pdf`, `/faxes/{id}/pdf`) accept
  `?download=1` (attachment instead of inline).
- Additional error codes: `username_taken` (409), `documents_deleted` (409 on resend/retry, 410 on job
  document downloads after `storage.keep_sent_documents_days`), `anonymous_caller` (409, reply to an
  anonymous fax), `not_simulated` (409), `csrf` (403). `too_many_attempts` carries
  `details.retry_after_secs`; `managed_by_config` carries `details.path`.

### Roles
Admin only: `PATCH /settings`, `/settings/smtp/test`, cover-logo upload/delete, SIP account writes, `/users*`,
forwarding rule writes and `/forwarding/{id}/test`, `/system/logs`, `/system/test-call`,
`/system/simulate/incoming`. Everything else is available to every logged-in user (shared office inbox,
jobs and phonebook).

### Settings
- Writing a managed path with its **current** value is accepted (so the UI may send whole sections);
  a different value → 409 `managed_by_config`. Unknown paths → 422 `validation`.
- `sip.*` (bind, RTP ports, NAT) changes take effect after a restart; account changes apply immediately.
- Accounts defined in the config file (`managed: true`): PUT/DELETE → 409 `managed_by_config`.
- `PUT /sip/accounts/{id}`: omitting `password` (or sending `""`) keeps the stored password. Setting
  `default_send` on a number clears it on all other accounts.
- `GET /numbers` entries additionally contain `account_enabled`.

### Drafts & jobs
- `PUT /drafts/{id}` replaces the draft; `options` is deep-merged over the existing options (so a partial
  `options` object is fine). A `schedule_at` in the past sends immediately.
- `GET /uploads/{id}/pages/{n}/preview.png` also accepts `brightness`, `contrast`, `fit`, `auto_rotate`.
- `POST /drafts/{id}/send` validation codes: `recipients` `required`, `recipients.N.number`
  `invalid_number`, `items` `required` (no pages and no cover page), `from_number_id` `not_found`,
  `schedule_at` `invalid`. A cover-only fax is allowed.
- Retry categories: busy ← `busy`, SIP 486/600; no_answer ← `no_answer`, SIP 480/408; network ← network
  errors, `not_registered`, SIP 5xx; fax_error ← T.30 errors and `hung_up`. SIP 404/484/604 and
  cancellations are never retried. A manual `POST /jobs/{id}/retry` restarts the retry budget.
- While its account is still `registering` (e.g. right after start) a queued job waits.
- Cancelling a job that is `sending` returns it as `cancelled` immediately; its attempt closes with
  result `cancelled` when the call has ended.
- Jobs interrupted by a crash/restart are requeued; the open attempt is closed as `hung_up`. On graceful
  shutdown running sends are cancelled and requeued.
- `GET /dashboard` → `active` is the list of `Job`s currently sending (with `progress`).

### Inbox & forwarding
- `POST /faxes/bulk` also supports `star`/`unstar` and returns `{"ok": true, "affected": n}`.
- `GET /faxes/{id}/pdf?download=1` uses the filename template of the first folder rule (default
  `Fax_{date:yyyy-MM-dd_HH-mm}_{caller}`).
- Email action `attach` also accepts `"both"`. Folder files are never overwritten (`_1`, `_2`, … suffix).
- Webhook payload (JSON): `{"event": "fax_received", "fax": Fax, "caller_display", "number_label",
  "document"?: {"filename", "content_type": "application/pdf", "content_base64"}}`. With
  `include_document: "multipart"` the body is `multipart/form-data` with parts `payload` (the JSON) and
  `file` (PDF). Methods: POST, PUT, PATCH. 5xx/429/network errors are retried (3×, backoff).
- Rule validation codes: `action.path` `not_found`/`outside_roots`, `action.to.N` `invalid_email`,
  `action.url` `invalid`, `number_ids.N` `not_found`.
- Received fax `failure.code` is the T.30 error code (e.g. `no_response`) or the call result (`hung_up`).
- `receive.retention_days` never deletes starred faxes.

### Journal
`result` filter: `ok`, `failed` (= everything except ok), or exactly `rejected`/`blocked`/`partial`.
`detail` for outgoing entries is the attempt result; for rejected calls `receive_disabled`,
`anonymous`, `blocked_number` or `number_not_receiving`.

### System & events
- `GET /system` additionally returns `simulated: bool` and `forward_roots: [path]`.
- `POST /system/simulate/incoming` (admin, simulation mode only): body (all optional)
  `{"caller_number", "caller_name", "called_number", "account_id", "pages", "fail": bool}` →
  `{"ok": true}`. The call goes through the normal incoming policy (blocked numbers etc.).
- Simulator: registrations become `registered` after ~1 s (registrar containing `fail` → `failed`);
  sends succeed with probability `simulator.success_rate`; destinations ending in `666` are busy, `777`
  no answer, `888` fail during transfer, `999` are rejected (404).
- Additional SSE events: `job_deleted` → `{"id"}`, `fax_deleted` → `{"id"}`. On connect the server sends
  `counts` and `registration` immediately.
