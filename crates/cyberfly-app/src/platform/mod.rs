#[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
use std::{future::Future, sync::Arc};

use anyhow::{Result, anyhow};
use cyberfly_core::models::{
    BlobRecord, ConnectionPathInfo, DbEntry, LogEntry, NodeInfo, NodeStatus, PeerInfo,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use waft::App;

#[cfg(not(target_arch = "wasm32"))]
use {
    cyberfly_node as node_backend,
    once_cell::sync::Lazy,
    parking_lot::RwLock,
    std::path::PathBuf,
    tokio::runtime::Runtime,
};

#[cfg(all(target_arch = "wasm32", feature = "browser-p2p"))]
use cyberfly_node_wasm as node_backend;

#[cfg(not(target_arch = "wasm32"))]
static TOKIO_RT: Lazy<Runtime> = Lazy::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("Tokio runtime")
});

#[cfg(not(target_arch = "wasm32"))]
static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("reqwest client")
});

#[cfg(not(target_arch = "wasm32"))]
pub fn app_data_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("cyberfly-waft")
}

pub fn load_persisted<T: DeserializeOwned>(key: &str) -> Option<T> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = app_data_dir().join(format!("{key}.json"));
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let storage = web_sys::window()?.local_storage().ok()??;
        let raw = storage.get_item(&format!("cyberfly:{key}")).ok()??;
        serde_json::from_str(&raw).ok()
    }
}

pub fn save_persisted<T: Serialize>(key: &str, value: &T) -> Result<()> {
    let raw = serde_json::to_string_pretty(value)?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = app_data_dir();
        std::fs::create_dir_all(&dir)?;
        let final_path = dir.join(format!("{key}.json"));
        let tmp_path = dir.join(format!("{key}.json.tmp"));
        std::fs::write(&tmp_path, raw)?;
        std::fs::rename(tmp_path, final_path)?;
        Ok(())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let storage = web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .ok_or_else(|| anyhow!("window.localStorage unavailable"))?;
        storage
            .set_item(&format!("cyberfly:{key}"), &raw)
            .map_err(|e| anyhow!("localStorage write failed: {e:?}"))?;
        Ok(())
    }
}

pub fn delete_persisted(key: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = std::fs::remove_file(app_data_dir().join(format!("{key}.json")));
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.remove_item(&format!("cyberfly:{key}"));
        }
    }
}

#[derive(Clone)]
pub struct HttpTransport {
    #[cfg(target_arch = "wasm32")]
    platform: waft_embedder::PlatformRef,
}

impl HttpTransport {
    pub fn capture(app: &App) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                platform: app.platform(),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = app;
            Self {}
        }
    }

    pub async fn post_json(&self, url: &str, body: String) -> Result<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let url = url.to_owned();
            spawn_tokio(async move {
                let resp = HTTP_CLIENT
                    .post(&url)
                    .header("content-type", "application/json")
                    .body(body)
                    .send()
                    .await
                    .map_err(|e| anyhow!("HTTP request failed: {e}"))?;
                let status = resp.status();
                let text = resp
                    .text()
                    .await
                    .map_err(|e| anyhow!("failed to read response body: {e}"))?;
                if !status.is_success() {
                    return Err(anyhow!("HTTP {status}: {text}"));
                }
                Ok(text)
            })
            .await
        }
        #[cfg(target_arch = "wasm32")]
        {
            let client = self
                .platform
                .http()
                .ok_or_else(|| anyhow!("browser HTTP client unavailable"))?;
            let req = http::Request::builder()
                .method("POST")
                .uri(url)
                .header("content-type", "application/json")
                .body(waft::Body::from(body.into_bytes()))
                .map_err(|e| anyhow!("invalid HTTP request: {e}"))?;
            let mut resp = client
                .send(req, waft::SendOptions::new())
                .await
                .map_err(|e| anyhow!("HTTP request failed: {e}"))?;
            let status = resp.status();
            let bytes = resp
                .body_mut()
                .read_all()
                .await
                .map_err(|e| anyhow!("failed reading HTTP body: {e}"))?;
            let text = String::from_utf8(bytes)
                .map_err(|e| anyhow!("response was not valid UTF-8: {e}"))?;
            if !status.is_success() {
                return Err(anyhow!("HTTP {status}: {text}"));
            }
            Ok(text)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn spawn_tokio<F, T>(fut: F) -> Result<T>
where
    F: Future<Output = Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    TOKIO_RT.spawn(async move {
        let res = fut.await;
        let _ = tx.send(res);
    });
    rx.await
        .map_err(|_| anyhow!("background Tokio task exited unexpectedly"))?
}

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub async fn local_inference(text: String, embed: bool) -> Result<String> {
    use cyberfly_node::inference::{EdgeModelProfile, LocalOutput};
    anyhow::ensure!(!text.trim().is_empty() && text.len() <= 4096, "Enter 1–4096 bytes of text");
    spawn_tokio(async move {
        #[cfg(target_os = "android")]
        let result = tokio::task::spawn_blocking(move || {
            let profile = if embed { EdgeModelProfile::EmbeddingGemma2Text270m } else { EdgeModelProfile::Gemma4E2bItLitertLm };
            let models = std::path::Path::new(ANDROID_MODELS);
            cyberfly_node::inference::litert::execute(models, profile, &text)
        }).await??;
        #[cfg(not(target_os = "android"))]
        let result = {
            let profile = if embed { EdgeModelProfile::EmbeddingGemma2 } else { EdgeModelProfile::Gemma4E4bItQat };
            let _worker = models::desktop_worker(embed).await?;
            cyberfly_node::inference::desktop::execute(profile, &text).await?
        };
        Ok(match result {
            LocalOutput::Text(value) => value,
            LocalOutput::Embedding(values) => format!("{} dimensions\n{:?}", values.len(), &values[..values.len().min(8)]),
        })
    }).await
}

#[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
pub fn init_node_logging() {
    node_backend::init_logging();
}

#[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
pub fn init_node_logging() {}

#[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
pub fn read_node_logs(limit: Option<usize>) -> Vec<LogEntry> {
    node_backend::get_logs(limit)
}

#[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
pub fn read_node_logs(_limit: Option<usize>) -> Vec<LogEntry> {
    Vec::new()
}

#[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
pub fn clear_node_logs() {
    node_backend::clear_logs();
}

#[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
pub fn clear_node_logs() {}

pub const fn embedded_p2p_supported() -> bool {
    cfg!(any(not(target_arch = "wasm32"), feature = "browser-p2p"))
}

/// Shared holder for the running local Iroh 1.6 node (native desktop/mobile, or optional wasm browser-p2p).
#[derive(Clone, Default)]
pub struct LocalNodeSlot {
    #[cfg(not(target_arch = "wasm32"))]
    inner: Arc<RwLock<Option<Arc<node_backend::CyberflyNode>>>>,
    #[cfg(all(target_arch = "wasm32", feature = "browser-p2p"))]
    inner: Arc<parking_lot::RwLock<Option<Arc<node_backend::CyberflyNode>>>>,
}

impl std::fmt::Debug for LocalNodeSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalNodeSlot")
            .field("active", &self.is_active())
            .finish()
    }
}

impl LocalNodeSlot {
    pub fn is_active(&self) -> bool {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.inner.read().is_some()
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            false
        }
    }

    pub fn snapshot(
        &self,
    ) -> Option<(NodeInfo, NodeStatus, Vec<PeerInfo>, Vec<ConnectionPathInfo>)> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            let guard = self.inner.read();
            let node = guard.as_ref()?;
            Some((
                node.node_info(),
                node.get_status_sync(),
                node.get_peers_sync(),
                node.get_connection_paths(),
            ))
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            None
        }
    }

    pub fn get_all_data(&self) -> Result<Vec<DbEntry>> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            let guard = self.inner.read();
            let Some(node) = guard.as_ref() else {
                return Ok(Vec::new());
            };
            node.get_all_data()
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            Ok(Vec::new())
        }
    }

    pub fn delete_local_data(&self, db_name: &str, key: &str) -> Result<()> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            let guard = self.inner.read();
            let node = guard
                .as_ref()
                .ok_or_else(|| anyhow!("embedded node is not running"))?;
            node.delete_data(db_name, key)
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = (db_name, key);
            Err(anyhow!("embedded node unavailable without browser-p2p feature"))
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn with_node<F, Fut, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(Arc<node_backend::CyberflyNode>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        let node = self
            .inner
            .read()
            .clone()
            .ok_or_else(|| anyhow!("embedded node is not running"))?;
        spawn_tokio(async move { f(node).await }).await
    }

    #[cfg(all(target_arch = "wasm32", feature = "browser-p2p"))]
    async fn with_node<F, Fut, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(Arc<node_backend::CyberflyNode>) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let node = self
            .inner
            .read()
            .clone()
            .ok_or_else(|| anyhow!("embedded node is not running"))?;
        f(node).await
    }

    pub async fn start_node(
        &self,
        wallet_secret_key: Option<String>,
        bootstrap_peers: Vec<String>,
        region: Option<String>,
    ) -> Result<()> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            if self.is_active() {
                return Ok(());
            }
            #[cfg(not(target_arch = "wasm32"))]
            let data_dir = app_data_dir().join("node_data").to_string_lossy().into_owned();
            #[cfg(target_arch = "wasm32")]
            let data_dir = String::new();

            #[cfg(not(target_arch = "wasm32"))]
            let node = spawn_tokio(async move {
                node_backend::CyberflyNode::start(
                    data_dir,
                    wallet_secret_key,
                    bootstrap_peers,
                    region,
                )
                .await
            })
            .await?;
            #[cfg(target_arch = "wasm32")]
            let node = node_backend::CyberflyNode::start(
                data_dir,
                wallet_secret_key,
                bootstrap_peers,
                region,
            )
            .await?;

            *self.inner.write() = Some(Arc::new(node));
            Ok(())
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = (wallet_secret_key, bootstrap_peers, region);
            Err(anyhow!(
                "Browser build uses Remote Node GraphQL by default (rebuild with `--features browser-p2p` + clang for in-browser Iroh P2P)"
            ))
        }
    }

    pub async fn stop_node(&self) -> Result<()> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            let Some(node) = self.inner.write().take() else {
                return Ok(());
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                spawn_tokio(async move { node.stop().await }).await
            }
            #[cfg(target_arch = "wasm32")]
            {
                node.stop().await
            }
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            Ok(())
        }
    }

    pub async fn store_data(
        &self,
        db_name: String,
        key: String,
        value: Vec<u8>,
        public_key: String,
        signature: String,
    ) -> Result<()> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move {
                node.store_data(db_name, key, value, public_key, signature)
                    .await
            })
            .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = (db_name, key, value, public_key, signature);
            Err(anyhow!("embedded node unavailable in remote-only web build"))
        }
    }

    pub async fn request_sync(&self, since_ts: Option<i64>) -> Result<()> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move { node.request_sync(since_ts).await })
                .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = since_ts;
            Err(anyhow!("embedded node unavailable in remote-only web build"))
        }
    }

    pub async fn dial_peer(&self, target: String) -> Result<String> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move { node.dial_peer_target(&target).await })
                .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = target;
            Err(anyhow!("direct Iroh dialing requires an embedded node"))
        }
    }

    pub async fn add_blob(&self, data: Vec<u8>, label: Option<String>) -> Result<BlobRecord> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move { node.add_blob(data, label).await })
                .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = (data, label);
            Err(anyhow!("Iroh Blobs require an embedded node"))
        }
    }

    pub async fn download_blob(&self, ticket: String, label: Option<String>) -> Result<BlobRecord> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move {
                node.download_blob_ticket(&ticket, label).await
            })
            .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = (ticket, label);
            Err(anyhow!("Iroh Blobs require an embedded node"))
        }
    }

    pub async fn list_blobs(&self) -> Result<Vec<BlobRecord>> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move { node.list_blobs().await })
                .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            Ok(Vec::new())
        }
    }

    pub async fn read_blob(&self, hash_str: String) -> Result<Vec<u8>> {
        #[cfg(any(not(target_arch = "wasm32"), feature = "browser-p2p"))]
        {
            self.with_node(move |node| async move { node.read_blob(&hash_str).await })
                .await
        }
        #[cfg(all(target_arch = "wasm32", not(feature = "browser-p2p")))]
        {
            let _ = hash_str;
            Err(anyhow!("Iroh Blobs require an embedded node"))
        }
    }
}

#[cfg(target_os = "android")]
const ANDROID_MODELS: &str = "/data/data/io.cyberfly.node/files/models";

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
mod models;
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
pub use models::download_model;

#[cfg(target_os = "android")]
#[path = "aicore.rs"]
mod shared;
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[path = "chrome.rs"]
mod shared;

#[cfg(not(any(target_os = "ios", target_arch = "wasm32")))]
pub async fn shared_chat(prompt: Option<String>) -> Result<String> {
    spawn_tokio(async move {
        tokio::task::spawn_blocking(move || shared::request(prompt)).await?
    }).await
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub async fn desktop_media(model: &'static str, input: String) -> Result<String> {
    spawn_tokio(async move {
        use tokio::io::AsyncWriteExt;
        let root = app_data_dir();
        let package = tempfile::tempdir()?;
        let script = package.path().join("media.py");
        std::fs::write(&script, include_bytes!("../../../../tools/desktop/media.py"))?;
        std::fs::write(package.path().join("models.json"), include_bytes!("../../../../tools/desktop/models.json"))?;
        let helper = std::env::current_exe()?.with_file_name(if cfg!(windows) { "desktop_speech.exe" } else { "desktop_speech" });
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut command = tokio::process::Command::new(python);
        command.args(["-I", "-X", "utf8"]).arg(script).arg(root).arg(model).arg(helper)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let mut child = command.kill_on_drop(true).spawn().map_err(|e| anyhow!("Starting Python 3.11+ for desktop inference: {e}"))?;
        let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("Missing worker input"))?;
        stdin.write_all(input.as_bytes()).await?;
        drop(stdin);
        let result = child.wait_with_output().await?;
        if !result.status.success() {
            let stderr = String::from_utf8_lossy(&result.stderr);
            let detail = stderr.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
            return Err(anyhow!("{model}: {detail}"));
        }
        let output = String::from_utf8(result.stdout)?;
        Ok(if output.trim().is_empty() { "No text recognized".into() } else { output.trim().to_owned() })
    }).await
}
