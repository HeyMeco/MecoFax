mod common;

use std::time::Duration;

use common::{TestApp, png};
use futures::StreamExt;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

async fn draft_with_pages(t: &mut TestApp, number: &str) -> String {
    let d = t.post("/drafts", json!({"subject": "Angebot"})).await;
    let id = d["id"].as_str().unwrap().to_string();
    let (st, d) = t
        .upload(
            &format!("/drafts/{id}/uploads"),
            &[("scan.png", png()), ("brief.txt", b"Hallo\nWelt".to_vec())],
            &[],
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{d}");
    assert_eq!(d["items"].as_array().unwrap().len(), 2);
    let mut d = d;
    d["recipients"] = json!([{"number": number, "name": "Kunde", "company": "ACME"}]);
    t.put(&format!("/drafts/{id}"), d).await;
    id
}

#[tokio::test]
async fn uploads_drafts_render_send_with_sse() {
    let mut t = TestApp::with_admin().await;
    t.add_account().await;
    // uploads
    let (st, ups) = t
        .upload(
            "/uploads",
            &[("a.png", png()), ("b.txt", b"text".to_vec())],
            &[],
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{ups}");
    assert_eq!(ups[0]["kind"], "image");
    assert_eq!(ups[1]["kind"], "text");
    assert_eq!(ups[0]["source_pages"], 1);
    let uid = ups[0]["id"].as_str().unwrap();
    assert_eq!(t.get(&format!("/uploads/{uid}")).await["filename"], "a.png");
    let (st, b, h) = t.bytes(&format!("/uploads/{uid}/pages/0/preview.png?w=120&resolution=standard&dither=ordered&threshold=100&rotation=90")).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["content-type"], "image/png");
    assert!(b.starts_with(b"\x89PNG"));
    let (st, _, _) = t
        .bytes(&format!("/uploads/{uid}/pages/5/preview.png"))
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _, _) = t
        .bytes(&format!("/uploads/{uid}/pages/0/preview.png?rotation=45"))
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, b, _) = t.bytes(&format!("/uploads/{uid}/original")).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b, png());
    let (st, v) = t
        .upload("/uploads", &[("x.bin", vec![0, 1, 2, 0, 255])], &[])
        .await;
    assert_eq!(st, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(v["error"]["code"], "unsupported_file");
    let (st, v) = t
        .upload(
            "/uploads",
            &[("e.pdf", b"%PDF-1.4 /Encrypt /Type /Page".to_vec())],
            &[],
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"]["code"], "encrypted_document");

    // drafts
    let id = draft_with_pages(&mut t, "+49 30 5551234").await;
    let mut d = t.get(&format!("/drafts/{id}")).await;
    d["cover"] = json!({"enabled": true, "message": "Bitte prüfen"});
    d["items"][1]["rotation"] = json!("180");
    let d = t.put(&format!("/drafts/{id}"), d).await;
    assert_eq!(d["items"][1]["rotation"], "180");
    assert_eq!(t.get("/drafts").await["total"], 1);
    let r = t.get(&format!("/drafts/{id}/render")).await;
    assert_eq!(r["page_count"], 3);
    assert_eq!(r["pages"][0]["kind"], "cover");
    assert_eq!(r["pages"][1]["kind"], "page");
    assert_eq!(r["pages"][1]["item_index"], 0);
    let url = r["pages"][2]["preview_url"]
        .as_str()
        .unwrap()
        .trim_start_matches("/api/v1")
        .to_string();
    let (st, b, _) = t.bytes(&format!("{url}?w=200")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"\x89PNG"));
    let (st, b, _) = t.bytes(&format!("/drafts/{id}/pdf")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"%PDF"));
    // invalid draft content
    let (st, v) = t
        .call(
            Method::PUT,
            &format!("/drafts/{id}"),
            Some(json!({"items": [{"upload_id": "nope", "source_page": 0}]})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // SSE: subscribe before sending
    let resp = t.req(Method::GET, "/events").send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(
        resp.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let mut stream = resp.bytes_stream();

    let sent = t.post(&format!("/drafts/{id}/send"), json!({})).await;
    let job = &sent["jobs"][0];
    let jid = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["pages"], 3);
    assert_eq!(job["recipient"]["name"], "Kunde");
    // draft is gone
    let (st, _) = t.call(Method::GET, &format!("/drafts/{id}"), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let mut buf = String::new();
    let mut saw_progress = false;
    let mut saw_sent = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !saw_sent && tokio::time::Instant::now() < deadline {
        let Ok(Some(Ok(chunk))) = tokio::time::timeout(Duration::from_secs(5), stream.next()).await
        else {
            break;
        };
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buf.find("\n\n") {
            let ev: String = buf[..pos].to_string();
            buf.drain(..pos + 2);
            let name = ev
                .lines()
                .find_map(|l| l.strip_prefix("event: "))
                .unwrap_or("");
            let data = ev
                .lines()
                .find_map(|l| l.strip_prefix("data: "))
                .unwrap_or("null");
            let v: Value = serde_json::from_str(data).unwrap_or(Value::Null);
            if name == "job_progress"
                && v["job_id"] == jid.as_str()
                && v["progress"]["phase"] == "transferring"
            {
                saw_progress = true;
            }
            if name == "job" && v["id"] == jid.as_str() && v["status"] == "sent" {
                saw_sent = true;
            }
        }
    }
    assert!(saw_progress, "no transferring progress event");
    assert!(saw_sent, "no job sent event");
    let j = t.wait_job_status(&jid, "sent").await;
    assert_eq!(j["pages_sent"], 3);
    assert_eq!(j["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(j["attempts"][0]["result"], "success");
    assert!(j["attempts"][0]["info"]["remote_id"].is_string());
    assert!(j["completed_at"].is_string());
    assert!(j.get("source").is_none());
    let (st, b, _) = t.bytes(&format!("/jobs/{jid}/pdf")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"%PDF"));
    let (st, b, _) = t.bytes(&format!("/jobs/{jid}/report.pdf")).await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"%PDF"));
    let (st, b, _) = t
        .bytes(&format!("/jobs/{jid}/pages/0/preview.png?w=100"))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"\x89PNG"));
    // list filters & search
    assert_eq!(t.get("/jobs?status=sent").await["total"], 1);
    assert_eq!(t.get("/jobs?status=queued,sending").await["total"], 0);
    assert_eq!(t.get("/jobs?q=kunde").await["total"], 1);
    assert_eq!(t.get("/jobs?q=5551234").await["total"], 1);
    assert_eq!(t.get("/jobs?q=angebot").await["total"], 1);
    assert_eq!(t.get("/jobs?q=nothing").await["total"], 0);
    assert_eq!(
        t.get("/jobs?from=2000-01-01&to=2100-01-01").await["total"],
        1
    );
    let (st, _) = t.call(Method::GET, "/jobs?status=bogus", None).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    // resend → new draft with same pages
    let d = t.post(&format!("/jobs/{jid}/resend"), json!({})).await;
    assert_eq!(d["items"].as_array().unwrap().len(), 2);
    assert_eq!(d["recipients"][0]["number"], "+49 30 5551234");
    // journal has the outgoing entry
    let jr = t.get("/journal?direction=out").await;
    assert_eq!(jr["total"], 1);
    assert_eq!(jr["items"][0]["result"], "ok");
    assert_eq!(jr["items"][0]["job_id"], jid.as_str());
    let (st, csv, _) = t.bytes("/journal/export.csv").await;
    assert_eq!(st, StatusCode::OK);
    assert!(String::from_utf8_lossy(&csv).starts_with("at,direction"));
    // dashboard
    let dash = t.get("/dashboard").await;
    assert_eq!(dash["sent_today"], 1);
    assert_eq!(dash["recent_jobs"].as_array().unwrap().len(), 1);
    assert_eq!(dash["stats_30d"].as_array().unwrap().len(), 30);
    // delete finished job
    assert_eq!(
        t.delete(&format!("/jobs/{jid}")).await,
        StatusCode::NO_CONTENT
    );
    t.shutdown().await;
}

#[tokio::test]
async fn send_validation_and_no_account() {
    let mut t = TestApp::with_admin().await;
    let d = t
        .post("/drafts", json!({"recipients": [{"number": "abc"}]}))
        .await;
    let id = d["id"].as_str().unwrap();
    let (st, v) = t
        .call(Method::POST, &format!("/drafts/{id}/send"), None)
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        v["error"]["details"]["fields"]["recipients.0.number"],
        "invalid_number"
    );
    assert_eq!(v["error"]["details"]["fields"]["items"], "required");
    // No SIP account → attempt fails with not_registered, retried later.
    let d = t.post("/drafts", json!({"recipients": [{"number": "0301234"}], "cover": {"enabled": true, "message": "x"}})).await;
    let v = t
        .post(
            &format!("/drafts/{}/send", d["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    let jid = v["jobs"][0]["id"].as_str().unwrap().to_string();
    let j = t.wait_job_status(&jid, "retry_wait").await;
    assert_eq!(j["attempts"][0]["result"], "not_registered");
    assert!(j["next_attempt_at"].is_string());
    t.shutdown().await;
}

#[tokio::test]
async fn busy_retry_cancel_and_manual_retry() {
    let mut t = TestApp::with_admin().await;
    t.add_account().await;
    t.patch(
        "/settings",
        json!({"fax": {"retries": 1, "retry_interval_minutes": 1}}),
    )
    .await;
    // "...666" → busy in the simulator
    let id = draft_with_pages(&mut t, "0301234666").await;
    let v = t.post(&format!("/drafts/{id}/send"), json!({})).await;
    let jid = v["jobs"][0]["id"].as_str().unwrap().to_string();
    let j = t.wait_job_status(&jid, "retry_wait").await;
    assert_eq!(j["attempts"][0]["result"], "busy");
    // cancel while waiting
    let j = t.post(&format!("/jobs/{jid}/cancel"), json!({})).await;
    assert_eq!(j["status"], "cancelled");
    let (st, _) = t
        .call(Method::POST, &format!("/jobs/{jid}/cancel"), None)
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    // manual retry → busy again → retry_wait (retry budget restarts)
    let j = t.post(&format!("/jobs/{jid}/retry"), json!({})).await;
    assert_eq!(j["status"], "queued");
    let j = t.wait_job_status(&jid, "retry_wait").await;
    assert_eq!(j["attempts"].as_array().unwrap().len(), 2);
    // make it due now: the second automatic attempt is the last → failed
    {
        let st = t.state().clone();
        let mut job = mecofax_server::jobs::load_job(&st, &jid)
            .await
            .unwrap()
            .unwrap();
        job.next_attempt_at = Some("2000-01-01T00:00:00Z".into());
        mecofax_server::jobs::save_job(&st, &job).await.unwrap();
        st.jobs.wake.notify_one();
    }
    let j = t.wait_job_status(&jid, "failed").await;
    assert_eq!(j["attempts"].as_array().unwrap().len(), 3);
    let (st, _) = t.call(Method::DELETE, &format!("/jobs/{jid}"), None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // rejected 404 is not retried
    let id = draft_with_pages(&mut t, "0301234999").await;
    let v = t.post(&format!("/drafts/{id}/send"), json!({})).await;
    let jid = v["jobs"][0]["id"].as_str().unwrap().to_string();
    let j = t.wait_job_status(&jid, "failed").await;
    assert_eq!(j["attempts"][0]["result"], "rejected");
    assert_eq!(j["attempts"][0]["detail"]["sip_code"], 404);
    // fax error mid-transfer
    let id = draft_with_pages(&mut t, "0301234888").await;
    t.patch("/settings", json!({"fax": {"retry_on": ["busy"]}}))
        .await;
    let v = t.post(&format!("/drafts/{id}/send"), json!({})).await;
    let jid = v["jobs"][0]["id"].as_str().unwrap().to_string();
    let j = t.wait_job_status(&jid, "failed").await;
    assert_eq!(j["attempts"][0]["result"], "fax_error");
    assert_eq!(j["attempts"][0]["detail"]["fax_error"], "no_response");
    assert_eq!(t.get("/journal?result=failed").await["total"], 5);
    t.shutdown().await;
}

#[tokio::test]
async fn cancel_while_sending_and_scheduled_jobs() {
    let mut t = TestApp::start_with(|c| c.simulator.seconds_per_page = 1.0).await;
    t.setup(true).await;
    t.add_account().await;
    let id = draft_with_pages(&mut t, "0301234567").await;
    let v = t.post(&format!("/drafts/{id}/send"), json!({})).await;
    let jid = v["jobs"][0]["id"].as_str().unwrap().to_string();
    let j = t.wait_job_status(&jid, "sending").await;
    assert!(j["progress"].is_object());
    let j = t.post(&format!("/jobs/{jid}/cancel"), json!({})).await;
    assert_eq!(j["status"], "cancelled");
    let j = t
        .wait_get(&format!("/jobs/{jid}"), |j| {
            j["attempts"][0]["result"].is_string()
        })
        .await;
    assert_eq!(j["attempts"][0]["result"], "cancelled");
    assert_eq!(j["status"], "cancelled");

    // scheduled in the future stays scheduled; cancel works
    let d = t.post("/drafts", json!({"recipients": [{"number": "0301111111"}], "cover": {"enabled": true}, "schedule_at": "2099-01-01T10:00:00Z"})).await;
    let v = t
        .post(
            &format!("/drafts/{}/send", d["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    let sj = v["jobs"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(v["jobs"][0]["status"], "scheduled");
    assert_eq!(v["jobs"][0]["scheduled_at"], "2099-01-01T10:00:00Z");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(t.get(&format!("/jobs/{sj}")).await["status"], "scheduled");
    let (st, _) = t.call(Method::DELETE, &format!("/jobs/{sj}"), None).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(
        t.post(&format!("/jobs/{sj}/cancel"), json!({})).await["status"],
        "cancelled"
    );

    // scheduled a moment from now is promoted and sent
    let soon =
        mecofax_server::util::fmt_ts(jiff::Timestamp::now() + jiff::SignedDuration::from_secs(2));
    t.patch("/settings", json!({"fax": {"max_concurrent_sends": 2}}))
        .await;
    let d = t.post("/drafts", json!({"recipients": [{"number": "0302222222"}], "cover": {"enabled": true}, "schedule_at": soon})).await;
    let v = t
        .post(
            &format!("/drafts/{}/send", d["id"].as_str().unwrap()),
            json!({}),
        )
        .await;
    let sj = v["jobs"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(v["jobs"][0]["status"], "scheduled");
    t.wait_job_status(&sj, "sent").await;
    t.shutdown().await;
}

#[tokio::test]
async fn simple_send_multipart_and_json() {
    let mut t = TestApp::with_admin().await;
    t.add_account().await;
    let (st, v) = t
        .upload(
            "/send",
            &[("a.png", png())],
            &[
                ("to", "0301234567"),
                ("to", "0307654321"),
                ("subject", "API"),
                ("cover", "true"),
            ],
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0]["pages"], 2);
    let b64 = mecofax_server::util::b64(b"Hello fax");
    let v = t.post("/send", json!({"to": ["+4930999123"], "files": [{"filename": "a.txt", "content_base64": b64}], "resolution": "standard"})).await;
    let jid = v["jobs"][0]["id"].as_str().unwrap().to_string();
    t.wait_job_status(&jid, "sent").await;
    // Plain text instead of a file, and text ahead of an attachment.
    let v = t.post("/send", json!({"to": "0301234567", "text": "Hallo,\nbitte zurückrufen."})).await;
    assert_eq!(v["jobs"][0]["pages"], 1, "{v}");
    let v = t.post("/send", json!({"to": "0301234567", "text": "Anbei:", "files": [{"filename": "a.png", "content_base64": mecofax_server::util::b64(&png())}]})).await;
    assert_eq!(v["jobs"][0]["pages"], 2, "{v}");
    let (st, _) = t
        .call(Method::POST, "/send", Some(json!({"to": ["0301234567"], "text": "  \n "})))
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = t
        .call(Method::POST, "/send", Some(json!({"to": [], "files": []})))
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    t.shutdown().await;
}

#[tokio::test]
async fn restart_recovers_sending_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = common::test_config(dir.path());
    let mut t = TestApp::start_cfg(dir, cfg.clone()).await;
    t.setup(true).await;
    t.add_account().await;
    let id = draft_with_pages(&mut t, "0301234567").await;
    t.post(&format!("/drafts/{id}/send"), json!({})).await;
    let st = t.state().clone();
    // Simulate a crash mid-send: mark a job as sending with an open attempt.
    let rows = st.db.query("SELECT id FROM jobs", vec![]).await.unwrap();
    let jid = rows[0].text(0);
    t.wait_job_status(&jid, "sent").await;
    let mut job = mecofax_server::jobs::load_job(&st, &jid)
        .await
        .unwrap()
        .unwrap();
    job.status = "sending".into();
    job.attempts[0].ended_at = None;
    job.attempts[0].result = None;
    mecofax_server::jobs::save_job(&st, &job).await.unwrap();
    let cookie = t.cookie.clone();
    t.shutdown().await;
    drop(st);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let TestApp { dir, .. } = t;
    let mut t2 = TestApp::start_cfg(dir, cfg).await;
    t2.cookie = cookie;
    let j = t2.wait_job_status(&jid, "sent").await;
    assert_eq!(j["attempts"][0]["result"], "hung_up");
    assert_eq!(j["attempts"].as_array().unwrap().len(), 2);
    t2.shutdown().await;
}
