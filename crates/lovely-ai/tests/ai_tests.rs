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
    assert_eq!(evt, AiStreamEvent::Error("接口错误 (401)".into()));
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
    assert_eq!(evt_err200, AiStreamEvent::Error("响应解析失败".into()));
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
