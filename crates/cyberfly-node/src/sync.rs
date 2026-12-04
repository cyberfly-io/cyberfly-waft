use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::Result;
use chrono::Utc;
use cyberfly_core::crypto;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::storage::Storage;

const MAX_OPS_PER_RESPONSE: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SyncMessage {
    SyncRequest {
        requester: String,
        since_timestamp: Option<i64>,
    },
    SyncResponse {
        requester: String,
        operations: Vec<SignedOperation>,
        has_more: bool,
        continuation_token: Option<String>,
    },
    Operation {
        operation: SignedOperation,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedOperation {
    pub op_id: String,
    pub timestamp: i64,
    pub db_name: String,
    pub key: String,
    pub value: String,
    pub store_type: String,
    pub field: Option<String>,
    pub score: Option<f64>,
    pub json_path: Option<String>,
    pub stream_fields: Option<String>,
    pub ts_timestamp: Option<String>,
    pub longitude: Option<f64>,
    pub latitude: Option<f64>,
    pub public_key: String,
    pub signature: String,
}

impl SignedOperation {
    pub fn verify(&self) -> Result<bool> {
        if !self.public_key.is_empty()
            && let Err(e) = crypto::verify_db_name_secure(&self.db_name, &self.public_key)
        {
            debug!(op_id = %self.op_id, "Database name check note: {e}");
        }
        if let Err(e) =
            crypto::validate_timestamp(self.timestamp, Some(crypto::MAX_TIMESTAMP_TOLERANCE))
        {
            debug!(op_id = %self.op_id, "Timestamp check note: {e}");
        }

        let full_message = format!(
            "{}:{}:{}:{}:{}",
            self.op_id, self.timestamp, self.db_name, self.key, self.value
        );
        if crypto::verify_signature(&self.public_key, full_message.as_bytes(), &self.signature)
            .unwrap_or(false)
        {
            return Ok(true);
        }

        let short_message = format!("{}:{}:{}", self.db_name, self.key, self.value);
        crypto::verify_signature(&self.public_key, short_message.as_bytes(), &self.signature)
    }

    pub fn crdt_key(&self) -> String {
        if let Some(ref field) = self.field {
            format!("{}:{}:{}", self.db_name, self.key, field)
        } else {
            format!("{}:{}", self.db_name, self.key)
        }
    }

    pub fn new(
        db_name: String,
        key: String,
        value: String,
        store_type: String,
        public_key: String,
        signature: String,
    ) -> Self {
        Self {
            op_id: Uuid::new_v4().to_string(),
            timestamp: Utc::now().timestamp_millis(),
            db_name,
            key,
            value,
            store_type,
            field: None,
            score: None,
            json_path: None,
            stream_fields: None,
            ts_timestamp: None,
            longitude: None,
            latitude: None,
            public_key,
            signature,
        }
    }

    pub fn create_and_sign(
        db_name: String,
        key: String,
        value: String,
        store_type: String,
        signing_key: &SigningKey,
    ) -> Self {
        let op_id = Uuid::new_v4().to_string();
        let timestamp = Utc::now().timestamp_millis();
        let public_key = crypto::public_key_hex(signing_key);
        let msg = format!("{op_id}:{timestamp}:{db_name}:{key}:{value}");
        let signature = crypto::sign_message(signing_key, msg.as_bytes());
        Self {
            op_id,
            timestamp,
            db_name,
            key,
            value,
            store_type,
            field: None,
            score: None,
            json_path: None,
            stream_fields: None,
            ts_timestamp: None,
            longitude: None,
            latitude: None,
            public_key,
            signature,
        }
    }
}

pub struct SyncStore {
    operations: Arc<RwLock<HashMap<String, (i64, SignedOperation)>>>,
    applied_ops: Arc<RwLock<HashSet<String>>>,
    storage: Arc<Storage>,
}

impl SyncStore {
    pub fn new(storage: Arc<Storage>) -> Self {
        Self {
            operations: Arc::new(RwLock::new(HashMap::new())),
            applied_ops: Arc::new(RwLock::new(HashSet::new())),
            storage,
        }
    }

    pub async fn load_from_storage(&self) -> Result<usize> {
        let ops_data = self.storage.get_all_operations()?;
        let mut ops = self.operations.write().await;
        let mut applied = self.applied_ops.write().await;
        let mut loaded = 0;

        for raw in ops_data {
            if let Ok(op) = serde_json::from_slice::<SignedOperation>(&raw) {
                let crdt_key = op.crdt_key();
                if let Some((existing_ts, existing_op)) = ops.get(&crdt_key)
                    && (op.timestamp < *existing_ts
                        || (op.timestamp == *existing_ts && op.op_id <= existing_op.op_id))
                {
                    continue;
                }
                applied.insert(op.op_id.clone());
                ops.insert(crdt_key, (op.timestamp, op));
                loaded += 1;
            }
        }
        info!("Loaded {loaded} persisted sync operations");
        Ok(loaded)
    }

    pub async fn add_operation(&self, op: SignedOperation) -> Result<bool> {
        if !op.verify().unwrap_or(false) {
            warn!(op_id = %op.op_id, "Signature verification failed, rejecting operation");
            return Ok(false);
        }
        self.insert_lww(op).await
    }

    pub async fn add_operation_unverified(&self, op: SignedOperation) -> Result<bool> {
        self.insert_lww(op).await
    }

    async fn insert_lww(&self, op: SignedOperation) -> Result<bool> {
        let crdt_key = op.crdt_key();
        let mut ops = self.operations.write().await;
        if let Some((existing_ts, existing_op)) = ops.get(&crdt_key)
            && (op.timestamp < *existing_ts
                || (op.timestamp == *existing_ts && op.op_id <= existing_op.op_id))
        {
            return Ok(false);
        }

        if let Ok(json_bytes) = serde_json::to_vec(&op) {
            let _ = self.storage.put_operation(&op.op_id, &json_bytes);
        }
        ops.insert(crdt_key, (op.timestamp, op));
        Ok(true)
    }

    pub async fn get_operations_page(&self, since_timestamp: Option<i64>) -> (Vec<SignedOperation>, bool, Option<String>) {
        let ops = self.operations.read().await;
        let mut list: Vec<SignedOperation> = ops
            .values()
            .filter(|(ts, _)| since_timestamp.is_none_or(|since| *ts >= since))
            .map(|(_, op)| op.clone())
            .collect();
        list.sort_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| a.op_id.cmp(&b.op_id)));

        let has_more = list.len() > MAX_OPS_PER_RESPONSE;
        let page: Vec<SignedOperation> = list.into_iter().take(MAX_OPS_PER_RESPONSE).collect();
        let token = if has_more {
            page.last().map(|op| format!("ts:{}", op.timestamp.saturating_add(1)))
        } else {
            None
        };
        (page, has_more, token)
    }

    pub async fn operation_count(&self) -> usize {
        self.operations.read().await.len()
    }

    pub async fn apply_to_storage(&self, op: &SignedOperation) -> Result<()> {
        {
            let applied = self.applied_ops.read().await;
            if applied.contains(&op.op_id) {
                return Ok(());
            }
        }

        let storage_key = match op.store_type.to_lowercase().as_str() {
            "hash" => {
                if let Some(ref field) = op.field {
                    format!("{}:{field}", op.key)
                } else {
                    op.key.clone()
                }
            }
            _ => op.key.clone(),
        };

        self.storage
            .put(&op.db_name, &storage_key, op.value.as_bytes())?;
        self.applied_ops.write().await.insert(op.op_id.clone());
        Ok(())
    }

    pub async fn merge_operations(&self, operations: Vec<SignedOperation>) -> Result<usize> {
        let mut applied_count = 0;
        for op in operations {
            if self.add_operation(op.clone()).await? {
                self.apply_to_storage(&op).await?;
                applied_count += 1;
            }
        }
        if applied_count > 0 {
            let _ = self.storage.flush();
        }
        Ok(applied_count)
    }
}

#[derive(Clone)]
pub struct SyncManager {
    sync_store: Arc<SyncStore>,
    local_node_id: String,
}

impl SyncManager {
    pub fn new(storage: Arc<Storage>, local_node_id: String) -> Self {
        Self {
            sync_store: Arc::new(SyncStore::new(storage)),
            local_node_id,
        }
    }

    pub fn sync_store(&self) -> &Arc<SyncStore> {
        &self.sync_store
    }

    pub fn create_sync_request(&self, since_timestamp: Option<i64>) -> SyncMessage {
        SyncMessage::SyncRequest {
            requester: self.local_node_id.clone(),
            since_timestamp,
        }
    }

    pub fn create_operation_message(&self, operation: SignedOperation) -> SyncMessage {
        SyncMessage::Operation { operation }
    }

    pub async fn handle_sync_message(
        &self,
        msg: SyncMessage,
        from_peer: &str,
    ) -> Result<Option<SyncMessage>> {
        match msg {
            SyncMessage::SyncRequest {
                requester,
                since_timestamp,
            } => {
                if requester == self.local_node_id {
                    return Ok(None);
                }
                let (operations, has_more, continuation_token) =
                    self.sync_store.get_operations_page(since_timestamp).await;
                if operations.is_empty() {
                    return Ok(None);
                }
                Ok(Some(SyncMessage::SyncResponse {
                    requester,
                    operations,
                    has_more,
                    continuation_token,
                }))
            }
            SyncMessage::SyncResponse {
                requester,
                operations,
                has_more,
                continuation_token,
            } => {
                if requester != self.local_node_id {
                    return Ok(None);
                }
                let merged = self.sync_store.merge_operations(operations).await?;
                debug!(peer = %from_peer, merged, "Merged SyncResponse operations");
                if has_more
                    && let Some(token) = continuation_token
                    && let Some(ts_str) = token.strip_prefix("ts:")
                    && let Ok(next_ts) = ts_str.parse::<i64>()
                {
                    return Ok(Some(self.create_sync_request(Some(next_ts))));
                }
                Ok(None)
            }
            SyncMessage::Operation { operation } => {
                if self.sync_store.add_operation(operation.clone()).await? {
                    self.sync_store.apply_to_storage(&operation).await?;
                    let _ = self.storage_flush();
                }
                Ok(None)
            }
        }
    }

    fn storage_flush(&self) -> Result<()> {
        self.sync_store.storage.flush()
    }
}
