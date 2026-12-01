use anyhow::{anyhow, bail, Context, Result};
use oi_kit_inference::{
    api::{
        GenerationRequest, LoadedModel, MemoryPromptCacheStore, OutputMode,
        PreparedChatGenerationSettings, PreparedChatInput,
    },
    runtime::chat::{ChatTemplateRequest, NativeToolSupport, ParallelToolCallPolicy, ToolChoice},
};
use oi_kit_inference_backend_mlx::MlxBackendFactory;
use oi_kit_inference_core::{
    AutomaticPromptCacheSession, DevicePlan, ExecutionPlan, FinishReason,
    GenerationCancellationToken, GenerationConfigOverrides, SemanticEvent, TextExecutionSession,
    TextGenerationBackend,
};
use serde_json::{Map, Value};
use std::{
    hash::{BuildHasher, RandomState},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::Instant,
};
use tokio::sync::oneshot;

const CONTEXT_TOKENS: usize = 8192;
const MAX_OUTPUT_TOKENS: usize = 2048;
const PROMPT_CACHE_BYTES: u64 = 256 * 1024 * 1024;

pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: Map<String, Value>,
}

#[derive(Default)]
pub struct Completion {
    pub text: String,
    pub calls: Vec<Call>,
    pub input_tokens: usize,
    pub output_tokens: usize,
}

struct Request {
    messages: Vec<Value>,
    tools: Vec<Value>,
    max_tokens: usize,
    reply: oneshot::Sender<Result<Completion>>,
}

/// MLX sessions are thread-affine. The two reviewers and judge share one resident model.
#[derive(Clone)]
pub struct Engine(mpsc::Sender<Request>);

impl Engine {
    pub async fn load(path: PathBuf) -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<Request>();
        let (ready, wait) = oneshot::channel();
        thread::Builder::new()
            .name("rejudge-metal".into())
            .spawn(move || {
                let start = Instant::now();
                let loaded: Result<_> = (|| {
                    let plan = ExecutionPlan::fully_resident(DevicePlan::new("mlx", "metal:0")?)
                        .with_prompt_cache_persistence(true);
                    let mut model = LoadedModel::load_execution_plan(
                        &MlxBackendFactory::default(),
                        &path,
                        &plan,
                        None,
                    )?
                    .into_parts()
                    .0;
                    // The store only spans turns from this worker's loaded checkpoint.
                    model.set_prompt_cache_store(
                        path.canonicalize()?.display().to_string(),
                        Box::new(MemoryPromptCacheStore::new(PROMPT_CACHE_BYTES)),
                    )?;
                    model.synchronize()?;
                    Ok(model)
                })();
                let mut model = match loaded {
                    Ok(model) => model,
                    Err(err) => {
                        let _ = ready.send(Err(
                            err.context(format!("load Eredu model {}", path.display()))
                        ));
                        return;
                    }
                };
                eprintln!(
                    "[Eredu] loaded {} on MLX Metal in {:.2}s",
                    path.display(),
                    start.elapsed().as_secs_f64()
                );
                if ready.send(Ok(())).is_err() {
                    return;
                }
                for request in receiver {
                    let result = infer(
                        &mut model,
                        request.messages,
                        request.tools,
                        request.max_tokens,
                    );
                    let _ = request.reply.send(result);
                }
            })?;
        wait.await
            .context("Eredu worker stopped during model load")??;
        Ok(Self(sender))
    }

    pub async fn generate(
        &self,
        messages: Vec<Value>,
        tools: Vec<Value>,
        max_tokens: usize,
    ) -> Result<Completion> {
        let (reply, wait) = oneshot::channel();
        self.0
            .send(Request {
                messages,
                tools,
                max_tokens,
                reply,
            })
            .map_err(|_| anyhow!("Eredu worker stopped"))?;
        wait.await
            .context("Eredu worker stopped during generation")?
    }
}

fn infer<B, S>(
    model: &mut LoadedModel<B, S>,
    messages: Vec<Value>,
    tools: Vec<Value>,
    max_tokens: usize,
) -> Result<Completion>
where
    B: TextGenerationBackend,
    S: TextExecutionSession<B> + AutomaticPromptCacheSession<B>,
{
    let start = Instant::now();
    model.reset()?;
    let allow_tools = !tools.is_empty();
    let chat = model.prepare_chat(ChatTemplateRequest {
        messages,
        tools,
        tool_choice: if allow_tools {
            ToolChoice::Auto
        } else {
            ToolChoice::None
        },
        parallel_tool_calls: ParallelToolCallPolicy::Disabled,
        enable_thinking: Some(false),
        add_generation_prompt: true,
        ..Default::default()
    })?;
    if allow_tools {
        if let NativeToolSupport::Unsupported { rejection } = chat.native_tool_support() {
            bail!("Eredu checkpoint did not enable native tool calls: {rejection}");
        }
    }
    let ids = model.encode(chat.rendered_prompt(), false)?;
    let limit = max_tokens
        .min(MAX_OUTPUT_TOKENS)
        .min(CONTEXT_TOKENS.saturating_sub(ids.len()));
    if limit == 0 {
        bail!("Eredu has no output budget within the {CONTEXT_TOKENS}-token context");
    }
    let mut completion = Completion {
        input_tokens: ids.len(),
        ..Default::default()
    };
    let mut rejected = None;
    // Match qwen3:4b-instruct's Ollama manifest parameters. Independent reviewers sample fresh seeds.
    let settings = PreparedChatGenerationSettings {
        overrides: GenerationConfigOverrides {
            do_sample: Some(true),
            temperature: Some(0.7),
            top_k: Some(20),
            top_p: Some(0.8),
            min_p: Some(0.0),
            repetition_penalty: Some(1.0),
            max_new_tokens: Some(limit),
            ..Default::default()
        },
        seed: RandomState::new().hash_one(()),
        ..Default::default()
    };
    let output = model.session().generate(GenerationRequest {
        input: PreparedChatInput::token_ids(&chat, ids),
        output_mode: OutputMode::Semantic,
        settings,
        cancellation: GenerationCancellationToken::new(),
        caller_stop_sequences: &[],
        control_handle: None,
        on_event: |event| match event {
            SemanticEvent::TextDelta(text) => completion.text.push_str(&text),
            SemanticEvent::ToolCallCompleted {
                id,
                name,
                arguments,
                ..
            } => {
                completion.calls.push(Call {
                    id,
                    name,
                    arguments,
                });
            }
            SemanticEvent::ToolCallRejected { error, .. } => rejected = Some(error),
            _ => {}
        },
    })?;
    completion.output_tokens = output.token_ids().len();
    let reused = output
        .stats()
        .prompt_cache
        .as_ref()
        .map_or(0, |cache| cache.reused_tokens);
    let first_token_ms = output
        .timing()
        .time_to_first_token()
        .map_or_else(|| "unavailable".into(), |d| d.as_millis().to_string());
    eprintln!(
        "[Eredu] prompt={} reused={} generated={} first_token_ms={} elapsed_ms={}",
        completion.input_tokens,
        reused,
        completion.output_tokens,
        first_token_ms,
        start.elapsed().as_millis()
    );
    if let Some(error) = rejected {
        bail!("Eredu rejected tool call: {error}");
    }
    if output.finish_reason() == FinishReason::MaxTokens {
        bail!("Eredu reached its {limit}-token output limit");
    }
    Ok(completion)
}
