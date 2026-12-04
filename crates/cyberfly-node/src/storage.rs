use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;
use sled::Db;

const OPLOG_TREE: &str = "__oplog__";
const BLOB_LABELS_TREE: &str = "__blob_labels__";
const DEFAULT_TREE: &str = "__sled__default";

/// Embedded sled storage with cached atomic size/key/operation stats for UI polling.
#[derive(Clone)]
pub struct Storage {
    db: Db,
    cached_size_bytes: Arc<AtomicU64>,
    cached_key_count: Arc<AtomicU64>,
    cached_op_count: Arc<AtomicU64>,
}

impl Storage {
    pub fn new(path: PathBuf) -> Result<Self> {
        let db = sled::Config::new()
            .path(path)
            .cache_capacity(128 * 1024 * 1024)
            .flush_every_ms(Some(5000))
            .mode(sled::Mode::HighThroughput)
            .use_compression(true)
            .open()?;

        let storage = Self {
            db,
            cached_size_bytes: Arc::new(AtomicU64::new(0)),
            cached_key_count: Arc::new(AtomicU64::new(0)),
            cached_op_count: Arc::new(AtomicU64::new(0)),
        };
        storage.refresh_stats();
        Ok(storage)
    }

    pub fn put_operation(&self, op_id: &str, operation_json: &[u8]) -> Result<()> {
        let tree = self.db.open_tree(OPLOG_TREE)?;
        tree.insert(op_id.as_bytes(), operation_json)?;
        self.cached_op_count.store(tree.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    pub fn get_operation(&self, op_id: &str) -> Result<Option<Vec<u8>>> {
        let tree = self.db.open_tree(OPLOG_TREE)?;
        Ok(tree.get(op_id.as_bytes())?.map(|v| v.to_vec()))
    }

    pub fn has_operation(&self, op_id: &str) -> Result<bool> {
        let tree = self.db.open_tree(OPLOG_TREE)?;
        Ok(tree.contains_key(op_id.as_bytes())?)
    }

    pub fn get_all_operations(&self) -> Result<Vec<Vec<u8>>> {
        let tree = self.db.open_tree(OPLOG_TREE)?;
        let mut ops = Vec::with_capacity(tree.len());
        for item in tree.iter() {
            let (_, value) = item?;
            ops.push(value.to_vec());
        }
        Ok(ops)
    }

    pub fn operation_count(&self) -> Result<u64> {
        Ok(self.cached_op_count.load(Ordering::Relaxed))
    }

    pub fn get(&self, db_name: &str, key: &str) -> Result<Option<Vec<u8>>> {
        let tree = self.db.open_tree(db_name)?;
        Ok(tree.get(key.as_bytes())?.map(|v| v.to_vec()))
    }

    pub fn put(&self, db_name: &str, key: &str, value: &[u8]) -> Result<()> {
        let tree = self.db.open_tree(db_name)?;
        let existed = tree.contains_key(key.as_bytes())?;
        tree.insert(key.as_bytes(), value)?;
        if !existed {
            self.cached_key_count.fetch_add(1, Ordering::Relaxed);
        }
        self.cached_size_bytes
            .fetch_add((key.len() + value.len()) as u64, Ordering::Relaxed);
        Ok(())
    }

    pub fn delete(&self, db_name: &str, key: &str) -> Result<()> {
        let tree = self.db.open_tree(db_name)?;
        if tree.remove(key.as_bytes())?.is_some() {
            self.refresh_stats();
        }
        Ok(())
    }

    pub fn list_keys(&self, db_name: &str) -> Result<Vec<String>> {
        let tree = self.db.open_tree(db_name)?;
        let mut keys = Vec::with_capacity(tree.len());
        for item in tree.iter() {
            let (k, _) = item?;
            if let Ok(key_str) = String::from_utf8(k.to_vec()) {
                keys.push(key_str);
            }
        }
        Ok(keys)
    }

    pub fn list_databases(&self) -> Result<Vec<String>> {
        let names: Vec<String> = self
            .db
            .tree_names()
            .iter()
            .filter_map(|n| String::from_utf8(n.to_vec()).ok())
            .filter(|n| n != DEFAULT_TREE && n != OPLOG_TREE && n != BLOB_LABELS_TREE)
            .collect();
        Ok(names)
    }

    pub fn put_blob_label(&self, hash: &str, label: &str) -> Result<()> {
        let tree = self.db.open_tree(BLOB_LABELS_TREE)?;
        tree.insert(hash.as_bytes(), label.as_bytes())?;
        Ok(())
    }

    pub fn get_blob_label(&self, hash: &str) -> Result<Option<String>> {
        let tree = self.db.open_tree(BLOB_LABELS_TREE)?;
        Ok(tree
            .get(hash.as_bytes())?
            .and_then(|v| String::from_utf8(v.to_vec()).ok()))
    }

    pub fn size_bytes(&self) -> Result<u64> {
        Ok(self.cached_size_bytes.load(Ordering::Relaxed))
    }

    pub fn key_count(&self) -> Result<u64> {
        Ok(self.cached_key_count.load(Ordering::Relaxed))
    }

    pub fn refresh_stats(&self) {
        let mut total_size: u64 = 0;
        let mut total_keys: u64 = 0;
        let mut op_count: u64 = 0;

        for name in self.db.tree_names() {
            let name_str = String::from_utf8_lossy(&name);
            if let Ok(tree) = self.db.open_tree(&name) {
                if name_str == OPLOG_TREE {
                    op_count = tree.len() as u64;
                } else if name_str != DEFAULT_TREE && name_str != BLOB_LABELS_TREE {
                    total_keys += tree.len() as u64;
                }
                for item in tree.iter() {
                    if let Ok((key, value)) = item {
                        total_size += (key.len() + value.len()) as u64;
                    }
                }
            }
        }

        self.cached_size_bytes.store(total_size, Ordering::Relaxed);
        self.cached_key_count.store(total_keys, Ordering::Relaxed);
        self.cached_op_count.store(op_count, Ordering::Relaxed);
    }

    pub fn flush(&self) -> Result<()> {
        self.db.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_and_stats_work() {
        let dir = std::env::temp_dir().join(format!("cyberfly-storage-{}", uuid::Uuid::new_v4()));
        let storage = Storage::new(dir.clone()).unwrap();

        storage.put("mydb-abc", "k1", b"hello").unwrap();
        storage.put("mydb-abc", "k2", b"world").unwrap();
        assert_eq!(storage.get("mydb-abc", "k1").unwrap().as_deref(), Some(b"hello".as_slice()));
        assert_eq!(storage.list_databases().unwrap(), vec!["mydb-abc".to_owned()]);
        assert_eq!(storage.key_count().unwrap(), 2);

        storage.delete("mydb-abc", "k1").unwrap();
        assert!(storage.get("mydb-abc", "k1").unwrap().is_none());
        assert_eq!(storage.key_count().unwrap(), 1);

        drop(storage);
        let _ = std::fs::remove_dir_all(dir);
    }
}
