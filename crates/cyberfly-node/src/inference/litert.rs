use super::{EdgeModelProfile, LocalOutput};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CString, c_char},
    fs::File,
    io,
    path::Path,
};

unsafe extern "C" {
    fn waft_litert_embed(
        model: *const c_char,
        text: *const c_char,
        out: *mut f32,
        limit: usize,
        size: *mut usize,
    ) -> i32;
    fn waft_litert_chat(
        model: *const c_char,
        msg: *const c_char,
        out: *mut u8,
        limit: usize,
        size: *mut usize,
    ) -> i32;
}

/// Execute in a blocking worker. The directory must be app-private. Only the
/// pinned CPU model for the selected profile may reach LiteRT's native loader.
pub fn execute(dir: &Path, profile: EdgeModelProfile, text: &str) -> Result<LocalOutput> {
    let result = execute_model(dir, profile, text);
    super::record_execution(profile, result.is_ok());
    result
}

fn execute_model(dir: &Path, profile: EdgeModelProfile, text: &str) -> Result<LocalOutput> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 4096,
        "Enter 1–4096 bytes of text"
    );
    let (name, digest) = match profile {
        EdgeModelProfile::EmbeddingGemma2Text270m => (
            "embeddinggemma-2-text-270m.litertlm",
            "2d079ee2f6f066b1f368e8d7c819f55214eaef1d0513b312321901f30ab286fb",
        ),
        EdgeModelProfile::Gemma4E2bItLitertLm => (
            "gemma-4-E2B-it.litertlm",
            "181938105e0eefd105961417e8da75903eacda102c4fce9ce90f50b97139a63c",
        ),
        _ => anyhow::bail!("Choose a LiteRT model"),
    };
    let path = dir.join(name);
    let mut hash = Sha256::new();
    io::copy(
        &mut File::open(&path).with_context(|| format!("Open {name}"))?,
        &mut hash,
    )?;
    ensure!(
        hex::encode(hash.finalize()) == digest,
        "Model digest mismatch for {name}"
    );
    let path = CString::new(path.to_str().context("Model path is not UTF-8")?)?;
    let mut count = 0;
    if profile == EdgeModelProfile::EmbeddingGemma2Text270m {
        let text = CString::new(text)?;
        let mut values = vec![0.0; 4096];
        let code = unsafe {
            waft_litert_embed(
                path.as_ptr(),
                text.as_ptr(),
                values.as_mut_ptr(),
                values.len(),
                &mut count,
            )
        };
        ensure!(
            code == 0 && count <= values.len(),
            "LiteRT embedding failed ({code})"
        );
        values.truncate(count);
        return LocalOutput::embedding(values);
    }
    let message = CString::new(
        serde_json::json!({"role":"user","content":[{"type":"text","text":text}]}).to_string(),
    )?;
    let mut buf = vec![0; 65536];
    let code = unsafe {
        waft_litert_chat(
            path.as_ptr(),
            message.as_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut count,
        )
    };
    ensure!(
        code == 0 && count <= buf.len(),
        "LiteRT conversation failed ({code})"
    );
    let response: serde_json::Value = serde_json::from_slice(&buf[..count])?;
    let content = &response["content"];
    let text = if let Some(text) = content.as_str() {
        text.to_owned()
    } else {
        content
            .as_array()
            .context("Missing response content")?
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<String>()
    };
    ensure!(!text.trim().is_empty(), "LiteRT returned empty text");
    Ok(LocalOutput::Text(text))
}
