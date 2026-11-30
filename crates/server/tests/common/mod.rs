//! Test harness: runs the server on an ephemeral port with a temp data dir, the
//! simulated telephony backend and the simple test renderer.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mecofax_server::config::{Config, SimulatorConfig};
use mecofax_server::render::SimpleRenderer;
use mecofax_server::{RunningApp, StartOptions};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

pub struct TestApp {
    pub app: Option<RunningApp>,
    pub base: String,
    pub dir: tempfile::TempDir,
    pub client: reqwest::Client,
    pub cookie: Option<String>,
}

pub fn fast_sim() -> SimulatorConfig {
    SimulatorConfig {
        incoming_interval_secs: 0,
        success_rate: 1.0,
        seconds_per_page: 0.05,
        register_delay_ms: 20,
        phase_secs: 0.05,
    }
}

pub fn test_config(dir: &std::path::Path) -> Config {
    let mnt = dir.join("mnt");
    std::fs::create_dir_all(mnt.join("faxes")).unwrap();
    Config {
        listen: "127.0.0.1:0".parse().unwrap(),
        data_dir: dir.join("data"),
        simulate: true,
        simulator: fast_sim(),
        forward_roots: vec![mnt],
        ..Default::default()
    }
}

impl TestApp {
    pub async fn start() -> TestApp {
        Self::start_with(|_| {}).await
    }

    pub async fn start_with(f: impl FnOnce(&mut Config)) -> TestApp {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = test_config(dir.path());
        f(&mut cfg);
        Self::start_cfg(dir, cfg).await
    }

    pub async fn start_cfg(dir: tempfile::TempDir, cfg: Config) -> TestApp {
        let app = mecofax_server::start(
            cfg,
            StartOptions {
                renderer: Some(Arc::new(SimpleRenderer)),
                forward_backoff: Some(vec![Duration::from_millis(10), Duration::from_millis(20)]),
                ..Default::default()
            },
        )
        .await
        .expect("start app");
        let base = format!("http://{}", app.addr);
        TestApp {
            app: Some(app),
            base,
            dir,
            client: reqwest::Client::new(),
            cookie: None,
        }
    }

    /// Start and complete setup as admin/secret123 (require_login = true), logged in.
    pub async fn with_admin() -> TestApp {
        let mut t = Self::start().await;
        t.setup(true).await;
        t
    }

    pub async fn setup(&mut self, require_login: bool) {
        let r = self
            .call(Method::POST, "/auth/setup", Some(json!({"username": "admin", "password": "secret123", "require_login": require_login, "language": "de"})))
            .await;
        assert_eq!(r.0, StatusCode::OK, "{}", r.1);
    }

    pub fn state(&self) -> &mecofax_server::state::AppState {
        &self.app.as_ref().unwrap().state
    }

    pub fn mnt(&self) -> PathBuf {
        self.dir.path().join("mnt")
    }

    pub fn url(&self, path: &str) -> String {
        if path.starts_with("/health") {
            format!("{}{path}", self.base)
        } else {
            format!("{}/api/v1{path}", self.base)
        }
    }

    pub fn req(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut b = self
            .client
            .request(method, self.url(path))
            .header("X-MecoFax", "1");
        if let Some(c) = &self.cookie {
            b = b.header("Cookie", c.clone());
        }
        b
    }

    /// JSON request; stores a session cookie from the response.
    pub async fn call(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut b = self.req(method, path);
        if let Some(body) = body {
            b = b.json(&body);
        }
        let resp = b.send().await.unwrap();
        self.take_cookie(&resp);
        let status = resp.status();
        let text = resp.text().await.unwrap();
        let v = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        (status, v)
    }

    pub fn take_cookie(&mut self, resp: &reqwest::Response) {
        for v in resp.headers().get_all("set-cookie") {
            let s = v.to_str().unwrap();
            let kv = s.split(';').next().unwrap().to_string();
            if kv.ends_with('=') {
                self.cookie = None;
            } else {
                self.cookie = Some(kv);
            }
        }
    }

    pub async fn get(&mut self, path: &str) -> Value {
        let (s, v) = self.call(Method::GET, path, None).await;
        assert!(s.is_success(), "GET {path}: {s} {v}");
        v
    }
    pub async fn post(&mut self, path: &str, body: Value) -> Value {
        let (s, v) = self.call(Method::POST, path, Some(body)).await;
        assert!(s.is_success(), "POST {path}: {s} {v}");
        v
    }
    pub async fn put(&mut self, path: &str, body: Value) -> Value {
        let (s, v) = self.call(Method::PUT, path, Some(body)).await;
        assert!(s.is_success(), "PUT {path}: {s} {v}");
        v
    }
    pub async fn patch(&mut self, path: &str, body: Value) -> Value {
        let (s, v) = self.call(Method::PATCH, path, Some(body)).await;
        assert!(s.is_success(), "PATCH {path}: {s} {v}");
        v
    }
    pub async fn delete(&mut self, path: &str) -> StatusCode {
        self.call(Method::DELETE, path, None).await.0
    }

    pub async fn bytes(&self, path: &str) -> (StatusCode, Vec<u8>, reqwest::header::HeaderMap) {
        let r = self.req(Method::GET, path).send().await.unwrap();
        let s = r.status();
        let h = r.headers().clone();
        (s, r.bytes().await.unwrap().to_vec(), h)
    }

    /// Multipart upload of files to `path`.
    pub async fn upload(
        &self,
        path: &str,
        files: &[(&str, Vec<u8>)],
        fields: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        let mut form = reqwest::multipart::Form::new();
        for (name, data) in files {
            form = form.part(
                "file",
                reqwest::multipart::Part::bytes(data.clone()).file_name(name.to_string()),
            );
        }
        for (k, v) in fields {
            form = form.text(k.to_string(), v.to_string());
        }
        let r = self
            .req(Method::POST, path)
            .multipart(form)
            .send()
            .await
            .unwrap();
        let s = r.status();
        let text = r.text().await.unwrap();
        (
            s,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// Create a SIP account with one sending/receiving number; waits until registered.
    pub async fn add_account(&mut self) -> (String, String) {
        let a = self
            .post(
                "/sip/accounts",
                json!({"name": "Box", "registrar": "fritz.box", "username": "620", "password": "pw",
                       "numbers": [{"number": "4930123456", "label": "Büro", "default_send": true}]}),
            )
            .await;
        let id = a["id"].as_str().unwrap().to_string();
        let nid = a["numbers"][0]["id"].as_str().unwrap().to_string();
        let id2 = id.clone();
        self.wait_get("/sip/status", move |s| {
            s.as_array().unwrap().iter().any(|x| {
                x["account_id"] == id2.as_str() && x["registration"]["state"] == "registered"
            })
        })
        .await;
        (id, nid)
    }

    /// Poll `GET path` until `pred` holds (max 10 s); returns the last value.
    pub async fn wait_get(&mut self, path: &str, pred: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..200 {
            let v = self.get(path).await;
            if pred(&v) {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let v = self.get(path).await;
        panic!("timeout waiting on {path}: {v}");
    }

    pub async fn wait_job_status(&mut self, id: &str, status: &str) -> Value {
        for _ in 0..200 {
            let j = self.get(&format!("/jobs/{id}")).await;
            if j["status"] == status {
                return j;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let j = self.get(&format!("/jobs/{id}")).await;
        panic!("job {id} did not reach {status}: {j}");
    }

    pub async fn shutdown(&mut self) {
        if let Some(a) = self.app.take() {
            a.shutdown().await;
        }
    }
}

/// A small grayscale PNG.
pub fn png() -> Vec<u8> {
    let w = 40;
    let h = 30;
    let px: Vec<u8> = (0..w * h)
        .map(|i| if i % 7 == 0 { 0 } else { 255 })
        .collect();
    mecofax_server::render::encode_png_gray(w, h, &px)
}
