//! `mecofax` — web fax server binary.
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use mecofax_server::config::{CliOverrides, Config};
use mecofax_server::logs::LogBuffer;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Parser)]
#[command(
    name = "mecofax",
    version,
    about = "MecoFax — web fax server (SIP, T.38/G.711)"
)]
struct Cli {
    /// Config file (TOML). Default: $MECOFAX_CONFIG or /data/mecofax.toml if it exists.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Data directory (database, documents). Default ./data (or /data in the container).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// HTTP listen address, e.g. 0.0.0.0:8080.
    #[arg(long)]
    listen: Option<String>,
    /// Use the telephony simulator instead of real SIP calls.
    #[arg(long)]
    simulate: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set a new random password for a user and print it.
    ResetPassword { username: String },
    /// Print the version.
    Version,
    /// Exit 0 if the local server answers GET /health (for container health checks).
    Healthcheck,
}

/// Minimal HTTP probe of `/health` on the local listen port (no shell/wget needed in the image).
fn healthcheck(listen: Option<&str>) -> bool {
    use std::io::{Read, Write};
    let listen = listen
        .map(str::to_string)
        .or_else(|| std::env::var("MECOFAX_LISTEN").ok())
        .unwrap_or_else(|| "0.0.0.0:8080".into());
    let port = listen.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).unwrap_or(8080);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(3)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    if s.write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\n\r\n").is_err() {
        return false;
    }
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).unwrap_or(0);
    let head = String::from_utf8_lossy(&buf[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Some(Cmd::Healthcheck) = cli.cmd {
        std::process::exit(if healthcheck(cli.listen.as_deref()) { 0 } else { 1 });
    }
    if let Some(Cmd::Version) = cli.cmd {
        println!("mecofax {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let cfg = Config::load(&CliOverrides {
        config: cli.config.clone(),
        data_dir: cli.data_dir.clone(),
        listen: cli.listen.clone(),
        simulate: cli.simulate,
    })?;
    let logs = LogBuffer::default();
    let filter = EnvFilter::try_new(&cfg.log).or_else(|_| EnvFilter::try_new("info"))?;
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(logs.clone())
        .init();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        if let Some(Cmd::ResetPassword { username }) = cli.cmd {
            return reset_password(cfg, &username).await;
        }
        run(cfg, logs).await
    })
}

async fn reset_password(cfg: Config, username: &str) -> anyhow::Result<()> {
    let db = mecofax_server::db::Db::open(&cfg.data_dir.join("mecofax.db")).await?;
    let name = username.to_lowercase();
    let row = db
        .query_one(
            "SELECT id FROM users WHERE username = ?",
            mecofax_server::params![name],
        )
        .await?;
    let Some(row) = row else {
        anyhow::bail!("user `{username}` not found");
    };
    let pw = mecofax_server::util::random_password(16);
    let hash = mecofax_server::auth::hash_password(pw.clone()).await?;
    db.execute(
        "UPDATE users SET password_hash = ? WHERE id = ?",
        mecofax_server::params![hash, row.text(0)],
    )
    .await?;
    db.execute(
        "DELETE FROM sessions WHERE user_id = ?",
        mecofax_server::params![row.text(0)],
    )
    .await?;
    println!("New password for {username}: {pw}");
    Ok(())
}

async fn run(cfg: Config, logs: LogBuffer) -> anyhow::Result<()> {
    if let Some(f) = &cfg.config_file {
        tracing::info!("config file: {}", f.display());
    }
    tracing::info!("data directory: {}", cfg.data_dir.display());
    let app = mecofax_server::start(
        cfg,
        mecofax_server::StartOptions {
            logs,
            ..Default::default()
        },
    )
    .await?;
    shutdown_signal().await;
    app.shutdown().await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
