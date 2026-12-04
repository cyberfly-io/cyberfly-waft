use anyhow::{Result, bail};
use cyberfly_node::inference::{EdgeModelProfile, LocalOutput};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let text = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("Provide a prompt"))?;
    let result = match mode.as_str() {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        "desktop-chat" | "desktop-embed" => {
            let profile = if mode == "desktop-chat" {
                EdgeModelProfile::Gemma4E4bItQat
            } else {
                EdgeModelProfile::EmbeddingGemma2
            };
            cyberfly_node::inference::desktop::execute(profile, &text).await?
        }
        #[cfg(feature = "litert-lm")]
        "litert-chat" | "litert-embed" => {
            let profile = if mode == "litert-chat" {
                EdgeModelProfile::Gemma4E2bItLitertLm
            } else {
                EdgeModelProfile::EmbeddingGemma2Text270m
            };
            let dir = std::path::PathBuf::from(
                args.next()
                    .ok_or_else(|| anyhow::anyhow!("Provide the verified model directory"))?,
            );
            cyberfly_node::inference::litert::execute(&dir, profile, &text)?
        }
        _ => bail!("Choose desktop-chat, desktop-embed, litert-chat or litert-embed"),
    };
    match result {
        LocalOutput::Text(value) => println!("{value}"),
        LocalOutput::Embedding(values) => println!(
            "{} dimensions; L2 norm {:.6}",
            values.len(),
            values.iter().map(|v| v * v).sum::<f32>().sqrt()
        ),
    }
    Ok(())
}
