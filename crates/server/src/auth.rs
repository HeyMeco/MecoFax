//! Authentication: users (argon2id), sessions (cookie), API tokens (Bearer), roles, login
//! rate limiting, first-run setup — plus the `/auth`, `/users` and `/tokens` handlers.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::Json;
use axum::extract::{ConnectInfo, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::Row;
use crate::error::{ApiError, ApiResult};
use crate::models::{ApiToken, User};
use crate::state::AppState;
use crate::{params, util};

pub const COOKIE: &str = "mecofax_session";
const NON_REMEMBER_HOURS: i64 = 12;
const MAX_FAILURES: u32 = 8;
const FAILURE_WINDOW: Duration = Duration::from_secs(600);

// ------------------------------------------------------------------ passwords

pub async fn hash_password(pw: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut argon2::password_hash::rand_core::OsRng);
        Argon2::default()
            .hash_password(pw.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| anyhow::anyhow!("hash: {e}"))
    })
    .await?
}

pub async fn verify_password(pw: String, hash: String) -> bool {
    tokio::task::spawn_blocking(move || {
        PasswordHash::new(&hash)
            .map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok())
            .unwrap_or(false)
    })
    .await
    .unwrap_or(false)
}

fn validate_password(pw: &str) -> ApiResult<()> {
    if pw.chars().count() < 6 {
        return Err(ApiError::validation(&[("password", "too_short")]));
    }
    if pw.len() > 1024 {
        return Err(ApiError::validation(&[("password", "too_long")]));
    }
    Ok(())
}

fn validate_username(u: &str) -> ApiResult<()> {
    let ok = !u.is_empty()
        && u.len() <= 64
        && u.chars().all(|c| c.is_alphanumeric() || "._-@".contains(c));
    if ok {
        Ok(())
    } else {
        Err(ApiError::validation(&[("username", "invalid")]))
    }
}

// ------------------------------------------------------------------ users

const USER_COLS: &str =
    "id, username, display_name, email, role, language, created_at, password_hash";

fn row_user(r: &Row) -> User {
    User {
        id: r.text(0),
        username: r.text(1),
        display_name: r.opt_text(2),
        email: r.opt_text(3),
        role: r.text(4),
        language: r.opt_text(5),
        created_at: r.text(6),
    }
}

pub async fn user_count(st: &AppState) -> anyhow::Result<i64> {
    st.db
        .query_int_dyn("SELECT COUNT(*) FROM users".into(), vec![])
        .await
}

pub async fn get_user(st: &AppState, id: &str) -> anyhow::Result<Option<User>> {
    let id = id.to_string();
    let r = st
        .db
        .query_dyn(
            format!("SELECT {USER_COLS} FROM users WHERE id = ?"),
            params![id],
        )
        .await?;
    Ok(r.first().map(row_user))
}

async fn get_user_by_name(st: &AppState, name: &str) -> anyhow::Result<Option<(User, String)>> {
    let r = st
        .db
        .query_dyn(
            format!("SELECT {USER_COLS} FROM users WHERE username = ?"),
            params![name.to_lowercase()],
        )
        .await?;
    Ok(r.first().map(|r| (row_user(r), r.text(7))))
}

async fn first_admin(st: &AppState) -> anyhow::Result<Option<User>> {
    let r = st
        .db
        .query_dyn(format!("SELECT {USER_COLS} FROM users WHERE role = 'admin' ORDER BY created_at, username LIMIT 1"), vec![])
        .await?;
    Ok(r.first().map(row_user))
}

pub async fn create_user(
    st: &AppState,
    username: &str,
    password: &str,
    role: &str,
    display_name: Option<String>,
    email: Option<String>,
    language: Option<String>,
) -> ApiResult<User> {
    validate_username(username)?;
    let username = username.to_lowercase();
    if get_user_by_name(st, &username).await?.is_some() {
        return Err(ApiError::conflict(
            "username_taken",
            "username already exists",
        ));
    }
    let hash = hash_password(password.to_string()).await?;
    let u = User {
        id: util::new_id(),
        username,
        display_name,
        email,
        role: role.to_string(),
        language,
        created_at: util::now_str(),
    };
    st.db
        .execute(
            "INSERT INTO users (id, username, password_hash, display_name, email, role, language, created_at) VALUES (?,?,?,?,?,?,?,?)",
            params![u.id.clone(), u.username.clone(), hash, u.display_name.clone(), u.email.clone(), u.role.clone(), u.language.clone(), u.created_at.clone()],
        )
        .await?;
    Ok(u)
}

pub async fn set_password(st: &AppState, user_id: &str, password: &str) -> anyhow::Result<()> {
    let hash = hash_password(password.to_string()).await?;
    st.db
        .execute(
            "UPDATE users SET password_hash = ? WHERE id = ?",
            params![hash, user_id],
        )
        .await?;
    Ok(())
}

/// Apply `admin_password` from config/env: creates the admin user on first run or resets
/// the password of user `admin`.
pub async fn apply_admin_password(st: &AppState, pw: &str) -> anyhow::Result<()> {
    match get_user_by_name(st, "admin").await? {
        Some((u, hash)) => {
            if !verify_password(pw.to_string(), hash).await {
                set_password(st, &u.id, pw).await?;
                tracing::info!("admin password updated from configuration");
            }
        }
        None => {
            create_user(st, "admin", pw, "admin", None, None, None)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            tracing::info!("admin user created from configuration");
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ sessions & tokens

fn now_secs() -> i64 {
    util::now().as_second()
}

async fn create_session(
    st: &AppState,
    user_id: &str,
    remember: bool,
) -> anyhow::Result<(String, Option<i64>)> {
    let token = util::random_token();
    let hash = util::sha256_hex(token.as_bytes());
    let max_age = if remember {
        st.settings().security.session_days as i64 * 86400
    } else {
        NON_REMEMBER_HOURS * 3600
    };
    let now = now_secs();
    st.db
        .execute(
            "INSERT INTO sessions (token_hash, user_id, created_at, expires_at, last_seen, remember) VALUES (?,?,?,?,?,?)",
            params![hash, user_id, util::now_str(), now + max_age, now, remember],
        )
        .await?;
    Ok((token, remember.then_some(max_age)))
}

fn session_cookie(headers: &HeaderMap, token: &str, max_age: Option<i64>) -> HeaderValue {
    let secure = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        == Some("https");
    let mut c = format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax");
    if let Some(a) = max_age {
        c.push_str(&format!("; Max-Age={a}"));
    }
    if secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).expect("cookie header")
}

fn clear_cookie() -> HeaderValue {
    HeaderValue::from_static("mecofax_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
}

fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == COOKIE && !v.is_empty()).then(|| v.to_string())
        })
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let t = v
        .strip_prefix("Bearer ")
        .or_else(|| v.strip_prefix("bearer "))?;
    Some(t.trim().to_string())
}

async fn user_from_session(st: &AppState, token: &str) -> anyhow::Result<Option<User>> {
    let hash = util::sha256_hex(token.as_bytes());
    let Some(r) = st
        .db
        .query_one(
            "SELECT user_id, expires_at, remember, last_seen FROM sessions WHERE token_hash = ?",
            params![hash.clone()],
        )
        .await?
    else {
        return Ok(None);
    };
    let now = now_secs();
    if r.int(1) < now {
        st.db
            .execute("DELETE FROM sessions WHERE token_hash = ?", params![hash])
            .await?;
        return Ok(None);
    }
    // Sliding expiry for non-remembered sessions; touch at most once a minute.
    if now - r.int(3) > 60 {
        let expires = if r.bool(2) {
            r.int(1)
        } else {
            now + NON_REMEMBER_HOURS * 3600
        };
        st.db
            .execute(
                "UPDATE sessions SET last_seen = ?, expires_at = ? WHERE token_hash = ?",
                params![now, expires, hash],
            )
            .await?;
    }
    get_user(st, &r.text(0)).await
}

async fn user_from_api_token(st: &AppState, token: &str) -> anyhow::Result<Option<User>> {
    if !token.starts_with("mfx_") {
        return Ok(None);
    }
    let hash = util::sha256_hex(token.as_bytes());
    let Some(r) = st
        .db
        .query_one(
            "SELECT id, user_id, expires_at, last_used_at FROM api_tokens WHERE token_hash = ?",
            params![hash],
        )
        .await?
    else {
        return Ok(None);
    };
    if let Some(exp) = r.opt_text(2).and_then(|e| util::parse_ts(&e))
        && exp < util::now()
    {
        return Ok(None);
    }
    let stale = r
        .opt_text(3)
        .and_then(|t| util::parse_ts(&t))
        .is_none_or(|t| util::now().as_second() - t.as_second() > 60);
    if stale {
        st.db
            .execute(
                "UPDATE api_tokens SET last_used_at = ? WHERE id = ?",
                params![util::now_str(), r.text(0)],
            )
            .await?;
    }
    get_user(st, &r.text(1)).await
}

/// How the request authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthVia {
    Session,
    Token,
    /// `require_login = false`: anonymous requests act as the admin.
    Open,
}

/// The authenticated user (any role).
#[derive(Debug, Clone)]
pub struct Auth {
    pub user: User,
    pub via: AuthVia,
}

/// Resolve the user of a request (`Ok(None)` = not authenticated).
pub async fn authenticate(st: &AppState, headers: &HeaderMap) -> ApiResult<Option<Auth>> {
    if let Some(t) = bearer_token(headers) {
        return match user_from_api_token(st, &t).await? {
            Some(user) => Ok(Some(Auth {
                user,
                via: AuthVia::Token,
            })),
            None => Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid or expired API token",
            )),
        };
    }
    if let Some(t) = cookie_token(headers)
        && let Some(user) = user_from_session(st, &t).await?
    {
        return Ok(Some(Auth {
            user,
            via: AuthVia::Session,
        }));
    }
    if !st.settings().security.require_login
        && let Some(user) = first_admin(st).await?
    {
        return Ok(Some(Auth {
            user,
            via: AuthVia::Open,
        }));
    }
    Ok(None)
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        if let Some(a) = parts.extensions.get::<Auth>() {
            return Ok(a.clone());
        }
        match authenticate(st, &parts.headers).await? {
            Some(a) => {
                parts.extensions.insert(a.clone());
                Ok(a)
            }
            None => {
                if user_count(st).await? == 0 {
                    Err(ApiError::new(
                        StatusCode::UNAUTHORIZED,
                        "setup_required",
                        "first-run setup required",
                    ))
                } else {
                    Err(ApiError::unauthorized())
                }
            }
        }
    }
}

/// An authenticated admin.
#[derive(Debug, Clone)]
pub struct Admin(pub Auth);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        let a = Auth::from_request_parts(parts, st).await?;
        if !a.user.is_admin() {
            return Err(ApiError::forbidden());
        }
        Ok(Admin(a))
    }
}

/// CSRF protection for browser requests: non-GET requests without a Bearer token must send
/// `Content-Type: application/json` or `X-MecoFax: 1` (both are impossible for cross-site
/// HTML forms).
pub async fn csrf_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let m = req.method();
    if !(m == axum::http::Method::GET
        || m == axum::http::Method::HEAD
        || m == axum::http::Method::OPTIONS)
    {
        let h = req.headers();
        let bearer = bearer_token(h).is_some();
        let json = h
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        let custom = h.get("x-mecofax").is_some();
        if !bearer && !json && !custom {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "csrf",
                "send Content-Type: application/json or the X-MecoFax: 1 header",
            )
            .into_response();
        }
    }
    next.run(req).await
}

// ------------------------------------------------------------------ rate limiting

fn client_ip(headers: &HeaderMap, addr: Option<SocketAddr>) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_string())
        .or_else(|| addr.map(|a| a.ip().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

fn rate_limited(st: &AppState, keys: &[String]) -> Option<u64> {
    let mut g = st.login_attempts.lock().unwrap();
    let now = Instant::now();
    g.retain(|_, (_, t)| now.duration_since(*t) < FAILURE_WINDOW);
    keys.iter()
        .filter_map(|k| g.get(k))
        .filter(|(n, _)| *n >= MAX_FAILURES)
        .map(|(_, t)| {
            FAILURE_WINDOW
                .saturating_sub(now.duration_since(*t))
                .as_secs()
                .max(1)
        })
        .max()
}

fn record_failure(st: &AppState, keys: &[String]) {
    let mut g = st.login_attempts.lock().unwrap();
    for k in keys {
        let e = g.entry(k.clone()).or_insert((0, Instant::now()));
        e.0 += 1;
    }
}

// ------------------------------------------------------------------ handlers: /auth

pub async fn auth_state(State(st): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let setup_required = user_count(&st).await? == 0;
    let require_login = st.settings().security.require_login;
    let auth = if setup_required {
        None
    } else {
        authenticate(&st, &headers).await.ok().flatten()
    };
    Ok(Json(json!({
        "setup_required": setup_required,
        "require_login": require_login,
        "authenticated": auth.is_some(),
        "user": auth.map(|a| a.user),
        "version": env!("CARGO_PKG_VERSION"),
    })))
}

#[derive(Deserialize)]
pub struct SetupBody {
    username: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    require_login: bool,
    #[serde(default)]
    language: Option<String>,
}

pub async fn setup(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(b): Json<SetupBody>,
) -> ApiResult<Response> {
    if user_count(&st).await? > 0 {
        return Err(ApiError::conflict("conflict", "setup already completed"));
    }
    let password = b.password.clone().filter(|p| !p.is_empty());
    if b.require_login && password.is_none() {
        return Err(ApiError::validation(&[("password", "required")]));
    }
    if let Some(p) = &password {
        validate_password(p)?;
    }
    let lang = b.language.clone().filter(|l| l == "de" || l == "en");
    // Without a password, a random one is stored (log in only after setting one).
    let pw = password.unwrap_or_else(|| util::random_password(24));
    let user = create_user(&st, &b.username, &pw, "admin", None, None, lang.clone()).await?;
    let mut patch = json!({});
    if !st.is_managed("security.require_login") {
        patch["security"] = json!({"require_login": b.require_login});
    }
    if let Some(l) = lang
        && !st.is_managed("general.language")
    {
        patch["general"] = json!({"language": l});
    }
    st.patch_settings(patch).await?;
    let (token, max_age) = create_session(&st, &user.id, true).await?;
    let mut resp = Json(user).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&headers, &token, max_age),
    );
    Ok(resp)
}

#[derive(Deserialize)]
pub struct LoginBody {
    username: String,
    password: String,
    #[serde(default)]
    remember: bool,
}

pub async fn login(
    State(st): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<LoginBody>,
) -> ApiResult<Response> {
    let username = b.username.trim().to_lowercase();
    let keys = vec![
        format!("ip:{}", client_ip(&headers, Some(addr))),
        format!("user:{username}"),
    ];
    if let Some(retry) = rate_limited(&st, &keys) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts",
            "too many failed login attempts",
        )
        .with_details(json!({"retry_after_secs": retry})));
    }
    let found = get_user_by_name(&st, &username).await?;
    let ok = match &found {
        Some((_, hash)) => verify_password(b.password.clone(), hash.clone()).await,
        None => {
            // Equalize timing a bit.
            let _ = verify_password(b.password.clone(), "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()).await;
            false
        }
    };
    let Some((user, _)) = found.filter(|_| ok) else {
        record_failure(&st, &keys);
        tracing::warn!(username, "failed login");
        return Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            "invalid username or password",
        ));
    };
    st.login_attempts.lock().unwrap().remove(&keys[1]);
    let (token, max_age) = create_session(&st, &user.id, b.remember).await?;
    tracing::info!(username, "login");
    let mut resp = Json(user).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&headers, &token, max_age),
    );
    Ok(resp)
}

pub async fn logout(State(st): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(t) = cookie_token(&headers) {
        st.db
            .execute(
                "DELETE FROM sessions WHERE token_hash = ?",
                params![util::sha256_hex(t.as_bytes())],
            )
            .await?;
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut()
        .insert(header::SET_COOKIE, clear_cookie());
    Ok(resp)
}

pub async fn me(a: Auth) -> Json<User> {
    Json(a.user)
}

#[derive(Deserialize)]
pub struct MeBody {
    #[serde(default, with = "double_option")]
    display_name: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    email: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    language: Option<Option<String>>,
}

/// Distinguish "absent" from "null".
mod double_option {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Option<String>>, D::Error> {
        Ok(Some(Option::deserialize(d)?))
    }
}

fn clean_opt(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub async fn update_me(
    State(st): State<AppState>,
    a: Auth,
    Json(b): Json<MeBody>,
) -> ApiResult<Json<User>> {
    let mut u = a.user;
    if let Some(d) = b.display_name {
        u.display_name = clean_opt(d);
    }
    if let Some(e) = b.email {
        u.email = clean_opt(e);
        if u.email
            .as_deref()
            .is_some_and(|e| !crate::settings::looks_like_email(e))
        {
            return Err(ApiError::validation(&[("email", "invalid_email")]));
        }
    }
    if let Some(l) = b.language {
        u.language = clean_opt(l);
        if u.language
            .as_deref()
            .is_some_and(|l| l != "de" && l != "en")
        {
            return Err(ApiError::validation(&[("language", "invalid")]));
        }
    }
    st.db
        .execute(
            "UPDATE users SET display_name = ?, email = ?, language = ? WHERE id = ?",
            params![
                u.display_name.clone(),
                u.email.clone(),
                u.language.clone(),
                u.id.clone()
            ],
        )
        .await?;
    Ok(Json(u))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    #[serde(default)]
    current_password: String,
    new_password: String,
}

pub async fn change_password(
    State(st): State<AppState>,
    a: Auth,
    Json(b): Json<PasswordBody>,
) -> ApiResult<StatusCode> {
    let Some((_, hash)) = get_user_by_name(&st, &a.user.username).await? else {
        return Err(ApiError::unauthorized());
    };
    // In open mode (no login) the admin may set a password without knowing the random one.
    let skip_check = a.via == AuthVia::Open && b.current_password.is_empty();
    if !skip_check && !verify_password(b.current_password, hash).await {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_credentials",
            "current password is wrong",
        )
        .with_details(json!({"fields": {"current_password": "invalid"}})));
    }
    validate_password(&b.new_password)
        .map_err(|_| ApiError::validation(&[("new_password", "too_short")]))?;
    set_password(&st, &a.user.id, &b.new_password).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------------ handlers: /users

pub async fn list_users(State(st): State<AppState>, _a: Admin) -> ApiResult<Json<Value>> {
    let rows = st
        .db
        .query_dyn(
            format!("SELECT {USER_COLS} FROM users ORDER BY username"),
            vec![],
        )
        .await?;
    let items: Vec<User> = rows.iter().map(row_user).collect();
    Ok(Json(json!({"items": items, "total": items.len()})))
}

#[derive(Deserialize)]
pub struct UserBody {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    language: Option<String>,
}

fn check_role(r: &str) -> ApiResult<()> {
    if r == "admin" || r == "user" {
        Ok(())
    } else {
        Err(ApiError::validation(&[("role", "invalid")]))
    }
}

pub async fn create_user_h(
    State(st): State<AppState>,
    _a: Admin,
    Json(b): Json<UserBody>,
) -> ApiResult<(StatusCode, Json<User>)> {
    let username = b.username.clone().unwrap_or_default();
    let password = b.password.clone().unwrap_or_default();
    let role = b.role.clone().unwrap_or_else(|| "user".into());
    check_role(&role)?;
    validate_password(&password)?;
    if b.email
        .as_deref()
        .is_some_and(|e| !e.is_empty() && !crate::settings::looks_like_email(e))
    {
        return Err(ApiError::validation(&[("email", "invalid_email")]));
    }
    let u = create_user(
        &st,
        username.trim(),
        &password,
        &role,
        clean_opt(b.display_name),
        clean_opt(b.email),
        clean_opt(b.language),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(u)))
}

async fn admin_count(st: &AppState) -> anyhow::Result<i64> {
    st.db
        .query_int_dyn(
            "SELECT COUNT(*) FROM users WHERE role = 'admin'".into(),
            vec![],
        )
        .await
}

pub async fn update_user_h(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
    Json(b): Json<UserBody>,
) -> ApiResult<Json<User>> {
    let mut u = get_user(&st, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))?;
    if let Some(name) = b
        .username
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        let name = name.to_lowercase();
        validate_username(&name)?;
        if name != u.username {
            if get_user_by_name(&st, &name).await?.is_some() {
                return Err(ApiError::conflict(
                    "username_taken",
                    "username already exists",
                ));
            }
            u.username = name;
        }
    }
    if let Some(role) = &b.role {
        check_role(role)?;
        if u.role == "admin" && role != "admin" && admin_count(&st).await? <= 1 {
            return Err(ApiError::conflict(
                "last_admin",
                "cannot demote the last admin",
            ));
        }
        u.role = role.clone();
    }
    u.display_name = clean_opt(b.display_name).or(u.display_name);
    if let Some(e) = b.email {
        if !e.is_empty() && !crate::settings::looks_like_email(&e) {
            return Err(ApiError::validation(&[("email", "invalid_email")]));
        }
        u.email = clean_opt(Some(e));
    }
    if let Some(l) = b.language {
        u.language = clean_opt(Some(l));
    }
    st.db
        .execute(
            "UPDATE users SET username = ?, display_name = ?, email = ?, role = ?, language = ? WHERE id = ?",
            params![u.username.clone(), u.display_name.clone(), u.email.clone(), u.role.clone(), u.language.clone(), id.clone()],
        )
        .await?;
    if let Some(pw) = b.password.filter(|p| !p.is_empty()) {
        validate_password(&pw)?;
        set_password(&st, &id, &pw).await?;
        // Log out other sessions of this user.
        st.db
            .execute("DELETE FROM sessions WHERE user_id = ?", params![id])
            .await?;
    }
    Ok(Json(u))
}

pub async fn delete_user_h(
    State(st): State<AppState>,
    _a: Admin,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let u = get_user(&st, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("user"))?;
    if u.role == "admin" && admin_count(&st).await? <= 1 {
        return Err(ApiError::conflict(
            "last_admin",
            "cannot delete the last admin",
        ));
    }
    st.db
        .call(move |c| {
            c.transaction(|c| {
                c.execute(
                    "DELETE FROM sessions WHERE user_id = ?",
                    params![id.clone()],
                )?;
                c.execute(
                    "DELETE FROM api_tokens WHERE user_id = ?",
                    params![id.clone()],
                )?;
                c.execute("DELETE FROM users WHERE id = ?", params![id])?;
                Ok(())
            })
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------------ handlers: /tokens

fn row_token(r: &Row) -> ApiToken {
    ApiToken {
        id: r.text(0),
        name: r.text(1),
        prefix: r.text(2),
        created_at: r.text(3),
        last_used_at: r.opt_text(4),
        expires_at: r.opt_text(5),
    }
}

pub async fn list_tokens(State(st): State<AppState>, a: Auth) -> ApiResult<Json<Value>> {
    let rows = st
        .db
        .query(
            "SELECT id, name, prefix, created_at, last_used_at, expires_at FROM api_tokens WHERE user_id = ? ORDER BY created_at DESC",
            params![a.user.id],
        )
        .await?;
    let items: Vec<ApiToken> = rows.iter().map(row_token).collect();
    Ok(Json(json!({"items": items, "total": items.len()})))
}

#[derive(Deserialize)]
pub struct TokenBody {
    name: String,
    #[serde(default)]
    expires_at: Option<String>,
}

pub async fn create_token(
    State(st): State<AppState>,
    a: Auth,
    Json(b): Json<TokenBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = b.name.trim().to_string();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::validation(&[("name", "required")]));
    }
    let expires_at = match b.expires_at.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => match util::parse_ts(s) {
            Some(t) if t > util::now() => Some(util::fmt_ts(t)),
            _ => return Err(ApiError::validation(&[("expires_at", "invalid")])),
        },
        None => None,
    };
    let secret = format!("mfx_{}", util::random_token());
    let t = ApiToken {
        id: util::new_id(),
        name,
        prefix: secret[..8].to_string(),
        created_at: util::now_str(),
        last_used_at: None,
        expires_at,
    };
    st.db
        .execute(
            "INSERT INTO api_tokens (id, user_id, name, prefix, token_hash, created_at, expires_at) VALUES (?,?,?,?,?,?,?)",
            params![t.id.clone(), a.user.id, t.name.clone(), t.prefix.clone(), util::sha256_hex(secret.as_bytes()), t.created_at.clone(), t.expires_at.clone()],
        )
        .await?;
    let mut v = serde_json::to_value(&t)?;
    v["token"] = json!(secret);
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn delete_token(
    State(st): State<AppState>,
    a: Auth,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let n = st
        .db
        .execute(
            "DELETE FROM api_tokens WHERE id = ? AND user_id = ?",
            params![id, a.user.id],
        )
        .await?;
    if n == 0 {
        return Err(ApiError::not_found("token"));
    }
    Ok(StatusCode::NO_CONTENT)
}
