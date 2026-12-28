//! limusic-friends: who is friends with whom, what they play right now, and the songs they send
//! each other. Reached only through links people send, so there is nothing here to search or browse.
//!
//! What it keeps is the point of its design. On disk: a random id, the name and face someone chose,
//! who is friends with whom, and sent songs for two weeks. What people play is in memory only, and
//! so is everything about addresses. No request is logged. Nobody's YouTube account is ever asked
//! for, and this program never talks to YouTube.

mod admin;
mod api;
mod live;
mod store;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::future::IntoFuture;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::Connection;
use sha2::{Digest, Sha256};

pub struct Config {
    pub bind: String,
    pub port: u16,
    pub db_path: String,
    /// Sockets at once. 0 is the off switch: every app is told to come back later.
    pub max_online: usize,
    /// Sites that may ask who a link is from.
    pub web_origins: Vec<String>,
}

impl Config {
    fn from_env() -> Result<Config, String> {
        let var = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.into());
        Ok(Config {
            bind: var("BIND", "127.0.0.1"),
            port: var("PORT", "8082").parse().map_err(|_| "PORT must be a port number")?,
            db_path: var("DB_PATH", "./friends.db"),
            max_online: var("MAX_ONLINE", "5000").parse().map_err(|_| "MAX_ONLINE")?,
            web_origins: var("WEB_ORIGINS", "https://limusic.app")
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        })
    }
}

pub struct App {
    pub cfg: Config,
    // shortcut: one connection behind one lock, never held across an await. A reader pool is the
    // upgrade if it ever shows in latency.
    db: Mutex<Connection>,
    /// Locked after `db` when both are needed, never before.
    live: Mutex<live::Live>,
    limits: Mutex<HashMap<(&'static str, String), (i64, u32)>>,
    /// Addresses are only ever seen through this, and it is new at every start.
    salt: [u8; 32],
}

impl App {
    pub fn new(cfg: Config, conn: Connection) -> App {
        App {
            cfg,
            db: Mutex::new(conn),
            live: Mutex::default(),
            limits: Mutex::default(),
            salt: rand::random(),
        }
    }

    pub fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn live(&self) -> MutexGuard<'_, live::Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Count one `what` by `who` in a window of `secs`, and say whether it is within `max`.
    pub fn allow(&self, what: &'static str, who: &str, max: u32, secs: i64) -> bool {
        let mut limits = self.limits.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_secs();
        let e = limits.entry((what, who.to_string())).or_insert((now + secs, 0));
        if e.0 <= now {
            *e = (now + secs, 0);
        }
        e.1 += 1;
        e.1 <= max
    }

    /// An address as the limits know it: scrambled, and by /64 for IPv6, which is what one
    /// subscriber gets.
    pub fn scramble(&self, ip: std::net::IpAddr) -> String {
        let ip = match ip {
            std::net::IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => v4.octets().to_vec(),
                None => v6.octets()[..8].to_vec(),
            },
            std::net::IpAddr::V4(v4) => v4.octets().to_vec(),
        };
        hex(&Sha256::new().chain_update(self.salt).chain_update(ip).finalize()[..8])
    }

    fn sweep_limits(&self, now: i64) {
        self.limits.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (end, _)| *end > now);
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("limusic-friends: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = Config::from_env()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("admin") {
        return Ok(admin::run(&cfg, &args[1..])?);
    }
    if !args.is_empty() {
        return Err(admin::USAGE.into());
    }
    let conn = store::open(&cfg.db_path)?;
    let addr: SocketAddr = format!("{}:{}", cfg.bind, cfg.port).parse()?;
    eprintln!(
        "limusic-friends {}: {addr}, db {}, at most {} online",
        env!("CARGO_PKG_VERSION"),
        cfg.db_path,
        cfg.max_online
    );
    let app = Arc::new(App::new(cfg, conn));

    let ticking = app.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(15));
        let mut n = 0u64;
        loop {
            every.tick().await;
            live::tick(&ticking, now_secs());
            if n % 240 == 0 {
                ticking.sweep_limits(now_secs());
                if let Err(e) = store::sweep(&mut ticking.db(), now_secs()) {
                    eprintln!("sweep: {e}");
                }
            }
            n += 1;
        }
    });

    let listener = tokio::net::TcpListener::bind(addr).await?;
    let service = api::router(app).into_make_service_with_connect_info::<SocketAddr>();
    // Sockets never end by themselves, so a graceful shutdown would wait for all of them: stop at
    // the signal, and the apps come back a random while later.
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = axum::serve(listener, service).into_future() => r?,
        _ = term.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    Ok(())
}
