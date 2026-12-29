use anyhow::{Result, anyhow, bail};
use chrono::Utc;
use ed25519_dalek::SigningKey;
use serde_json::{Value, json};

use crate::crypto::sign_message;
use crate::models::{
    DbEntry, NodeInfo, NodeMetricsSnapshot, NodeStatus, PeerInfo, WalletInfo,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteNodeSnapshot {
    pub info: NodeInfo,
    pub status: NodeStatus,
    pub peers: Vec<PeerInfo>,
    pub metrics: NodeMetricsSnapshot,
}

pub fn graphql_endpoint(base_url: &str) -> String {
    format!("{}/graphql", base_url.trim_end_matches('/'))
}

pub fn build_overview_query() -> String {
    json!({
        "query": r#"
            query CyberflyOverview {
                getNodeInfo {
                    nodeId
                    peerId
                    health
                    region
                    version
                    connectedPeers
                    discoveredPeers
                    uptimeSeconds
                    storageSizeBytes
                    totalKeys
                }
                getDiscoveredPeers {
                    nodeId
                    publicKey
                    address
                    region
                    version
                    latencyMs
                    isMobile
                }
                getMetrics {
                    totalQueries
                    cacheHitRate
                    avgLatencyMs
                    p95LatencyMs
                    totalBytesStored
                }
            }
        "#
    })
    .to_string()
}

pub fn parse_overview_response(body: &str) -> Result<RemoteNodeSnapshot> {
    let parsed: Value =
        serde_json::from_str(body).map_err(|e| anyhow!("invalid GraphQL response: {e}"))?;
    if let Some(err) = parsed
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("GraphQL query failed");
        bail!("{msg}");
    }

    let data = parsed
        .get("data")
        .ok_or_else(|| anyhow!("missing 'data' field in GraphQL response"))?;
    let node_obj = data.get("getNodeInfo").unwrap_or(&Value::Null);

    let node_id = node_obj
        .get("nodeId")
        .or_else(|| node_obj.get("peerId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let health = node_obj
        .get("health")
        .and_then(Value::as_str)
        .unwrap_or("healthy")
        .to_owned();
    let version = node_obj
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("remote")
        .to_owned();

    let peers: Vec<PeerInfo> = data
        .get("getDiscoveredPeers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|p| PeerInfo {
                    node_id: p
                        .get("nodeId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    public_key: p
                        .get("publicKey")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    address: p
                        .get("address")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    region: p
                        .get("region")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    version: p
                        .get("version")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    latency_ms: p.get("latencyMs").and_then(Value::as_u64),
                    transport_kind: None,
                    path_rtt_ms: None,
                    is_mobile: p.get("isMobile").and_then(Value::as_bool).unwrap_or(false),
                    is_connected: true,
                })
                .collect()
        })
        .unwrap_or_default();

    let connected = node_obj
        .get("connectedPeers")
        .and_then(Value::as_u64)
        .unwrap_or(peers.len() as u64) as u32;
    let discovered = node_obj
        .get("discoveredPeers")
        .and_then(Value::as_u64)
        .unwrap_or(peers.len() as u64) as u32;

    let metrics_obj = data.get("getMetrics").unwrap_or(&Value::Null);
    let metrics = NodeMetricsSnapshot {
        total_queries: metrics_obj
            .get("totalQueries")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_hit_rate_bps: (metrics_obj
            .get("cacheHitRate")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            * 100.0) as u32,
        avg_latency_ms: metrics_obj
            .get("avgLatencyMs")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        p95_latency_ms: metrics_obj
            .get("p95LatencyMs")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_bytes_stored: metrics_obj
            .get("totalBytesStored")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    };

    let info = NodeInfo {
        node_id: node_id.clone(),
        public_key: node_id.clone(),
        relay_url: None,
        relay_status: "remote".to_owned(),
        endpoint_ticket: None,
        local_addrs: vec![],
        version,
        is_running: !node_id.is_empty(),
        udp_rx_bytes: 0,
        udp_tx_bytes: 0,
    };

    let status = NodeStatus {
        is_running: !node_id.is_empty(),
        is_starting: false,
        node_id: if node_id.is_empty() {
            None
        } else {
            Some(node_id)
        },
        health,
        connected_peers: connected,
        discovered_peers: discovered,
        uptime_seconds: node_obj
            .get("uptimeSeconds")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        gossip_messages_received: 0,
        storage_size_bytes: node_obj
            .get("storageSizeBytes")
            .and_then(Value::as_u64)
            .unwrap_or(metrics.total_bytes_stored),
        total_keys: node_obj
            .get("totalKeys")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        total_operations: 0,
        sync_operations: 0,
        latency_requests_sent: 0,
        latency_responses_received: 0,
        crawl_tasks_completed: 0,
        crawl_domains_verified: 0,
    };

    Ok(RemoteNodeSnapshot {
        info,
        status,
        peers,
        metrics,
    })
}

pub fn build_query_db_request(db_name: &str) -> String {
    json!({
        "query": r#"
            query GetAll($dbName: String!) {
                getAll(dbName: $dbName) {
                    key
                    value
                    storeType
                    timestamp
                }
            }
        "#,
        "variables": {
            "dbName": db_name.trim(),
        }
    })
    .to_string()
}

pub fn parse_query_db_response(db_name: &str, body: &str) -> Result<Vec<DbEntry>> {
    let parsed: Value =
        serde_json::from_str(body).map_err(|e| anyhow!("invalid GraphQL response: {e}"))?;
    if let Some(err) = parsed
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("GraphQL query failed");
        bail!("{msg}");
    }

    let items = parsed
        .pointer("/data/getAll")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let raw_key = item
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let clean_key = raw_key
            .strip_prefix(&format!("{db_name}:"))
            .unwrap_or(&raw_key)
            .to_owned();
        let val = item
            .get("value")
            .map(|v| {
                v.as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| v.to_string())
            })
            .unwrap_or_default();
        let store_type = item
            .get("storeType")
            .and_then(Value::as_str)
            .unwrap_or("string")
            .to_owned();
        let timestamp = item
            .get("timestamp")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| Utc::now().timestamp_millis());

        entries.push(DbEntry {
            db_name: db_name.to_owned(),
            key: clean_key,
            value: val,
            store_type,
            timestamp,
        });
    }
    Ok(entries)
}

pub fn build_submit_data_request(
    wallet: &WalletInfo,
    db_name: &str,
    key: &str,
    value: &str,
) -> Result<String> {
    let secret_bytes = hex::decode(&wallet.secret_key)
        .map_err(|e| anyhow!("invalid wallet secret key: {e}"))?;
    let secret_arr: [u8; 32] = secret_bytes
        .try_into()
        .map_err(|_| anyhow!("secret key must be 32 bytes"))?;
    let signing_key = SigningKey::from_bytes(&secret_arr);
    let message = format!("{db_name}:{key}:{value}");
    let sig = sign_message(&signing_key, message.as_bytes());

    let store_type = if value.trim_start().starts_with('{') || value.trim_start().starts_with('[')
    {
        "json"
    } else {
        "string"
    };

    Ok(json!({
        "query": r#"
            mutation SubmitData($input: DataInput!) {
                submitData(input: $input) {
                    success
                    message
                }
            }
        "#,
        "variables": {
            "input": {
                "dbName": db_name.trim(),
                "key": key.trim(),
                "value": value,
                "storeType": store_type,
                "publicKey": wallet.public_key,
                "signature": sig,
            }
        }
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wallet::derive_wallet_from_mnemonic;

    #[test]
    fn parses_overview_graphql_snapshot() {
        let raw = json!({
            "data": {
                "getNodeInfo": {
                    "nodeId": "node123",
                    "health": "healthy",
                    "version": "0.1.0",
                    "connectedPeers": 3,
                    "discoveredPeers": 5,
                    "uptimeSeconds": 120,
                    "storageSizeBytes": 4096,
                    "totalKeys": 12
                },
                "getDiscoveredPeers": [
                    {
                        "nodeId": "peerA",
                        "publicKey": "pubA",
                        "address": "1.2.3.4:31001",
                        "region": "us-east",
                        "version": "cyberfly-rust-0.1.0",
                        "latencyMs": 42,
                        "isMobile": false
                    }
                ],
                "getMetrics": {
                    "totalQueries": 100,
                    "cacheHitRate": 85.5,
                    "avgLatencyMs": 12,
                    "p95LatencyMs": 30,
                    "totalBytesStored": 4096
                }
            }
        })
        .to_string();

        let snap = parse_overview_response(&raw).unwrap();
        assert!(snap.status.is_running);
        assert_eq!(snap.status.connected_peers, 3);
        assert_eq!(snap.peers.len(), 1);
        assert_eq!(snap.peers[0].latency_ms, Some(42));
        assert_eq!(snap.metrics.cache_hit_rate_bps, 8550);
    }

    #[test]
    fn builds_signed_submit_data_mutation() {
        let wallet = derive_wallet_from_mnemonic(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let body = build_submit_data_request(&wallet, "mydb", "temp", "24.5").unwrap();
        let val: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            val["variables"]["input"]["publicKey"].as_str(),
            Some(wallet.public_key.as_str())
        );
        assert_eq!(
            val["variables"]["input"]["signature"]
                .as_str()
                .unwrap()
                .len(),
            128
        );
    }
}
