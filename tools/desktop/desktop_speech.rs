use anyhow::{bail, Context, Result};
use cyberfly_rust_node::{
    inference_runtime::{
        mithi_tts::MithiOnnxEngine, supertonic_tts::SupertonicOnnxEngine, AudioOutputFormat,
        InferenceBackend, InferenceInput, InferenceOutput, ModelLoadSpec, RuntimeRequest,
    },
    model_registry::default_catalog,
};
use std::{io::Read, path::PathBuf};

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let id = args.next().context("missing model")?;
    let dir = PathBuf::from(args.next().context("missing model directory")?);
    let output = PathBuf::from(args.next().context("missing output file")?);
    let model = default_catalog().into_iter().find(|m| id == m.model_id.as_str()).context("unknown model")?;
    let (engine, voice): (Box<dyn InferenceBackend>, _) = match model.model_id.as_str() {
        "mithi-tiny" => (Box::new(MithiOnnxEngine::new(model.capabilities, model.hardware)), "satvik"),
        "supertonic-3" => (Box::new(SupertonicOnnxEngine::new(model.capabilities, model.hardware)), "M1"),
        _ => bail!("unsupported speech model"),
    };
    let mut text = String::new();
    std::io::stdin().take(4097).read_to_string(&mut text)?;
    anyhow::ensure!(!text.trim().is_empty() && text.len() <= 4096, "Expected 1–4096 bytes of text");
    engine.load_model(ModelLoadSpec {
        model_id: model.model_id.clone(), revision: model.revision,
        model_dir: dir.clone(), primary_file: dir, aux_files: Default::default(),
        context_length: 0, threads: 2, gpu_layers: 0, use_gpu: false,
    }).await?;
    let response = engine.execute(RuntimeRequest {
        request_id: "desktop".into(), model_id: model.model_id, cancel: Default::default(),
        input: InferenceInput::Tts { text, language: "en".into(), voice: voice.into(), speed: 1.,
            format: AudioOutputFormat::Wav, stream: false, seed: Some(1), total_steps: Some(5) },
    }).await?;
    if let InferenceOutput::TtsAudio { audio_bytes, .. } = response.output {
        std::fs::write(output, audio_bytes)?;
    } else { bail!("Expected WAV output"); }
    Ok(())
}
