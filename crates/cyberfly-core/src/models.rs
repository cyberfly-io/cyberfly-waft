use serde::{Deserialize, Serialize};

pub const DEFAULT_BOOTSTRAP_PEERS: [&str; 2] = [
    "04b754ba2a3da0970d72d08b8740fb2ad96e63cf8f8bef6b7f1ab84e5b09a7f8@67.211.219.34:31001",
    "f53f94261cd3c60832c347fda7b92c6c8b7249baab8196a5bfc3915418c43e72@208.73.202.62:31001",
];

pub const DEFAULT_REMOTE_NODE_URL: &str = "http://localhost:31003";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    System,
    Light,
    #[default]
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendMode {
    #[default]
    Embedded,
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WalletInfo {
    pub mnemonic: String,
    pub public_key: String,
    pub secret_key: String,
    pub account: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeInfo {
    pub node_id: String,
    pub public_key: String,
    pub relay_url: Option<String>,
    pub relay_status: String,
    pub endpoint_ticket: Option<String>,
    pub local_addrs: Vec<String>,
    pub version: String,
    pub is_running: bool,
    pub udp_rx_bytes: u64,
    pub udp_tx_bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerInfo {
    pub node_id: String,
    pub public_key: String,
    pub address: Option<String>,
    pub region: Option<String>,
    pub version: Option<String>,
    pub latency_ms: Option<u64>,
    pub transport_kind: Option<String>,
    pub path_rtt_ms: Option<u64>,
    pub is_mobile: bool,
    pub is_connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlobRecord {
    pub hash: String,
    pub size_bytes: u64,
    pub ticket: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectionPathInfo {
    pub remote_id: String,
    pub alpn: String,
    pub transport_kind: String,
    pub selected_addr: Option<String>,
    pub rtt_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeStatus {
    pub is_running: bool,
    pub is_starting: bool,
    pub node_id: Option<String>,
    pub health: String,
    pub connected_peers: u32,
    pub discovered_peers: u32,
    pub uptime_seconds: u64,
    pub gossip_messages_received: u64,
    pub storage_size_bytes: u64,
    pub total_keys: u64,
    pub total_operations: u64,
    pub sync_operations: u32,
    pub latency_requests_sent: u64,
    pub latency_responses_received: u64,
    #[serde(default)]
    pub crawl_tasks_completed: u64,
    #[serde(default)]
    pub crawl_domains_verified: u64,
}

impl NodeStatus {
    pub fn stopped() -> Self {
        Self {
            health: "stopped".to_owned(),
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
}

impl LogLevel {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "ERROR" => Self::Error,
            "WARN" | "WARNING" => Self::Warn,
            "DEBUG" | "TRACE" => Self::Debug,
            _ => Self::Info,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp_ms: i64,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbEntry {
    pub db_name: String,
    pub key: String,
    pub value: String,
    pub store_type: String,
    pub timestamp: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeMetricsSnapshot {
    pub total_queries: u64,
    pub cache_hit_rate_bps: u32,
    pub avg_latency_ms: u64,
    pub p95_latency_ms: u64,
    pub total_bytes_stored: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub auto_start: bool,
    pub run_in_background: bool,
    pub show_notifications: bool,
    pub theme: ThemePreference,
    pub backend_mode: BackendMode,
    pub remote_node_url: String,
    pub bootstrap_peers: Vec<String>,
    pub manual_peers: Vec<String>,
    pub region: Option<String>,
    pub terms_accepted: bool,
    pub has_started_node_before: bool,
    pub edge_ai_opt_in: bool,
    pub edge_ai_require_charging: bool,
    pub edge_ai_wifi_only: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_start: true,
            run_in_background: true,
            show_notifications: true,
            theme: ThemePreference::Dark,
            backend_mode: if cfg!(target_arch = "wasm32") {
                BackendMode::Remote
            } else {
                BackendMode::Embedded
            },
            remote_node_url: DEFAULT_REMOTE_NODE_URL.to_owned(),
            bootstrap_peers: DEFAULT_BOOTSTRAP_PEERS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            manual_peers: Vec::new(),
            region: None,
            terms_accepted: false,
            has_started_node_before: false,
            edge_ai_opt_in: false,
            edge_ai_require_charging: true,
            edge_ai_wifi_only: true,
        }
    }
}
