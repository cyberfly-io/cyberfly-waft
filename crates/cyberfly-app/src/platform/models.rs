use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::{io::AsyncWriteExt, sync::mpsc::UnboundedSender};

#[derive(serde::Deserialize)]
struct Model {
    repo: String,
    revision: String,
    file: String,
    sha256: String,
}

fn model(embed: bool) -> Result<(Model, PathBuf, u64)> {
    #[cfg(target_os = "android")]
    let (key, size) = if embed {
        ("embeddinggemma-2-text-270m", 164626432)
    } else {
        ("gemma-4-E2B-it-litert-lm", 2588147712)
    };
    #[cfg(not(target_os = "android"))]
    let (key, size) = if embed {
        ("embeddinggemma-2", 309855520)
    } else {
        ("gemma-4-e4b-it-qat", 4215695776)
    };
    let mut catalog: std::collections::HashMap<String, Model> =
        serde_json::from_str(include_str!("../../../../tools/edge-models.json"))?;
    let entry = catalog.remove(key).context("Missing model in catalog")?;
    #[cfg(target_os = "android")]
    let dir = PathBuf::from(super::ANDROID_MODELS);
    #[cfg(not(target_os = "android"))]
    let dir = {
        let old = std::env::temp_dir()
            .join("cyberfly-verified-intake")
            .join(
                entry
                    .repo
                    .rsplit('/')
                    .next()
                    .context("Missing repository")?,
            )
            .join(&entry.revision);
        if old.join(&entry.file).is_file() {
            old
        } else {
            dirs::data_local_dir()
                .context("Missing app data directory")?
                .join("cyberfly-waft/models")
                .join(&entry.revision)
        }
    };
    let path = dir.join(&entry.file);
    Ok((entry, path, size))
}

pub async fn download_model(embed: bool, progress: UnboundedSender<String>) -> Result<String> {
    super::spawn_tokio(async move {
        let (model, path, size) = model(embed)?;
        if tokio::fs::metadata(&path)
            .await
            .is_ok_and(|m| m.len() == size)
        {
            let candidate = path.clone();
            let digest = tokio::task::spawn_blocking(move || -> Result<_> {
                let mut hash = Sha256::new();
                std::io::copy(&mut std::fs::File::open(candidate)?, &mut hash)?;
                Ok(hex::encode(hash.finalize()))
            })
            .await??;
            if digest == model.sha256 {
                return Ok("Ready".into());
            }
        }
        let dir = path.parent().context("Missing model directory")?;
        tokio::fs::create_dir_all(dir).await?;
        let url = format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            model.repo, model.revision, model.file
        );
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(90))
            .build()?;
        let _ = progress.send("Downloading…".into());
        let mut response = client.get(url).send().await?.error_for_status()?;
        let (file, temp) = tempfile::NamedTempFile::new_in(dir)?.into_parts();
        let mut output = tokio::fs::File::from_std(file);
        let mut hash = Sha256::new();
        let mut received = 0;
        let mut last_percent = 0;
        while let Some(chunk) = response.chunk().await? {
            received += chunk.len() as u64;
            ensure!(received <= size, "Model exceeds expected size");
            output.write_all(&chunk).await?;
            hash.update(&chunk);
            let percent = received * 100 / size;
            if percent != last_percent {
                let _ = progress.send(format!("Downloading {percent}%"));
                last_percent = percent;
            }
        }
        ensure!(
            received == size && hex::encode(hash.finalize()) == model.sha256,
            "Incomplete or damaged model"
        );
        output.sync_all().await?;
        drop(output);
        temp.persist(path)?;
        Ok("Ready".into())
    })
    .await
}

#[cfg(not(target_os = "android"))]
pub(super) async fn desktop_worker(embed: bool) -> Result<Option<tokio::process::Child>> {
    let port = if embed { 18742 } else { 18741 };
    if tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
    {
        return Ok(None);
    }
    let (_, path, _) = model(embed)?;
    let executable = std::env::var_os("CYBERFLY_LLAMA_SERVER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let binary = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
            if let Ok(exe) = std::env::current_exe() {
                let bundled = exe.with_file_name("llama-runtime").join(binary);
                if bundled.is_file() { return bundled; }
            }
            let staged =
                std::env::temp_dir().join("waft-native-acceptance/b12977/llama-server.exe");
            if cfg!(windows) && staged.is_file() {
                staged
            } else {
                "llama-server".into()
            }
        });
    let mut cmd = tokio::process::Command::new(executable);
    cmd.arg("-m").arg(path).args([
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--alias",
        if embed {
            "embeddinggemma-2"
        } else {
            "gemma-4-e4b-it-qat"
        },
        "-c",
        "1024",
        "--parallel",
        "1",
        "-ngl",
        "0",
    ]);
    if embed {
        cmd.arg("--embedding");
    } else {
        cmd.args(["--reasoning", "off"]);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let mut child = cmd
        .kill_on_drop(true)
        .spawn()
        .context("Starting llama-server (set CYBERFLY_LLAMA_SERVER to its executable)")?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()?;
    let health = format!("http://127.0.0.1:{port}/health");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    loop {
        ensure!(
            child.try_wait()?.is_none(),
            "Local model server exited during startup"
        );
        if client
            .get(&health)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            return Ok(Some(child));
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "Local model server startup timed out"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
