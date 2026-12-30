//! Streaming HTTP client (`ureq` + `rustls`/`ring`) for OpenAI-compatible SSE,
//! Anthropic-compatible Messages SSE, and Ollama NDJSON, plus model discovery
//! and endpoint connection testing.

use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use lovely_config::{AiConfig, AiProvider};
use serde::Serialize;
use serde_json::Value;

use crate::error::{AiError, extract_concise_error_detail};
use crate::prompts::{
    PromptMessage, build_chat_messages, build_diagnose_messages, build_inline_messages,
};
use crate::types::{
    AiStreamEvent, ChatMessage, ChatRole, ConnectionTestResult, FailedCommandContext, InlineAiMode,
    TerminalContext,
};

const USER_AGENT: &str = concat!("LovelyShell/", env!("CARGO_PKG_VERSION"));
const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_DEFAULT_MAX_TOKENS: u32 = 4096;
const MAX_REASONING_FALLBACK_BYTES: usize = 16 * 1024;

/// Callback invoked whenever a streaming event or async result is emitted so the UI can redraw immediately.
pub type WakeupCallback = Arc<dyn Fn() + Send + Sync>;

/// Shared cancellation flag for aborting an in-flight AI stream.
pub type CancellationFlag = Arc<AtomicBool>;

/// Active handle returned by streaming AI requests.
pub struct AiRequestHandle {
    pub rx: mpsc::Receiver<AiStreamEvent>,
    cancel_flag: CancellationFlag,
}

impl std::fmt::Debug for AiRequestHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiRequestHandle")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

impl AiRequestHandle {
    /// Request cancellation of the underlying streaming request.
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::SeqCst)
    }

    /// Non-blocking poll for the next stream event.
    pub fn try_recv(&self) -> std::result::Result<AiStreamEvent, mpsc::TryRecvError> {
        self.rx.try_recv()
    }

    /// Consume handle and return the underlying event receiver.
    pub fn into_receiver(self) -> mpsc::Receiver<AiStreamEvent> {
        self.rx
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WireProtocol {
    OpenAiSse,
    AnthropicSse,
    OllamaNdjson,
}

#[derive(Debug, Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    messages: &'a [PromptMessage],
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct AnthropicMessage {
    role: String,
    content: String,
}

#[derive(Debug, Serialize)]
struct AnthropicChatRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct OllamaOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    num_predict: Option<u32>,
}

#[derive(Debug, Serialize)]
struct OllamaChatRequest<'a> {
    model: &'a str,
    messages: &'a [PromptMessage],
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    options: Option<OllamaOptions>,
}

/// Thread-safe streaming AI client supporting OpenAI-compatible SSE, Anthropic-compatible SSE,
/// and Ollama NDJSON APIs.
#[derive(Debug, Clone)]
pub struct AiClient {
    connect_timeout: Duration,
}

impl Default for AiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AiClient {
    /// Create a new AI client with default connection timeout (15s).
    pub fn new() -> Self {
        Self {
            connect_timeout: Duration::from_secs(15),
        }
    }

    /// Create an AI client with a custom TCP/TLS connect timeout.
    pub fn with_connect_timeout(connect_timeout: Duration) -> Self {
        Self { connect_timeout }
    }

    /// Trigger the `Ctrl+K` inline command generator or explainer.
    pub fn generate_or_explain(
        &self,
        config: &AiConfig,
        mode: InlineAiMode,
        input: &str,
        ctx: TerminalContext,
        wakeup: Option<WakeupCallback>,
    ) -> AiRequestHandle {
        let messages = build_inline_messages(config, mode, input, &ctx);
        self.send_messages(config, messages, wakeup)
    }

    /// Trigger OSC 133 failed-command diagnosis and fix suggestion.
    pub fn diagnose_failed_command(
        &self,
        config: &AiConfig,
        failed: FailedCommandContext,
        wakeup: Option<WakeupCallback>,
    ) -> AiRequestHandle {
        let messages = build_diagnose_messages(config, &failed);
        self.send_messages(config, messages, wakeup)
    }

    /// Trigger a streaming sidebar chat completion.
    pub fn stream_chat(
        &self,
        config: &AiConfig,
        history: &[ChatMessage],
        ctx: Option<TerminalContext>,
        wakeup: Option<WakeupCallback>,
    ) -> AiRequestHandle {
        let messages = build_chat_messages(config, history, ctx.as_ref());
        self.send_messages(config, messages, wakeup)
    }

    /// Spawn a background worker thread to stream chat completions for `messages`.
    pub fn send_messages(
        &self,
        config: &AiConfig,
        messages: Vec<PromptMessage>,
        wakeup: Option<WakeupCallback>,
    ) -> AiRequestHandle {
        let (tx, rx) = mpsc::channel::<AiStreamEvent>();
        let cancel_flag: CancellationFlag = Arc::new(AtomicBool::new(false));

        let cfg = config.clone();
        let cancel = Arc::clone(&cancel_flag);
        let connect_timeout = self.connect_timeout;

        let spawn_result = std::thread::Builder::new()
            .name("lovely-ai-stream".into())
            .spawn(move || {
                run_stream_worker(cfg, messages, connect_timeout, tx, cancel, wakeup);
            });

        if let Err(err) = spawn_result {
            tracing::error!(error = %err, "failed to spawn AI worker thread");
        }

        AiRequestHandle { rx, cancel_flag }
    }

    /// Fetch available model IDs from the configured provider on a background thread.
    pub fn fetch_models(
        &self,
        config: &AiConfig,
        wakeup: Option<WakeupCallback>,
    ) -> mpsc::Receiver<std::result::Result<Vec<String>, String>> {
        let (tx, rx) = mpsc::channel();
        let cfg = config.clone();
        let connect_timeout = self.connect_timeout;

        let spawn_result = std::thread::Builder::new()
            .name("lovely-ai-models".into())
            .spawn(move || {
                let res = fetch_models_blocking(&cfg, connect_timeout).map_err(|e| e.ui_message());
                let _ = tx.send(res);
                if let Some(cb) = wakeup {
                    cb();
                }
            });

        if let Err(err) = spawn_result {
            tracing::error!(error = %err, "failed to spawn AI model fetcher thread");
        }

        rx
    }

    /// Test endpoint reachability, authentication, and model compatibility on a background thread.
    pub fn test_connection(
        &self,
        config: &AiConfig,
        wakeup: Option<WakeupCallback>,
    ) -> mpsc::Receiver<ConnectionTestResult> {
        let (tx, rx) = mpsc::channel();
        let cfg = config.clone();
        let connect_timeout = self.connect_timeout;

        let spawn_result = std::thread::Builder::new()
            .name("lovely-ai-test".into())
            .spawn(move || {
                let res = test_connection_blocking(&cfg, connect_timeout);
                let _ = tx.send(res);
                if let Some(cb) = wakeup {
                    cb();
                }
            });

        if let Err(err) = spawn_result {
            tracing::error!(error = %err, "failed to spawn AI connection test thread");
        }

        rx
    }
}

/// Resolve the full chat completion endpoint URL for `config`, applying smart auto-completion.
///
/// Trailing `#` on `base_url` disables auto-completion and uses the preceding URL verbatim.
pub fn resolve_chat_endpoint(config: &AiConfig) -> std::result::Result<String, AiError> {
    resolve_chat_endpoint_with_protocol(config).map(|(url, _)| url)
}

/// Resolve the model-listing endpoint URL for `config` (`/models` or Ollama `/api/tags`).
pub fn resolve_models_endpoint(config: &AiConfig) -> std::result::Result<String, AiError> {
    let raw = config.effective_base_url();
    let trimmed = raw.trim();
    let stripped = trimmed.strip_suffix('#').unwrap_or(trimmed).trim();
    let base = stripped.trim_end_matches('/');
    validate_http_url(base)?;

    match config.provider {
        AiProvider::OpenAiCompatible => {
            let root = base.strip_suffix("/chat/completions").unwrap_or(base);
            if root.ends_with("/models") {
                Ok(root.to_string())
            } else if has_explicit_version_segment(root) {
                Ok(format!("{root}/models"))
            } else {
                Ok(format!("{root}/v1/models"))
            }
        }
        AiProvider::AnthropicCompatible => {
            let root = base.strip_suffix("/messages").unwrap_or(base);
            if root.ends_with("/models") {
                Ok(root.to_string())
            } else if has_explicit_version_segment(root) {
                Ok(format!("{root}/models"))
            } else {
                Ok(format!("{root}/v1/models"))
            }
        }
        AiProvider::Ollama => {
            if let Some(root) = base.strip_suffix("/v1/chat/completions") {
                Ok(format!("{root}/v1/models"))
            } else if base.ends_with("/v1/models") || base.ends_with("/api/tags") {
                Ok(base.to_string())
            } else if base.ends_with("/v1") {
                Ok(format!("{base}/models"))
            } else if let Some(root) = base.strip_suffix("/api/chat") {
                Ok(format!("{root}/api/tags"))
            } else {
                Ok(format!("{base}/api/tags"))
            }
        }
    }
}

fn validate_http_url(url: &str) -> std::result::Result<(), AiError> {
    if url.is_empty() || (!url.starts_with("http://") && !url.starts_with("https://")) {
        return Err(AiError::InvalidEndpoint(url.to_string()));
    }
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or("");
    let host = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() {
        return Err(AiError::InvalidEndpoint(url.to_string()));
    }
    Ok(())
}

fn has_explicit_version_segment(url: &str) -> bool {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let Some(slash_idx) = after_scheme.find('/') else {
        return false;
    };
    let path_and_query = &after_scheme[slash_idx + 1..];
    let path = path_and_query.split(['?', '#']).next().unwrap_or("");
    path.split('/')
        .filter(|seg| !seg.is_empty())
        .any(is_version_segment)
}

fn is_version_segment(seg: &str) -> bool {
    let bytes = seg.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    if !matches!(bytes[0], b'v' | b'V') || !bytes[1].is_ascii_digit() {
        return false;
    }
    bytes[2..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'-')
}

fn resolve_chat_endpoint_with_protocol(
    config: &AiConfig,
) -> std::result::Result<(String, WireProtocol), AiError> {
    let raw = config.effective_base_url();
    let trimmed = raw.trim();

    if let Some(verbatim) = trimmed.strip_suffix('#') {
        let verbatim = verbatim.trim();
        validate_http_url(verbatim)?;
        let proto = match config.provider {
            AiProvider::OpenAiCompatible => WireProtocol::OpenAiSse,
            AiProvider::AnthropicCompatible => WireProtocol::AnthropicSse,
            AiProvider::Ollama => {
                if verbatim.ends_with("/chat/completions") {
                    WireProtocol::OpenAiSse
                } else {
                    WireProtocol::OllamaNdjson
                }
            }
        };
        return Ok((verbatim.to_string(), proto));
    }

    let base = trimmed.trim_end_matches('/');
    validate_http_url(base)?;

    match config.provider {
        AiProvider::OpenAiCompatible => {
            let url = if base.ends_with("/chat/completions") {
                base.to_string()
            } else if has_explicit_version_segment(base) {
                format!("{base}/chat/completions")
            } else {
                format!("{base}/v1/chat/completions")
            };
            Ok((url, WireProtocol::OpenAiSse))
        }
        AiProvider::AnthropicCompatible => {
            let url = if base.ends_with("/messages") {
                base.to_string()
            } else if has_explicit_version_segment(base) {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            };
            Ok((url, WireProtocol::AnthropicSse))
        }
        AiProvider::Ollama => {
            if base.ends_with("/v1/chat/completions") {
                Ok((base.to_string(), WireProtocol::OpenAiSse))
            } else if base.ends_with("/v1") {
                Ok((format!("{base}/chat/completions"), WireProtocol::OpenAiSse))
            } else if base.ends_with("/api/chat") {
                Ok((base.to_string(), WireProtocol::OllamaNdjson))
            } else {
                Ok((format!("{base}/api/chat"), WireProtocol::OllamaNdjson))
            }
        }
    }
}

fn requires_api_key(provider: AiProvider) -> bool {
    matches!(
        provider,
        AiProvider::OpenAiCompatible | AiProvider::AnthropicCompatible
    )
}

fn build_http_agent(connect_timeout: Duration, read_timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(connect_timeout)
        .timeout_read(read_timeout)
        .timeout_write(Duration::from_secs(15))
        .build()
}

fn build_post_request(
    agent: &ureq::Agent,
    url: &str,
    protocol: WireProtocol,
    api_key: Option<&str>,
    stream: bool,
) -> ureq::Request {
    let accept = if stream {
        match protocol {
            WireProtocol::OpenAiSse | WireProtocol::AnthropicSse => "text/event-stream",
            WireProtocol::OllamaNdjson => "application/x-ndjson, application/json",
        }
    } else {
        "application/json"
    };

    let mut req = agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("Accept", accept)
        .set("User-Agent", USER_AGENT);

    match protocol {
        WireProtocol::AnthropicSse => {
            req = req.set("anthropic-version", ANTHROPIC_VERSION);
            if let Some(key) = api_key {
                req = req.set("x-api-key", key);
            }
        }
        WireProtocol::OpenAiSse | WireProtocol::OllamaNdjson => {
            if let Some(key) = api_key {
                req = req.set("Authorization", &format!("Bearer {key}"));
            }
        }
    }
    req
}

fn build_get_request(
    agent: &ureq::Agent,
    url: &str,
    provider: AiProvider,
    api_key: Option<&str>,
) -> ureq::Request {
    let mut req = agent
        .get(url)
        .set("Accept", "application/json")
        .set("User-Agent", USER_AGENT);

    match provider {
        AiProvider::AnthropicCompatible => {
            req = req.set("anthropic-version", ANTHROPIC_VERSION);
            if let Some(key) = api_key {
                req = req.set("x-api-key", key);
            }
        }
        AiProvider::OpenAiCompatible | AiProvider::Ollama => {
            if let Some(key) = api_key {
                req = req.set("Authorization", &format!("Bearer {key}"));
            }
        }
    }
    req
}

fn build_anthropic_messages(messages: &[PromptMessage]) -> (Option<String>, Vec<AnthropicMessage>) {
    let mut system_parts = Vec::new();
    let mut out: Vec<AnthropicMessage> = Vec::new();

    for msg in messages {
        if msg.role == ChatRole::System {
            let trimmed = msg.content.trim();
            if !trimmed.is_empty() {
                system_parts.push(trimmed.to_string());
            }
            continue;
        }
        let role = match msg.role {
            ChatRole::Assistant => "assistant",
            ChatRole::User | ChatRole::System => "user",
        };
        if let Some(last) = out.last_mut()
            && last.role == role
        {
            if !last.content.is_empty() && !msg.content.is_empty() {
                last.content.push_str("\n\n");
            }
            last.content.push_str(&msg.content);
        } else {
            out.push(AnthropicMessage {
                role: role.to_string(),
                content: msg.content.clone(),
            });
        }
    }

    if out.is_empty() {
        out.push(AnthropicMessage {
            role: "user".to_string(),
            content: "hi".to_string(),
        });
    } else if out[0].role != "user" {
        out.insert(
            0,
            AnthropicMessage {
                role: "user".to_string(),
                content: "继续".to_string(),
            },
        );
    }

    let system = if system_parts.is_empty() {
        None
    } else {
        Some(system_parts.join("\n\n"))
    };
    (system, out)
}

fn build_chat_payload(
    config: &AiConfig,
    protocol: WireProtocol,
    messages: &[PromptMessage],
    include_temperature: bool,
    max_tokens: Option<u32>,
    stream: bool,
) -> std::result::Result<Value, AiError> {
    let temp = include_temperature.then(|| config.temperature.clamp(0.0, 2.0));
    let model = config.model.trim();

    let res = match protocol {
        WireProtocol::OpenAiSse => serde_json::to_value(OpenAiChatRequest {
            model,
            messages,
            temperature: temp,
            max_tokens,
            stream,
        }),
        WireProtocol::AnthropicSse => {
            let (system, anth_messages) = build_anthropic_messages(messages);
            serde_json::to_value(AnthropicChatRequest {
                model,
                max_tokens: max_tokens.unwrap_or(ANTHROPIC_DEFAULT_MAX_TOKENS),
                system,
                messages: anth_messages,
                temperature: temp,
                stream,
            })
        }
        WireProtocol::OllamaNdjson => {
            let options = if temp.is_some() || max_tokens.is_some() {
                Some(OllamaOptions {
                    temperature: temp,
                    num_predict: max_tokens,
                })
            } else {
                None
            };
            serde_json::to_value(OllamaChatRequest {
                model,
                messages,
                stream,
                options,
            })
        }
    };

    res.map_err(|e| AiError::ParseError(e.to_string()))
}

fn emit(
    tx: &mpsc::Sender<AiStreamEvent>,
    wakeup: &Option<WakeupCallback>,
    event: AiStreamEvent,
) -> bool {
    let ok = tx.send(event).is_ok();
    if ok && let Some(cb) = wakeup {
        cb();
    }
    ok
}

#[allow(clippy::too_many_arguments)]
fn send_chat_with_retry(
    agent: &ureq::Agent,
    url: &str,
    protocol: WireProtocol,
    api_key: Option<&str>,
    config: &AiConfig,
    messages: &[PromptMessage],
    mut max_tokens: Option<u32>,
    stream: bool,
    cancel: Option<&CancellationFlag>,
) -> std::result::Result<ureq::Response, AiError> {
    let mut include_temperature = !config.auto_temperature;
    let mut retried_temp = false;
    let mut retried_max_tokens = false;

    loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(AiError::Cancelled);
        }

        let payload = build_chat_payload(
            config,
            protocol,
            messages,
            include_temperature,
            max_tokens,
            stream,
        )?;
        let req = build_post_request(agent, url, protocol, api_key, stream);

        match req.send_json(payload) {
            Ok(resp) => return Ok(resp),
            Err(ureq::Error::Status(400, resp)) => {
                let detail = resp.into_string().unwrap_or_default();
                let lower = detail.to_ascii_lowercase();

                if include_temperature && !retried_temp && lower.contains("temperature") {
                    tracing::info!(
                        url = %url,
                        "AI server rejected explicit temperature (HTTP 400); retrying once without temperature"
                    );
                    include_temperature = false;
                    retried_temp = true;
                    continue;
                }

                if protocol == WireProtocol::OpenAiSse
                    && max_tokens.is_some()
                    && !retried_max_tokens
                    && (lower.contains("max_tokens") || lower.contains("max_completion_tokens"))
                {
                    tracing::info!(
                        url = %url,
                        "AI server rejected max_tokens (HTTP 400); retrying once without max_tokens"
                    );
                    max_tokens = None;
                    retried_max_tokens = true;
                    continue;
                }

                return Err(AiError::HttpStatus {
                    status: 400,
                    detail,
                });
            }
            Err(err) => return Err(map_ureq_error(err)),
        }
    }
}

fn run_stream_worker(
    config: AiConfig,
    messages: Vec<PromptMessage>,
    connect_timeout: Duration,
    tx: mpsc::Sender<AiStreamEvent>,
    cancel: CancellationFlag,
    wakeup: Option<WakeupCallback>,
) {
    if cancel.load(Ordering::SeqCst) {
        return;
    }

    let api_key = config.effective_api_key();
    if requires_api_key(config.provider) && api_key.is_none() {
        let _ = emit(
            &tx,
            &wakeup,
            AiStreamEvent::Error(AiError::MissingApiKey.ui_message()),
        );
        return;
    }

    let (url, protocol) = match resolve_chat_endpoint_with_protocol(&config) {
        Ok(res) => res,
        Err(err) => {
            let _ = emit(&tx, &wakeup, AiStreamEvent::Error(err.ui_message()));
            return;
        }
    };

    let read_timeout = Duration::from_secs(config.timeout_secs.clamp(5, 300));
    let agent = build_http_agent(connect_timeout, read_timeout);

    let response = match send_chat_with_retry(
        &agent,
        &url,
        protocol,
        api_key.as_deref(),
        &config,
        &messages,
        None,
        true,
        Some(&cancel),
    ) {
        Ok(resp) => resp,
        Err(AiError::Cancelled) => return,
        Err(ai_err) => {
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            tracing::debug!(error = %ai_err, url = %url, "AI HTTP request failed");
            let _ = emit(&tx, &wakeup, AiStreamEvent::Error(ai_err.ui_message()));
            return;
        }
    };

    let reader = response.into_reader();
    let result = match protocol {
        WireProtocol::OpenAiSse => parse_openai_sse_stream(reader, &tx, &cancel, &wakeup),
        WireProtocol::AnthropicSse => parse_anthropic_sse_stream(reader, &tx, &cancel, &wakeup),
        WireProtocol::OllamaNdjson => parse_ollama_ndjson_stream(reader, &tx, &cancel, &wakeup),
    };

    if cancel.load(Ordering::SeqCst) {
        return;
    }

    match result {
        Ok(done_emitted) => {
            if !done_emitted {
                let _ = emit(&tx, &wakeup, AiStreamEvent::Done);
            }
        }
        Err(err) => {
            tracing::debug!(error = %err, "AI stream read failed");
            let _ = emit(&tx, &wakeup, AiStreamEvent::Error(err.ui_message()));
        }
    }
}

fn fetch_models_blocking(
    config: &AiConfig,
    connect_timeout: Duration,
) -> std::result::Result<Vec<String>, AiError> {
    let api_key = config.effective_api_key();
    if requires_api_key(config.provider) && api_key.is_none() {
        return Err(AiError::MissingApiKey);
    }

    let url = resolve_models_endpoint(config)?;
    let read_timeout = Duration::from_secs(config.timeout_secs.clamp(5, 60));
    let agent = build_http_agent(connect_timeout, read_timeout);

    let resp = build_get_request(&agent, &url, config.provider, api_key.as_deref())
        .call()
        .map_err(map_ureq_error)?;

    let body = resp
        .into_string()
        .map_err(|e| AiError::ParseError(e.to_string()))?;
    let json: Value =
        serde_json::from_str(&body).map_err(|e| AiError::ParseError(e.to_string()))?;

    if json.get("error").is_some() {
        return Err(AiError::ServerError(
            extract_concise_error_detail(&body).unwrap_or_else(|| "unknown".into()),
        ));
    }

    let mut models = Vec::new();
    if let Some(arr) = json.get("data").and_then(Value::as_array) {
        for item in arr {
            if let Some(id) = item
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| item.get("name").and_then(Value::as_str))
            {
                let trimmed = id.trim();
                if !trimmed.is_empty() {
                    models.push(trimmed.to_string());
                }
            }
        }
    } else if let Some(arr) = json.get("models").and_then(Value::as_array) {
        for item in arr {
            if let Some(name) = item
                .get("name")
                .and_then(Value::as_str)
                .or_else(|| item.get("model").and_then(Value::as_str))
                .or_else(|| item.get("id").and_then(Value::as_str))
            {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    models.push(trimmed.to_string());
                }
            }
        }
    } else if let Some(arr) = json.as_array() {
        for item in arr {
            if let Some(s) = item
                .as_str()
                .or_else(|| item.get("id").and_then(Value::as_str))
                .or_else(|| item.get("name").and_then(Value::as_str))
            {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    models.push(trimmed.to_string());
                }
            }
        }
    }

    models.sort_unstable();
    models.dedup();
    Ok(models)
}

fn test_connection_blocking(config: &AiConfig, connect_timeout: Duration) -> ConnectionTestResult {
    let start = Instant::now();
    let api_key = config.effective_api_key();
    if requires_api_key(config.provider) && api_key.is_none() {
        return ConnectionTestResult {
            ok: false,
            latency_ms: start.elapsed().as_millis() as u64,
            message: AiError::MissingApiKey.ui_message(),
            model_count: None,
        };
    }

    // If no model is entered yet, verify credentials + reachability via the models endpoint.
    if config.model.trim().is_empty() {
        return match fetch_models_blocking(config, connect_timeout) {
            Ok(models) => {
                let latency_ms = start.elapsed().as_millis() as u64;
                ConnectionTestResult {
                    ok: true,
                    latency_ms,
                    message: format!("连接正常 · {latency_ms}ms"),
                    model_count: Some(models.len()),
                }
            }
            Err(err) => ConnectionTestResult {
                ok: false,
                latency_ms: start.elapsed().as_millis() as u64,
                message: err.ui_message(),
                model_count: None,
            },
        };
    }

    let (url, protocol) = match resolve_chat_endpoint_with_protocol(config) {
        Ok(res) => res,
        Err(err) => {
            return ConnectionTestResult {
                ok: false,
                latency_ms: start.elapsed().as_millis() as u64,
                message: err.ui_message(),
                model_count: None,
            };
        }
    };

    let read_timeout = Duration::from_secs(config.timeout_secs.clamp(5, 45));
    let agent = build_http_agent(connect_timeout, read_timeout);
    let ping_messages = vec![PromptMessage {
        role: ChatRole::User,
        content: "hi".to_string(),
    }];

    match send_chat_with_retry(
        &agent,
        &url,
        protocol,
        api_key.as_deref(),
        config,
        &ping_messages,
        Some(1),
        false,
        None,
    ) {
        Ok(resp) => {
            let body = resp.into_string().unwrap_or_default();
            if let Ok(json) = serde_json::from_str::<Value>(&body)
                && (json.get("error").is_some()
                    || json.get("type").and_then(Value::as_str) == Some("error"))
            {
                let detail =
                    extract_concise_error_detail(&body).unwrap_or_else(|| "unknown".into());
                return ConnectionTestResult {
                    ok: false,
                    latency_ms: start.elapsed().as_millis() as u64,
                    message: AiError::ServerError(detail).ui_message(),
                    model_count: None,
                };
            }
            let latency_ms = start.elapsed().as_millis() as u64;
            ConnectionTestResult {
                ok: true,
                latency_ms,
                message: format!("连接正常 · {latency_ms}ms"),
                model_count: None,
            }
        }
        Err(err) => ConnectionTestResult {
            ok: false,
            latency_ms: start.elapsed().as_millis() as u64,
            message: err.ui_message(),
            model_count: None,
        },
    }
}

fn is_timeout_error_chain(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = current {
        if let Some(io_err) = e.downcast_ref::<std::io::Error>()
            && (matches!(
                io_err.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) || io_err.raw_os_error() == Some(10060))
        {
            return true;
        }
        current = e.source();
    }
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("timed out") || msg.contains("timeout")
}

fn map_ureq_error(err: ureq::Error) -> AiError {
    match err {
        ureq::Error::Status(status, resp) => {
            let detail = resp.into_string().unwrap_or_default();
            AiError::HttpStatus { status, detail }
        }
        ureq::Error::Transport(transport) => {
            if is_timeout_error_chain(&transport) {
                AiError::Timeout
            } else {
                AiError::ConnectionFailed(transport.to_string())
            }
        }
    }
}

fn append_bounded(buf: &mut String, chunk: &str, max_bytes: usize) {
    if buf.len() >= max_bytes || chunk.is_empty() {
        return;
    }
    let remaining = max_bytes - buf.len();
    if chunk.len() <= remaining {
        buf.push_str(chunk);
    } else {
        let mut end = remaining;
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        buf.push_str(&chunk[..end]);
    }
}

/// Parse OpenAI-compatible Server-Sent Events (`data: {...}` / `data: [DONE]`).
/// Handles reasoning/thinking models cleanly by streaming `delta.content` without stalling on
/// `delta.reasoning_content`, and falling back to buffered reasoning only if zero content arrived.
fn parse_openai_sse_stream<R: Read>(
    reader: R,
    tx: &mpsc::Sender<AiStreamEvent>,
    cancel: &CancellationFlag,
    wakeup: &Option<WakeupCallback>,
) -> std::result::Result<bool, AiError> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut non_sse_body = String::new();
    let mut emitted_content = false;
    let mut reasoning_fallback = String::new();

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }

        line.clear();
        match buf_reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                if cancel.load(Ordering::SeqCst) {
                    return Ok(true);
                }
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    return Err(AiError::Timeout);
                }
                return Err(AiError::ConnectionFailed(err.to_string()));
            }
        }

        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }

        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }

        let Some(data) = trimmed.strip_prefix("data:").map(str::trim_start) else {
            // Some proxies return a plain non-streaming JSON body even when `stream: true`.
            if trimmed.starts_with('{') || !non_sse_body.is_empty() {
                non_sse_body.push_str(trimmed);
            }
            continue;
        };

        if data == "[DONE]" {
            if !emitted_content && !reasoning_fallback.is_empty() {
                let _ = emit(tx, wakeup, AiStreamEvent::Delta(reasoning_fallback));
            }
            let _ = emit(tx, wakeup, AiStreamEvent::Done);
            return Ok(true);
        }

        let json: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(err) => {
                tracing::debug!(error = %err, data = %data, "skipping malformed SSE JSON chunk");
                continue;
            }
        };

        if json.get("error").is_some() {
            let detail = extract_concise_error_detail(data).unwrap_or_else(|| "unknown".into());
            return Err(AiError::ServerError(detail));
        }

        if let Some(delta_text) = extract_openai_delta(&json)
            && !delta_text.is_empty()
        {
            emitted_content = true;
            if !emit(tx, wakeup, AiStreamEvent::Delta(delta_text)) {
                return Ok(true);
            }
        } else if let Some(reasoning) = extract_openai_reasoning(&json) {
            append_bounded(&mut reasoning_fallback, &reasoning, MAX_REASONING_FALLBACK_BYTES);
        }
    }

    // Fallback: handle non-SSE single JSON completion or error payload if received.
    if !non_sse_body.is_empty()
        && let Ok(json) = serde_json::from_str::<Value>(&non_sse_body)
    {
        if json.get("error").is_some() {
            let detail =
                extract_concise_error_detail(&non_sse_body).unwrap_or_else(|| "unknown".into());
            return Err(AiError::ServerError(detail));
        }
        if let Some(text) = extract_openai_delta(&json)
            && !text.is_empty()
        {
            emitted_content = true;
            let _ = emit(tx, wakeup, AiStreamEvent::Delta(text));
        } else if let Some(reasoning) = extract_openai_reasoning(&json) {
            append_bounded(&mut reasoning_fallback, &reasoning, MAX_REASONING_FALLBACK_BYTES);
        }
    }

    if !emitted_content && !reasoning_fallback.is_empty() {
        let _ = emit(tx, wakeup, AiStreamEvent::Delta(reasoning_fallback));
    }

    Ok(false)
}

fn extract_openai_delta(json: &Value) -> Option<String> {
    let choice = json.get("choices")?.as_array()?.first()?;
    if let Some(content) = choice
        .get("delta")
        .and_then(|d| d.get("content"))
        .and_then(Value::as_str)
    {
        return Some(content.to_string());
    }
    choice
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn extract_openai_reasoning(json: &Value) -> Option<String> {
    let choice = json.get("choices")?.as_array()?.first()?;
    let container = choice.get("delta").or_else(|| choice.get("message"))?;
    container
        .get("reasoning_content")
        .or_else(|| container.get("reasoning"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// Parse Anthropic Messages Server-Sent Events (`content_block_delta`, `message_stop`, `error`).
fn parse_anthropic_sse_stream<R: Read>(
    reader: R,
    tx: &mpsc::Sender<AiStreamEvent>,
    cancel: &CancellationFlag,
    wakeup: &Option<WakeupCallback>,
) -> std::result::Result<bool, AiError> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut non_sse_body = String::new();
    let mut emitted_content = false;
    let mut thinking_fallback = String::new();

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }

        line.clear();
        match buf_reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                if cancel.load(Ordering::SeqCst) {
                    return Ok(true);
                }
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    return Err(AiError::Timeout);
                }
                return Err(AiError::ConnectionFailed(err.to_string()));
            }
        }

        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }

        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') || trimmed.starts_with("event:") {
            continue;
        }

        let Some(data) = trimmed.strip_prefix("data:").map(str::trim_start) else {
            if trimmed.starts_with('{') || !non_sse_body.is_empty() {
                non_sse_body.push_str(trimmed);
            }
            continue;
        };

        let json: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(err) => {
                tracing::debug!(error = %err, data = %data, "skipping malformed Anthropic SSE JSON");
                continue;
            }
        };

        let event_type = json.get("type").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "content_block_delta" => {
                if let Some(delta) = json.get("delta") {
                    let delta_type = delta.get("type").and_then(Value::as_str).unwrap_or("");
                    match delta_type {
                        "text_delta" => {
                            if let Some(text) = delta.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                emitted_content = true;
                                if !emit(tx, wakeup, AiStreamEvent::Delta(text.to_string())) {
                                    return Ok(true);
                                }
                            }
                        }
                        "thinking_delta" => {
                            if let Some(thinking) = delta.get("thinking").and_then(Value::as_str) {
                                append_bounded(
                                    &mut thinking_fallback,
                                    thinking,
                                    MAX_REASONING_FALLBACK_BYTES,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_stop" => {
                if !emitted_content && !thinking_fallback.is_empty() {
                    let _ = emit(tx, wakeup, AiStreamEvent::Delta(thinking_fallback));
                }
                let _ = emit(tx, wakeup, AiStreamEvent::Done);
                return Ok(true);
            }
            "error" => {
                let detail = extract_concise_error_detail(data).unwrap_or_else(|| "unknown".into());
                return Err(AiError::ServerError(detail));
            }
            _ => {
                if json.get("error").is_some() {
                    let detail =
                        extract_concise_error_detail(data).unwrap_or_else(|| "unknown".into());
                    return Err(AiError::ServerError(detail));
                }
            }
        }
    }

    // Fallback: handle non-SSE single JSON Anthropic message or error payload.
    if !non_sse_body.is_empty()
        && let Ok(json) = serde_json::from_str::<Value>(&non_sse_body)
    {
        if json.get("error").is_some() || json.get("type").and_then(Value::as_str) == Some("error")
        {
            let detail =
                extract_concise_error_detail(&non_sse_body).unwrap_or_else(|| "unknown".into());
            return Err(AiError::ServerError(detail));
        }
        if let Some(blocks) = json.get("content").and_then(Value::as_array) {
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = block.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    emitted_content = true;
                    let _ = emit(tx, wakeup, AiStreamEvent::Delta(text.to_string()));
                }
            }
        }
    }

    if !emitted_content && !thinking_fallback.is_empty() {
        let _ = emit(tx, wakeup, AiStreamEvent::Delta(thinking_fallback));
    }

    Ok(false)
}

/// Parse Ollama NDJSON streaming lines (`{"message":{"content":"..."},"done":false}`).
/// Returns `Ok(true)` if `AiStreamEvent::Done` was already emitted.
fn parse_ollama_ndjson_stream<R: Read>(
    reader: R,
    tx: &mpsc::Sender<AiStreamEvent>,
    cancel: &CancellationFlag,
    wakeup: &Option<WakeupCallback>,
) -> std::result::Result<bool, AiError> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut emitted_content = false;
    let mut thinking_fallback = String::new();

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }

        line.clear();
        match buf_reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                if cancel.load(Ordering::SeqCst) {
                    return Ok(true);
                }
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    return Err(AiError::Timeout);
                }
                return Err(AiError::ConnectionFailed(err.to_string()));
            }
        }

        if cancel.load(Ordering::SeqCst) {
            return Ok(true);
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let json: Value =
            serde_json::from_str(trimmed).map_err(|err| AiError::ParseError(err.to_string()))?;

        if let Some(err_str) = json.get("error").and_then(Value::as_str) {
            return Err(AiError::ServerError(err_str.to_string()));
        }

        let chunk = json
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .or_else(|| json.get("response").and_then(Value::as_str));

        if let Some(text) = chunk
            && !text.is_empty()
        {
            emitted_content = true;
            if !emit(tx, wakeup, AiStreamEvent::Delta(text.to_string())) {
                return Ok(true);
            }
        } else if let Some(thinking) = json
            .get("message")
            .and_then(|m| m.get("thinking"))
            .and_then(Value::as_str)
        {
            append_bounded(
                &mut thinking_fallback,
                thinking,
                MAX_REASONING_FALLBACK_BYTES,
            );
        }

        if json.get("done").and_then(Value::as_bool) == Some(true) {
            if !emitted_content && !thinking_fallback.is_empty() {
                let _ = emit(tx, wakeup, AiStreamEvent::Delta(thinking_fallback));
            }
            let _ = emit(tx, wakeup, AiStreamEvent::Done);
            return Ok(true);
        }
    }

    if !emitted_content && !thinking_fallback.is_empty() {
        let _ = emit(tx, wakeup, AiStreamEvent::Delta(thinking_fallback));
    }

    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_detection_handles_localized_windows_io_error() {
        let localized = std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "由于连接方在一段时间后没有正确答复或连接的主机没有反应，连接尝试失败。",
        );
        assert!(is_timeout_error_chain(&localized));

        let refused = std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "拒绝连接");
        assert!(!is_timeout_error_chain(&refused));
    }
}
