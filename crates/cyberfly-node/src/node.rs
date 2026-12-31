use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bytes::Bytes;
use chrono::Utc;
use cyberfly_core::crypto;
use cyberfly_core::models::{
    BlobRecord, ConnectionPathInfo, DEFAULT_BOOTSTRAP_PEERS, DbEntry, NodeInfo, NodeStatus,
    PeerInfo,
};
use dashmap::DashMap;
use ed25519_dalek::SigningKey;
use futures::StreamExt;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr, Watcher};
use iroh_blobs::api::blobs::BlobStatus;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::ticket::BlobTicket;
use iroh_blobs::{BlobFormat, BlobsProtocol, Hash};
use iroh_gossip::{Event as GossipEvent, Gossip, GossipSender, TopicId};
use iroh_mainline_address_lookup::DhtAddressLookup;
use iroh_mdns_address_lookup::MdnsAddressLookup;
use iroh_tickets::endpoint::EndpointTicket;
use parking_lot::RwLock;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::{error, info};
use url::Url;

use crate::common::{DATA_TOPIC, SYNC_TOPIC};
pub use crate::common::parse_dial_target;
use crate::crawl_worker::{
    CYBERFLY_CRAWL_JOBS_TOPIC_BYTES, CYBERFLY_CRAWL_RESULTS_TOPIC_BYTES, CrawlMeshWorker,
    CrawlStats,
};
use crate::discovery::{
    ANNOUNCE_INTERVAL_SECS, DiscoveryMessage, DiscoveryNode, LatencyRequest, LatencyResponse,
    NodeCapabilities, PeerAnnouncement, PeerDiscoveryAnnouncement, PeerListAnnouncement,
    PeerRegistry, SignedDiscoveryMessage,
};
use crate::iroh_telemetry::{CyberflyConnectionHooks, summarize_paths};
use crate::resilience::NetworkResilience;
use crate::storage::Storage;
use crate::sync::{SignedOperation, SyncManager, SyncMessage};

const DISCOVERY_TOPIC: &[u8; 32] = b"decentralized-db-discovery-iroh!";
const PEER_DISCOVERY_TOPIC: &[u8; 32] = b"decentralized-peer-list-v1-iroh!";
const IMPROVED_DISCOVERY_TOPIC: &[u8; 32] = b"cyberfly-discovery-v2-postcard!!";
const LATENCY_TOPIC: &[u8; 32] = b"cyberfly-fetch-latency-request!!";

const NODE_VERSION: &str = "cyberfly-waft-0.1.0";
const WHITELISTED_KEYS: &[&str] =
    &["f53f94261cd3c60832c347fda7b92c6c8b7249baab8196a5bfc3915418c43e72"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "msg_type")]
pub enum GossipMessage {
    Custom {
        from: String,
        content: String,
        timestamp: u64,
    },
    LatencyRequest {
        request_id: String,
        from_node_id: String,
        public_key: String,
        sent_at: i64,
        signature: String,
    },
    LatencyResponse {
        request_id: String,
        from_node_id: String,
        public_key: String,
        region: Option<String>,
        responded_at: i64,
        signature: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedLatencyRequest {
    pub data: LatencyRequestData,
    pub sig: String,
    pub pubkey: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyRequestData {
    pub request_id: String,
    pub url: String,
    pub method: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FetchLatencyResponse {
    pub request_id: String,
    pub status: u16,
    #[serde(rename = "statusText")]
    pub status_text: String,
    pub latency: f64,
    #[serde(rename = "nodeRegion")]
    pub node_region: Option<String>,
    #[serde(rename = "nodeId")]
    pub node_id: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyGossipMessage {
    #[serde(rename = "__origin")]
    pub origin: String,
    #[serde(rename = "__broker")]
    pub broker: String,
    #[serde(rename = "__timestamp")]
    pub timestamp: i64,
    pub message_id: String,
    pub topic: Option<String>,
    #[serde(with = "base64_bytes")]
    pub payload: Vec<u8>,
}

mod base64_bytes {
    use base64::{Engine as _, engine::general_purpose};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        general_purpose::STANDARD
            .decode(s)
            .map_err(serde::de::Error::custom)
    }
}

struct PendingLatencyRequest {
    sent_at: i64,
}

enum NodeCommand {
    Stop(oneshot::Sender<()>),
    SendGossip {
        message: String,
    },
    SendLatencyRequest,
    StoreData {
        db_name: String,
        key: String,
        value: Vec<u8>,
        public_key: String,
        signature: String,
    },
    RequestSync {
        since_timestamp: Option<i64>,
    },
}

#[derive(Debug, Clone)]
struct SharedNodeState {
    is_running: bool,
    gossip_messages_received: u64,
    latency_requests_sent: u64,
    latency_responses_received: u64,
    sync_operations: usize,
}

impl Default for SharedNodeState {
    fn default() -> Self {
        Self {
            is_running: true,
            gossip_messages_received: 0,
            latency_requests_sent: 0,
            latency_responses_received: 0,
            sync_operations: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct LiveEndpointSnapshot {
    relay_url: Option<String>,
    relay_status: String,
    local_addrs: Vec<String>,
    endpoint_ticket: Option<String>,
}

pub struct CyberflyNode {
    command_tx: mpsc::Sender<NodeCommand>,
    endpoint: Endpoint,
    memory_lookup: MemoryLookup,
    blob_store: FsStore,
    hooks: CyberflyConnectionHooks,
    live_info: Arc<RwLock<LiveEndpointSnapshot>>,
    node_id: String,
    public_key: String,
    start_time: Instant,
    shared_state: Arc<RwLock<SharedNodeState>>,
    peer_registry: Arc<RwLock<PeerRegistry>>,
    storage: Arc<Storage>,
    crawl_stats: Arc<CrawlStats>,
    _resilience: Arc<NetworkResilience>,
}

impl CyberflyNode {
    pub async fn start(
        data_dir: String,
        wallet_secret_key: Option<String>,
        bootstrap_peers: Vec<String>,
        region: Option<String>,
    ) -> Result<Self> {
        let data_path = PathBuf::from(&data_dir);
        std::fs::create_dir_all(&data_path)?;

        let secret_key = if let Some(sk_hex) = wallet_secret_key {
            let sk_bytes = hex::decode(sk_hex.trim())?;
            let sk_array: [u8; 32] = sk_bytes
                .try_into()
                .map_err(|_| anyhow!("invalid secret key length (expected 32 bytes)"))?;
            SecretKey::try_from(&sk_array[..])?
        } else {
            let key_path = data_path.join("secret_key");
            if key_path.exists() {
                let key_bytes = std::fs::read(&key_path)?;
                if key_bytes.len() < 32 {
                    return Err(anyhow!("corrupt secret_key file (< 32 bytes)"));
                }
                SecretKey::try_from(&key_bytes[0..32])?
            } else {
                let key = SecretKey::generate();
                std::fs::write(&key_path, key.to_bytes())?;
                key
            }
        };

        let public_key_hex = hex::encode(secret_key.public().as_bytes());
        let signing_key = SigningKey::from_bytes(&secret_key.to_bytes());
        let storage = Arc::new(Storage::new(data_path.join("sled_db"))?);

        let memory_lookup = MemoryLookup::new();
        let hooks = CyberflyConnectionHooks::new();

        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret_key)
            .address_lookup(DhtAddressLookup::builder())
            .address_lookup(MdnsAddressLookup::builder())
            .address_lookup(memory_lookup.clone())
            .hooks(hooks.clone())
            .relay_mode(RelayMode::Default)
            .bind()
            .await?;

        let node_id = endpoint.id();
        let node_id_str = node_id.to_string();
        info!("Started Cyberfly Waft node (iroh 1.6): {node_id_str}");

        let _ = tokio::time::timeout(Duration::from_secs(2), endpoint.online()).await;
        let initial_addr = endpoint.addr();
        let initial_relay = initial_addr.relay_urls().next().map(ToString::to_string);
        let initial_local_addrs: Vec<String> =
            initial_addr.ip_addrs().map(ToString::to_string).collect();
        let initial_ticket = EndpointTicket::from(initial_addr).to_string();
        let live_info = Arc::new(RwLock::new(LiveEndpointSnapshot {
            relay_url: initial_relay.clone(),
            relay_status: if initial_relay.is_some() {
                "Connected".to_owned()
            } else {
                "Connecting".to_owned()
            },
            local_addrs: initial_local_addrs,
            endpoint_ticket: Some(initial_ticket),
        }));
        spawn_endpoint_watchers(endpoint.clone(), live_info.clone());

        let blob_store = FsStore::load(&data_path.join("blobs")).await?;
        let blobs = BlobsProtocol::new(&blob_store, None);
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, blobs)
            .accept(iroh_gossip::ALPN, gossip.clone())
            .spawn();

        let mut all_bootstrap_strings: Vec<String> = DEFAULT_BOOTSTRAP_PEERS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        for extra in bootstrap_peers {
            if !extra.trim().is_empty() && !all_bootstrap_strings.contains(&extra) {
                all_bootstrap_strings.push(extra);
            }
        }

        let mut bootstrap_node_ids = Vec::new();
        for peer_str in &all_bootstrap_strings {
            if let Some((id_part, _)) = peer_str.split_once('@')
                && let Ok(peer_id) = id_part.parse::<EndpointId>()
                && peer_id != node_id
            {
                bootstrap_node_ids.push(peer_id);
            }
        }

        let peer_registry = Arc::new(RwLock::new(PeerRegistry::new(node_id_str.clone())));
        for pid in &bootstrap_node_ids {
            peer_registry.write().register_connected_peer(pid.to_string());
        }

        let shared_state = Arc::new(RwLock::new(SharedNodeState::default()));
        let resilience = Arc::new(NetworkResilience::new());
        resilience.clone().start_background();
        resilience
            .clone()
            .start_bootstrap_reconnects(endpoint.clone(), all_bootstrap_strings.clone());

        for peer_str in &all_bootstrap_strings {
            if let Some((id_str, addr_str)) = peer_str.split_once('@')
                && let Ok(peer_id) = id_str.parse::<EndpointId>()
                && peer_id != node_id
            {
                let ep = endpoint.clone();
                let addr = addr_str.to_owned();
                let res = resilience.clone();
                tokio::spawn(async move {
                    let jitter_ms = rand::rng().random_range(0..=1000u64);
                    tokio::time::sleep(Duration::from_millis(jitter_ms)).await;
                    let _ = tokio::time::timeout(
                        Duration::from_secs(5),
                        connect_peer(ep, peer_id, Some(addr), res),
                    )
                    .await;
                });
            }
        }

        let (command_tx, command_rx) = mpsc::channel(100);

        let task_storage = storage.clone();
        let task_node_id = node_id_str.clone();
        let task_pub = public_key_hex.clone();
        let task_state = shared_state.clone();
        let task_registry = peer_registry.clone();
        let task_resilience = resilience.clone();
        let crawl_stats = Arc::new(CrawlStats::default());
        let task_crawl_stats = crawl_stats.clone();

        let task_ep = endpoint.clone();
        tokio::spawn(async move {
            run_node_loop(
                task_ep,
                router,
                gossip,
                task_storage,
                command_rx,
                task_node_id,
                task_pub,
                bootstrap_node_ids,
                signing_key,
                region,
                task_resilience,
                task_state,
                task_registry,
                task_crawl_stats,
            )
            .await;
        });

        Ok(Self {
            command_tx,
            endpoint,
            memory_lookup,
            blob_store,
            hooks,
            live_info,
            node_id: node_id_str,
            public_key: public_key_hex,
            start_time: Instant::now(),
            shared_state,
            peer_registry,
            storage,
            crawl_stats,
            _resilience: resilience,
        })
    }

    pub fn node_info(&self) -> NodeInfo {
        let live = self.live_info.read().clone();
        let (udp_rx_bytes, udp_tx_bytes) = self.hooks.udp_totals();
        let fresh_addr = self.endpoint.addr();
        let ticket = live
            .endpoint_ticket
            .or_else(|| Some(EndpointTicket::from(fresh_addr.clone()).to_string()));
        let local_addrs = if live.local_addrs.is_empty() {
            fresh_addr.ip_addrs().map(ToString::to_string).collect()
        } else {
            live.local_addrs
        };
        NodeInfo {
            node_id: self.node_id.clone(),
            public_key: self.public_key.clone(),
            relay_url: live
                .relay_url
                .or_else(|| fresh_addr.relay_urls().next().map(ToString::to_string)),
            relay_status: live.relay_status,
            endpoint_ticket: ticket,
            local_addrs,
            version: NODE_VERSION.to_owned(),
            is_running: self.shared_state.read().is_running,
            udp_rx_bytes,
            udp_tx_bytes,
        }
    }

    pub fn get_status_sync(&self) -> NodeStatus {
        let state = self.shared_state.read().clone();
        let peer_count = self.peer_registry.read().peer_count() as u32;
        NodeStatus {
            is_running: state.is_running,
            is_starting: false,
            node_id: Some(self.node_id.clone()),
            health: if state.is_running {
                "healthy".to_owned()
            } else {
                "stopped".to_owned()
            },
            connected_peers: peer_count,
            discovered_peers: peer_count,
            uptime_seconds: self.start_time.elapsed().as_secs(),
            gossip_messages_received: state.gossip_messages_received,
            storage_size_bytes: self.storage.size_bytes().unwrap_or(0),
            total_keys: self.storage.key_count().unwrap_or(0),
            total_operations: self.storage.operation_count().unwrap_or(0),
            sync_operations: state.sync_operations as u32,
            latency_requests_sent: state.latency_requests_sent,
            latency_responses_received: state.latency_responses_received,
            crawl_tasks_completed: self
                .crawl_stats
                .tasks_completed
                .load(std::sync::atomic::Ordering::Relaxed),
            crawl_domains_verified: self
                .crawl_stats
                .domains_verified
                .load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    pub fn get_peers_sync(&self) -> Vec<PeerInfo> {
        self.peer_registry
            .read()
            .get_all_peers()
            .into_iter()
            .map(|p| {
                let path_meta = self.hooks.lookup_peer_path(&p.node_id);
                let (transport_kind, path_rtt_ms, live_addr) = match path_meta {
                    Some((k, rtt, addr)) => (Some(k), rtt, addr),
                    None => (None, None, None),
                };
                PeerInfo {
                    node_id: p.node_id.clone(),
                    public_key: p.public_key.clone(),
                    address: p.address.clone().or(live_addr),
                    region: p.region.clone(),
                    version: p.version.clone(),
                    latency_ms: p.latency_ms.or(path_rtt_ms),
                    transport_kind,
                    path_rtt_ms,
                    is_mobile: p
                        .version
                        .as_deref()
                        .is_some_and(|v| v.contains("mobile") || v.contains("waft")),
                    is_connected: true,
                }
            })
            .collect()
    }

    pub fn get_connection_paths(&self) -> Vec<ConnectionPathInfo> {
        self.hooks.active_paths()
    }

    pub fn endpoint_ticket(&self) -> String {
        EndpointTicket::from(self.endpoint.addr()).to_string()
    }

    /// Dial a remote peer from an `EndpointTicket`, `BlobTicket`, `node_id@ip:port`, or bare `EndpointId`.
    pub async fn dial_peer_target(&self, raw_target: &str) -> Result<String> {
        let ep_addr = parse_dial_target(raw_target)?;
        let peer_id = ep_addr.id;
        self.memory_lookup.add_endpoint_info(ep_addr.clone());

        let conn = tokio::time::timeout(
            Duration::from_secs(12),
            self.endpoint.connect(ep_addr.clone(), iroh_gossip::ALPN),
        )
        .await
        .map_err(|_| anyhow!("dial timed out after 12s"))??;

        let paths = conn.paths();
        let (kind, selected_addr, rtt_ms) = summarize_paths(&paths);
        let addr_display = selected_addr.or_else(|| ep_addr.ip_addrs().next().map(ToString::to_string));

        let pid_str = peer_id.to_string();
        self.peer_registry
            .write()
            .register_peer_from_list(pid_str.clone(), addr_display, None);
        if let Some(rtt) = rtt_ms {
            self.peer_registry.write().update_latency(&pid_str, rtt);
        }

        Ok(match rtt_ms {
            Some(rtt) => format!("Connected to {} via {kind} ({rtt} ms)", peer_id.fmt_short()),
            None => format!("Connected to {} via {kind}", peer_id.fmt_short()),
        })
    }

    /// Add bytes to the BLAKE3-verified `iroh-blobs` store and produce a shareable `BlobTicket`.
    pub async fn add_blob(&self, data: Vec<u8>, label: Option<String>) -> Result<BlobRecord> {
        let size_bytes = data.len() as u64;
        let tag = self.blob_store.blobs().add_bytes(Bytes::from(data)).with_tag().await?;
        let hash_str = tag.hash.to_string();
        let clean_label = label.and_then(|l| {
            let t = l.trim().to_owned();
            if t.is_empty() { None } else { Some(t) }
        });
        if let Some(ref lbl) = clean_label {
            let _ = self.storage.put_blob_label(&hash_str, lbl);
        }
        let ticket = BlobTicket::new(self.endpoint.addr(), tag.hash, tag.format).to_string();
        Ok(BlobRecord {
            hash: hash_str,
            size_bytes,
            ticket,
            label: clean_label,
        })
    }

    /// Download and BLAKE3-verify a blob from a peer using an `iroh-blobs` `BlobTicket`.
    pub async fn download_blob_ticket(
        &self,
        ticket_str: &str,
        label: Option<String>,
    ) -> Result<BlobRecord> {
        let ticket: BlobTicket = ticket_str
            .trim()
            .parse()
            .map_err(|e| anyhow!("invalid BlobTicket: {e}"))?;
        self.memory_lookup.add_endpoint_info(ticket.addr().clone());

        let downloader = self.blob_store.downloader(&self.endpoint);
        downloader
            .download(ticket.hash_and_format(), Some(ticket.addr().id))
            .await?;
        self.blob_store
            .tags()
            .create(ticket.hash_and_format())
            .await?;

        let size_bytes = match self.blob_store.blobs().status(ticket.hash()).await? {
            BlobStatus::Complete { size } => size,
            _ => 0,
        };
        let hash_str = ticket.hash().to_string();
        let clean_label = label.and_then(|l| {
            let t = l.trim().to_owned();
            if t.is_empty() { None } else { Some(t) }
        });
        if let Some(ref lbl) = clean_label {
            let _ = self.storage.put_blob_label(&hash_str, lbl);
        }
        let share_ticket =
            BlobTicket::new(self.endpoint.addr(), ticket.hash(), ticket.format()).to_string();
        Ok(BlobRecord {
            hash: hash_str,
            size_bytes,
            ticket: share_ticket,
            label: clean_label.or_else(|| self.storage.get_blob_label(&ticket.hash().to_string()).ok().flatten()),
        })
    }

    /// Read verified bytes for a local blob by hex/base32 BLAKE3 hash.
    pub async fn read_blob(&self, hash_str: &str) -> Result<Vec<u8>> {
        let hash: Hash = hash_str
            .trim()
            .parse()
            .map_err(|e| anyhow!("invalid BLAKE3 hash: {e}"))?;
        let bytes = self.blob_store.blobs().get_bytes(hash).await?;
        Ok(bytes.to_vec())
    }

    /// List non-empty blobs currently stored locally along with shareable `BlobTicket`s.
    pub async fn list_blobs(&self) -> Result<Vec<BlobRecord>> {
        let hashes = self.blob_store.blobs().list().hashes().await?;
        let ep_addr = self.endpoint.addr();
        let mut records = Vec::new();
        for hash in hashes {
            if hash == Hash::EMPTY {
                continue;
            }
            let size_bytes = match self.blob_store.blobs().status(hash).await? {
                BlobStatus::Complete { size } => size,
                _ => continue,
            };
            let hash_str = hash.to_string();
            let ticket = BlobTicket::new(ep_addr.clone(), hash, BlobFormat::Raw).to_string();
            let label = self.storage.get_blob_label(&hash_str).ok().flatten();
            records.push(BlobRecord {
                hash: hash_str,
                size_bytes,
                ticket,
                label,
            });
        }
        Ok(records)
    }

    pub async fn send_gossip(&self, message: String) -> Result<()> {
        self.command_tx
            .send(NodeCommand::SendGossip { message })
            .await?;
        Ok(())
    }

    pub async fn send_latency_request(&self) -> Result<()> {
        self.command_tx.send(NodeCommand::SendLatencyRequest).await?;
        Ok(())
    }

    pub async fn store_data(
        &self,
        db_name: String,
        key: String,
        value: Vec<u8>,
        public_key: String,
        signature: String,
    ) -> Result<()> {
        self.command_tx
            .send(NodeCommand::StoreData {
                db_name,
                key,
                value,
                public_key,
                signature,
            })
            .await?;
        Ok(())
    }

    pub async fn request_sync(&self, since_timestamp: Option<i64>) -> Result<()> {
        self.command_tx
            .send(NodeCommand::RequestSync { since_timestamp })
            .await?;
        Ok(())
    }

    pub fn list_databases(&self) -> Result<Vec<String>> {
        self.storage.list_databases()
    }

    pub fn list_keys(&self, db_name: &str) -> Result<Vec<String>> {
        self.storage.list_keys(db_name)
    }

    pub fn get_all_entries(&self, db_name: &str) -> Result<Vec<DbEntry>> {
        let keys = self.storage.list_keys(db_name)?;
        let now = Utc::now().timestamp_millis();
        let mut entries = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(bytes) = self.storage.get(db_name, &key)? {
                let value = String::from_utf8(bytes.clone())
                    .unwrap_or_else(|_| format!("0x{}", hex::encode(&bytes)));
                let store_type = if value.trim_start().starts_with('{')
                    || value.trim_start().starts_with('[')
                {
                    "json".to_owned()
                } else {
                    "string".to_owned()
                };
                entries.push(DbEntry {
                    db_name: db_name.to_owned(),
                    key,
                    value,
                    store_type,
                    timestamp: now,
                });
            }
        }
        Ok(entries)
    }

    pub fn get_all_data(&self) -> Result<Vec<DbEntry>> {
        let mut all = Vec::new();
        for db in self.storage.list_databases()? {
            all.extend(self.get_all_entries(&db)?);
        }
        Ok(all)
    }

    pub fn delete_data(&self, db_name: &str, key: &str) -> Result<()> {
        self.storage.delete(db_name, key)?;
        let _ = self.storage.flush();
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        self.shared_state.write().is_running = false;
        let (tx, rx) = oneshot::channel();
        let _ = self.command_tx.send(NodeCommand::Stop(tx)).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), rx).await;
        Ok(())
    }
}

fn spawn_endpoint_watchers(endpoint: Endpoint, live_info: Arc<RwLock<LiveEndpointSnapshot>>) {
    let ep_addr = endpoint.clone();
    let live_addr = live_info.clone();
    tokio::spawn(async move {
        let mut addr_stream = ep_addr.watch_addr().stream();
        while let Some(addr) = addr_stream.next().await {
            let mut guard = live_addr.write();
            guard.relay_url = addr.relay_urls().next().map(ToString::to_string);
            guard.local_addrs = addr.ip_addrs().map(ToString::to_string).collect();
            guard.endpoint_ticket = Some(EndpointTicket::from(addr).to_string());
        }
    });

    tokio::spawn(async move {
        let mut relay_stream = endpoint.home_relay_status().stream();
        while let Some(statuses) = relay_stream.next().await {
            let status_text = if statuses.is_empty() {
                "Disconnected".to_owned()
            } else {
                statuses
                    .iter()
                    .map(|status| {
                        if status.is_connected() {
                            format!("Connected ({})", status.url())
                        } else if let Some(reason) = status.auth_denied_reason() {
                            format!("Auth denied: {reason}")
                        } else if let Some(err) = status.last_error() {
                            format!("Error: {err}")
                        } else {
                            "Connecting".to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            live_info.write().relay_status = status_text;
        }
    });
}

async fn connect_peer(
    endpoint: Endpoint,
    peer_id: EndpointId,
    addr_opt: Option<String>,
    resilience: Arc<NetworkResilience>,
) -> Result<()> {
    if resilience.should_skip_backoff(&peer_id) {
        return Err(anyhow!("peer in backoff"));
    }
    if !resilience.allow_connection_attempt() {
        return Err(anyhow!("connection cycle limit reached"));
    }

    let result = if let Some(addr_str) = addr_opt
        && let Ok(sock) = addr_str.parse::<std::net::SocketAddr>()
    {
        let ep_addr = EndpointAddr::from_parts(peer_id, vec![TransportAddr::Ip(sock)]);
        endpoint.connect(ep_addr, iroh_gossip::ALPN).await
    } else {
        endpoint.connect(peer_id, iroh_gossip::ALPN).await
    };

    match result {
        Ok(_) => {
            resilience.record_success(peer_id);
            Ok(())
        }
        Err(e) => {
            resilience.record_failure(peer_id);
            Err(anyhow!(e))
        }
    }
}

/// Prevent SSRF from incoming latency probe requests targeting local/private networks.
fn is_safe_public_http_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".local") || lower.ends_with(".internal") {
        return false;
    }
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                !(v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast())
            }
            IpAddr::V6(v6) => {
                !(v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80)
            }
        };
    }
    true
}

#[allow(clippy::too_many_arguments)]
async fn run_node_loop(
    endpoint: Endpoint,
    router: Router,
    gossip: Gossip,
    storage: Arc<Storage>,
    mut command_rx: mpsc::Receiver<NodeCommand>,
    node_id: String,
    public_key: String,
    bootstrap_peers: Vec<EndpointId>,
    signing_key: SigningKey,
    region: Option<String>,
    resilience: Arc<NetworkResilience>,
    shared_state: Arc<RwLock<SharedNodeState>>,
    peer_registry: Arc<RwLock<PeerRegistry>>,
    crawl_stats: Arc<CrawlStats>,
) {
    let sync_manager = Arc::new(SyncManager::new(storage.clone(), node_id.clone()));
    if let Err(e) = sync_manager.sync_store().load_from_storage().await {
        error!("Failed loading persisted operations: {e}");
    }

    let pending_latency: Arc<RwLock<HashMap<String, PendingLatencyRequest>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let connected_peers: Arc<DashMap<String, Instant>> = Arc::new(DashMap::new());

    // Periodic cleanup & stats refresh
    {
        let pending_cleanup = pending_latency.clone();
        let connected_cleanup = connected_peers.clone();
        let storage_refresh = storage.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            loop {
                interval.tick().await;
                let now_ms = Utc::now().timestamp_millis();
                pending_cleanup
                    .write()
                    .retain(|_, req| now_ms.saturating_sub(req.sent_at) < 60_000);
                let now = Instant::now();
                connected_cleanup.retain(|_, last| now.duration_since(*last) < Duration::from_secs(600));
                storage_refresh.refresh_stats();
            }
        });
    }

    let data_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));
    let discovery_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));
    let sync_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));
    let peer_discovery_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));
    let improved_discovery_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));
    let latency_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));

    // 1. Data & Latency topic
    if let Ok(topic) = gossip
        .subscribe(TopicId::from_bytes(*DATA_TOPIC), bootstrap_peers.clone())
        .await
    {
        let (sender, mut receiver) = topic.split();
        *data_sender.lock().await = Some(sender);
        let state = shared_state.clone();
        let registry = peer_registry.clone();
        let pending = pending_latency.clone();
        let sk = signing_key.clone();
        let nid = node_id.clone();
        let pk = public_key.clone();
        let reg = region.clone();
        let ds = data_sender.clone();
        let conn = connected_peers.clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.next().await {
                match event {
                    Ok(GossipEvent::Received(msg)) => {
                        state.write().gossip_messages_received += 1;
                        if let Ok(gossip_msg) = serde_json::from_slice::<GossipMessage>(&msg.content) {
                            match gossip_msg {
                                GossipMessage::Custom { from, content, .. } => {
                                    info!("Gossip [{from}]: {content}");
                                }
                                GossipMessage::LatencyRequest {
                                    request_id,
                                    from_node_id,
                                    public_key,
                                    sent_at,
                                    signature,
                                } => {
                                    let req = LatencyRequest {
                                        request_id: request_id.clone(),
                                        from_node_id,
                                        public_key,
                                        sent_at,
                                        signature,
                                    };
                                    if req.verify().unwrap_or(false) {
                                        let mut resp = LatencyResponse::new(
                                            request_id,
                                            nid.clone(),
                                            pk.clone(),
                                            reg.clone(),
                                        );
                                        resp.sign(&sk);
                                        let wire = GossipMessage::LatencyResponse {
                                            request_id: resp.request_id,
                                            from_node_id: resp.from_node_id,
                                            public_key: resp.public_key,
                                            region: resp.region,
                                            responded_at: resp.responded_at,
                                            signature: resp.signature,
                                        };
                                        if let Some(s) = ds.lock().await.as_ref()
                                            && let Ok(bytes) = serde_json::to_vec(&wire)
                                        {
                                            let _ = s.broadcast(Bytes::from(bytes)).await;
                                        }
                                    }
                                }
                                GossipMessage::LatencyResponse {
                                    request_id,
                                    from_node_id,
                                    public_key,
                                    region,
                                    responded_at,
                                    signature,
                                } => {
                                    let resp = LatencyResponse {
                                        request_id: request_id.clone(),
                                        from_node_id: from_node_id.clone(),
                                        public_key,
                                        region,
                                        responded_at,
                                        signature,
                                    };
                                    if resp.verify().unwrap_or(false)
                                        && let Some(req) = pending.write().remove(&request_id)
                                    {
                                        let rtt = Utc::now()
                                            .timestamp_millis()
                                            .saturating_sub(req.sent_at)
                                            .max(0) as u64;
                                        let one_way = rtt / 2;
                                        state.write().latency_responses_received += 1;
                                        registry.write().update_latency(&from_node_id, one_way);
                                    }
                                }
                            }
                        }
                    }
                    Ok(GossipEvent::NeighborUp(peer)) => {
                        let pid = peer.to_string();
                        conn.insert(pid.clone(), Instant::now());
                        registry.write().register_connected_peer(pid);
                    }
                    Ok(GossipEvent::NeighborDown(peer)) => {
                        let pid = peer.to_string();
                        conn.remove(&pid);
                        registry.write().unregister_peer(&pid);
                    }
                    _ => {}
                }
            }
        });
    }

    // 2. Discovery v1 topic
    if let Ok(topic) = gossip
        .subscribe(TopicId::from_bytes(*DISCOVERY_TOPIC), bootstrap_peers.clone())
        .await
    {
        let (sender, mut receiver) = topic.split();
        *discovery_sender.lock().await = Some(sender);
        let registry = peer_registry.clone();
        let ep = endpoint.clone();
        let res = resilience.clone();
        tokio::spawn(async move {
            while let Some(event) = receiver.next().await {
                if let Ok(GossipEvent::Received(msg)) = event
                    && let Ok(DiscoveryMessage::Announce(ann)) = serde_json::from_slice(&msg.content)
                    && registry.write().process_announcement(&ann)
                    && let Ok(peer_id) = ann.node_id.parse::<EndpointId>()
                {
                    let ep2 = ep.clone();
                    let res2 = res.clone();
                    let addr = ann.address.clone();
                    tokio::spawn(async move {
                        let _ = connect_peer(ep2, peer_id, addr, res2).await;
                    });
                }
            }
        });
    }

    // 3. Peer List Discovery topic
    if let Ok(topic) = gossip
        .subscribe(TopicId::from_bytes(*PEER_DISCOVERY_TOPIC), bootstrap_peers.clone())
        .await
    {
        let (sender, mut receiver) = topic.split();
        *peer_discovery_sender.lock().await = Some(sender);
        let registry = peer_registry.clone();
        let ep = endpoint.clone();
        let res = resilience.clone();
        let local_id = node_id.clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.next().await {
                let Ok(GossipEvent::Received(msg)) = event else {
                    continue;
                };
                if let Ok(desktop_ann) =
                    serde_json::from_slice::<PeerDiscoveryAnnouncement>(&msg.content)
                {
                    if desktop_ann.node_id != local_id {
                        let _ = registry.write().register_peer_from_list(
                            desktop_ann.node_id,
                            None,
                            Some(desktop_ann.region),
                        );
                    }
                    for entry in desktop_ann.connected_peers {
                        if let Some((pid_str, addr_str)) = entry.split_once('@')
                            && pid_str != local_id
                            && registry.write().register_peer_from_list(
                                pid_str.to_owned(),
                                Some(addr_str.to_owned()),
                                None,
                            )
                            && let Ok(peer_id) = pid_str.parse::<EndpointId>()
                        {
                            let ep2 = ep.clone();
                            let res2 = res.clone();
                            let addr = addr_str.to_owned();
                            tokio::spawn(async move {
                                let _ = connect_peer(ep2, peer_id, Some(addr), res2).await;
                            });
                        }
                    }
                } else if let Ok(DiscoveryMessage::PeerList(list_ann)) =
                    serde_json::from_slice::<DiscoveryMessage>(&msg.content)
                    && list_ann.verify().unwrap_or(false)
                {
                    for entry in list_ann.peers {
                        let (pid_str, addr_opt) = match entry.split_once('@') {
                            Some((id, addr)) => (id, Some(addr.to_owned())),
                            None => (entry.as_str(), None),
                        };
                        if pid_str != local_id
                            && registry.write().register_peer_from_list(
                                pid_str.to_owned(),
                                addr_opt.clone(),
                                None,
                            )
                            && let Ok(peer_id) = pid_str.parse::<EndpointId>()
                        {
                            let ep2 = ep.clone();
                            let res2 = res.clone();
                            tokio::spawn(async move {
                                let _ = connect_peer(ep2, peer_id, addr_opt, res2).await;
                            });
                        }
                    }
                }
            }
        });
    }

    // 4. Improved Discovery v2 (postcard + Ed25519)
    if let Ok(topic) = gossip
        .subscribe(
            TopicId::from_bytes(*IMPROVED_DISCOVERY_TOPIC),
            bootstrap_peers.clone(),
        )
        .await
    {
        let (sender, mut receiver) = topic.split();
        *improved_discovery_sender.lock().await = Some(sender);
        let registry = peer_registry.clone();
        let ep = endpoint.clone();
        let res = resilience.clone();
        let local_id = node_id.clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.next().await {
                if let Ok(GossipEvent::Received(msg)) = event
                    && let Ok((verifying_key, d_node)) =
                        SignedDiscoveryMessage::verify_and_decode(&msg.content)
                    && let Ok(expected_ep) = EndpointId::from_bytes(verifying_key.as_bytes())
                    && expected_ep == d_node.node_id
                {
                    let pid = d_node.node_id.to_string();
                    if pid != local_id {
                        let is_new = registry.write().register_peer_from_list(
                            pid,
                            None,
                            Some(d_node.region),
                        );
                        if is_new {
                            let ep2 = ep.clone();
                            let res2 = res.clone();
                            tokio::spawn(async move {
                                let _ = connect_peer(ep2, d_node.node_id, None, res2).await;
                            });
                        }
                    }
                }
            }
        });
    }

    // 5. Sync topic
    if let Ok(topic) = gossip
        .subscribe(TopicId::from_bytes(*SYNC_TOPIC), bootstrap_peers.clone())
        .await
    {
        let (sender, mut receiver) = topic.split();
        *sync_sender.lock().await = Some(sender);
        let sm = sync_manager.clone();
        let ss = sync_sender.clone();
        let state = shared_state.clone();

        tokio::spawn(async move {
            while let Some(event) = receiver.next().await {
                if let Ok(GossipEvent::Received(msg)) = event
                    && let Ok(sync_msg) = serde_json::from_slice::<SyncMessage>(&msg.content)
                {
                    state.write().sync_operations += 1;
                    if let Ok(Some(reply)) = sm
                        .handle_sync_message(sync_msg, &msg.delivered_from.to_string())
                        .await
                        && let Some(s) = ss.lock().await.as_ref()
                        && let Ok(bytes) = serde_json::to_vec(&reply)
                    {
                        let _ = s.broadcast(Bytes::from(bytes)).await;
                    }
                }
            }
        });
    }

    // 6. Latency HTTP Probe topic (whitelisted + SSRF-hardened)
    if let Ok(topic) = gossip
        .subscribe(TopicId::from_bytes(*LATENCY_TOPIC), bootstrap_peers.clone())
        .await
    {
        let (sender, mut receiver) = topic.split();
        *latency_sender.lock().await = Some(sender);
        let ls = latency_sender.clone();
        let nid = node_id.clone();
        let reg = region.clone();
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();

        tokio::spawn(async move {
            while let Some(event) = receiver.next().await {
                let Ok(GossipEvent::Received(msg)) = event else {
                    continue;
                };
                let Ok(req) = serde_json::from_slice::<SignedLatencyRequest>(&msg.content) else {
                    continue;
                };
                let authorized = WHITELISTED_KEYS.contains(&req.pubkey.as_str())
                    && serde_json::to_vec(&req.data).is_ok_and(|bytes| {
                        crypto::verify_signature(&req.pubkey, &bytes, &req.sig).unwrap_or(false)
                    });
                if !authorized || !is_safe_public_http_url(&req.data.url) {
                    continue;
                }

                let client = http_client.clone();
                let sender_arc = ls.clone();
                let node_id_c = nid.clone();
                let region_c = reg.clone();
                tokio::spawn(async move {
                    let start = Instant::now();
                    let method = req
                        .data
                        .method
                        .as_deref()
                        .and_then(|m| reqwest::Method::from_bytes(m.as_bytes()).ok())
                        .unwrap_or(reqwest::Method::GET);
                    let mut builder = client.request(method, &req.data.url);
                    for (k, v) in req.data.headers {
                        builder = builder.header(k, v);
                    }
                    if let Some(body) = req.data.body {
                        builder = builder.body(body);
                    }

                    let resp_payload = match builder.send().await {
                        Ok(resp) => {
                            let status = resp.status();
                            let _ = resp.bytes().await;
                            FetchLatencyResponse {
                                request_id: req.data.request_id,
                                status: status.as_u16(),
                                status_text: status.canonical_reason().unwrap_or("").to_owned(),
                                latency: start.elapsed().as_secs_f64() * 1000.0,
                                node_region: region_c,
                                node_id: node_id_c.clone(),
                                error: None,
                            }
                        }
                        Err(e) => FetchLatencyResponse {
                            request_id: req.data.request_id,
                            status: 500,
                            status_text: "Error".to_owned(),
                            latency: start.elapsed().as_secs_f64() * 1000.0,
                            node_region: region_c,
                            node_id: node_id_c.clone(),
                            error: Some(e.to_string()),
                        },
                    };

                    if let Ok(inner_bytes) = serde_json::to_vec(&resp_payload) {
                        let wrapped = LatencyGossipMessage {
                            origin: "local".to_owned(),
                            broker: node_id_c,
                            timestamp: Utc::now().timestamp_millis(),
                            message_id: uuid::Uuid::new_v4().to_string(),
                            topic: Some("api-latency".to_owned()),
                            payload: inner_bytes,
                        };
                        if let Ok(out) = serde_json::to_vec(&wrapped)
                            && let Some(s) = sender_arc.lock().await.as_ref()
                        {
                            let _ = s.broadcast(Bytes::from(out)).await;
                        }
                    }
                });
            }
        });
    }

    // 7. Qefro Intel Distributed Crawl Mesh (whitelisted Ed25519 coordinator + SSRF-hardened)
    {
        let crawl_jobs_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));
        let crawl_results_sender: Arc<Mutex<Option<GossipSender>>> = Arc::new(Mutex::new(None));

        if let Ok(res_topic) = gossip
            .subscribe(
                TopicId::from_bytes(CYBERFLY_CRAWL_RESULTS_TOPIC_BYTES),
                bootstrap_peers.clone(),
            )
            .await
        {
            let (sender, mut receiver) = res_topic.split();
            *crawl_results_sender.lock().await = Some(sender);
            // Keep results subscription alive on the gossip mesh
            tokio::spawn(async move {
                while let Some(_ev) = receiver.next().await {}
            });
        }

        if let Ok(jobs_topic) = gossip
            .subscribe(
                TopicId::from_bytes(CYBERFLY_CRAWL_JOBS_TOPIC_BYTES),
                bootstrap_peers.clone(),
            )
            .await
        {
            let (sender, mut receiver) = jobs_topic.split();
            *crawl_jobs_sender.lock().await = Some(sender);
            let crawl_worker = CrawlMeshWorker::new(
                signing_key.clone(),
                crawl_jobs_sender.clone(),
                crawl_results_sender.clone(),
                crawl_stats.clone(),
            );
            let local_ep_id = endpoint.id();
            tokio::spawn(async move {
                while let Some(event) = receiver.next().await {
                    let Ok(GossipEvent::Received(msg)) = event else {
                        continue;
                    };
                    if msg.delivered_from == local_ep_id {
                        continue;
                    }
                    crawl_worker.handle_job_gossip(&msg.content);
                }
            });
        }

        // Periodically rejoin bootstrap & discovered peers on both crawl gossip topics
        // so HyParView overlays self-heal after relay/gateway reconnects.
        {
            let jobs_s = crawl_jobs_sender.clone();
            let res_s = crawl_results_sender.clone();
            let registry = peer_registry.clone();
            let boot = bootstrap_peers.clone();
            let self_ep = endpoint.id();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(30));
                loop {
                    interval.tick().await;
                    let mut peer_set: std::collections::HashSet<EndpointId> =
                        boot.iter().copied().collect();
                    for entry in registry.read().get_peer_list_for_broadcast() {
                        let id_str = entry.split('@').next().unwrap_or(&entry);
                        if let Ok(pid) = id_str.parse::<EndpointId>() {
                            peer_set.insert(pid);
                        }
                    }
                    peer_set.remove(&self_ep);
                    let peers: Vec<EndpointId> = peer_set.into_iter().collect();
                    if !peers.is_empty() {
                        if let Some(s) = jobs_s.lock().await.as_ref() {
                            let _ = s.join_peers(peers.clone()).await;
                        }
                        if let Some(s) = res_s.lock().await.as_ref() {
                            let _ = s.join_peers(peers).await;
                        }
                    }
                }
            });
        }
    }

    // Initial bootstrap sync after 5s
    {
        let sm = sync_manager.clone();
        let ss = sync_sender.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let req = sm.create_sync_request(None);
            if let Some(s) = ss.lock().await.as_ref()
                && let Ok(bytes) = serde_json::to_vec(&req)
            {
                let _ = s.broadcast(Bytes::from(bytes)).await;
            }
        });
    }

    // Periodic peer announcements (v1 + peer-list + v2 postcard)
    {
        let ds = discovery_sender.clone();
        let pds = peer_discovery_sender.clone();
        let ids = improved_discovery_sender.clone();
        let registry = peer_registry.clone();
        let nid = node_id.clone();
        let pk = public_key.clone();
        let sk = signing_key.clone();
        let ep_id = endpoint.id();
        let reg = region.clone();
        let counter = Arc::new(AtomicU32::new(0));

        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(ANNOUNCE_INTERVAL_SECS));
            loop {
                interval.tick().await;
                let mut ann = PeerAnnouncement::new(
                    nid.clone(),
                    pk.clone(),
                    None,
                    NodeCapabilities::client_node(),
                    reg.clone(),
                    Some(NODE_VERSION.to_owned()),
                );
                ann.sign(&sk);
                if let Some(s) = ds.lock().await.as_ref()
                    && let Ok(bytes) = serde_json::to_vec(&DiscoveryMessage::Announce(ann))
                {
                    let _ = s.broadcast(Bytes::from(bytes)).await;
                }

                let peer_list = registry.read().get_peer_list_for_broadcast();
                if !peer_list.is_empty() {
                    let mut list_ann = PeerListAnnouncement::new(nid.clone(), pk.clone(), peer_list);
                    list_ann.sign(&sk);
                    if let Some(s) = pds.lock().await.as_ref()
                        && let Ok(bytes) = serde_json::to_vec(&DiscoveryMessage::PeerList(list_ann))
                    {
                        let _ = s.broadcast(Bytes::from(bytes)).await;
                    }
                }

                let d_node = DiscoveryNode {
                    name: format!("cyberfly-waft-{}", &nid[..8.min(nid.len())]),
                    node_id: ep_id,
                    count: counter.fetch_add(1, Ordering::Relaxed),
                    region: reg.clone().unwrap_or_else(|| "unknown".to_owned()),
                    capabilities: NodeCapabilities::client_node(),
                };
                if let Ok(encoded) = SignedDiscoveryMessage::sign_and_encode(&sk, &d_node)
                    && let Some(s) = ids.lock().await.as_ref()
                {
                    let _ = s.broadcast(Bytes::from(encoded)).await;
                }

                registry.write().cleanup_expired();
            }
        });
    }

    // Main command loop
    while let Some(cmd) = command_rx.recv().await {
        match cmd {
            NodeCommand::Stop(reply) => {
                let _ = storage.flush();
                let _ = router.shutdown().await;
                let _ = reply.send(());
                break;
            }
            NodeCommand::SendGossip { message } => {
                let msg = GossipMessage::Custom {
                    from: node_id.clone(),
                    content: message,
                    timestamp: Utc::now().timestamp() as u64,
                };
                if let Some(s) = data_sender.lock().await.as_ref()
                    && let Ok(bytes) = serde_json::to_vec(&msg)
                {
                    let _ = s.broadcast(Bytes::from(bytes)).await;
                }
            }
            NodeCommand::SendLatencyRequest => {
                shared_state.write().latency_requests_sent += 1;
                let mut req = LatencyRequest::new(node_id.clone(), public_key.clone());
                req.sign(&signing_key);
                pending_latency.write().insert(
                    req.request_id.clone(),
                    PendingLatencyRequest {
                        sent_at: req.sent_at,
                    },
                );
                let msg = GossipMessage::LatencyRequest {
                    request_id: req.request_id,
                    from_node_id: req.from_node_id,
                    public_key: req.public_key,
                    sent_at: req.sent_at,
                    signature: req.signature,
                };
                if let Some(s) = data_sender.lock().await.as_ref()
                    && let Ok(bytes) = serde_json::to_vec(&msg)
                {
                    let _ = s.broadcast(Bytes::from(bytes)).await;
                }
            }
            NodeCommand::StoreData {
                db_name,
                key,
                value,
                public_key: op_pub,
                signature,
            } => {
                if let Err(e) = storage.put(&db_name, &key, &value) {
                    error!("Failed storing data in sled: {e}");
                    continue;
                }
                let _ = storage.flush();

                let value_str = String::from_utf8_lossy(&value).to_string();
                let store_type = if value_str.trim_start().starts_with('{')
                    || value_str.trim_start().starts_with('[')
                {
                    "Json"
                } else {
                    "String"
                };

                let op = if signature.is_empty() {
                    SignedOperation::create_and_sign(
                        db_name,
                        key,
                        value_str,
                        store_type.to_owned(),
                        &signing_key,
                    )
                } else {
                    SignedOperation::new(
                        db_name,
                        key,
                        value_str,
                        store_type.to_owned(),
                        op_pub,
                        signature,
                    )
                };

                let _ = sync_manager.sync_store().add_operation_unverified(op.clone()).await;
                let sync_msg = sync_manager.create_operation_message(op);
                if let Some(s) = sync_sender.lock().await.as_ref()
                    && let Ok(bytes) = serde_json::to_vec(&sync_msg)
                {
                    let _ = s.broadcast(Bytes::from(bytes)).await;
                }
            }
            NodeCommand::RequestSync { since_timestamp } => {
                let req = sync_manager.create_sync_request(since_timestamp);
                if let Some(s) = sync_sender.lock().await.as_ref()
                    && let Ok(bytes) = serde_json::to_vec(&req)
                {
                    let _ = s.broadcast(Bytes::from(bytes)).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use iroh::SecretKey;

    use super::{is_safe_public_http_url, parse_dial_target};

    #[test]
    fn blocks_ssrf_local_and_private_urls() {
        assert!(!is_safe_public_http_url("http://127.0.0.1:8080/health"));
        assert!(!is_safe_public_http_url("http://169.254.169.254/latest/meta-data"));
        assert!(!is_safe_public_http_url("http://192.168.1.1"));
        assert!(!is_safe_public_http_url("http://localhost:31003/graphql"));
        assert!(!is_safe_public_http_url("file:///etc/passwd"));
        assert!(is_safe_public_http_url("https://api.chainweb-community.org/health"));
    }

    #[test]
    fn parses_endpoint_tickets_peer_addrs_and_ids() {
        let key = SecretKey::generate();
        let id = key.public();
        let bare = parse_dial_target(&id.to_string()).unwrap();
        assert_eq!(bare.id, id);

        let with_ip = parse_dial_target(&format!("{id}@1.2.3.4:31001")).unwrap();
        assert_eq!(with_ip.id, id);
        assert_eq!(with_ip.ip_addrs().count(), 1);

        let ticket = iroh_tickets::endpoint::EndpointTicket::from(with_ip.clone()).to_string();
        let from_ticket = parse_dial_target(&ticket).unwrap();
        assert_eq!(from_ticket.id, id);
        assert_eq!(from_ticket.ip_addrs().count(), 1);

        assert!(parse_dial_target("   ").is_err());
        assert!(parse_dial_target("not-a-valid-target").is_err());
    }
}
