//! Streaming HTTP client (`ureq` + `rustls`/`ring`) for OpenAI-compatible SSE and Ollama NDJSON.

use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use lovely_config::{AiConfig, AiProvider};
use serde::Serialize;
use serde_json::Value;

use crate::error::AiError;
use crate::prompts::{
    PromptMessage, build_chat_messages, build_diagnose_messages, build_inline_messages,
};
use crate::types::{
    AiStreamEvent, ChatMessage, FailedCommandContext, InlineAiMode, TerminalContext,
};

/// Callback invoked whenever a streaming event is emitted so the UI can redraw immediately.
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
    OllamaNdjson,
}

#[derive(Debug, Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    messages: &'a [PromptMessage],
    temperature: f32,
    stream: bool,
}

#[derive(Debug, Serialize)]
struct OllamaOptions {
    temperature: f32,
}

#[derive(Debug, Serialize)]
struct OllamaChatRequest<'a> {
    model: &'a str,
    messages: &'a [PromptMessage],
    stream: bool,
    options: OllamaOptions,
}

/// Thread-safe streaming AI client supporting OpenAI-compatible SSE and Ollama NDJSON APIs.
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
}

fn emit(tx: &mpsc::Sender<AiStreamEvent>, wakeup: &Option<WakeupCallback>, event: AiStreamEvent) -> bool {
    let ok = tx.send(event).is_ok();
    if ok && let Some(cb) = wakeup {
        cb();
    }
    ok
}

fn resolve_endpoint(config: &AiConfig) -> std::result::Result<(String, WireProtocol), AiError> {
    let base = config.effective_base_url();
    if base.is_empty() || (!base.starts_with("http://") && !base.starts_with("https://")) {
        return Err(AiError::InvalidEndpoint(base));
    }

    match config.provider {
        AiProvider::OpenAiCompatible => {
            let url = if base.ends_with("/chat/completions") {
                base
            } else {
                format!("{base}/chat/completions")
            };
            Ok((url, WireProtocol::OpenAiSse))
        }
        AiProvider::Ollama => {
            if base.ends_with("/v1/chat/completions") {
                Ok((base, WireProtocol::OpenAiSse))
            } else if base.ends_with("/v1") {
                Ok((format!("{base}/chat/completions"), WireProtocol::OpenAiSse))
            } else if base.ends_with("/api/chat") {
                Ok((base, WireProtocol::OllamaNdjson))
            } else {
                Ok((format!("{base}/api/chat"), WireProtocol::OllamaNdjson))
            }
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
    if config.provider == AiProvider::OpenAiCompatible && api_key.is_none() {
        let _ = emit(&tx, &wakeup, AiStreamEvent::Error(AiError::MissingApiKey.ui_message()));
        return;
    }

    let (url, protocol) = match resolve_endpoint(&config) {
        Ok(res) => res,
        Err(err) => {
            let _ = emit(&tx, &wakeup, AiStreamEvent::Error(err.ui_message()));
            return;
        }
    };

    let read_timeout = Duration::from_secs(config.timeout_secs.clamp(5, 300));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(connect_timeout)
        .timeout_read(read_timeout)
        .timeout_write(Duration::from_secs(15))
        .build();

    let mut req = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", match protocol {
            WireProtocol::OpenAiSse => "text/event-stream",
            WireProtocol::OllamaNdjson => "application/x-ndjson, application/json",
        });

    if let Some(ref key) = api_key {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }

    let payload = match protocol {
        WireProtocol::OpenAiSse => serde_json::to_value(OpenAiChatRequest {
            model: config.model.trim(),
            messages: &messages,
            temperature: config.temperature.clamp(0.0, 2.0),
            stream: true,
        }),
        WireProtocol::OllamaNdjson => serde_json::to_value(OllamaChatRequest {
            model: config.model.trim(),
            messages: &messages,
            stream: true,
            options: OllamaOptions {
                temperature: config.temperature.clamp(0.0, 2.0),
            },
        }),
    };

    let payload = match payload {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(error = %err, "failed to serialize AI request");
            let _ = emit(
                &tx,
                &wakeup,
                AiStreamEvent::Error(AiError::ParseError(err.to_string()).ui_message()),
            );
            return;
        }
    };

    let response = match req.send_json(payload) {
        Ok(resp) => resp,
        Err(err) => {
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let ai_err = map_ureq_error(err);
            tracing::debug!(error = %ai_err, url = %url, "AI HTTP request failed");
            let _ = emit(&tx, &wakeup, AiStreamEvent::Error(ai_err.ui_message()));
            return;
        }
    };

    let reader = response.into_reader();
    let result = match protocol {
        WireProtocol::OpenAiSse => parse_openai_sse_stream(reader, &tx, &cancel, &wakeup),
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

/// Parse OpenAI-compatible Server-Sent Events (`data: {...}` / `data: [DONE]`).
/// Returns `Ok(true)` if `AiStreamEvent::Done` was already emitted.
fn parse_openai_sse_stream<R: Read>(
    reader: R,
    tx: &mpsc::Sender<AiStreamEvent>,
    cancel: &CancellationFlag,
    wakeup: &Option<WakeupCallback>,
) -> std::result::Result<bool, AiError> {
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let mut non_sse_body = String::new();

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

        let Some(data) = trimmed
            .strip_prefix("data:")
            .map(str::trim_start)
        else {
            // Some proxies return a plain non-streaming JSON body even when `stream: true`.
            if trimmed.starts_with('{') || !non_sse_body.is_empty() {
                non_sse_body.push_str(trimmed);
            }
            continue;
        };

        if data == "[DONE]" {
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

        if let Some(err_obj) = json.get("error") {
            let detail = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            return Err(AiError::ParseError(detail));
        }

        if let Some(delta_text) = extract_openai_delta(&json)
            && !delta_text.is_empty()
            && !emit(tx, wakeup, AiStreamEvent::Delta(delta_text))
        {
            return Ok(true);
        }
    }

    // Fallback: handle non-SSE single JSON completion or error payload if received.
    if !non_sse_body.is_empty()
        && let Ok(json) = serde_json::from_str::<Value>(&non_sse_body)
    {
        if let Some(err_obj) = json.get("error") {
            let detail = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            return Err(AiError::ParseError(detail));
        }
        if let Some(text) = extract_openai_delta(&json)
            && !text.is_empty()
        {
            let _ = emit(tx, wakeup, AiStreamEvent::Delta(text));
        }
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

        let json: Value = serde_json::from_str(trimmed)
            .map_err(|err| AiError::ParseError(err.to_string()))?;

        if let Some(err_str) = json.get("error").and_then(Value::as_str) {
            return Err(AiError::ParseError(err_str.to_string()));
        }

        let chunk = json
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .or_else(|| json.get("response").and_then(Value::as_str));

        if let Some(text) = chunk
            && !text.is_empty()
            && !emit(tx, wakeup, AiStreamEvent::Delta(text.to_string()))
        {
            return Ok(true);
        }

        if json.get("done").and_then(Value::as_bool) == Some(true) {
            let _ = emit(tx, wakeup, AiStreamEvent::Done);
            return Ok(true);
        }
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
