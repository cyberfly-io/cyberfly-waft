use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use dashmap::DashMap;
use iroh::{Endpoint, EndpointAddr, EndpointId, TransportAddr};
use rand::RngExt;
use tracing::{debug, info, warn};

const MAX_CONNECTIONS_PER_CYCLE: usize = 8;
const CYCLE_DURATION_SECS: u64 = 30;
const BASE_BACKOFF_SECS: u64 = 2;
const MAX_BACKOFF_SECS: u64 = 300;

/// Exponential backoff and cycle-capped reconnect coordinator for Iroh peers.
pub struct NetworkResilience {
    peer_backoff: Arc<DashMap<EndpointId, (u32, DateTime<Utc>)>>,
    connection_attempts: Arc<AtomicUsize>,
    success_count: Arc<AtomicU64>,
    failure_count: Arc<AtomicU64>,
}

impl Default for NetworkResilience {
    fn default() -> Self {
        Self::new()
    }
}

impl NetworkResilience {
    pub fn new() -> Self {
        Self {
            peer_backoff: Arc::new(DashMap::new()),
            connection_attempts: Arc::new(AtomicUsize::new(0)),
            success_count: Arc::new(AtomicU64::new(0)),
            failure_count: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn peer_backoff(&self) -> Arc<DashMap<EndpointId, (u32, DateTime<Utc>)>> {
        self.peer_backoff.clone()
    }

    pub fn allow_connection_attempt(&self) -> bool {
        let prev = self.connection_attempts.fetch_add(1, Ordering::Relaxed);
        if prev >= MAX_CONNECTIONS_PER_CYCLE {
            self.connection_attempts.fetch_sub(1, Ordering::Relaxed);
            false
        } else {
            true
        }
    }

    pub fn record_success(&self, peer_id: EndpointId) {
        self.peer_backoff.remove(&peer_id);
        self.success_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_failure(&self, peer_id: EndpointId) {
        self.failure_count.fetch_add(1, Ordering::Relaxed);
        let failures = self
            .peer_backoff
            .get(&peer_id)
            .map(|e| e.value().0.saturating_add(1))
            .unwrap_or(1);
        let shift = failures.saturating_sub(1).min(16);
        let backoff_secs = BASE_BACKOFF_SECS
            .checked_shl(shift)
            .unwrap_or(MAX_BACKOFF_SECS)
            .min(MAX_BACKOFF_SECS);
        let next_allowed = Utc::now() + chrono::Duration::seconds(backoff_secs as i64);
        self.peer_backoff.insert(peer_id, (failures, next_allowed));
    }

    pub fn should_skip_backoff(&self, peer_id: &EndpointId) -> bool {
        self.peer_backoff
            .get(peer_id)
            .is_some_and(|entry| Utc::now() < entry.value().1)
    }

    pub fn start_background(self: Arc<Self>) {
        let cycle_resilience = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(CYCLE_DURATION_SECS));
            loop {
                interval.tick().await;
                cycle_resilience
                    .connection_attempts
                    .store(0, Ordering::Relaxed);
            }
        });

        let cleanup_resilience = self;
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(3600));
            loop {
                interval.tick().await;
                let cutoff = Utc::now() - chrono::Duration::hours(2);
                cleanup_resilience
                    .peer_backoff
                    .retain(|_, (_, next_allowed)| *next_allowed > cutoff);
            }
        });
    }

    pub fn start_bootstrap_reconnects(
        self: Arc<Self>,
        endpoint: Endpoint,
        bootstrap_strings: Vec<String>,
    ) {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(CYCLE_DURATION_SECS));
            loop {
                interval.tick().await;
                for peer_str in &bootstrap_strings {
                    let Some((id_str, addr_str)) = peer_str.split_once('@') else {
                        continue;
                    };
                    let Ok(peer_id) = id_str.parse::<EndpointId>() else {
                        continue;
                    };
                    if peer_id == endpoint.id() {
                        continue;
                    }
                    if self.should_skip_backoff(&peer_id) {
                        debug!(%peer_id, "Skipping bootstrap reconnect during backoff");
                        continue;
                    }
                    if !self.allow_connection_attempt() {
                        break;
                    }

                    let ep = endpoint.clone();
                    let addr = addr_str.to_owned();
                    let res = self.clone();
                    tokio::spawn(async move {
                        let jitter_ms = rand::rng().random_range(0..=1000u64);
                        tokio::time::sleep(Duration::from_millis(jitter_ms)).await;

                        let fut = async {
                            if let Ok(sock) = addr.parse::<std::net::SocketAddr>() {
                                let ep_addr =
                                    EndpointAddr::from_parts(peer_id, vec![TransportAddr::Ip(sock)]);
                                ep.connect(ep_addr, iroh_gossip::ALPN).await
                            } else {
                                ep.connect(peer_id, iroh_gossip::ALPN).await
                            }
                        };

                        match tokio::time::timeout(Duration::from_secs(10), fut).await {
                            Ok(Ok(_)) => {
                                res.record_success(peer_id);
                                info!(peer = %peer_id.fmt_short(), "Bootstrap reconnect succeeded");
                            }
                            Ok(Err(e)) => {
                                res.record_failure(peer_id);
                                warn!(peer = %peer_id.fmt_short(), "Bootstrap reconnect failed: {e}");
                            }
                            Err(_) => {
                                res.record_failure(peer_id);
                                warn!(peer = %peer_id.fmt_short(), "Bootstrap reconnect timed out");
                            }
                        }
                    });
                }
            }
        });
    }
}
