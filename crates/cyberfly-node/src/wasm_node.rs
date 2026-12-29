use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bytes::Bytes;
use chrono::Utc;
use cyberfly_core::crypto;
use cyberfly_core::models::{
    BlobRecord, ConnectionPathInfo, DbEntry, LogLevel, NodeInfo, NodeStatus, PeerInfo,
};
use dashmap::DashMap;
use ed25519_dalek::{Signer, SigningKey};
use futures::StreamExt;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, RelayMode, SecretKey, Watcher};
use iroh_blobs::api::blobs::BlobStatus;
use iroh_blobs::store::mem::MemStore;
use iroh_blobs::ticket::BlobTicket;
use iroh_blobs::{BlobFormat, BlobsProtocol, Hash};
use iroh_gossip::{Event as GossipEvent, Gossip, GossipSender, TopicId};
use iroh_tickets::endpoint::EndpointTicket;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use web_time::Instant;

use crate::common::{DATA_TOPIC, SYNC_TOPIC, parse_dial_target};
use crate::log_buffer::add_log_entry;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "msg_type")]
enum BrowserGossipMessage {
    Custom {
        from: String,
        content: String,
        timestamp: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
enum BrowserSyncMessage {
    SyncRequest {
        requester: String,
        since_timestamp: Option<i64>,
    },
    SyncResponse {
        requester: String,
        operations: Vec<BrowserSignedOperation>,
        has_more: bool,
        continuation_token: Option<String>,
    },
    Operation {
        operation: BrowserSignedOperation,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BrowserSignedOperation {
    pub op_id: String,
    pub timestamp: i64,
    pub db_name: String,
    pub key: String,
    pub value: String,
    pub store_type: String,
    pub public_key: String,
    pub signature: String,
}

#[derive(Debug, Clone, Default)]
struct LiveState {
    is_running: bool,
    relay_url: Option<String>,
    relay_status: String,
    endpoint_ticket: Option<String>,
    gossip_messages_received: u64,
    sync_operations: u32,
}

/// Browser-compatible `wasm32` Cyberfly P2P node using Iroh 1.6 over WebSocket relays + `MemStore`.
pub struct CyberflyNode {
    endpoint: Endpoint,
    router: Router,
    memory_lookup: MemoryLookup,
    blob_store: MemStore,
    signing_key: SigningKey,
    node_id: String,
    public_key: String,
    start_time: Instant,
    state: Arc<RwLock<LiveState>>,
    peers: Arc<DashMap<String, PeerInfo>>,
    entries: Arc<RwLock<HashMap<(String, String), DbEntry>>>,
    blob_labels: Arc<RwLock<HashMap<String, String>>>,
    data_sender: Arc<RwLock<Option<GossipSender>>>,
    sync_sender: Arc<RwLock<Option<GossipSender>>>,
}

impl CyberflyNode {
    pub async fn start(
        _data_dir: String,
        wallet_secret_key: Option<String>,
        bootstrap_peers: Vec<String>,
        _region: Option<String>,
    ) -> Result<Self> {
        let secret_key = if let Some(sk_hex) = wallet_secret_key {
            let sk_bytes = hex::decode(sk_hex.trim())?;
            let sk_array: [u8; 32] = sk_bytes
                .try_into()
                .map_err(|_| anyhow!("invalid secret key length (expected 32 bytes)"))?;
            SecretKey::try_from(&sk_array[..])?
        } else {
            SecretKey::generate()
        };

        let public_key_hex = hex::encode(secret_key.public().as_bytes());
        let signing_key = SigningKey::from_bytes(&secret_key.to_bytes());
        let memory_lookup = MemoryLookup::new();

        let endpoint = Endpoint::builder(presets::N0)
            .secret_key(secret_key)
            .address_lookup(memory_lookup.clone())
            .relay_mode(RelayMode::Default)
            .bind()
            .await?;

        let node_id = endpoint.id();
        let node_id_str = node_id.to_string();
        add_log_entry(
            LogLevel::Info,
            format!("Browser P2P node starting (iroh 1.6 WASM): {node_id_str}"),
        );

        let initial_addr = endpoint.addr();
        let initial_relay = initial_addr.relay_urls().next().map(ToString::to_string);
        let initial_ticket = EndpointTicket::from(initial_addr).to_string();
        let state = Arc::new(RwLock::new(LiveState {
            is_running: true,
            relay_url: initial_relay,
            relay_status: "Connecting WebSocket relay".to_owned(),
            endpoint_ticket: Some(initial_ticket),
            gossip_messages_received: 0,
            sync_operations: 0,
        }));

        let blob_store = MemStore::new();
        let blobs = BlobsProtocol::new(&blob_store, None);
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, blobs)
            .accept(iroh_gossip::ALPN, gossip.clone())
            .spawn();

        let peers: Arc<DashMap<String, PeerInfo>> = Arc::new(DashMap::new());
        let entries = Arc::new(RwLock::new(HashMap::new()));
        let blob_labels = Arc::new(RwLock::new(HashMap::new()));
        let data_sender: Arc<RwLock<Option<GossipSender>>> = Arc::new(RwLock::new(None));
        let sync_sender: Arc<RwLock<Option<GossipSender>>> = Arc::new(RwLock::new(None));

        // Watch address and home relay updates in browser
        {
            let ep = endpoint.clone();
            let st = state.clone();
            n0_future::task::spawn(async move {
                let mut stream = ep.watch_addr().stream();
                while let Some(addr) = stream.next().await {
                    let mut guard = st.write();
                    guard.relay_url = addr.relay_urls().next().map(ToString::to_string);
                    guard.endpoint_ticket = Some(EndpointTicket::from(addr).to_string());
                }
            });
        }
        {
            let ep = endpoint.clone();
            let st = state.clone();
            n0_future::task::spawn(async move {
                let mut stream = ep.home_relay_status().stream();
                while let Some(statuses) = stream.next().await {
                    let text = if statuses.is_empty() {
                        "Disconnected".to_owned()
                    } else {
                        statuses
                            .iter()
                            .map(|s| {
                                if s.is_connected() {
                                    format!("Connected ({})", s.url())
                                } else if let Some(err) = s.last_error() {
                                    format!("Error: {err}")
                                } else {
                                    "Connecting".to_owned()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("; ")
                    };
                    st.write().relay_status = text;
                }
            });
        }

        let mut bootstrap_ids = Vec::new();
        for raw in &bootstrap_peers {
            if let Ok(addr) = parse_dial_target(raw)
                && addr.id != node_id
            {
                bootstrap_ids.push(addr.id);
                peers.insert(
                    addr.id.to_string(),
                    PeerInfo {
                        node_id: addr.id.to_string(),
                        public_key: addr.id.to_string(),
                        address: addr.relay_urls().next().map(ToString::to_string),
                        region: None,
                        version: Some("bootstrap".to_owned()),
                        latency_ms: None,
                        transport_kind: Some("Relay".to_owned()),
                        path_rtt_ms: None,
                        is_mobile: false,
                        is_connected: true,
                    },
                );
            }
        }

        if let Ok(topic) = gossip
            .subscribe(TopicId::from_bytes(*DATA_TOPIC), bootstrap_ids.clone())
            .await
        {
            let (sender, mut receiver) = topic.split();
            *data_sender.write() = Some(sender);
            let st = state.clone();
            let peer_map = peers.clone();
            n0_future::task::spawn(async move {
                while let Some(Ok(ev)) = receiver.next().await {
                    match ev {
                        GossipEvent::Received(msg) => {
                            st.write().gossip_messages_received += 1;
                            if let Ok(BrowserGossipMessage::Custom { from, content, .. }) =
                                serde_json::from_slice::<BrowserGossipMessage>(&msg.content)
                            {
                                add_log_entry(LogLevel::Info, format!("Gossip [{from}]: {content}"));
                            }
                        }
                        GossipEvent::NeighborUp(pid) => {
                            let s = pid.to_string();
                            peer_map.insert(
                                s.clone(),
                                PeerInfo {
                                    node_id: s.clone(),
                                    public_key: s,
                                    address: None,
                                    region: None,
                                    version: None,
                                    latency_ms: None,
                                    transport_kind: Some("Relay".to_owned()),
                                    path_rtt_ms: None,
                                    is_mobile: false,
                                    is_connected: true,
                                },
                            );
                        }
                        GossipEvent::NeighborDown(pid) => {
                            peer_map.remove(&pid.to_string());
                        }
                        _ => {}
                    }
                }
            });
        }

        if let Ok(topic) = gossip
            .subscribe(TopicId::from_bytes(*SYNC_TOPIC), bootstrap_ids)
            .await
        {
            let (sender, mut receiver) = topic.split();
            *sync_sender.write() = Some(sender);
            let st = state.clone();
            let ent = entries.clone();
            n0_future::task::spawn(async move {
                while let Some(Ok(GossipEvent::Received(msg))) = receiver.next().await {
                    if let Ok(sync_msg) = serde_json::from_slice::<BrowserSyncMessage>(&msg.content) {
                        match sync_msg {
                            BrowserSyncMessage::Operation { operation } => {
                                st.write().sync_operations += 1;
                                apply_sync_op(&ent, operation);
                            }
                            BrowserSyncMessage::SyncResponse { operations, .. } => {
                                st.write().sync_operations += operations.len() as u32;
                                for op in operations {
                                    apply_sync_op(&ent, op);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            });
        }

        Ok(Self {
            endpoint,
            router,
            memory_lookup,
            blob_store,
            signing_key,
            node_id: node_id_str,
            public_key: public_key_hex,
            start_time: Instant::now(),
            state,
            peers,
            entries,
            blob_labels,
            data_sender,
            sync_sender,
        })
    }

    pub fn node_info(&self) -> NodeInfo {
        let st = self.state.read().clone();
        NodeInfo {
            node_id: self.node_id.clone(),
            public_key: self.public_key.clone(),
            relay_url: st.relay_url,
            relay_status: st.relay_status,
            endpoint_ticket: st.endpoint_ticket,
            local_addrs: Vec::new(),
            version: "cyberfly-waft-wasm-0.1.0".to_owned(),
            is_running: st.is_running,
            udp_rx_bytes: 0,
            udp_tx_bytes: 0,
        }
    }

    pub fn get_status_sync(&self) -> NodeStatus {
        let st = self.state.read().clone();
        let count = self.peers.len() as u32;
        let entries_guard = self.entries.read();
        let total_bytes: u64 = entries_guard
            .values()
            .map(|e| (e.key.len() + e.value.len()) as u64)
            .sum();
        NodeStatus {
            is_running: st.is_running,
            is_starting: false,
            node_id: Some(self.node_id.clone()),
            health: if st.is_running { "healthy" } else { "stopped" }.to_owned(),
            connected_peers: count,
            discovered_peers: count,
            uptime_seconds: self.start_time.elapsed().as_secs(),
            gossip_messages_received: st.gossip_messages_received,
            storage_size_bytes: total_bytes,
            total_keys: entries_guard.len() as u64,
            total_operations: st.sync_operations as u64,
            sync_operations: st.sync_operations,
            latency_requests_sent: 0,
            latency_responses_received: 0,
            crawl_tasks_completed: 0,
            crawl_domains_verified: 0,
        }
    }

    pub fn get_peers_sync(&self) -> Vec<PeerInfo> {
        self.peers.iter().map(|e| e.value().clone()).collect()
    }

    pub fn get_connection_paths(&self) -> Vec<ConnectionPathInfo> {
        Vec::new()
    }

    pub fn endpoint_ticket(&self) -> String {
        EndpointTicket::from(self.endpoint.addr()).to_string()
    }

    pub async fn dial_peer_target(&self, raw_target: &str) -> Result<String> {
        let addr = parse_dial_target(raw_target)?;
        let peer_id = addr.id;
        self.memory_lookup.add_endpoint_info(addr.clone());
        let conn = self.endpoint.connect(addr, iroh_gossip::ALPN).await?;
        let pid_str = peer_id.to_string();
        let rtt = conn.paths().iter().map(|p| p.rtt().as_millis() as u64).min();
        self.peers.insert(
            pid_str.clone(),
            PeerInfo {
                node_id: pid_str,
                public_key: peer_id.to_string(),
                address: None,
                region: None,
                version: None,
                latency_ms: rtt,
                transport_kind: Some("Relay".to_owned()),
                path_rtt_ms: rtt,
                is_mobile: false,
                is_connected: true,
            },
        );
        Ok(match rtt {
            Some(ms) => format!("Connected to {} via Relay ({ms} ms)", peer_id.fmt_short()),
            None => format!("Connected to {} via Relay", peer_id.fmt_short()),
        })
    }

    pub async fn add_blob(&self, data: Vec<u8>, label: Option<String>) -> Result<BlobRecord> {
        let size_bytes = data.len() as u64;
        let tag = self.blob_store.blobs().add_bytes(Bytes::from(data)).with_tag().await?;
        let hash_str = tag.hash.to_string();
        let clean_label = label.and_then(|l| {
            let t = l.trim().to_owned();
            if t.is_empty() { None } else { Some(t) }
        });
        if let Some(ref lbl) = clean_label {
            self.blob_labels.write().insert(hash_str.clone(), lbl.clone());
        }
        let ticket = BlobTicket::new(self.endpoint.addr(), tag.hash, tag.format).to_string();
        Ok(BlobRecord {
            hash: hash_str,
            size_bytes,
            ticket,
            label: clean_label,
        })
    }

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
            self.blob_labels.write().insert(hash_str.clone(), lbl.clone());
        }
        let share_ticket =
            BlobTicket::new(self.endpoint.addr(), ticket.hash(), ticket.format()).to_string();
        Ok(BlobRecord {
            hash: hash_str,
            size_bytes,
            ticket: share_ticket,
            label: clean_label,
        })
    }

    pub async fn read_blob(&self, hash_str: &str) -> Result<Vec<u8>> {
        let hash: Hash = hash_str
            .trim()
            .parse()
            .map_err(|e| anyhow!("invalid BLAKE3 hash: {e}"))?;
        Ok(self.blob_store.blobs().get_bytes(hash).await?.to_vec())
    }

    pub async fn list_blobs(&self) -> Result<Vec<BlobRecord>> {
        let hashes = self.blob_store.blobs().list().hashes().await?;
        let ep_addr = self.endpoint.addr();
        let labels = self.blob_labels.read();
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
            records.push(BlobRecord {
                hash: hash_str.clone(),
                size_bytes,
                ticket: BlobTicket::new(ep_addr.clone(), hash, BlobFormat::Raw).to_string(),
                label: labels.get(&hash_str).cloned(),
            });
        }
        Ok(records)
    }

    pub async fn send_gossip(&self, message: String) -> Result<()> {
        let sender = self.data_sender.read().clone();
        if let Some(s) = sender {
            let wire = BrowserGossipMessage::Custom {
                from: self.node_id.clone(),
                content: message,
                timestamp: Utc::now().timestamp() as u64,
            };
            let bytes = serde_json::to_vec(&wire)?;
            s.broadcast(Bytes::from(bytes)).await?;
        }
        Ok(())
    }

    pub async fn send_latency_request(&self) -> Result<()> {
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
        let value_str = String::from_utf8_lossy(&value).to_string();
        let store_type = if value_str.trim_start().starts_with('{')
            || value_str.trim_start().starts_with('[')
        {
            "Json"
        } else {
            "String"
        }
        .to_owned();
        let ts = Utc::now().timestamp_millis();
        self.entries.write().insert(
            (db_name.clone(), key.clone()),
            DbEntry {
                db_name: db_name.clone(),
                key: key.clone(),
                value: value_str.clone(),
                store_type: store_type.to_ascii_lowercase(),
                timestamp: ts,
            },
        );

        let op_id = Uuid::new_v4().to_string();
        let (op_pub, op_sig) = if signature.is_empty() {
            let msg = format!("{op_id}:{ts}:{db_name}:{key}:{value_str}");
            let sig = hex::encode(self.signing_key.sign(msg.as_bytes()).to_bytes());
            (self.public_key.clone(), sig)
        } else {
            (public_key, signature)
        };

        let sync_msg = BrowserSyncMessage::Operation {
            operation: BrowserSignedOperation {
                op_id,
                timestamp: ts,
                db_name,
                key,
                value: value_str,
                store_type,
                public_key: op_pub,
                signature: op_sig,
            },
        };
        let sender = self.sync_sender.read().clone();
        if let Some(s) = sender
            && let Ok(bytes) = serde_json::to_vec(&sync_msg)
        {
            let _ = s.broadcast(Bytes::from(bytes)).await;
        }
        Ok(())
    }

    pub async fn request_sync(&self, since_timestamp: Option<i64>) -> Result<()> {
        let req = BrowserSyncMessage::SyncRequest {
            requester: self.node_id.clone(),
            since_timestamp,
        };
        let sender = self.sync_sender.read().clone();
        if let Some(s) = sender
            && let Ok(bytes) = serde_json::to_vec(&req)
        {
            s.broadcast(Bytes::from(bytes)).await?;
        }
        Ok(())
    }

    pub fn get_all_data(&self) -> Result<Vec<DbEntry>> {
        Ok(self.entries.read().values().cloned().collect())
    }

    pub fn delete_data(&self, db_name: &str, key: &str) -> Result<()> {
        self.entries
            .write()
            .remove(&(db_name.to_owned(), key.to_owned()));
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        self.state.write().is_running = false;
        let _ = self.router.shutdown().await;
        Ok(())
    }
}

fn apply_sync_op(
    entries: &Arc<RwLock<HashMap<(String, String), DbEntry>>>,
    op: BrowserSignedOperation,
) {
    let msg = format!(
        "{}:{}:{}:{}:{}",
        op.op_id, op.timestamp, op.db_name, op.key, op.value
    );
    let valid = crypto::verify_signature(&op.public_key, msg.as_bytes(), &op.signature)
        .unwrap_or(false);
    if !valid {
        return;
    }
    entries.write().insert(
        (op.db_name.clone(), op.key.clone()),
        DbEntry {
            db_name: op.db_name,
            key: op.key,
            value: op.value,
            store_type: op.store_type.to_ascii_lowercase(),
            timestamp: op.timestamp,
        },
    );
}
