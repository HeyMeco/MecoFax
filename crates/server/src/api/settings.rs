//! Settings, SIP accounts, numbers.

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{file_response, no_content, read_form};
use crate::auth::{Admin, Auth};
use crate::error::{ApiError, ApiResult};
use crate::models::SipAccount;
use crate::state::AppState;
use crate::{inbox, mail, params, util};

pub async fn get_settings(State(st): State<AppState>, _a: Auth) -> Json<Value> {
    Json(st.settings().to_api())
}

pub async fn patch_settings(
    State(st): State<AppState>,
    _a: Admin,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Value>> {
    let before = st.settings();
    let s = st.patch_settings(patch).await?;
    if before.sip != s.sip {
        tracing::warn!("SIP transport settings changed; they take effect after a restart");
    }
    Ok(Json(s.to_api()))
}

pub async fn managed(State(st): State<AppState>, _a: Auth) -> Json<Value> {
    Json(json!({"paths": st.managed_paths()}))
}

#[derive(Deserialize)]
pub struct TestMail {
    to: String,
}

pub async fn smtp_test(
    State(st): State<AppState>,
    _a: Admin,
    Json(b): Json<TestMail>,
) -> ApiResult<Json<Value>> {
    let s = st.settings();
    if !crate::settings::looks_like_email(&b.to) {
        return Err(ApiError::validation(&[("to", "invalid_email")]));
    }
    if s.smtp.host.trim().is_empty() {
        return Ok(Json(
            json!({"ok": false, "message": "SMTP host is not configured"}),
        ));
    }
    let de = s.general.language != "en";
    let m = mail::OutgoingMail {
        to: vec![b.to.clone()],
        subject: if de {
            "MecoFax Test-E-Mail".into()
        } else {
            "MecoFax test email".into()
        },
        text: if de {
            "Diese Test-E-Mail bestätigt, dass der E-Mail-Versand von MecoFax funktioniert.".into()
        } else {
            "This test email confirms that MecoFax can send email.".into()
        },
        ..Default::default()
    };
    Ok(Json(
        match mail::send_mail(&inbox::smtp_config(&s), m).await {
            Ok(()) => json!({"ok": true, "message": format!("sent to {}", b.to)}),
            Err(e) => json!({"ok": false, "message": e}),
        },
    ))
}

// ------------------------------------------------------------------ cover logo

fn image_type(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

pub async fn get_logo(State(st): State<AppState>, _a: Auth) -> ApiResult<Response> {
    let data = tokio::fs::read(st.logo_path())
        .await
        .map_err(|_| ApiError::not_found("logo"))?;
    let ct = image_type(&data).unwrap_or("application/octet-stream");
    Ok(file_response(ct, data, None, false))
}

pub async fn upload_logo(
    State(st): State<AppState>,
    _a: Admin,
    mp: Multipart,
) -> ApiResult<Json<Value>> {
    let form = read_form(&st, mp, "file").await?;
    let Some((_, data)) = form.files.into_iter().next() else {
        return Err(ApiError::validation(&[("file", "required")]));
    };
    if image_type(&data).is_none() {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_file",
            "logo must be PNG or JPEG",
        ));
    }
    if data.len() > 5 * 1024 * 1024 {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "logo too large (max 5 MB)",
        ));
    }
    tokio::fs::write(st.logo_path(), data).await?;
    st.set_setting_internal("fax.cover_logo", json!(true))
        .await?;
    Ok(Json(st.settings().to_api()))
}

pub async fn delete_logo(State(st): State<AppState>, _a: Admin) -> ApiResult<Response> {
    let _ = tokio::fs::remove_file(st.logo_path()).await;
    st.set_setting_internal("fax.cover_logo", json!(false))
        .await?;
    Ok(no_content())
}

// ------------------------------------------------------------------ SIP accounts

pub async fn account_statuses(st: &AppState, list: &[mecofax_engine::AccountStatus]) -> Vec<Value> {
    let accounts = st.accounts().await.unwrap_or_default();
    accounts
        .iter()
        .map(|a| match list.iter().find(|s| s.account_id == a.id) {
            Some(s) => serde_json::to_value(s).unwrap_or_default(),
            None => json!({"account_id": a.id, "registration": {"state": if a.enabled { "registering" } else { "disabled" }}, "contact": null}),
        })
        .collect()
}

pub async fn list_accounts(State(st): State<AppState>, _a: Auth) -> ApiResult<Json<Value>> {
    let items: Vec<Value> = st
        .accounts()
        .await?
        .iter()
        .map(SipAccount::to_api)
        .collect();
    let n = items.len() as i64;
    Ok(super::list(items, n))
}

pub async fn get_account(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let a = st
        .accounts()
        .await?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| ApiError::not_found("account"))?;
    Ok(Json(a.to_api()))
}

fn validate_account(a: &mut SipAccount) -> ApiResult<()> {
    let mut errs: Vec<(String, &'static str)> = vec![];
    a.name = a.name.trim().to_string();
    a.registrar = a.registrar.trim().to_string();
    a.username = a.username.trim().to_string();
    if a.registrar.is_empty() {
        errs.push(("registrar".into(), "required"));
    }
    if a.username.is_empty() {
        errs.push(("username".into(), "required"));
    }
    if a.name.is_empty() {
        a.name = format!("{}@{}", a.username, a.registrar);
    }
    if !["udp", "tcp"].contains(&a.transport.as_str()) {
        errs.push(("transport".into(), "invalid"));
    }
    if !["off", "accept", "initiate"].contains(&a.t38.as_str()) {
        errs.push(("t38".into(), "invalid"));
    }
    if a.codecs.is_empty() || a.codecs.iter().any(|c| c != "pcma" && c != "pcmu") {
        errs.push(("codecs".into(), "invalid"));
    }
    if !(30..=86400).contains(&a.register_expires) {
        errs.push(("register_expires".into(), "out_of_range"));
    }
    let mut seen = std::collections::HashSet::new();
    for (i, n) in a.numbers.iter_mut().enumerate() {
        n.number = n.number.trim().to_string();
        if n.number.is_empty() || crate::phone::normalize(&n.number).is_empty() {
            errs.push((format!("numbers.{i}.number"), "required"));
        }
        if n.id.is_empty() || !seen.insert(n.id.clone()) {
            n.id = util::new_id();
            seen.insert(n.id.clone());
        }
        if n.label.trim().is_empty() {
            n.label = n.number.clone();
        }
        if let Some(sid) = &n.station_id
            && sid.chars().count() > 20
        {
            errs.push((format!("numbers.{i}.station_id"), "invalid"));
        }
    }
    if a.numbers.iter().filter(|n| n.default_send).count() > 1 {
        errs.push(("numbers".into(), "multiple_default_send"));
    }
    if !errs.is_empty() {
        let f: Vec<(&str, &str)> = errs.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        return Err(ApiError::validation(&f));
    }
    Ok(())
}

async fn save_account(st: &AppState, a: &SipAccount, position: Option<i64>) -> anyhow::Result<()> {
    let a = a.clone();
    let data = serde_json::to_string(&a)?;
    st.db
        .call(move |c| {
            c.transaction(|c| {
                let pos = match position {
                    Some(p) => p,
                    None => c
                        .query_one(
                            "SELECT position FROM sip_accounts WHERE id = ?",
                            params![a.id.clone()],
                        )?
                        .map(|r| r.int(0))
                        .unwrap_or(c.query_int(
                            "SELECT COALESCE(MAX(position), 0) + 1 FROM sip_accounts",
                            vec![],
                        )?),
                };
                c.execute(
                    "DELETE FROM sip_accounts WHERE id = ?",
                    params![a.id.clone()],
                )?;
                c.execute(
                    "INSERT INTO sip_accounts (id, position, data) VALUES (?, ?, ?)",
                    params![a.id.clone(), pos, data],
                )?;
                // Exactly one default sender across all (DB) accounts.
                if a.numbers.iter().any(|n| n.default_send) {
                    for r in c.query(
                        "SELECT id, data FROM sip_accounts WHERE id <> ?",
                        params![a.id.clone()],
                    )? {
                        let mut other: SipAccount = r.json(1)?;
                        if other.numbers.iter().any(|n| n.default_send) {
                            for n in &mut other.numbers {
                                n.default_send = false;
                            }
                            c.execute(
                                "UPDATE sip_accounts SET data = ? WHERE id = ?",
                                params![serde_json::to_string(&other)?, r.text(0)],
                            )?;
                        }
                    }
                }
                Ok(())
            })
        })
        .await
}

pub async fn create_account(
    State(st): State<AppState>,
    _a: Admin,
    Json(mut a): Json<SipAccount>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    a.id = util::new_id();
    a.managed = false;
    validate_account(&mut a)?;
    save_account(&st, &a, None).await?;
    st.apply_accounts().await?;
    Ok((StatusCode::CREATED, Json(a.to_api())))
}

pub async fn put_account(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
    Json(mut a): Json<SipAccount>,
) -> ApiResult<Json<Value>> {
    if st.cfg.accounts.iter().any(|x| x.id == id) {
        return Err(ApiError::managed(&format!("sip.accounts.{id}")));
    }
    let existing = st
        .accounts()
        .await?
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| ApiError::not_found("account"))?;
    a.id = id;
    a.managed = false;
    if a.password.is_empty() {
        a.password = existing.password;
    }
    validate_account(&mut a)?;
    save_account(&st, &a, None).await?;
    st.apply_accounts().await?;
    Ok(Json(a.to_api()))
}

pub async fn delete_account(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    if st.cfg.accounts.iter().any(|x| x.id == id) {
        return Err(ApiError::managed(&format!("sip.accounts.{id}")));
    }
    let n = st
        .db
        .execute("DELETE FROM sip_accounts WHERE id = ?", params![id])
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("account"));
    }
    st.apply_accounts().await?;
    Ok(no_content())
}

pub async fn sip_status(State(st): State<AppState>, _a: Auth) -> Json<Value> {
    let list = st.backend().status();
    Json(json!(account_statuses(&st, &list).await))
}

pub async fn presets(_a: Auth) -> Json<Value> {
    Json(json!([
        {"id": "fritzbox", "name": "FRITZ!Box (IP-Telefon)", "registrar": "fritz.box", "transport": "udp", "t38": "accept",
         "hint_de": "In der FRITZ!Box unter Telefonie → Telefoniegeräte ein neues „Telefon (mit und ohne Anrufbeantworter)“ → „LAN/WLAN (IP-Telefon)“ anlegen. Benutzername und Kennwort hier eintragen. Die Rufnummern, auf die das Gerät reagieren soll, in der FRITZ!Box zuordnen.",
         "hint_en": "On the FRITZ!Box go to Telephony → Telephony Devices, add a new “Telephone” → “LAN/WLAN (IP telephone)”. Enter its username and password here and assign the numbers it should react to in the FRITZ!Box."},
        {"id": "telekom", "name": "Deutsche Telekom (Magenta Zuhause)", "registrar": "tel.t-online.de", "transport": "udp", "t38": "accept",
         "hint_de": "Benutzername ist die Rufnummer mit Vorwahl (z. B. 0301234567), Domain tel.t-online.de. Zugangsdaten aus dem Kundencenter.",
         "hint_en": "The username is the phone number with area code (e.g. 0301234567), domain tel.t-online.de. Credentials are in the customer centre."},
        {"id": "sipgate", "name": "sipgate", "registrar": "sipgate.de", "transport": "udp", "t38": "off",
         "hint_de": "SIP-ID und SIP-Passwort aus der sipgate-Weboberfläche (Telefonie → Telefone) verwenden.",
         "hint_en": "Use the SIP ID and SIP password from the sipgate web interface (Telephony → Phones)."},
        {"id": "easybell", "name": "easybell", "registrar": "sip.easybell.de", "transport": "udp", "t38": "accept",
         "hint_de": "SIP-Benutzername und Passwort aus dem easybell-Kundenportal (Telefonie → SIP-Daten).",
         "hint_en": "SIP username and password from the easybell customer portal (Telephony → SIP data)."},
        {"id": "generic", "name": "SIP (generisch / generic)", "registrar": "", "transport": "udp", "t38": "accept",
         "hint_de": "Registrar, Benutzername und Kennwort von Ihrem Anbieter oder Ihrer Telefonanlage.",
         "hint_en": "Registrar, username and password from your provider or PBX."}
    ]))
}

pub async fn list_numbers(State(st): State<AppState>, _a: Auth) -> ApiResult<Json<Value>> {
    let items: Vec<Value> = st
        .numbers()
        .await?
        .into_iter()
        .map(|(a, n)| {
            let mut v = serde_json::to_value(&n).unwrap_or_default();
            v["account_id"] = json!(a.id);
            v["account_name"] = json!(a.name);
            v["account_enabled"] = json!(a.enabled);
            v
        })
        .collect();
    Ok(Json(json!(items)))
}
