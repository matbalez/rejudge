use std::{
    hash::{BuildHasher, RandomState},
    path::Path,
    sync::Arc,
};

use anyhow::{ensure, Result};
use oi_kit_provider_types::{base::Provider, conversation::message::Message, model::ModelConfig};
use oi_kit_providers::local_inference::{
    config_resolver, is_model_loaded,
    model::{ModelSettings, SamplingConfig},
    LocalInferenceProvider,
};

// In alpha.15 the llama.cpp backend reads its token budget from ModelSettings.
// Scope the one-token limit to the warmup request so reviewers use the full budget.
tokio::task_local! {
    static OUTPUT_LIMIT: usize;
}

fn settings(_: &str) -> Result<Option<ModelSettings>> {
    // Match the Ollama Qwen3-4B-Instruct-2507 demo model's sampling parameters.
    Ok(Some(ModelSettings {
        context_size: Some(8192),
        max_output_tokens: Some(OUTPUT_LIMIT.try_with(|n| *n).unwrap_or(2048)),
        enable_thinking: false,
        sampling: SamplingConfig::Temperature {
            temperature: 0.7,
            top_k: 20,
            top_p: 0.8,
            min_p: 0.0,
            seed: Some(RandomState::new().hash_one(()) as u32),
        },
        ..ModelSettings::default()
    }))
}

pub async fn load(model_id: &str) -> Result<Arc<LocalInferenceProvider>> {
    let path = Path::new(model_id);
    ensure!(
        path.is_absolute()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf")),
        "local-inference expects an absolute .gguf path"
    );
    config_resolver::set_model_settings_resolver(settings);
    let provider = LocalInferenceProvider::from_env().await?;
    let model = ModelConfig::new(model_id).with_max_tokens(Some(1));
    let messages = [Message::user().with_text("Say OK.")];
    let (_, usage) = OUTPUT_LIMIT
        .scope(1, provider.complete(&model, "", &messages, &[]))
        .await?;
    ensure!(
        is_model_loaded(model_id).await?,
        "llama.cpp model was not loaded"
    );
    if let Some(tokens) = usage.usage.output_tokens {
        ensure!(tokens <= 1, "llama.cpp warmup generated {tokens} tokens");
    }
    Ok(Arc::new(provider))
}
