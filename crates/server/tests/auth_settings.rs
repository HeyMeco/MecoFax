mod common;

use common::TestApp;
use reqwest::{Method, StatusCode};
use serde_json::json;

#[tokio::test]
async fn setup_login_logout_rate_limit() {
    let mut t = TestApp::start().await;
    let s = t.get("/auth/state").await;
    assert_eq!(s["setup_required"], true);
    // API locked until setup.
    let (st, v) = t.call(Method::GET, "/jobs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(v["error"]["code"], "setup_required");
    // require_login without password is invalid
    let (st, v) = t
        .call(
            Method::POST,
            "/auth/setup",
            Some(json!({"username": "admin", "require_login": true})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"]["details"]["fields"]["password"], "required");
    t.setup(true).await;
    assert!(t.cookie.is_some());
    // second setup → 409
    let (st, _) = t
        .call(
            Method::POST,
            "/auth/setup",
            Some(json!({"username": "x", "password": "secret123"})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let me = t.get("/auth/me").await;
    assert_eq!(me["username"], "admin");
    assert_eq!(me["role"], "admin");
    let s = t.get("/auth/state").await;
    assert_eq!(s["authenticated"], true);
    assert_eq!(s["require_login"], true);
    assert_eq!(t.get("/settings").await["general"]["language"], "de");

    // CSRF: cookie request without JSON content type or X-MecoFax header is refused.
    let r = t
        .client
        .post(t.url("/auth/logout"))
        .header("Cookie", t.cookie.clone().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    let (st, _) = t.call(Method::POST, "/auth/logout", None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert!(t.cookie.is_none());
    let (st, v) = t.call(Method::GET, "/auth/me", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(v["error"]["code"], "unauthorized");

    let (st, v) = t
        .call(
            Method::POST,
            "/auth/login",
            Some(json!({"username": "admin", "password": "nope", "remember": false})),
        )
        .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(v["error"]["code"], "invalid_credentials");
    let r = t
        .req(Method::POST, "/auth/login")
        .json(&json!({"username": "ADMIN", "password": "secret123", "remember": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let cookie = r
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        cookie.contains("HttpOnly")
            && cookie.contains("SameSite=Lax")
            && cookie.contains("Max-Age="),
        "{cookie}"
    );
    t.take_cookie(&r);
    assert_eq!(t.get("/auth/me").await["username"], "admin");

    // Profile + password change
    let me = t
        .put(
            "/auth/me",
            json!({"display_name": "Chef", "language": "en"}),
        )
        .await;
    assert_eq!(me["display_name"], "Chef");
    let (st, _) = t
        .call(
            Method::POST,
            "/auth/me/password",
            Some(json!({"current_password": "wrong", "new_password": "newpass123"})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = t
        .call(
            Method::POST,
            "/auth/me/password",
            Some(json!({"current_password": "secret123", "new_password": "newpass123"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // Rate limiting.
    let mut last = StatusCode::OK;
    for _ in 0..10 {
        last = t
            .call(
                Method::POST,
                "/auth/login",
                Some(json!({"username": "admin", "password": "bad"})),
            )
            .await
            .0;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let (st, v) = t
        .call(
            Method::POST,
            "/auth/login",
            Some(json!({"username": "admin", "password": "newpass123"})),
        )
        .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(v["error"]["code"], "too_many_attempts");
    t.shutdown().await;
}

#[tokio::test]
async fn open_mode_everyone_is_admin() {
    let mut t = TestApp::start().await;
    t.setup(false).await;
    t.cookie = None;
    let s = t.get("/auth/state").await;
    assert_eq!(s["require_login"], false);
    assert_eq!(s["authenticated"], true);
    assert_eq!(s["user"]["username"], "admin");
    // anonymous request acts as admin
    assert_eq!(t.get("/auth/me").await["role"], "admin");
    t.patch("/settings", json!({"general": {"station_name": "Open"}}))
        .await;
    // still possible to log in after setting a password
    let (st, _) = t
        .call(
            Method::POST,
            "/auth/me/password",
            Some(json!({"current_password": "", "new_password": "pw123456"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (st, _) = t
        .call(
            Method::POST,
            "/auth/login",
            Some(json!({"username": "admin", "password": "pw123456"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    // switching require_login on locks anonymous access
    t.patch("/settings", json!({"security": {"require_login": true}}))
        .await;
    let c = t.cookie.take();
    let (st, _) = t.call(Method::GET, "/jobs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    t.cookie = c;
    t.get("/jobs").await;
    t.shutdown().await;
}

#[tokio::test]
async fn tokens_users_and_roles() {
    let mut t = TestApp::with_admin().await;
    let tok = t.post("/tokens", json!({"name": "script"})).await;
    let secret = tok["token"].as_str().unwrap().to_string();
    assert!(secret.starts_with("mfx_"));
    assert_eq!(tok["prefix"], &secret[..8]);
    let list = t.get("/tokens").await;
    assert_eq!(list["total"], 1);
    assert!(list["items"][0].get("token").is_none());
    // Bearer works without cookie and without CSRF header
    let r = t
        .client
        .get(t.url("/auth/me"))
        .bearer_auth(&secret)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = t
        .client
        .post(t.url("/contacts"))
        .bearer_auth(&secret)
        .body(r#"{"name":"A"}"#)
        .header("content-type", "text/plain")
        .send()
        .await
        .unwrap();
    assert_ne!(r.status(), StatusCode::FORBIDDEN);
    let r = t
        .client
        .get(t.url("/auth/me"))
        .bearer_auth("mfx_invalid")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    // last_used_at set
    assert!(t.get("/tokens").await["items"][0]["last_used_at"].is_string());
    let (st, _) = t
        .call(
            Method::POST,
            "/tokens",
            Some(json!({"name": "old", "expires_at": "2000-01-01T00:00:00Z"})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // users
    let u = t.post("/users", json!({"username": "bob", "password": "bobpass1", "role": "user", "email": "bob@example.com"})).await;
    let uid = u["id"].as_str().unwrap().to_string();
    let (st, v) = t
        .call(
            Method::POST,
            "/users",
            Some(json!({"username": "bob", "password": "bobpass1", "role": "user"})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    let (st, _) = t
        .call(
            Method::POST,
            "/users",
            Some(json!({"username": "x", "password": "1", "role": "user"})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(t.get("/users").await["total"], 2);
    let admin_id = t.get("/auth/me").await["id"].as_str().unwrap().to_string();
    let (st, v) = t
        .call(Method::DELETE, &format!("/users/{admin_id}"), None)
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(v["error"]["code"], "last_admin");

    // as user: fax features ok, admin features forbidden
    let mut ut = TestApp {
        app: None,
        base: t.base.clone(),
        dir: tempfile::tempdir().unwrap(),
        client: t.client.clone(),
        cookie: None,
    };
    let (st, _) = ut
        .call(
            Method::POST,
            "/auth/login",
            Some(json!({"username": "bob", "password": "bobpass1"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    ut.get("/jobs").await;
    ut.get("/settings").await;
    let (st, v) = ut
        .call(
            Method::PATCH,
            "/settings",
            Some(json!({"general": {"station_name": "x"}})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(v["error"]["code"], "forbidden");
    let (st, _) = ut.call(Method::GET, "/users", None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = ut
        .call(
            Method::POST,
            "/sip/accounts",
            Some(json!({"registrar": "a", "username": "b"})),
        )
        .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // admin updates the user (role promote) and deletes it
    let u = t
        .put(
            &format!("/users/{uid}"),
            json!({"role": "admin", "display_name": "Bob"}),
        )
        .await;
    assert_eq!(u["role"], "admin");
    assert_eq!(
        t.delete(&format!("/users/{uid}")).await,
        StatusCode::NO_CONTENT
    );
    let (st, _) = ut.call(Method::GET, "/jobs", None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let tid = t.get("/tokens").await["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        t.delete(&format!("/tokens/{tid}")).await,
        StatusCode::NO_CONTENT
    );
    let r = t
        .client
        .get(t.url("/auth/me"))
        .bearer_auth(&secret)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    t.shutdown().await;
}

#[tokio::test]
async fn settings_patch_and_managed_paths() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mecofax.toml");
    std::fs::write(
        &file,
        r#"
[general]
station_name = "Managed GmbH"
[sip]
bind = "0.0.0.0:5070"
[[sip.accounts]]
name = "Config Box"
registrar = "fritz.box"
username = "621"
password = "cfgpw"
[[sip.accounts.numbers]]
number = "4930999"
"#,
    )
    .unwrap();
    let env = vec![("MECOFAX_FAX_RETRIES".to_string(), "1".to_string())];
    let mut cfg = mecofax_server::config::Config::load_from(
        &mecofax_server::config::CliOverrides {
            config: Some(file),
            ..Default::default()
        },
        &env,
    )
    .unwrap();
    let base = common::test_config(dir.path());
    cfg.listen = base.listen;
    cfg.data_dir = base.data_dir;
    cfg.simulate = true;
    cfg.simulator = base.simulator;
    cfg.forward_roots = base.forward_roots;
    let mut t = TestApp::start_cfg(dir, cfg).await;
    t.setup(true).await;

    let m = t.get("/settings/managed").await;
    let paths: Vec<String> = serde_json::from_value(m["paths"].clone()).unwrap();
    assert!(paths.contains(&"general.station_name".into()));
    assert!(paths.contains(&"sip.bind".into()));
    assert!(paths.contains(&"fax.retries".into()));
    let s = t.get("/settings").await;
    assert_eq!(s["general"]["station_name"], "Managed GmbH");
    assert_eq!(s["fax"]["retries"], 1);
    // writing a managed value → 409
    let (st, v) = t
        .call(
            Method::PATCH,
            "/settings",
            Some(json!({"general": {"station_name": "Other"}})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(v["error"]["code"], "managed_by_config");
    // echoing the same value is fine; other fields update (deep merge)
    let s = t.patch("/settings", json!({"general": {"station_name": "Managed GmbH", "company": "ACME"}, "fax": {"ecm": false}})).await;
    assert_eq!(s["general"]["company"], "ACME");
    assert_eq!(s["fax"]["ecm"], false);
    assert_eq!(s["fax"]["max_speed"], "v34_33600");
    // validation
    let (st, v) = t
        .call(
            Method::PATCH,
            "/settings",
            Some(json!({"fax": {"max_speed": "warp"}})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"]["details"]["fields"]["fax.max_speed"], "invalid");
    let (st, _) = t
        .call(
            Method::PATCH,
            "/settings",
            Some(json!({"general": {"time_zone": "Mars/Base"}})),
        )
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = t
        .call(Method::PATCH, "/settings", Some(json!({"nope": {"x": 1}})))
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    // SMTP password write-only
    let s = t
        .patch(
            "/settings",
            json!({"smtp": {"host": "mail.example.com", "password": "geheim"}}),
        )
        .await;
    assert_eq!(s["smtp"]["password_set"], true);
    assert!(s["smtp"].get("password").is_none());
    let s = t
        .patch(
            "/settings",
            json!({"smtp": {"password_set": true, "port": 465}}),
        )
        .await;
    assert_eq!(s["smtp"]["password_set"], true);
    assert_eq!(s["smtp"]["port"], 465);

    // config-defined account is managed and read-only
    let accs = t.get("/sip/accounts").await;
    let acc = &accs["items"][0];
    assert_eq!(acc["managed"], true);
    assert_eq!(acc["password_set"], true);
    let id = acc["id"].as_str().unwrap().to_string();
    let (st, v) = t
        .call(
            Method::PUT,
            &format!("/sip/accounts/{id}"),
            Some(json!({"registrar": "x", "username": "y"})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(v["error"]["code"], "managed_by_config");
    assert_eq!(
        t.delete(&format!("/sip/accounts/{id}")).await,
        StatusCode::CONFLICT
    );
    // logo
    let (st, v) = t
        .upload("/settings/cover-logo", &[("logo.png", common::png())], &[])
        .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["fax"]["cover_logo"], true);
    let (st, b, _) = t.bytes("/settings/cover-logo").await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.starts_with(b"\x89PNG"));
    assert_eq!(
        t.delete("/settings/cover-logo").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(t.get("/settings").await["fax"]["cover_logo"], false);
    t.shutdown().await;
}

#[tokio::test]
async fn sip_accounts_crud() {
    let mut t = TestApp::with_admin().await;
    let presets = t.get("/sip/presets").await;
    assert!(
        presets
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "fritzbox")
    );
    let (st, v) = t
        .call(Method::POST, "/sip/accounts", Some(json!({"name": "x"})))
        .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(v["error"]["details"]["fields"]["registrar"], "required");
    let (aid, nid) = t.add_account().await;
    let a = t.get(&format!("/sip/accounts/{aid}")).await;
    assert_eq!(a["password_set"], true);
    assert!(a.get("password").is_none());
    assert_eq!(a["numbers"][0]["label"], "Büro");
    assert_eq!(a["numbers"][0]["receive"], true);
    // PUT replaces numbers, keeps password when omitted
    let a2 = t
        .put(
            &format!("/sip/accounts/{aid}"),
            json!({"name": "Box 2", "registrar": "fritz.box", "username": "620", "t38": "initiate", "codecs": ["pcma"],
                   "numbers": [{"id": nid, "number": "4930123456", "label": "Büro", "default_send": true},
                               {"number": "4930777", "label": "Zweit", "receive": false}]}),
        )
        .await;
    assert_eq!(a2["numbers"].as_array().unwrap().len(), 2);
    assert_eq!(a2["numbers"][0]["id"], nid.as_str());
    assert_eq!(a2["password_set"], true);
    assert_eq!(a2["t38"], "initiate");
    let st = t.state().clone();
    let stored = st.accounts().await.unwrap();
    assert_eq!(stored[0].password, "pw");
    // second account taking over the default sender
    let b = t
        .post("/sip/accounts", json!({"name": "B", "registrar": "sip.example.com", "username": "u", "numbers": [{"number": "123456", "default_send": true}]}))
        .await;
    let numbers = t.get("/numbers").await;
    let arr = numbers.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    assert_eq!(arr.iter().filter(|n| n["default_send"] == true).count(), 1);
    assert!(
        arr.iter()
            .any(|n| n["account_name"] == "B" && n["default_send"] == true)
    );
    // status lists both accounts
    let s = t
        .wait_get("/sip/status", |s| s.as_array().unwrap().len() == 2)
        .await;
    assert!(
        s.as_array()
            .unwrap()
            .iter()
            .all(|x| x["registration"]["state"].is_string())
    );
    assert_eq!(
        t.delete(&format!("/sip/accounts/{}", b["id"].as_str().unwrap()))
            .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(t.delete("/sip/accounts/nope").await, StatusCode::NOT_FOUND);
    assert_eq!(t.get("/sip/accounts").await["total"], 1);
    t.shutdown().await;
}

#[tokio::test]
async fn health_spa_and_unknown_api() {
    let mut t = TestApp::start().await;
    let (st, b, _) = t.bytes("/health").await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&b).unwrap()["status"],
        "ok"
    );
    let r = t
        .client
        .get(format!("{}/inbox/123", t.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert!(
        r.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let (st, v) = t.call(Method::GET, "/does/not/exist", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(v["error"]["code"], "not_found");
    t.shutdown().await;
}
