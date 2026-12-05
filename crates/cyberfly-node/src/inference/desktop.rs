use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

use super::EdgeModelProfile;

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}
#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
}
#[derive(Debug, Deserialize)]
struct Message {
    content: String,
}
#[derive(Debug, Deserialize)]
struct Embeddings {
    data: Vec<Vector>,
}
#[derive(Debug, Deserialize)]
struct Vector {
    embedding: Vec<f32>,
}

/// Connect only to operator-owned local llama.cpp services. Never forward prompts
/// through a system HTTP proxy or follow redirects outside the device.
pub async fn execute(profile: EdgeModelProfile, text: &str) -> Result<super::LocalOutput> {
    let result = execute_model(profile, text).await;
    super::record_execution(profile, result.is_ok());
    result
}

async fn execute_model(profile: EdgeModelProfile, text: &str) -> Result<super::LocalOutput> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(120))
        .build()?;
    match profile {
        EdgeModelProfile::Gemma4E4bItQat => {
            let body = json!({"model":profile.model_id(),"messages":[{"role":"user","content":text}],"max_tokens":128,"stream":false});
            let response = client
                .post("http://127.0.0.1:18741/v1/chat/completions")
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json::<ChatResponse>()
                .await?;
            let text = response
                .choices
                .into_iter()
                .next()
                .context("No completion")?
                .message
                .content;
            ensure!(
                !text.trim().is_empty(),
                "The chat model returned empty text"
            );
            Ok(super::LocalOutput::Text(text))
        }
        EdgeModelProfile::EmbeddingGemma2 => {
            let body = json!({"model":profile.model_id(),"input":text,"encoding_format":"float"});
            let response = client
                .post("http://127.0.0.1:18742/v1/embeddings")
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json::<Embeddings>()
                .await?;
            let values = response
                .data
                .into_iter()
                .next()
                .context("No embedding")?
                .embedding;
            super::LocalOutput::embedding(values)
        }
        _ => anyhow::bail!("Desktop inference requires a desktop model"),
    }
}
