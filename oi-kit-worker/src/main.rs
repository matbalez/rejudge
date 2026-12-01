#[cfg(feature = "local-inference")]
mod local_inference;

use std::{
    collections::{HashMap, HashSet},
    env,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use oi_kit_agent::{
    events::AgentEvent,
    inference::{
        InferenceEffect, InferenceRequestPreparer, InferenceRunner, PreparedInferenceRequest,
    },
    machine::{EffectHandler, MachineSession, SessionLoader, StateMachine, Step},
    max_turns::MaxTurnsOperation,
    operation::{Emitter, InferenceInput, MachineEffect},
    tool::{ToolOperation, ToolProvider},
    unhandled_tool_calls::UnhandledToolCallsOperation,
};
use oi_kit_provider_types::{
    base::Provider,
    conversation::{message::Message, token_usage::ProviderUsage, Conversation},
    model::ModelConfig,
};
use oi_kit_providers::{
    api_client::{ApiClient, AuthMethod},
    declarative::EnvKeyResolver,
    openai::OpenAiProvider,
    openai_compatible::OpenAiCompatibleProvider,
    opencode_go,
};
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, ErrorData, Role, Tool};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    fs,
    io::{self, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter},
    sync::mpsc::{self, UnboundedSender},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;

const MAX_FILE_BYTES: u64 = 32_768;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Command {
    Preload {
        id: String,
        model: String,
    },
    // The original prompt command has no type field.
    #[serde(untagged)]
    Review(Request),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    id: String,
    cwd: PathBuf,
    model: String,
    reasoning: Option<String>,
    system_prompt: Option<String>,
    prompt: String,
    tools: bool,
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Output {
    Tool {
        id: String,
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Result {
        id: String,
        text: String,
    },
    Error {
        id: String,
        error: String,
    },
}

#[derive(Clone)]
struct Session {
    id: String,
    cwd: PathBuf,
    conversation: Conversation,
}

impl MachineSession for Session {
    fn id(&self) -> &str {
        &self.id
    }

    fn conversation(&self) -> Option<&Conversation> {
        Some(&self.conversation)
    }
}

enum Effect {
    Message(Message),
    Usage(ProviderUsage),
}

impl From<Message> for Effect {
    fn from(message: Message) -> Self {
        Self::Message(message)
    }
}

impl InferenceEffect for Effect {
    fn record_usage(usage: ProviderUsage) -> Self {
        Self::Usage(usage)
    }
}

impl MachineEffect for Effect {
    fn ensure_message_ids(&mut self) {
        if let Self::Message(message) = self {
            *message = message.clone().with_generated_id_if_missing();
        }
    }
}

struct Runtime(Mutex<Session>);

#[async_trait]
impl SessionLoader<Session> for Runtime {
    async fn load(&self, id: &str) -> Result<Session> {
        let session = self.0.lock().expect("session lock");
        anyhow::ensure!(session.id == id, "unknown session {id}");
        Ok(session.clone())
    }
}

#[async_trait]
impl EffectHandler<Session, Effect> for Runtime {
    async fn apply_effects(&self, _: &Session, effects: &mut [Effect], _: &Emitter) -> Result<()> {
        let mut session = self.0.lock().expect("session lock");
        for effect in effects {
            match effect {
                Effect::Message(message) => session.conversation.push(message.clone()),
                Effect::Usage(usage) => {
                    if let (Some(input), Some(output)) =
                        (usage.usage.input_tokens, usage.usage.output_tokens)
                    {
                        eprintln!(
                            "[oi-kit usage] {} input={input} output={output}",
                            session.id
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

struct ReadTool;

#[async_trait]
impl ToolProvider<Session> for ReadTool {
    async fn tools(&self, _: &Session) -> Result<Vec<Tool>> {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "File path relative to the repository"}
            },
            "required": ["path"],
            "additionalProperties": false
        });
        Ok(vec![Tool::new(
            "read",
            "Read a UTF-8 file in the repository, up to 32 KiB.",
            schema.as_object().expect("object tool schema").clone(),
        )])
    }

    async fn call(
        &self,
        session: &Session,
        _: &str,
        call: CallToolRequestParams,
        _: &Emitter,
    ) -> Result<CallToolResult, ErrorData> {
        let path = call
            .arguments
            .as_ref()
            .and_then(|arguments| arguments.get("path"))
            .and_then(|path| path.as_str())
            .ok_or_else(|| ErrorData::invalid_params("read expects a path", None))?;
        match read_file(session, path).await {
            Ok(text) => Ok(CallToolResult::success(vec![ContentBlock::text(text)])),
            Err(error) => Ok(CallToolResult::error(vec![ContentBlock::text(
                error.to_string(),
            )])),
        }
    }
}

async fn read_file(session: &Session, path: &str) -> Result<String> {
    let path = fs::canonicalize(session.cwd.join(path)).await?;
    anyhow::ensure!(
        path.starts_with(&session.cwd),
        "read path is outside the repository"
    );
    anyhow::ensure!(
        fs::metadata(&path).await?.is_file(),
        "read path is not a regular file"
    );
    let file = fs::File::open(path).await?;

    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    let truncated = bytes.len() as u64 > MAX_FILE_BYTES;
    bytes.truncate(MAX_FILE_BYTES as usize);
    let mut text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.to_owned(),
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()])?.to_owned()
        }
        Err(error) => return Err(error.into()),
    };
    if truncated {
        text.push_str("\n[File truncated at 32768 bytes]");
    }
    Ok(text)
}

struct Prompt(String);

#[async_trait]
impl InferenceRequestPreparer<Session> for Prompt {
    async fn prepare(
        &self,
        _: &Session,
        _: &Conversation,
        input: InferenceInput,
    ) -> Result<PreparedInferenceRequest> {
        Ok(PreparedInferenceRequest {
            system_prompt: std::iter::once(self.0.clone())
                .chain(input.prompt_parts.into_iter().map(|(_, text)| text))
                .collect::<Vec<_>>()
                .join("\n\n"),
            tools: input.tools,
            additional_messages: vec![],
        })
    }
}

#[derive(Default)]
struct WorkerModels {
    #[cfg(feature = "local-inference")]
    local: tokio::sync::OnceCell<(
        String,
        Arc<oi_kit_providers::local_inference::LocalInferenceProvider>,
    )>,
}

impl WorkerModels {
    async fn local(&self, model_path: &str) -> Result<Arc<dyn Provider>> {
        #[cfg(feature = "local-inference")]
        {
            let (loaded_path, provider) = self
                .local
                .get_or_try_init(|| async {
                    let provider = local_inference::load(model_path).await?;
                    anyhow::Ok((model_path.to_owned(), provider))
                })
                .await?;
            anyhow::ensure!(
                loaded_path == model_path,
                "worker already loaded a different GGUF"
            );
            Ok(provider.clone())
        }
        #[cfg(not(feature = "local-inference"))]
        {
            let _ = model_path;
            bail!("build oi-kit-worker with --features local-inference for llama.cpp")
        }
    }
}

async fn provider(name: &str, model_id: &str, models: &WorkerModels) -> Result<Arc<dyn Provider>> {
    let tls = Some(Default::default());
    match name {
        "local-inference" => models.local(model_id).await,
        "opencode-go" => {
            let provider = opencode_go::create(tls, EnvKeyResolver)
                .context("configure OpenCode Go with OPENCODE_API_KEY")?;
            Ok(Arc::from(provider))
        }
        "ollama" => {
            let host = env::var("OLLAMA_HOST").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
            let host = if host.contains("://") {
                host
            } else {
                format!("http://{host}")
            };
            let host = host.trim_end_matches('/');
            let base = if host.ends_with("/v1") {
                host.to_owned()
            } else {
                format!("{host}/v1")
            };
            let client = ApiClient::new_with_tls(base, AuthMethod::NoAuth, tls)?;
            Ok(Arc::new(OpenAiCompatibleProvider::new(
                "ollama".into(),
                client,
                String::new(),
            )))
        }
        "openai" => {
            let key = env::var("OPENAI_API_KEY").context("set OPENAI_API_KEY for openai models")?;
            let auth = AuthMethod::BearerToken(key);
            if let Ok(base) = env::var("OPENAI_BASE_URL") {
                let client = ApiClient::new_with_tls(base, auth, tls)?;
                return Ok(Arc::new(OpenAiCompatibleProvider::new(
                    "openai".into(),
                    client,
                    String::new(),
                )));
            }
            let client = ApiClient::new_with_tls("https://api.openai.com".into(), auth, tls)?;
            Ok(Arc::new(OpenAiProvider::new(client)))
        }
        _ => bail!(
            "unsupported oi-kit demo provider {name}; use local-inference, opencode-go, ollama, or openai"
        ),
    }
}

fn report_tools(
    event: AgentEvent,
    id: &str,
    output: &UnboundedSender<Output>,
    seen: &mut HashSet<String>,
) {
    let AgentEvent::Message(message) = event else {
        return;
    };
    for item in &message.content {
        let Some(request) = item.as_tool_request() else {
            continue;
        };
        let Ok(call) = &request.tool_call else {
            continue;
        };
        if !seen.insert(request.id.clone()) {
            continue;
        }
        let path = call
            .arguments
            .as_ref()
            .and_then(|arguments| arguments.get("path"))
            .and_then(|value| value.as_str())
            .map(str::to_owned);
        let _ = output.send(Output::Tool {
            id: id.to_owned(),
            name: call.name.to_string(),
            path,
        });
    }
}

async fn run(
    request: Request,
    output: UnboundedSender<Output>,
    models: &WorkerModels,
) -> Result<String> {
    let (provider_name, model_id) = request
        .model
        .split_once('/')
        .filter(|(provider, model)| !provider.is_empty() && !model.is_empty())
        .context("model must use provider/model-id format")?;
    let provider = provider(provider_name, model_id, models).await?;
    let mut model = ModelConfig::new(model_id);
    if let Some(reasoning) = request.reasoning.as_deref() {
        let reasoning = if reasoning == "minimal" {
            "low"
        } else {
            reasoning
        };
        model =
            model.with_thinking_effort(reasoning.parse().map_err(|error: String| anyhow!(error))?);
        if provider_name == "ollama" {
            let effort = env::var("REJUDGE_OLLAMA_REASONING_EFFORT").unwrap_or_else(|_| {
                match reasoning {
                    "off" => "none",
                    "xhigh" => "max",
                    effort => effort,
                }
                .into()
            });
            model = model.with_merged_request_params(HashMap::from([
                ("reasoning_effort".into(), json!(effort)),
                ("max_tokens".into(), json!(2048)),
            ]));
        }
    }

    let cwd = fs::canonicalize(request.cwd)
        .await
        .context("open repository")?;
    let conversation = Conversation::new([Message::user()
        .with_text(request.prompt)
        .with_generated_id()])?;
    let runtime = Runtime(Mutex::new(Session {
        id: request.id.clone(),
        cwd,
        conversation,
    }));
    let system_prompt = request.system_prompt.unwrap_or_default();

    let cancel = CancellationToken::new();
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let emitter = Emitter::new(events_tx, cancel.clone());
    let id = request.id.clone();
    let progress = tokio::spawn(async move {
        let mut seen = HashSet::new();
        while let Some(event) = events_rx.recv().await {
            report_tools(event, &id, &output, &mut seen);
        }
    });

    let mut steps = Vec::new();
    if request.tools {
        steps.push(Step::Operation(Arc::new(
            ToolOperation::<Session>::new().with_provider(Arc::new(ReadTool)),
        )));
    }
    steps.push(Step::Operation(
        Arc::new(UnhandledToolCallsOperation::new()),
    ));
    steps.push(Step::Operation(Arc::new(MaxTurnsOperation::new(10))));
    steps.push(Step::Inference(Arc::new(
        InferenceRunner::<Session, Effect>::new(provider, model)
            .with_request_preparer(Arc::new(Prompt(system_prompt))),
    )));

    let final_session = StateMachine::new(steps, cancel)
        .run(&runtime, &request.id, &emitter)
        .await;
    drop(emitter);
    progress.await?;
    let final_session = final_session?;
    let final_message = final_session
        .conversation
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .context("model returned no final message")?;
    if let Some(error) = final_message.error() {
        bail!("{}", error.message);
    }
    if let Some(kind) = final_message.error_kind() {
        bail!("model did not finish: {kind:?}");
    }
    anyhow::ensure!(
        !final_message.metadata.output_token_limit_reached,
        "model reached its output token limit"
    );
    let text = final_message.as_concat_text();
    anyhow::ensure!(!text.trim().is_empty(), "model returned an empty verdict");
    Ok(text)
}

#[tokio::main]
async fn main() -> Result<()> {
    let (output, mut outputs) = mpsc::unbounded_channel();
    let writer = tokio::spawn(async move {
        let mut stdout = BufWriter::new(io::stdout());
        while let Some(message) = outputs.recv().await {
            let mut line = serde_json::to_vec(&message)?;
            line.push(b'\n');
            stdout.write_all(&line).await?;
            stdout.flush().await?;
        }
        Ok::<_, anyhow::Error>(())
    });
    let mut tasks = JoinSet::new();
    let mut lines = BufReader::new(io::stdin()).lines();
    let models = Arc::new(WorkerModels::default());

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let command = match serde_json::from_str::<Command>(&line) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("worker received an invalid request: {error}");
                continue;
            }
        };
        let output = output.clone();
        let models = models.clone();
        tasks.spawn(async move {
            let (id, result) = match command {
                Command::Preload { id, model } => {
                    let result = match model.strip_prefix("local-inference/") {
                        Some(path) if !path.is_empty() => {
                            models.local(path).await.map(|_| "ready".into())
                        }
                        _ => Err(anyhow!(
                            "preload requires local-inference/<absolute-gguf-path>"
                        )),
                    };
                    (id, result)
                }
                Command::Review(request) => {
                    let id = request.id.clone();
                    (id, run(request, output.clone(), &models).await)
                }
            };
            let result = match result {
                Ok(text) => Output::Result { id, text },
                Err(error) => Output::Error {
                    id,
                    error: format!("{error:#}"),
                },
            };
            let _ = output.send(result);
        });
    }
    while let Some(result) = tasks.join_next().await {
        result?;
    }
    drop(output);
    writer.await??;
    Ok(())
}
