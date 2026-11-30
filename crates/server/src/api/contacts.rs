//! Phonebook.

use axum::Json;
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Q, file_response, list as list_json, no_content, paging, q_bool, q_str, read_form};
use crate::auth::Auth;
use crate::contacts_io::{self, ContactRecord};
use crate::db::V;
use crate::error::{ApiError, ApiResult};
use crate::models::{Contact, FaxNumber};
use crate::state::AppState;
use crate::{inbox, params, phone, util};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ContactInput {
    name: String,
    company: String,
    fax_numbers: Vec<FaxNumber>,
    phone: String,
    email: String,
    notes: String,
    favorite: bool,
}

fn validate(c: &ContactInput) -> ApiResult<()> {
    let mut e: Vec<(String, &str)> = vec![];
    if c.name.trim().is_empty() && c.company.trim().is_empty() {
        e.push(("name".into(), "required"));
    }
    for (i, n) in c.fax_numbers.iter().enumerate() {
        if !phone::is_valid_destination(&n.number) {
            e.push((format!("fax_numbers.{i}.number"), "invalid_number"));
        }
    }
    if !c.email.trim().is_empty() && !crate::settings::looks_like_email(&c.email) {
        e.push(("email".into(), "invalid_email"));
    }
    if e.is_empty() {
        Ok(())
    } else {
        let f: Vec<(&str, &str)> = e.iter().map(|(a, b)| (a.as_str(), *b)).collect();
        Err(ApiError::validation(&f))
    }
}

pub async fn save_contact(st: &AppState, c: &Contact) -> anyhow::Result<()> {
    let c = c.clone();
    let data = serde_json::to_string(&c)?;
    st.db
        .call(move |conn| {
            conn.transaction(|conn| {
                conn.execute("DELETE FROM contacts WHERE id = ?", params![c.id.clone()])?;
                conn.execute(
                    "INSERT INTO contacts (id, name, favorite, search, data) VALUES (?,?,?,?,?)",
                    params![
                        c.id.clone(),
                        c.name.to_lowercase(),
                        c.favorite,
                        c.search_text(),
                        data
                    ],
                )?;
                Ok(())
            })
        })
        .await
}

fn from_input(
    id: String,
    created_at: String,
    last_used_at: Option<String>,
    i: ContactInput,
) -> Contact {
    let name = if i.name.trim().is_empty() {
        i.company.trim().to_string()
    } else {
        i.name.trim().to_string()
    };
    Contact {
        id,
        name,
        company: i.company.trim().to_string(),
        fax_numbers: i
            .fax_numbers
            .into_iter()
            .map(|n| FaxNumber {
                label: n.label.trim().to_string(),
                number: n.number.trim().to_string(),
            })
            .filter(|n| !n.number.is_empty())
            .collect(),
        phone: i.phone.trim().to_string(),
        email: i.email.trim().to_string(),
        notes: i.notes,
        favorite: i.favorite,
        created_at,
        updated_at: util::now_str(),
        last_used_at,
    }
}

pub async fn list(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let (limit, offset) = paging(&q);
    let mut w = vec!["1 = 1".to_string()];
    let mut p: Vec<V> = vec![];
    if let Some(term) = q_str(&q, "q") {
        w.push("search LIKE ? ESCAPE '\\'".into());
        p.push(util::like_pattern(term).into());
    }
    if let Some(f) = q_bool(&q, "favorite") {
        w.push("favorite = ?".into());
        p.push(f.into());
    }
    let wh = w.join(" AND ");
    let total = st
        .db
        .query_int_dyn(
            format!("SELECT COUNT(*) FROM contacts WHERE {wh}"),
            p.clone(),
        )
        .await?;
    p.push(limit.into());
    p.push(offset.into());
    let rows = st.db.query_dyn(format!("SELECT data FROM contacts WHERE {wh} ORDER BY favorite DESC, name, id LIMIT ? OFFSET ?"), p).await?;
    Ok(list_json(
        rows.iter().filter_map(|r| r.json(0).ok()).collect(),
        total,
    ))
}

pub async fn create(
    State(st): State<AppState>,
    _a: Auth,
    Json(i): Json<ContactInput>,
) -> ApiResult<(StatusCode, Json<Contact>)> {
    validate(&i)?;
    let c = from_input(util::new_id(), util::now_str(), None, i);
    save_contact(&st, &c).await?;
    Ok((StatusCode::CREATED, Json(c)))
}

async fn load(st: &AppState, id: &str) -> ApiResult<Contact> {
    let r = st
        .db
        .query_one("SELECT data FROM contacts WHERE id = ?", params![id])
        .await?
        .ok_or_else(|| ApiError::not_found("contact"))?;
    Ok(r.json(0)?)
}

pub async fn get(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Json<Contact>> {
    Ok(Json(load(&st, &id).await?))
}

pub async fn put(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
    Json(i): Json<ContactInput>,
) -> ApiResult<Json<Contact>> {
    let old = load(&st, &id).await?;
    validate(&i)?;
    let c = from_input(id, old.created_at, old.last_used_at, i);
    save_contact(&st, &c).await?;
    Ok(Json(c))
}

pub async fn delete(
    State(st): State<AppState>,
    _a: Auth,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    if st
        .db
        .execute("DELETE FROM contacts WHERE id = ?", params![id])
        .await?
        == 0
    {
        return Err(ApiError::not_found("contact"));
    }
    Ok(no_content())
}

pub async fn lookup(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let n = q_str(&q, "number").ok_or_else(|| ApiError::validation(&[("number", "required")]))?;
    Ok(Json(
        json!({"contact": inbox::lookup_contact(&st, n).await?}),
    ))
}

pub async fn search(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Json<Value>> {
    let term = q_str(&q, "q").unwrap_or("").to_string();
    let rows = if term.is_empty() {
        st.db
            .query(
                "SELECT data FROM contacts ORDER BY favorite DESC, name LIMIT 50",
                vec![],
            )
            .await?
    } else {
        st.db
            .query("SELECT data FROM contacts WHERE search LIKE ? ESCAPE '\\' ORDER BY favorite DESC, name LIMIT 50", params![util::like_pattern(&term)])
            .await?
    };
    let digits = phone::normalize(&term);
    let mut out = Vec::new();
    for r in rows {
        let Ok(c) = r.json::<Contact>(0) else {
            continue;
        };
        for n in &c.fax_numbers {
            out.push(json!({"contact_id": c.id, "name": c.name, "company": c.company, "label": n.label, "number": n.number}));
        }
        if out.len() >= 10 {
            break;
        }
    }
    // Prefer entries whose number matches the typed digits.
    if digits.len() >= 3 {
        out.sort_by_key(|v| {
            !phone::normalize(v["number"].as_str().unwrap_or(""))
                .contains(digits.trim_start_matches('+'))
        });
    }
    out.truncate(10);
    Ok(Json(json!(out)))
}

pub async fn import(
    State(st): State<AppState>,
    _a: Auth,
    q: Q,
    mp: Multipart,
) -> ApiResult<Json<Value>> {
    let form = read_form(&st, mp, "file").await?;
    let mode = form
        .field("mode")
        .or(q_str(&q, "mode"))
        .unwrap_or("merge")
        .to_string();
    if mode != "merge" && mode != "replace" {
        return Err(ApiError::validation(&[("mode", "invalid")]));
    }
    let Some((fname, data)) = form.files.into_iter().next() else {
        return Err(ApiError::validation(&[("file", "required")]));
    };
    if contacts_io::detect_format(&data, Some(&fname)).is_none() {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_file",
            "unknown phonebook format",
        ));
    }
    let records = contacts_io::parse(&data, Some(&fname))
        .map_err(|e| ApiError::unprocessable("invalid_document", e))?;
    if mode == "replace" {
        st.db.execute("DELETE FROM contacts", vec![]).await?;
    }
    let existing = inbox::all_contacts(&st).await?;
    let (mut imported, mut updated, mut skipped) = (0, 0, 0);
    let mut seen: Vec<Contact> = existing;
    for r in records {
        let numbers: Vec<FaxNumber> = r
            .fax_numbers
            .iter()
            .filter(|(_, n)| phone::is_valid_destination(n))
            .map(|(l, n)| FaxNumber {
                label: l.clone(),
                number: n.clone(),
            })
            .collect();
        if r.name.trim().is_empty() && r.company.trim().is_empty() {
            skipped += 1;
            continue;
        }
        // Match by name (case-insensitive) or by a shared fax number.
        let pos = seen.iter().position(|c| {
            c.name.to_lowercase() == r.name.trim().to_lowercase()
                || numbers.iter().any(|n| {
                    c.fax_numbers
                        .iter()
                        .any(|m| phone::numbers_match(&m.number, &n.number))
                })
        });
        match pos {
            Some(i) => {
                let mut c = seen[i].clone();
                let before = c.clone();
                for n in numbers {
                    if !c
                        .fax_numbers
                        .iter()
                        .any(|m| phone::numbers_match(&m.number, &n.number))
                    {
                        c.fax_numbers.push(n);
                    }
                }
                if c.company.is_empty() {
                    c.company = r.company.clone();
                }
                if c.phone.is_empty() {
                    c.phone = r.phone.clone();
                }
                if c.email.is_empty() {
                    c.email = r.email.clone();
                }
                if c.notes.is_empty() {
                    c.notes = r.notes.clone();
                }
                if c == before {
                    skipped += 1;
                } else {
                    c.updated_at = util::now_str();
                    save_contact(&st, &c).await?;
                    seen[i] = c;
                    updated += 1;
                }
            }
            None => {
                let now = util::now_str();
                let c = Contact {
                    id: util::new_id(),
                    name: if r.name.trim().is_empty() {
                        r.company.clone()
                    } else {
                        r.name.trim().to_string()
                    },
                    company: r.company,
                    fax_numbers: numbers,
                    phone: r.phone,
                    email: r.email,
                    notes: r.notes,
                    favorite: false,
                    created_at: now.clone(),
                    updated_at: now,
                    last_used_at: None,
                };
                save_contact(&st, &c).await?;
                seen.push(c);
                imported += 1;
            }
        }
    }
    Ok(Json(
        json!({"imported": imported, "updated": updated, "skipped": skipped}),
    ))
}

pub async fn export(State(st): State<AppState>, _a: Auth, q: Q) -> ApiResult<Response> {
    let mut contacts = inbox::all_contacts(&st).await?;
    contacts.sort_by_key(|a| a.name.to_lowercase());
    let records: Vec<ContactRecord> = contacts
        .into_iter()
        .map(|c| ContactRecord {
            name: c.name,
            company: c.company,
            fax_numbers: c
                .fax_numbers
                .into_iter()
                .map(|n| (n.label, n.number))
                .collect(),
            phone: c.phone,
            email: c.email,
            notes: c.notes,
        })
        .collect();
    match q_str(&q, "format").unwrap_or("vcf") {
        "vcf" | "vcard" => Ok(file_response(
            "text/vcard; charset=utf-8",
            contacts_io::export_vcard(&records).into_bytes(),
            Some("mecofax-contacts.vcf"),
            true,
        )),
        "csv" => Ok(file_response(
            "text/csv; charset=utf-8",
            contacts_io::export_csv(&records).into_bytes(),
            Some("mecofax-contacts.csv"),
            true,
        )),
        _ => Err(ApiError::validation(&[("format", "invalid")])),
    }
}
