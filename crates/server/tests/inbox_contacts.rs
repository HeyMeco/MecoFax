mod common;

use std::sync::{Arc, Mutex};

use common::TestApp;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

async fn incoming(t: &mut TestApp, caller: &str, pages: u32) -> Value {
    let before = t.get("/faxes?folder=all").await["total"].as_i64().unwrap();
    t.post(
        "/system/simulate/incoming",
        json!({"caller_number": caller, "pages": pages}),
    )
    .await;
    let v = t
        .wait_get("/faxes?folder=all", move |v| {
            v["total"].as_i64().unwrap() > before
        })
        .await;
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["caller_number"] == caller)
        .unwrap()
        .clone()
}

/// The live `fax_received` event names the call it ends, so the UI can close exactly that
/// reception (two calls can come from the same number at the same time).
#[tokio::test]
async fn fax_received_event_carries_call_id() {
    let mut t = TestApp::with_admin().await;
    t.add_account().await;
    let mut events = t.state().events.subscribe();
    let f = incoming(&mut t, "+49301234567", 1).await;
    let mut receiving_ids = std::collections::HashSet::new();
    let received = loop {
        let e = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
            .await
            .expect("event")
            .expect("recv");
        match e.name {
            "fax_receiving" => {
                receiving_ids.insert(e.data["call_id"].as_str().unwrap().to_string());
                assert!(e.data["started_at"].is_string(), "{}", e.data);
            }
            "fax_received" => break e.data,
            _ => {}
        }
    };
    assert_eq!(received["id"], f["id"]);
    let call_id = received["call_id"].as_str().expect("call_id").to_string();
    assert!(receiving_ids.contains(&call_id), "{call_id} not in {receiving_ids:?}");
    // the live entry is gone once the fax is stored
    assert!(t.state().receiving.lock().unwrap().is_empty());
}

#[tokio::test]
async fn incoming_fax_inbox_actions() {
    let mut t = TestApp::with_admin().await;
    let (_aid, nid) = t.add_account().await;
    // a contact for the caller → lookup on receipt
    t.post("/contacts", json!({"name": "Kanzlei Weber", "company": "Weber & Partner", "fax_numbers": [{"label": "Büro", "number": "030 1234567"}]}))
        .await;
    let f = incoming(&mut t, "+49301234567", 2).await;
    assert_eq!(f["status"], "ok");
    assert_eq!(f["pages"], 2);
    assert_eq!(f["read"], false);
    assert_eq!(f["number_id"], nid.as_str());
    assert_eq!(f["contact"]["name"], "Kanzlei Weber");
    let id = f["id"].as_str().unwrap().to_string();
    let list = t.get("/faxes").await;
    assert_eq!(list["unread_count"], 1);
    // files
    let (st, b, h) = t.bytes(&format!("/faxes/{id}/pdf?download=1")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"%PDF"));
    assert!(
        h["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    let (st, b, _) = t.bytes(&format!("/faxes/{id}/tiff")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"II*\0"));
    let (st, b, _) = t
        .bytes(&format!("/faxes/{id}/pages/1/preview.png?w=150"))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"\x89PNG"));
    // peek does not mark read, plain GET does
    assert_eq!(t.get(&format!("/faxes/{id}?peek=1")).await["read"], false);
    assert_eq!(t.get(&format!("/faxes/{id}")).await["read"], true);
    // PATCH
    let f = t
        .patch(
            &format!("/faxes/{id}"),
            json!({"read": false, "starred": true, "label": "Wichtig", "note": "Rückruf"}),
        )
        .await;
    assert_eq!(f["starred"], true);
    assert_eq!(f["label"], "Wichtig");
    assert_eq!(t.get("/faxes?starred=true").await["total"], 1);
    assert_eq!(t.get("/faxes?unread=true").await["total"], 1);
    assert_eq!(t.get("/faxes?q=rückruf").await["total"], 1);
    assert_eq!(t.get("/faxes?q=weber").await["total"], 1);
    assert_eq!(t.get("/faxes?q=1234567").await["total"], 1);
    assert_eq!(t.get(&format!("/faxes?number_id={nid}")).await["total"], 1);
    let f = t
        .patch(&format!("/faxes/{id}"), json!({"label": null}))
        .await;
    assert!(f["label"].is_null());
    // second fax, partial
    t.post(
        "/system/simulate/incoming",
        json!({"caller_number": "0401111111", "pages": 3, "fail": true}),
    )
    .await;
    let v = t.wait_get("/faxes?folder=all", |v| v["total"] == 2).await;
    let f2 = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["caller_number"] == "0401111111")
        .unwrap();
    assert_eq!(f2["status"], "partial");
    assert!(f2["failure"]["code"].is_string());
    let id2 = f2["id"].as_str().unwrap().to_string();
    // bulk archive
    let r = t
        .post(
            "/faxes/bulk",
            json!({"ids": [id.clone(), id2.clone()], "action": "archive"}),
        )
        .await;
    assert_eq!(r["affected"], 2);
    assert_eq!(t.get("/faxes").await["total"], 0);
    assert_eq!(t.get("/faxes?folder=archive").await["total"], 2);
    t.post(
        "/faxes/bulk",
        json!({"ids": [id.clone()], "action": "unarchive"}),
    )
    .await;
    t.post(
        "/faxes/bulk",
        json!({"ids": [id.clone()], "action": "read"}),
    )
    .await;
    assert_eq!(t.get("/faxes").await["unread_count"], 0);
    let (st, _) = t
        .call(
            Method::POST,
            "/faxes/bulk",
            Some(json!({"ids": [], "action": "explode"})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    // reply → draft addressed to caller
    let d = t.post(&format!("/faxes/{id}/reply"), json!({})).await;
    assert_eq!(d["recipients"][0]["number"], "+49301234567");
    assert_eq!(d["recipients"][0]["name"], "Kanzlei Weber");
    // delete
    t.post(
        "/faxes/bulk",
        json!({"ids": [id2.clone()], "action": "delete"}),
    )
    .await;
    assert_eq!(
        t.delete(&format!("/faxes/{id}")).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        t.delete(&format!("/faxes/{id}")).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(t.get("/faxes?folder=all").await["total"], 0);
    // journal has both receptions
    let j = t.get("/journal?direction=in").await;
    assert_eq!(j["total"], 2);
    assert_eq!(
        t.get("/journal?direction=in&result=failed").await["total"],
        1
    );
    t.shutdown().await;
}

#[tokio::test]
async fn blocked_and_anonymous_calls_are_journaled() {
    let mut t = TestApp::with_admin().await;
    t.add_account().await;
    t.patch(
        "/settings",
        json!({"receive": {"blocked_numbers": ["0301234*"], "reject_anonymous": true}}),
    )
    .await;
    t.post(
        "/system/simulate/incoming",
        json!({"caller_number": "+49301234999"}),
    )
    .await;
    t.post(
        "/system/simulate/incoming",
        json!({"caller_number": "anonymous"}),
    )
    .await;
    let j = t
        .wait_get("/journal?result=blocked", |j| j["total"] == 2)
        .await;
    let details: Vec<&str> = j["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["detail"].as_str().unwrap())
        .collect();
    assert!(
        details.contains(&"blocked_number") && details.contains(&"anonymous"),
        "{details:?}"
    );
    t.patch("/settings", json!({"receive": {"enabled": false}}))
        .await;
    t.post(
        "/system/simulate/incoming",
        json!({"caller_number": "0409999999"}),
    )
    .await;
    t.wait_get("/journal?result=rejected", |j| j["total"] == 1)
        .await;
    assert_eq!(t.get("/faxes?folder=all").await["total"], 0);
    t.shutdown().await;
}

#[tokio::test]
async fn forwarding_folder_email_webhook() {
    let mut t = TestApp::with_admin().await;
    let (_aid, nid) = t.add_account().await;
    let folder = t.mnt().join("faxes");
    // folder listing
    let folders = t.get("/forwarding/folders").await;
    assert!(
        folders
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["path"].as_str().unwrap().ends_with("faxes") && f["writable"] == true)
    );
    // invalid folder outside roots
    let (st, v) = t
        .call(
            Method::POST,
            "/forwarding",
            Some(json!({"name": "bad", "action": {"type": "folder", "path": "/etc"}})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(
        v["error"]["details"]["fields"]["action.path"],
        "outside_roots"
    );
    let rule = t
        .post(
            "/forwarding",
            json!({"name": "Archiv", "applies_to": "all", "action": {"type": "folder", "path": folder.display().to_string(),
                   "filename_template": "{date:yyyy-MM-dd}_{caller}_{pages}p", "format": "both", "create_subdirs": "{date:yyyy}"}}),
        )
        .await;
    let rid = rule["id"].as_str().unwrap().to_string();
    assert_eq!(rule["action"]["type"], "folder");
    assert_eq!(rule["enabled"], true);

    // webhook receiver
    let got: Arc<Mutex<Vec<Value>>> = Arc::default();
    let got2 = got.clone();
    let app = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |body: axum::Json<Value>| {
            let got = got2.clone();
            async move {
                got.lock().unwrap().push(body.0);
                "ok"
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook = format!("http://{}/hook", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let wh = t
        .post(
            "/forwarding",
            json!({"name": "Hook", "applies_to": "numbers", "number_ids": [nid], "action": {"type": "webhook", "url": hook, "include_document": "base64", "headers": {"X-Key": "k"}}, "mark_read": true}),
        )
        .await;
    // email via fake SMTP
    let (port, mut mails) = mecofax_server::mail::fake_smtp::start().await;
    t.patch("/settings", json!({"smtp": {"host": "127.0.0.1", "port": port, "security": "none", "from": "MecoFax <fax@example.com>"}})).await;
    t.post("/forwarding", json!({"name": "Mail", "action": {"type": "email", "to": ["office@example.com"], "attach": "pdf", "include_preview": true}}))
        .await;
    assert_eq!(t.get("/forwarding").await["total"], 3);

    let f = incoming(&mut t, "+49301234567", 1).await;
    let id = f["id"].as_str().unwrap().to_string();
    let f = t
        .wait_get(&format!("/faxes/{id}?peek=1"), |f| {
            let fw = f["forwarding"].as_array().unwrap();
            fw.len() == 3 && fw.iter().all(|s| s["status"] != "pending")
        })
        .await;
    for s in f["forwarding"].as_array().unwrap() {
        assert_eq!(s["status"], "ok", "{s}");
    }
    assert_eq!(f["read"], true, "mark_read rule");
    // files written into a year subdirectory, both formats
    let year = jiff::Timestamp::now().strftime("%Y").to_string();
    let files: Vec<String> = std::fs::read_dir(folder.join(&year))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(
        files.iter().any(|f| f.ends_with("_+49301234567_1p.pdf")),
        "{files:?}"
    );
    assert!(files.iter().any(|f| f.ends_with(".tiff")));
    // webhook payload
    let hooks = got.lock().unwrap().clone();
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0]["event"], "fax_received");
    assert_eq!(hooks[0]["fax"]["id"], id.as_str());
    assert!(
        hooks[0]["document"]["content_base64"]
            .as_str()
            .unwrap()
            .len()
            > 10
    );
    // email
    let m = tokio::time::timeout(std::time::Duration::from_secs(5), mails.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m.to, vec!["office@example.com".to_string()]);
    assert!(m.data.contains("multipart/mixed"));
    assert!(m.data.contains(".pdf"));

    // manual run never overwrites: adds suffix
    let r = t
        .post(&format!("/faxes/{id}/forward"), json!({"rule_id": rid}))
        .await;
    assert_eq!(r["ok"], true, "{r}");
    let n = std::fs::read_dir(folder.join(&year)).unwrap().count();
    assert_eq!(n, 4);
    // ad-hoc email
    let r = t
        .post(
            &format!("/faxes/{id}/forward"),
            json!({"email": "boss@example.com"}),
        )
        .await;
    assert_eq!(r["ok"], true, "{r}");
    // test run with sample fax
    let r = t.post(&format!("/forwarding/{rid}/test"), json!({})).await;
    assert_eq!(r["ok"], true, "{r}");
    // rule update / delete + delete_after_forward
    let mut r2 = t.get(&format!("/forwarding/{rid}")).await;
    r2["delete_after_forward"] = json!(true);
    r2["action"]["format"] = json!("pdf");
    t.put(&format!("/forwarding/{rid}"), r2).await;
    assert_eq!(
        t.delete(&format!("/forwarding/{}", wh["id"].as_str().unwrap()))
            .await,
        StatusCode::NO_CONTENT
    );
    t.post(
        "/system/simulate/incoming",
        json!({"caller_number": "0307777771", "pages": 1}),
    )
    .await;
    t.wait_get("/journal?direction=in", |j| j["total"] == 2)
        .await;
    let folder2 = folder.join(&year);
    for _ in 0..100 {
        if std::fs::read_dir(&folder2).unwrap().count() == 7 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        std::fs::read_dir(&folder2).unwrap().count(),
        7,
        "4 + 2 (test run) + 1 pdf"
    );
    t.wait_get("/faxes?folder=all", |v| v["total"] == 1).await;

    // failing webhook is reported as failed
    t.post(
        "/forwarding",
        json!({"name": "Dead", "action": {"type": "webhook", "url": "http://127.0.0.1:9/x"}}),
    )
    .await;
    let mut rules = t.get("/forwarding").await;
    for r in rules["items"].as_array_mut().unwrap() {
        if r["name"] == "Archiv" {
            r["delete_after_forward"] = json!(false);
            t.put(
                &format!("/forwarding/{}", r["id"].as_str().unwrap()),
                r.clone(),
            )
            .await;
        }
    }
    let f = incoming(&mut t, "0307777772", 1).await;
    let id3 = f["id"].as_str().unwrap().to_string();
    let f = t
        .wait_get(&format!("/faxes/{id3}?peek=1"), |f| {
            let fw = f["forwarding"].as_array().unwrap();
            !fw.is_empty() && fw.iter().all(|s| s["status"] != "pending")
        })
        .await;
    let dead = f["forwarding"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["rule_name"] == "Dead")
        .unwrap()
        .clone();
    assert_eq!(dead["status"], "failed");
    t.shutdown().await;
}

#[tokio::test]
async fn contacts_crud_import_export_lookup() {
    let mut t = TestApp::with_admin().await;
    let (st, v) = t
        .call(
            Method::POST,
            "/contacts",
            Some(json!({"fax_numbers": [{"number": "x"}]})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"]["details"]["fields"]["name"].is_string());
    let c = t
        .post("/contacts", json!({"name": "Zahnarzt Müller", "company": "Praxis", "fax_numbers": [{"label": "Praxis", "number": "+49 89 1234567"}], "email": "praxis@example.com"}))
        .await;
    let cid = c["id"].as_str().unwrap().to_string();
    t.post("/contacts", json!({"name": "Anwalt", "favorite": true, "fax_numbers": [{"label": "", "number": "040 555666"}]})).await;
    let l = t.get("/contacts").await;
    assert_eq!(l["total"], 2);
    assert_eq!(l["items"][0]["name"], "Anwalt", "favorites first");
    assert_eq!(t.get("/contacts?q=müller").await["total"], 1);
    assert_eq!(t.get("/contacts?favorite=true").await["total"], 1);
    let lk = t.get("/contacts/lookup?number=0891234567").await;
    assert_eq!(lk["contact"]["id"], cid.as_str());
    assert!(t.get("/contacts/lookup?number=0899999999").await["contact"].is_null());
    let s = t.get("/contacts/search?q=zahn").await;
    assert_eq!(s.as_array().unwrap().len(), 1);
    assert_eq!(s[0]["number"], "+49 89 1234567");
    assert_eq!(s[0]["contact_id"], cid.as_str());
    let mut c2 = c.clone();
    c2["notes"] = json!("Montags zu");
    let c2 = t.put(&format!("/contacts/{cid}"), c2).await;
    assert_eq!(c2["notes"], "Montags zu");
    assert_eq!(c2["created_at"], c["created_at"]);

    // vCard import
    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Firma Schulz\r\nORG:Schulz GmbH\r\nTEL;TYPE=WORK,FAX:+49 30 7777777\r\nTEL;TYPE=WORK:+49 30 7777770\r\nEMAIL:info@schulz.de\r\nEND:VCARD\r\nBEGIN:VCARD\r\nVERSION:4.0\r\nFN:Zahnarzt Müller\r\nTEL;TYPE=\"fax,home\":+49 89 1234999\r\nEND:VCARD\r\n";
    let (st, r) = t
        .upload(
            "/contacts/import",
            &[("c.vcf", vcf.as_bytes().to_vec())],
            &[("mode", "merge")],
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["imported"], 1);
    assert_eq!(r["updated"], 1);
    let m = t.get(&format!("/contacts/{cid}")).await;
    assert_eq!(m["fax_numbers"].as_array().unwrap().len(), 2);
    // CSV (German headers, semicolon)
    let csv = "Name;Firma;Fax;Telefon;E-Mail;Notiz\nHerr Klein;Klein KG;0221 123456;0221 1;k@klein.de;VIP\n";
    let (_, r) = t
        .upload(
            "/contacts/import",
            &[("c.csv", csv.as_bytes().to_vec())],
            &[],
        )
        .await;
    assert_eq!(r["imported"], 1, "{r}");
    // FRITZ!Box XML
    let xml = r#"<?xml version="1.0" encoding="utf-8"?><phonebooks><phonebook name="Telefonbuch"><contact><category>0</category><person><realName>Steuerbüro Lang</realName></person><telephony nid="2"><number type="fax_work" prio="0" id="0">0711 998877</number><number type="work" prio="1" id="1">0711 998870</number></telephony><services><email classifier="work">lang@example.com</email></services></contact></phonebook></phonebooks>"#;
    let (_, r) = t
        .upload(
            "/contacts/import",
            &[("fb.xml", xml.as_bytes().to_vec())],
            &[],
        )
        .await;
    assert_eq!(r["imported"], 1, "{r}");
    let lang = t.get("/contacts?q=lang").await;
    assert_eq!(lang["items"][0]["fax_numbers"][0]["number"], "0711 998877");
    assert_eq!(lang["items"][0]["email"], "lang@example.com");
    assert_eq!(t.get("/contacts").await["total"], 5);
    // re-import is idempotent
    let (_, r) = t
        .upload(
            "/contacts/import",
            &[("fb.xml", xml.as_bytes().to_vec())],
            &[],
        )
        .await;
    assert_eq!(r["imported"], 0);
    assert_eq!(r["skipped"], 1);
    // unsupported
    let (st, _) = t
        .upload("/contacts/import", &[("x.bin", vec![0, 0, 1])], &[])
        .await;
    assert_eq!(st, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // export
    let (st, b, h) = t.bytes("/contacts/export?format=csv").await;
    assert_eq!(st, StatusCode::OK);
    assert!(h["content-type"].to_str().unwrap().starts_with("text/csv"));
    let text = String::from_utf8(b).unwrap();
    assert!(text.contains("Steuerbüro Lang"));
    let (st, b, _) = t.bytes("/contacts/export?format=vcf").await;
    assert_eq!(st, StatusCode::OK);
    let vcf = String::from_utf8(b).unwrap();
    assert_eq!(vcf.matches("BEGIN:VCARD").count(), 5);
    // replace mode with the exported file
    let (_, r) = t
        .upload(
            "/contacts/import",
            &[("all.vcf", vcf.into_bytes())],
            &[("mode", "replace")],
        )
        .await;
    assert_eq!(r["imported"], 5, "{r}");
    assert_eq!(t.get("/contacts").await["total"], 5);
    let any = t.get("/contacts").await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        t.delete(&format!("/contacts/{any}")).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(t.get("/contacts").await["total"], 4);
    t.shutdown().await;
}

#[tokio::test]
async fn system_endpoints() {
    let mut t = TestApp::with_admin().await;
    let (aid, _) = t.add_account().await;
    let s = t.get("/system").await;
    assert_eq!(s["version"], env!("CARGO_PKG_VERSION"));
    assert!(s["db_size_bytes"].as_u64().unwrap() > 0);
    t.state().logs.push(mecofax_server::logs::LogLine {
        at: mecofax_server::util::now_str(),
        level: "warn".into(),
        target: "test".into(),
        message: "hello log".into(),
        level_num: 4,
    });
    let logs = t.get("/system/logs?level=warn&limit=50").await;
    assert!(
        logs.as_array()
            .unwrap()
            .iter()
            .any(|l| l["message"] == "hello log")
    );
    let logs = t.get("/system/logs?level=error").await;
    assert!(logs.as_array().unwrap().is_empty());
    let r = t
        .post(
            "/system/test-call",
            json!({"account_id": aid, "number": "0301234567"}),
        )
        .await;
    assert_eq!(r["ok"], true, "{r}");
    let r = t
        .post(
            "/system/test-call",
            json!({"account_id": aid, "number": "0301234666"}),
        )
        .await;
    assert_eq!(r["ok"], false, "{r}");
    let d = t.get("/dashboard").await;
    assert_eq!(d["registrations"][0]["registration"]["state"], "registered");
    t.shutdown().await;
}
