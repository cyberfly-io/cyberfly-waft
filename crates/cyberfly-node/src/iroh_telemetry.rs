use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cyberfly_core::models::ConnectionPathInfo;
use dashmap::DashMap;
use iroh::EndpointId;
use iroh::endpoint::{
    AfterHandshakeOutcome, Closed, Connection, EndpointHooks, PathList, WeakConnectionHandle,
};
use tracing::debug;

#[derive(Debug, Clone)]
struct TrackedConnection {
    remote_id: EndpointId,
    alpn: String,
    handle: WeakConnectionHandle,
    fallback_kind: String,
    fallback_addr: Option<String>,
    fallback_rtt_ms: Option<u64>,
}

/// Inspects live QUIC paths (Direct IP vs Relay + RTT) from an Iroh connection's `PathList`.
pub fn summarize_paths(paths: &PathList<'_>) -> (String, Option<String>, Option<u64>) {
    let mut has_ip = false;
    let mut has_relay = false;
    let mut selected_addr: Option<String> = None;
    let mut selected_rtt: Option<u64> = None;
    let mut min_rtt: Option<u64> = None;

    for path in paths.iter() {
        let rtt_ms = path.rtt().as_millis() as u64;
        min_rtt = Some(min_rtt.map_or(rtt_ms, |m| m.min(rtt_ms)));
        if path.is_ip() {
            has_ip = true;
        }
        if path.is_relay() {
            has_relay = true;
        }
        if path.is_selected() || selected_addr.is_none() {
            selected_addr = Some(path.remote_addr().to_string());
            if path.is_selected() {
                selected_rtt = Some(rtt_ms);
            }
        }
    }

    let kind = match (has_ip, has_relay) {
        (true, true) => "Direct + Relay",
        (true, false) => "Direct",
        (false, true) => "Relay",
        (false, false) => "Connecting",
    };

    (kind.to_owned(), selected_addr, selected_rtt.or(min_rtt))
}

/// EndpointHooks tracker observing live Iroh handshakes, selected paths, RTT, and closed UDP counters.
#[derive(Clone, Debug, Default)]
pub struct CyberflyConnectionHooks {
    active: Arc<DashMap<EndpointId, TrackedConnection>>,
    udp_rx_bytes: Arc<AtomicU64>,
    udp_tx_bytes: Arc<AtomicU64>,
}

impl CyberflyConnectionHooks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_paths(&self) -> Vec<ConnectionPathInfo> {
        let mut stale = Vec::new();
        let mut out = Vec::new();

        for entry in self.active.iter() {
            let tracked = entry.value();
            if let Some(conn) = tracked.handle.upgrade() {
                let paths = conn.paths();
                let (transport_kind, selected_addr, rtt_ms) = summarize_paths(&paths);
                out.push(ConnectionPathInfo {
                    remote_id: tracked.remote_id.to_string(),
                    alpn: tracked.alpn.clone(),
                    transport_kind,
                    selected_addr,
                    rtt_ms,
                });
            } else {
                stale.push(*entry.key());
            }
        }

        for key in stale {
            self.active.remove(&key);
        }

        out
    }

    pub fn lookup_peer_path(&self, peer_id: &str) -> Option<(String, Option<u64>, Option<String>)> {
        let parsed = peer_id.parse::<EndpointId>().ok()?;
        let entry = self.active.get(&parsed)?;
        if let Some(conn) = entry.handle.upgrade() {
            let paths = conn.paths();
            let (kind, addr, rtt) = summarize_paths(&paths);
            Some((kind, rtt, addr))
        } else {
            Some((
                entry.fallback_kind.clone(),
                entry.fallback_rtt_ms,
                entry.fallback_addr.clone(),
            ))
        }
    }

    pub fn udp_totals(&self) -> (u64, u64) {
        (
            self.udp_rx_bytes.load(Ordering::Relaxed),
            self.udp_tx_bytes.load(Ordering::Relaxed),
        )
    }
}

impl EndpointHooks for CyberflyConnectionHooks {
    async fn after_handshake(&self, conn: &Connection) -> AfterHandshakeOutcome {
        let remote_id = conn.remote_id();
        let alpn = String::from_utf8_lossy(conn.alpn()).into_owned();
        let paths = conn.paths();
        let (fallback_kind, fallback_addr, fallback_rtt_ms) = summarize_paths(&paths);
        let handle = conn.weak_handle();

        debug!(
            peer = %remote_id.fmt_short(),
            alpn = %alpn,
            path = %fallback_kind,
            rtt_ms = ?fallback_rtt_ms,
            "Iroh connection established"
        );

        self.active.insert(
            remote_id,
            TrackedConnection {
                remote_id,
                alpn,
                handle: handle.clone(),
                fallback_kind,
                fallback_addr,
                fallback_rtt_ms,
            },
        );

        let active = self.active.clone();
        let rx_total = self.udp_rx_bytes.clone();
        let tx_total = self.udp_tx_bytes.clone();
        tokio::spawn(async move {
            if let Some(Closed { stats, .. }) = handle.closed().await {
                rx_total.fetch_add(stats.udp_rx.bytes, Ordering::Relaxed);
                tx_total.fetch_add(stats.udp_tx.bytes, Ordering::Relaxed);
            }
            if let Some(existing) = active.get(&remote_id)
                && existing.handle.upgrade().is_none()
            {
                drop(existing);
                active.remove(&remote_id);
            }
        });

        AfterHandshakeOutcome::Accept
    }
}
