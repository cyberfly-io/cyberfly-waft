use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use chrono::Utc;
use cyberfly_core::crypto;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PEER_EXPIRY_SECS: u64 = 300;
pub const ANNOUNCE_INTERVAL_SECS: u64 = 10;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NodeCapabilities {
    pub mqtt: bool,
    pub streams: bool,
    pub timeseries: bool,
    pub geo: bool,
    pub blobs: bool,
}

impl NodeCapabilities {
    pub fn client_node() -> Self {
        Self {
            mqtt: false,
            streams: false,
            timeseries: false,
            geo: false,
            blobs: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryNode {
    pub name: String,
    pub node_id: iroh::EndpointId,
    pub count: u32,
    pub region: String,
    pub capabilities: NodeCapabilities,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedDiscoveryMessage {
    pub from: Vec<u8>,
    pub data: Vec<u8>,
    pub signature: Vec<u8>,
}

impl SignedDiscoveryMessage {
    pub fn sign_and_encode(signing_key: &SigningKey, node: &DiscoveryNode) -> Result<Vec<u8>> {
        let data =
            postcard::to_stdvec(node).map_err(|e| anyhow!("postcard serialize error: {e}"))?;
        let signature = signing_key.sign(&data);
        let from = signing_key.verifying_key();

        let msg = Self {
            from: from.to_bytes().to_vec(),
            data,
            signature: signature.to_bytes().to_vec(),
        };
        postcard::to_stdvec(&msg).map_err(|e| anyhow!("postcard encode error: {e}"))
    }

    pub fn verify_and_decode(bytes: &[u8]) -> Result<(VerifyingKey, DiscoveryNode)> {
        let signed: Self =
            postcard::from_bytes(bytes).map_err(|e| anyhow!("postcard decode error: {e}"))?;
        let from_bytes: [u8; 32] = signed
            .from
            .try_into()
            .map_err(|_| anyhow!("invalid public key length"))?;
        let key =
            VerifyingKey::from_bytes(&from_bytes).map_err(|e| anyhow!("invalid public key: {e}"))?;
        let sig_bytes: [u8; 64] = signed
            .signature
            .try_into()
            .map_err(|_| anyhow!("invalid signature length"))?;
        let signature = Signature::from_bytes(&sig_bytes);

        key.verify(&signed.data, &signature)
            .map_err(|e| anyhow!("signature verification failed: {e}"))?;

        let node: DiscoveryNode = postcard::from_bytes(&signed.data)
            .map_err(|e| anyhow!("postcard decode node error: {e}"))?;
        Ok((key, node))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub node_id: String,
    pub public_key: String,
    pub address: Option<String>,
    pub capabilities: NodeCapabilities,
    pub region: Option<String>,
    pub version: Option<String>,
    #[serde(skip)]
    pub last_seen: Option<Instant>,
    #[serde(skip)]
    pub latency_ms: Option<u64>,
}

impl DiscoveredPeer {
    pub fn is_expired(&self) -> bool {
        self.last_seen
            .is_none_or(|t| t.elapsed() > Duration::from_secs(PEER_EXPIRY_SECS))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerAnnouncement {
    pub id: String,
    pub node_id: String,
    pub public_key: String,
    pub address: Option<String>,
    pub capabilities: NodeCapabilities,
    pub region: Option<String>,
    pub version: Option<String>,
    pub timestamp: i64,
    pub signature: String,
}

impl PeerAnnouncement {
    pub fn new(
        node_id: String,
        public_key: String,
        address: Option<String>,
        capabilities: NodeCapabilities,
        region: Option<String>,
        version: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            node_id,
            public_key,
            address,
            capabilities,
            region,
            version,
            timestamp: Utc::now().timestamp_millis(),
            signature: String::new(),
        }
    }

    pub fn signing_message(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.id,
            self.node_id,
            self.timestamp,
            self.address.as_deref().unwrap_or("")
        )
    }

    pub fn sign(&mut self, signing_key: &SigningKey) {
        let message = self.signing_message();
        self.signature = crypto::sign_message(signing_key, message.as_bytes());
    }

    pub fn verify(&self) -> Result<bool> {
        if self.signature.is_empty() {
            return Ok(false);
        }
        let message = self.signing_message();
        crypto::verify_signature(&self.public_key, message.as_bytes(), &self.signature)
    }

    pub fn to_discovered_peer(&self) -> DiscoveredPeer {
        DiscoveredPeer {
            node_id: self.node_id.clone(),
            public_key: self.public_key.clone(),
            address: self.address.clone(),
            capabilities: self.capabilities.clone(),
            region: self.region.clone(),
            version: self.version.clone(),
            last_seen: Some(Instant::now()),
            latency_ms: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerListAnnouncement {
    pub from_node_id: String,
    pub public_key: String,
    pub peers: Vec<String>,
    pub timestamp: i64,
    pub signature: String,
}

impl PeerListAnnouncement {
    pub fn new(from_node_id: String, public_key: String, peers: Vec<String>) -> Self {
        Self {
            from_node_id,
            public_key,
            peers,
            timestamp: Utc::now().timestamp_millis(),
            signature: String::new(),
        }
    }

    pub fn signing_message(&self) -> String {
        format!(
            "{}:{}:{}",
            self.from_node_id,
            self.timestamp,
            self.peers.join(",")
        )
    }

    pub fn sign(&mut self, signing_key: &SigningKey) {
        let message = self.signing_message();
        self.signature = crypto::sign_message(signing_key, message.as_bytes());
    }

    pub fn verify(&self) -> Result<bool> {
        if self.signature.is_empty() {
            return Ok(false);
        }
        let message = self.signing_message();
        crypto::verify_signature(&self.public_key, message.as_bytes(), &self.signature)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerDiscoveryAnnouncement {
    pub node_id: String,
    pub connected_peers: Vec<String>,
    pub timestamp: i64,
    pub region: String,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyRequest {
    pub request_id: String,
    pub from_node_id: String,
    pub public_key: String,
    pub sent_at: i64,
    pub signature: String,
}

impl LatencyRequest {
    pub fn new(from_node_id: String, public_key: String) -> Self {
        Self {
            request_id: Uuid::new_v4().to_string(),
            from_node_id,
            public_key,
            sent_at: Utc::now().timestamp_millis(),
            signature: String::new(),
        }
    }

    pub fn signing_message(&self) -> String {
        format!("{}:{}:{}", self.request_id, self.from_node_id, self.sent_at)
    }

    pub fn sign(&mut self, signing_key: &SigningKey) {
        let message = self.signing_message();
        self.signature = crypto::sign_message(signing_key, message.as_bytes());
    }

    pub fn verify(&self) -> Result<bool> {
        if self.signature.is_empty() {
            return Ok(false);
        }
        let message = self.signing_message();
        crypto::verify_signature(&self.public_key, message.as_bytes(), &self.signature)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LatencyResponse {
    pub request_id: String,
    pub from_node_id: String,
    pub public_key: String,
    pub region: Option<String>,
    pub responded_at: i64,
    pub signature: String,
}

impl LatencyResponse {
    pub fn new(
        request_id: String,
        from_node_id: String,
        public_key: String,
        region: Option<String>,
    ) -> Self {
        Self {
            request_id,
            from_node_id,
            public_key,
            region,
            responded_at: Utc::now().timestamp_millis(),
            signature: String::new(),
        }
    }

    pub fn signing_message(&self) -> String {
        format!(
            "{}:{}:{}",
            self.request_id, self.from_node_id, self.responded_at
        )
    }

    pub fn sign(&mut self, signing_key: &SigningKey) {
        let message = self.signing_message();
        self.signature = crypto::sign_message(signing_key, message.as_bytes());
    }

    pub fn verify(&self) -> Result<bool> {
        if self.signature.is_empty() {
            return Ok(false);
        }
        let message = self.signing_message();
        crypto::verify_signature(&self.public_key, message.as_bytes(), &self.signature)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum DiscoveryMessage {
    Announce(PeerAnnouncement),
    PeerList(PeerListAnnouncement),
    LatencyRequest(LatencyRequest),
    LatencyResponse(LatencyResponse),
}

pub struct PeerRegistry {
    local_node_id: String,
    peers: HashMap<String, DiscoveredPeer>,
}

impl PeerRegistry {
    pub fn new(local_node_id: String) -> Self {
        Self {
            local_node_id,
            peers: HashMap::new(),
        }
    }

    pub fn process_announcement(&mut self, announcement: &PeerAnnouncement) -> bool {
        if announcement.node_id == self.local_node_id {
            return false;
        }
        if !announcement.verify().unwrap_or(false) {
            return false;
        }
        let mut peer = announcement.to_discovered_peer();
        if let Some(existing) = self.peers.get(&peer.node_id) {
            peer.latency_ms = existing.latency_ms;
            if peer.address.is_none() {
                peer.address = existing.address.clone();
            }
        }
        let is_new = !self.peers.contains_key(&peer.node_id);
        self.peers.insert(peer.node_id.clone(), peer);
        is_new
    }

    pub fn register_connected_peer(&mut self, node_id: String) {
        if node_id == self.local_node_id {
            return;
        }
        self.peers
            .entry(node_id.clone())
            .and_modify(|p| p.last_seen = Some(Instant::now()))
            .or_insert_with(|| DiscoveredPeer {
                node_id: node_id.clone(),
                public_key: node_id,
                address: None,
                capabilities: NodeCapabilities::default(),
                region: None,
                version: None,
                last_seen: Some(Instant::now()),
                latency_ms: None,
            });
    }

    pub fn register_peer_from_list(
        &mut self,
        node_id: String,
        address: Option<String>,
        region: Option<String>,
    ) -> bool {
        if node_id == self.local_node_id {
            return false;
        }
        let is_new = !self.peers.contains_key(&node_id);
        self.peers
            .entry(node_id.clone())
            .and_modify(|p| {
                p.last_seen = Some(Instant::now());
                if p.address.is_none() {
                    p.address = address.clone();
                }
                if p.region.is_none() {
                    p.region = region.clone();
                }
            })
            .or_insert_with(|| DiscoveredPeer {
                node_id: node_id.clone(),
                public_key: node_id,
                address,
                capabilities: NodeCapabilities::default(),
                region,
                version: None,
                last_seen: Some(Instant::now()),
                latency_ms: None,
            });
        is_new
    }

    pub fn unregister_peer(&mut self, node_id: &str) {
        self.peers.remove(node_id);
    }

    pub fn update_latency(&mut self, node_id: &str, latency_ms: u64) {
        if let Some(peer) = self.peers.get_mut(node_id) {
            peer.latency_ms = Some(latency_ms);
            peer.last_seen = Some(Instant::now());
        }
    }

    pub fn has_peer(&self, node_id: &str) -> bool {
        self.peers.contains_key(node_id)
    }

    pub fn get_all_peers(&self) -> Vec<&DiscoveredPeer> {
        self.peers.values().collect()
    }

    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    pub fn cleanup_expired(&mut self) -> usize {
        let before = self.peers.len();
        self.peers.retain(|_, peer| !peer.is_expired());
        before.saturating_sub(self.peers.len())
    }

    pub fn get_peer_list_for_broadcast(&self) -> Vec<String> {
        self.peers
            .values()
            .filter(|p| !p.is_expired())
            .map(|p| match &p.address {
                Some(addr) => format!("{}@{addr}", p.node_id),
                None => p.node_id.clone(),
            })
            .collect()
    }
}
