//! Counters, served as plain text (the Prometheus format) at http://127.0.0.1:PORT/metrics. Local only.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What a transaction does. The order matches `KINDS`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Record,
    Claim,
    Graduate,
    Reopen,
}
const KINDS: [&str; 4] = ["record", "claim", "graduate", "reopen"];

#[derive(Default)]
pub struct Metrics {
    pub passes: AtomicU64,
    pub sends: [AtomicU64; 4],
    pub simulated: [AtomicU64; 4],
    pub failures: [AtomicU64; 4],
    pub races: [AtomicU64; 4],
    pub alerts: AtomicU64,
    pub resyncs: AtomicU64,
    pub resync_failures: AtomicU64,
    pub missed_updates: AtomicU64,
    pub reconnects: AtomicU64,
    // Current values.
    pub stream_up: AtomicU64,
    pub slot: AtomicU64,
    pub last_pass: AtomicU64,
    pub launches: AtomicU64,
    pub orders: AtomicU64,
    pub parked: AtomicU64,
    pub balance: AtomicU64,
}

pub fn add(c: &AtomicU64) {
    c.fetch_add(1, Relaxed);
}
pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Metrics {
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut one = |name: &str, kind: &str, help: &str, v: &AtomicU64| {
            out += &format!("# HELP globber_keeper_{name} {help}\n# TYPE globber_keeper_{name} {kind}\nglobber_keeper_{name} {}\n", v.load(Relaxed));
        };
        one("passes_total", "counter", "Passes over the in-memory state.", &self.passes);
        one("alerts_total", "counter", "ALERT lines logged.", &self.alerts);
        one("resyncs_total", "counter", "Full resyncs done.", &self.resyncs);
        one("resync_failures_total", "counter", "Full resyncs that failed.", &self.resync_failures);
        one("missed_updates_total", "counter", "Accounts the resync corrected that the stream never reported.", &self.missed_updates);
        one("reconnects_total", "counter", "Times the live subscriptions were restarted.", &self.reconnects);
        one("stream_up", "gauge", "1 while the live subscriptions work, 0 while polling instead.", &self.stream_up);
        one("slot", "gauge", "Latest slot seen.", &self.slot);
        one("last_pass_timestamp_seconds", "gauge", "Unix time of the last pass.", &self.last_pass);
        one("launches", "gauge", "Launches tracked.", &self.launches);
        one("orders_undelivered", "gauge", "Orders not delivered yet.", &self.orders);
        one("orders_parked", "gauge", "Orders set aside because their claim fails.", &self.parked);
        one("wallet_lamports", "gauge", "The keeper wallet's balance at the last resync.", &self.balance);
        for (name, help, v) in [
            ("sends_total", "Transactions sent.", &self.sends),
            ("simulated_total", "Transactions that would have been sent (--dry-run).", &self.simulated),
            ("failures_total", "Transactions refused by the program or lost to an RPC error.", &self.failures),
            ("races_total", "Refusals that are normal: the glob is still open, or someone else was first.", &self.races),
        ] {
            out += &format!("# HELP globber_keeper_{name} {help}\n# TYPE globber_keeper_{name} counter\n");
            for (k, c) in KINDS.iter().zip(v) {
                out += &format!("globber_keeper_{name}{{kind=\"{k}\"}} {}\n", c.load(Relaxed));
            }
        }
        out
    }
}

/// Serve on this machine only. A taken port is reported and the keeper runs on without metrics.
pub fn serve(port: u16, m: Arc<Metrics>) {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("metrics: can't listen on 127.0.0.1:{port} ({e}); running without them");
            return;
        }
    };
    println!("metrics: http://127.0.0.1:{port}/metrics");
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let (status, body) = if buf[..n].starts_with(b"GET /metrics ") { ("200 OK", m.render()) } else { ("404 Not Found", String::new()) };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/plain; version=0.0.4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
}
