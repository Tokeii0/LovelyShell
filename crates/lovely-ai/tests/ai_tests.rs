use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use lovely_ai::*;
use lovely_config::{AiConfig, AiProvider};

/// Read HTTP request head + body from a mock TCP connection and return `(request_line, headers_lower, body)`.
fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String, String) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut request_line = String::new();
    reader.read_line(&mut request_line).expect("read req line");

    let mut headers = String::new();
    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read header");
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
        headers.push_str(&line);
    }

    let mut body_bytes = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body_bytes).expect("read body");
    }
    let body = String::from_utf8_lossy(&body_bytes).to_string();
    (request_line, headers, body)
}

#[test]
fn openai_sse_streaming_and_wakeup() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let (req_line, headers, body) = read_http_request(&mut stream);
        assert!(req_line.starts_with("POST /v1/chat/completions "));
        assert!(headers.to_ascii_lowercase().contains("authorization: bearer sk-test-key"));
        assert!(body.contains("\"stream\":true"));

        let response = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n",
            "\r\n",
            ": keep-alive\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"```powershell\\n\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Get-Process\"}}]}\n\n",
            "data:{\"choices\":[{\"delta\":{\"content\":\"\\n```\\n列出当前进程。\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        stream.write_all(response.as_bytes()).expect("write sse");
        stream.flush().ok();
    });

    let cfg = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr}/v1"),
        api_key: "sk-test-key".into(),
        model: "gpt-4o-mini".into(),
        ..AiConfig::default()
    };

    let wakeups = Arc::new(AtomicUsize::new(0));
    let wakeups_clone = Arc::clone(&wakeups);
    let client = AiClient::new();
    let handle = client.generate_or_explain(
        &cfg,
        InlineAiMode::Generate,
        "列出所有进程",
        TerminalContext {
            cwd: Some("E:\\LovelyShell".into()),
            shell_name: "PowerShell 7".into(),
            os_info: "Windows 11".into(),
            recent_lines: vec!["PS E:\\LovelyShell>".into()],
        },
        Some(Arc::new(move || {
            wakeups_clone.fetch_add(1, Ordering::SeqCst);
        })),
    );

    let mut full = String::new();
    let mut got_done = false;
    while let Ok(evt) = handle.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(chunk) => full.push_str(&chunk),
            AiStreamEvent::Done => {
                got_done = true;
                break;
            }
            AiStreamEvent::Error(err) => panic!("unexpected error: {err}"),
        }
    }

    server.join().expect("server thread");
    assert!(got_done);
    assert!(wakeups.load(Ordering::SeqCst) >= 4);
    assert_eq!(primary_command(&full).as_deref(), Some("Get-Process"));
}

#[test]
fn ollama_ndjson_and_v1_compat_streaming() {
    // 1) Native Ollama NDJSON (/api/chat)
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ollama mock");
    let addr = listener.local_addr().unwrap();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let (req_line, _headers, body) = read_http_request(&mut stream);
        assert!(req_line.starts_with("POST /api/chat "));
        assert!(body.contains("\"model\":\"qwen2.5-coder:7b\""));

        let response = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/x-ndjson\r\n",
            "Connection: close\r\n",
            "\r\n",
            "{\"message\":{\"role\":\"assistant\",\"content\":\"根因：端口被占用。\\n```powershell\\n\"},\"done\":false}\n",
            "{\"message\":{\"role\":\"assistant\",\"content\":\"netstat -ano\"},\"done\":false}\n",
            "{\"message\":{\"role\":\"assistant\",\"content\":\"\\n```\"},\"done\":true}\n"
        );
        stream.write_all(response.as_bytes()).expect("write ndjson");
        stream.flush().ok();
    });

    let cfg = AiConfig {
        provider: AiProvider::Ollama,
        base_url: format!("http://{addr}"),
        api_key: String::new(),
        model: "qwen2.5-coder:7b".into(),
        ..AiConfig::default()
    };

    let client = AiClient::new();
    let handle = client.diagnose_failed_command(
        &cfg,
        FailedCommandContext {
            command: "cargo run".into(),
            exit_code: Some(1),
            output: "AddrInUse: 127.0.0.1:8080".into(),
            cwd: Some("E:\\LovelyShell".into()),
            shell_name: "PowerShell 7".into(),
        },
        None,
    );

    let mut full = String::new();
    let mut done = false;
    while let Ok(evt) = handle.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => full.push_str(&d),
            AiStreamEvent::Done => {
                done = true;
                break;
            }
            AiStreamEvent::Error(e) => panic!("ollama error: {e}"),
        }
    }
    server.join().expect("ollama server");
    assert!(done);
    assert!(full.contains("端口被占用"));
    assert_eq!(primary_command(&full).as_deref(), Some("netstat -ano"));

    // 2) Ollama with `/v1` base URL automatically uses OpenAI SSE format without requiring an API key.
    let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind ollama v1 mock");
    let addr2 = listener2.local_addr().unwrap();
    let server2 = std::thread::spawn(move || {
        let (mut stream, _) = listener2.accept().expect("accept");
        let (req_line, _, _) = read_http_request(&mut stream);
        assert!(req_line.starts_with("POST /v1/chat/completions "));
        let response = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n",
            "\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        stream.write_all(response.as_bytes()).expect("write sse");
    });

    let cfg2 = AiConfig {
        provider: AiProvider::Ollama,
        base_url: format!("http://{addr2}/v1"),
        api_key: String::new(),
        model: "qwen2.5-coder:7b".into(),
        ..AiConfig::default()
    };
    let h2 = client.stream_chat(&cfg2, &[ChatMessage::user("测试")], None, None);
    let mut text = String::new();
    while let Ok(evt) = h2.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => text.push_str(&d),
            AiStreamEvent::Done => break,
            AiStreamEvent::Error(e) => panic!("unexpected error: {e}"),
        }
    }
    server2.join().expect("ollama v1 server");
    assert_eq!(text, "你好");
}

#[test]
fn mid_stream_cancellation_stops_deltas() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind cancel mock");
    let addr = listener.local_addr().unwrap();
    let (gate_tx, gate_rx) = mpsc::channel::<()>();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);

        let head_and_first = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n",
            "\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"chunk-1\"}}]}\n\n"
        );
        stream.write_all(head_and_first.as_bytes()).ok();
        stream.flush().ok();

        // Wait until client cancels before emitting subsequent chunks.
        let _ = gate_rx.recv_timeout(Duration::from_secs(3));
        let rest = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"chunk-2\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"chunk-3\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let _ = stream.write_all(rest.as_bytes());
        let _ = stream.flush();
    });

    let cfg = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr}/v1"),
        api_key: "sk-cancel".into(),
        model: "gpt-4o-mini".into(),
        ..AiConfig::default()
    };

    let client = AiClient::new();
    let handle = client.stream_chat(&cfg, &[ChatMessage::user("hi")], None, None);

    let first = handle.rx.recv_timeout(Duration::from_secs(5)).expect("first delta");
    assert_eq!(first, AiStreamEvent::Delta("chunk-1".into()));

    handle.cancel();
    assert!(handle.is_cancelled());
    let _ = gate_tx.send(());

    // Stream must exit without delivering chunk-2 / chunk-3 or an error.
    let remaining: Vec<AiStreamEvent> = handle.rx.iter().collect();
    assert!(
        remaining.is_empty(),
        "expected no events after cancel, got: {remaining:?}"
    );
    server.join().expect("cancel server");
}

#[test]
fn http_error_and_missing_api_key_messages() {
    // 1) HTTP 401 -> concise "接口错误 (401)"
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind 401 mock");
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        let response = concat!(
            "HTTP/1.1 401 Unauthorized\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n",
            "\r\n",
            "{\"error\":{\"message\":\"invalid_api_key\"}}"
        );
        stream.write_all(response.as_bytes()).ok();
    });

    let cfg = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr}/v1"),
        api_key: "bad-key".into(),
        model: "gpt-4o-mini".into(),
        ..AiConfig::default()
    };
    let client = AiClient::new();
    let h = client.stream_chat(&cfg, &[ChatMessage::user("hello")], None, None);
    let evt = h.rx.recv_timeout(Duration::from_secs(5)).expect("401 event");
    assert_eq!(
        evt,
        AiStreamEvent::Error("接口错误 (401): invalid_api_key".into())
    );
    server.join().expect("401 server");

    // 2) HTTP 200 non-SSE JSON error payload must emit AiStreamEvent::Error (not silent empty Done)
    let listener_err200 = TcpListener::bind("127.0.0.1:0").expect("bind 200-err mock");
    let addr_err200 = listener_err200.local_addr().unwrap();
    let server_err200 = std::thread::spawn(move || {
        let (mut stream, _) = listener_err200.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        let response = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n",
            "\r\n",
            "{\"error\":{\"message\":\"quota_exceeded\"}}"
        );
        stream.write_all(response.as_bytes()).ok();
    });

    let cfg_err200 = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr_err200}/v1"),
        api_key: "sk-test".into(),
        model: "gpt-4o-mini".into(),
        ..AiConfig::default()
    };
    let h_err200 = client.stream_chat(&cfg_err200, &[ChatMessage::user("hi")], None, None);
    let evt_err200 = h_err200
        .rx
        .recv_timeout(Duration::from_secs(5))
        .expect("200 error event");
    assert_eq!(
        evt_err200,
        AiStreamEvent::Error("接口错误: quota_exceeded".into())
    );
    server_err200.join().expect("200-err server");

    // 3) Missing API key under OpenAiCompatible (only runs assertion when env vars are unset)
    if std::env::var("LOVELYSHELL_AI_API_KEY").is_err() && std::env::var("OPENAI_API_KEY").is_err() {
        let cfg_missing = AiConfig {
            provider: AiProvider::OpenAiCompatible,
            base_url: "http://127.0.0.1:9/v1".into(),
            api_key: String::new(),
            ..AiConfig::default()
        };
        let h2 = client.stream_chat(&cfg_missing, &[ChatMessage::user("hello")], None, None);
        let evt2 = h2
            .rx
            .recv_timeout(Duration::from_secs(2))
            .expect("missing key event");
        assert_eq!(evt2, AiStreamEvent::Error("未配置 API Key".into()));
    }
}

#[test]
fn command_extraction_and_markdown_segments() {
    // Fenced blocks
    let md = "清理并检查工作区：\n```powershell\ncargo check --workspace\n```\n接着测试：\n```bash\n$ cargo test\n```";
    let blocks = extract_commands(md);
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].language.as_deref(), Some("powershell"));
    assert_eq!(blocks[0].code, "cargo check --workspace");
    assert_eq!(blocks[1].language.as_deref(), Some("bash"));
    assert_eq!(blocks[1].code, "cargo test");

    let segs = split_markdown_segments(md);
    assert_eq!(segs.len(), 4);

    // PowerShell variable `$env:PATH` must NOT be stripped as a `$ ` prompt prefix.
    let ps_var = "```powershell\n$env:PATH\n```";
    assert_eq!(primary_command(ps_var).as_deref(), Some("$env:PATH"));

    // Streaming unclosed fence preview
    let partial = "```powershell\nGet-ChildItem -Recurse";
    assert_eq!(
        primary_command(partial).as_deref(),
        Some("Get-ChildItem -Recurse")
    );

    // Inline backtick fallback
    assert_eq!(primary_command("`git status -sb`").as_deref(), Some("git status -sb"));

    // Bare single-line command fallback
    assert_eq!(primary_command("dir /a").as_deref(), Some("dir /a"));

    // Pure Chinese prose must NOT be mistaken for a command
    assert!(extract_commands("该命令用于查看当前分支状态。").is_empty());
}

#[test]
fn prompt_builders_and_context_opt_in() {
    let mut cfg = AiConfig::default();
    assert_eq!(shell_fence_lang("PowerShell 7"), "powershell");
    assert_eq!(shell_fence_lang("命令提示符"), "cmd");
    assert_eq!(shell_fence_lang("WSL · Ubuntu"), "bash");
    assert_eq!(shell_fence_lang("WSL · Kali Linux"), "bash");
    assert_eq!(shell_fence_lang("WSL · Arch Linux"), "bash");
    assert_eq!(shell_fence_lang("GNU Bash"), "bash");
    assert_eq!(shell_fence_lang("NuShell"), "nu");
    assert_eq!(shell_fence_lang("nu"), "nu");

    // Chat without context must not leak terminal context block.
    let msgs_no_ctx = build_chat_messages(&cfg, &[ChatMessage::user("你好")], None);
    assert_eq!(msgs_no_ctx.len(), 2);
    assert!(!msgs_no_ctx[0].content.contains("当前终端上下文"));

    // Chat with explicit context includes CWD, shell, and recent_lines even when default flag is false.
    cfg.include_terminal_context = false;
    let ctx = TerminalContext {
        cwd: Some("E:\\LovelyShell".into()),
        shell_name: "PowerShell 7".into(),
        os_info: "Windows 11".into(),
        recent_lines: vec!["cargo build failed".into()],
    };
    let msgs_with_ctx = build_chat_messages(&cfg, &[ChatMessage::user("你好")], Some(&ctx));
    assert!(msgs_with_ctx[0].content.contains("E:\\LovelyShell"));
    assert!(msgs_with_ctx[0].content.contains("cargo build failed"));

    // UTF-8 safe truncation on long CJK failure output.
    let long_cjk = "错误信息测试".repeat(1000);
    let diag = build_diagnose_messages(
        &cfg,
        &FailedCommandContext {
            command: "cargo build".into(),
            exit_code: Some(101),
            output: long_cjk,
            cwd: Some("E:\\LovelyShell".into()),
            shell_name: "PowerShell 7".into(),
        },
    );
    assert_eq!(diag.len(), 2);
    assert!(diag[1].content.contains("退出码: 101"));
    assert!(diag[1].content.chars().count() < 4500);
}

#[test]
fn smart_url_auto_completion_for_all_providers_and_verbatim_hash() {
    let mk = |provider: AiProvider, base_url: &str| AiConfig {
        provider,
        base_url: base_url.to_string(),
        ..AiConfig::default()
    };

    // OpenAI-compatible: bare hosts, versioned paths, full URLs, and verbatim `#`.
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::OpenAiCompatible, "https://api.openai.com")).unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(AiProvider::OpenAiCompatible, "https://api.openai.com")).unwrap(),
        "https://api.openai.com/v1/models"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::OpenAiCompatible, "https://api.deepseek.com")).unwrap(),
        "https://api.deepseek.com/v1/chat/completions"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::OpenAiCompatible, "https://api.moonshot.cn")).unwrap(),
        "https://api.moonshot.cn/v1/chat/completions"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::OpenAiCompatible, "https://api.kimi.com/coding/v1"))
            .unwrap(),
        "https://api.kimi.com/coding/v1/chat/completions"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(AiProvider::OpenAiCompatible, "https://api.kimi.com/coding/v1"))
            .unwrap(),
        "https://api.kimi.com/coding/v1/models"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(
            AiProvider::OpenAiCompatible,
            "https://open.bigmodel.cn/api/paas/v4"
        ))
        .unwrap(),
        "https://open.bigmodel.cn/api/paas/v4/chat/completions"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(
            AiProvider::OpenAiCompatible,
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        ))
        .unwrap(),
        "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(
            AiProvider::OpenAiCompatible,
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        ))
        .unwrap(),
        "https://dashscope.aliyuncs.com/compatible-mode/v1/models"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(
            AiProvider::OpenAiCompatible,
            "https://custom.proxy/raw-endpoint#"
        ))
        .unwrap(),
        "https://custom.proxy/raw-endpoint"
    );

    // Anthropic-compatible: blank default, bare host, subpath, `/v1`, full `/messages`, `#` verbatim.
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::AnthropicCompatible, "")).unwrap(),
        "https://api.anthropic.com/v1/messages"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(AiProvider::AnthropicCompatible, "")).unwrap(),
        "https://api.anthropic.com/v1/models"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::AnthropicCompatible, "https://api.kimi.com/coding"))
            .unwrap(),
        "https://api.kimi.com/coding/v1/messages"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(AiProvider::AnthropicCompatible, "https://api.kimi.com/coding"))
            .unwrap(),
        "https://api.kimi.com/coding/v1/models"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(
            AiProvider::AnthropicCompatible,
            "https://api.anthropic.com/v1/messages"
        ))
        .unwrap(),
        "https://api.anthropic.com/v1/messages"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(
            AiProvider::AnthropicCompatible,
            "https://api.anthropic.com/custom#"
        ))
        .unwrap(),
        "https://api.anthropic.com/custom"
    );

    // Ollama: native `/api/chat` + `/api/tags`, and `/v1` OpenAI compat.
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::Ollama, "")).unwrap(),
        "http://127.0.0.1:11434/api/chat"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(AiProvider::Ollama, "")).unwrap(),
        "http://127.0.0.1:11434/api/tags"
    );
    assert_eq!(
        resolve_chat_endpoint(&mk(AiProvider::Ollama, "http://127.0.0.1:11434/v1")).unwrap(),
        "http://127.0.0.1:11434/v1/chat/completions"
    );
    assert_eq!(
        resolve_models_endpoint(&mk(AiProvider::Ollama, "http://127.0.0.1:11434/v1")).unwrap(),
        "http://127.0.0.1:11434/v1/models"
    );
}

#[test]
fn auto_temperature_omission_and_http_400_temperature_retry() {
    // 1) Default `auto_temperature = true` omits `"temperature"` and sends honest LovelyShell UA.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind auto-temp mock");
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let (req_line, headers, body) = read_http_request(&mut stream);
        assert!(req_line.starts_with("POST /coding/v1/chat/completions "));
        assert!(headers.to_ascii_lowercase().contains("user-agent: lovelyshell/"));
        assert!(
            !body.contains("\"temperature\""),
            "auto_temperature=true must omit temperature from payload: {body}"
        );
        let resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        stream.write_all(resp.as_bytes()).ok();
    });

    let cfg_auto = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr}/coding/v1"),
        api_key: "sk-kimi".into(),
        model: "k3.2-flash".into(),
        auto_temperature: true,
        ..AiConfig::default()
    };
    let client = AiClient::new();
    let h = client.stream_chat(&cfg_auto, &[ChatMessage::user("hi")], None, None);
    let mut out = String::new();
    while let Ok(evt) = h.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => out.push_str(&d),
            AiStreamEvent::Done => break,
            AiStreamEvent::Error(e) => panic!("unexpected error: {e}"),
        }
    }
    server.join().unwrap();
    assert_eq!(out, "ok");

    // 2) When `auto_temperature = false` and server rejects temperature with HTTP 400,
    // client automatically retries ONCE without `temperature` and succeeds!
    let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind 400-retry mock");
    let addr2 = listener2.local_addr().unwrap();
    let server2 = std::thread::spawn(move || {
        // Attempt 1: contains temperature -> return 400 invalid temperature
        let (mut s1, _) = listener2.accept().expect("accept 1");
        let (_, _, body1) = read_http_request(&mut s1);
        assert!(body1.contains("\"temperature\""));
        let err_resp = concat!(
            "HTTP/1.1 400 Bad Request\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"error\":{\"message\":\"invalid temperature: only 1 is allowed for this model\"}}"
        );
        s1.write_all(err_resp.as_bytes()).ok();
        drop(s1);

        // Attempt 2: retried without temperature -> 200 OK
        let (mut s2, _) = listener2.accept().expect("accept 2");
        let (_, _, body2) = read_http_request(&mut s2);
        assert!(
            !body2.contains("\"temperature\""),
            "retry payload must omit temperature: {body2}"
        );
        let ok_resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        s2.write_all(ok_resp.as_bytes()).ok();
    });

    let cfg_manual = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr2}/v1"),
        api_key: "sk-kimi".into(),
        model: "k3.2-flash".into(),
        auto_temperature: false,
        temperature: 0.2,
        ..AiConfig::default()
    };
    let h2 = client.stream_chat(&cfg_manual, &[ChatMessage::user("hi")], None, None);
    let mut out2 = String::new();
    while let Ok(evt) = h2.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => out2.push_str(&d),
            AiStreamEvent::Done => break,
            AiStreamEvent::Error(e) => panic!("expected retry recovery, got error: {e}"),
        }
    }
    server2.join().unwrap();
    assert_eq!(out2, "recovered");

    // 3) Concise server error message surfacing on non-retryable 400.
    let err = AiError::HttpStatus {
        status: 400,
        detail: r#"{"error":{"message":"invalid temperature: only 1 is allowed"}}"#.into(),
    };
    assert_eq!(
        err.ui_message(),
        "接口错误 (400): invalid temperature: only 1 is allowed"
    );
}

#[test]
fn openai_reasoning_content_resilience_and_fallback() {
    // 1) Normal thinking model: reasoning_content chunks followed by real content -> only content emitted.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind reasoning mock");
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        let resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"thinking step 1\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":null,\"reasoning_content\":\" step 2\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"git status\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        stream.write_all(resp.as_bytes()).ok();
    });

    let cfg = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr}/v1"),
        api_key: "sk-think".into(),
        model: "k3.2-flash".into(),
        ..AiConfig::default()
    };
    let client = AiClient::new();
    let h = client.stream_chat(&cfg, &[ChatMessage::user("git")], None, None);
    let mut text = String::new();
    while let Ok(evt) = h.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => text.push_str(&d),
            AiStreamEvent::Done => break,
            AiStreamEvent::Error(e) => panic!("unexpected error: {e}"),
        }
    }
    server.join().unwrap();
    assert_eq!(text, "git status");

    // 2) Reasoning-only stream (zero content) -> emits buffered reasoning rather than empty response.
    let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind reasoning-only mock");
    let addr2 = listener2.local_addr().unwrap();
    let server2 = std::thread::spawn(move || {
        let (mut stream, _) = listener2.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        let resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"only reasoning\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        stream.write_all(resp.as_bytes()).ok();
    });

    let cfg2 = AiConfig {
        base_url: format!("http://{addr2}/v1"),
        ..cfg
    };
    let h2 = client.stream_chat(&cfg2, &[ChatMessage::user("git")], None, None);
    let mut text2 = String::new();
    while let Ok(evt) = h2.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => text2.push_str(&d),
            AiStreamEvent::Done => break,
            AiStreamEvent::Error(e) => panic!("unexpected error: {e}"),
        }
    }
    server2.join().unwrap();
    assert_eq!(text2, "only reasoning");
}

#[test]
fn anthropic_messages_sse_streaming_headers_and_thinking() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind anthropic mock");
    let addr = listener.local_addr().unwrap();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let (req_line, headers, body) = read_http_request(&mut stream);
        assert!(req_line.starts_with("POST /coding/v1/messages "));
        let h_lower = headers.to_ascii_lowercase();
        assert!(h_lower.contains("x-api-key: sk-ant-test"));
        assert!(h_lower.contains("anthropic-version: 2023-06-01"));
        assert!(h_lower.contains("user-agent: lovelyshell/"));

        let parsed: serde_json::Value = serde_json::from_str(&body).expect("valid json body");
        assert!(parsed.get("system").and_then(|v| v.as_str()).is_some());
        assert!(parsed.get("temperature").is_none());
        assert_eq!(parsed["stream"], true);
        assert_eq!(parsed["max_tokens"], 4096);
        assert_eq!(parsed["messages"][0]["role"], "user");

        let resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"let me check...\"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"cargo \"}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"check\"}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        stream.write_all(resp.as_bytes()).ok();
    });

    let cfg = AiConfig {
        provider: AiProvider::AnthropicCompatible,
        base_url: format!("http://{addr}/coding"),
        api_key: "sk-ant-test".into(),
        model: "claude-3-7-sonnet".into(),
        ..AiConfig::default()
    };

    let client = AiClient::new();
    let h = client.stream_chat(&cfg, &[ChatMessage::user("如何检查项目")], None, None);
    let mut text = String::new();
    let mut got_done = false;
    while let Ok(evt) = h.rx.recv_timeout(Duration::from_secs(5)) {
        match evt {
            AiStreamEvent::Delta(d) => text.push_str(&d),
            AiStreamEvent::Done => {
                got_done = true;
                break;
            }
            AiStreamEvent::Error(e) => panic!("anthropic error: {e}"),
        }
    }
    server.join().unwrap();
    assert!(got_done);
    assert_eq!(text, "cargo check");
}

#[test]
fn fetch_models_and_test_connection_for_openai_and_ollama() {
    let client = AiClient::new();

    // 1) OpenAI-compatible `fetch_models` (sorted & deduplicated)
    let listener1 = TcpListener::bind("127.0.0.1:0").expect("bind openai models");
    let addr1 = listener1.local_addr().unwrap();
    let server1 = std::thread::spawn(move || {
        let (mut stream, _) = listener1.accept().expect("accept");
        let (req_line, headers, _) = read_http_request(&mut stream);
        assert!(req_line.starts_with("GET /coding/v1/models "));
        assert!(headers.to_ascii_lowercase().contains("authorization: bearer sk-models"));
        let resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"data\":[{\"id\":\"k3.2-flash\"},{\"id\":\"gpt-4o-mini\"},{\"id\":\"k3.2-flash\"}]}"
        );
        stream.write_all(resp.as_bytes()).ok();
    });

    let cfg_openai = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr1}/coding/v1"),
        api_key: "sk-models".into(),
        model: "k3.2-flash".into(),
        ..AiConfig::default()
    };
    let wakeups = Arc::new(AtomicUsize::new(0));
    let w_clone = Arc::clone(&wakeups);
    let models = client
        .fetch_models(
            &cfg_openai,
            Some(Arc::new(move || {
                w_clone.fetch_add(1, Ordering::SeqCst);
            })),
        )
        .recv_timeout(Duration::from_secs(5))
        .expect("models result")
        .expect("models ok");
    server1.join().unwrap();
    assert_eq!(models, vec!["gpt-4o-mini", "k3.2-flash"]);
    assert!(wakeups.load(Ordering::SeqCst) >= 1);

    // 2) Ollama `/api/tags` `fetch_models`
    let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind ollama tags");
    let addr2 = listener2.local_addr().unwrap();
    let server2 = std::thread::spawn(move || {
        let (mut stream, _) = listener2.accept().expect("accept");
        let (req_line, _, _) = read_http_request(&mut stream);
        assert!(req_line.starts_with("GET /api/tags "));
        let resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"models\":[{\"name\":\"qwen2.5-coder:7b\"},{\"name\":\"llama3.2:latest\"}]}"
        );
        stream.write_all(resp.as_bytes()).ok();
    });
    let cfg_ollama = AiConfig {
        provider: AiProvider::Ollama,
        base_url: format!("http://{addr2}"),
        ..AiConfig::default()
    };
    let ollama_models = client
        .fetch_models(&cfg_ollama, None)
        .recv_timeout(Duration::from_secs(5))
        .expect("ollama models result")
        .expect("ollama models ok");
    server2.join().unwrap();
    assert_eq!(ollama_models, vec!["llama3.2:latest", "qwen2.5-coder:7b"]);

    // 3) `test_connection` success + failure reporting exact server error
    let listener3 = TcpListener::bind("127.0.0.1:0").expect("bind conn test");
    let addr3 = listener3.local_addr().unwrap();
    let server3 = std::thread::spawn(move || {
        // First connection: 200 OK
        let (mut s1, _) = listener3.accept().expect("accept ok");
        let (req_line, _, body) = read_http_request(&mut s1);
        assert!(req_line.starts_with("POST /v1/chat/completions "));
        assert!(body.contains("\"stream\":false"));
        let ok_resp = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"choices\":[{\"message\":{\"content\":\"hi\"}}]}"
        );
        s1.write_all(ok_resp.as_bytes()).ok();
        drop(s1);

        // Second connection: 403 error
        let (mut s2, _) = listener3.accept().expect("accept err");
        let _ = read_http_request(&mut s2);
        let err_resp = concat!(
            "HTTP/1.1 403 Forbidden\r\n",
            "Content-Type: application/json\r\n",
            "Connection: close\r\n\r\n",
            "{\"error\":{\"message\":\"model not enabled for this key\"}}"
        );
        s2.write_all(err_resp.as_bytes()).ok();
    });

    let cfg_test = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: format!("http://{addr3}"),
        api_key: "sk-test".into(),
        model: "k3.2-flash".into(),
        ..AiConfig::default()
    };
    let res_ok = client
        .test_connection(&cfg_test, None)
        .recv_timeout(Duration::from_secs(5))
        .expect("conn ok result");
    assert!(res_ok.ok);
    assert!(res_ok.message.starts_with("连接正常 · "));
    assert!(res_ok.message.ends_with("ms"));

    let res_err = client
        .test_connection(&cfg_test, None)
        .recv_timeout(Duration::from_secs(5))
        .expect("conn err result");
    assert!(!res_err.ok);
    assert_eq!(
        res_err.message,
        "接口错误 (403): model not enabled for this key"
    );
    server3.join().unwrap();
}
