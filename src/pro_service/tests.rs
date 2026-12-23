mod streaming;
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    thread,
};

fn chat() -> Task {
    Task::Chat {
        history: vec![("first".into(), "prior answer".into())],
        question: "继续".into(),
        context: "河流".into(),
        chinese: true,
    }
}

fn translate(deepl: bool, source: &str) -> Task {
    Task::Translate {
        text: "Reading".into(),
        source: source.into(),
        target: "ZH".into(),
        deepl,
    }
}

fn service(endpoint: &str) -> Service {
    Service {
        proxy: Proxy::default(),
        endpoint: endpoint.into(),
        key: "local-test-key".into(),
        model: "local-test-model".into(),
    }
}

// Local HTTP only. Capture the request before sending a canned reply.
fn mock(
    task: Task,
    status: u16,
    reply: &str,
    key: &str,
) -> (Result<String, &'static str>, String, Value) {
    capture("POST /api", status, reply, key, move |config| {
        run(config, task, &AtomicBool::new(false))
    })
}

fn probe(deepl: bool, status: u16, reply: &str) -> (Result<(), &'static str>, String, Value) {
    capture("POST /api", status, reply, "draft-key", move |config| {
        test_connection(config, deepl, &AtomicBool::new(false))
    })
}

pub(super) fn capture<R: Send + 'static>(
    expected: &str,
    status: u16,
    reply: &str,
    key: &str,
    send: impl FnOnce(Service) -> R + Send + 'static,
) -> (R, String, Value) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/api", listener.local_addr().unwrap());
    let mut config = service(&endpoint);
    config.key = key.into();
    let worker = thread::spawn(move || send(config));
    let (mut socket, headers, body) = receive(&listener, &worker, expected);
    drop(listener);
    write!(socket, "HTTP/1.1 {status} Test\r\nLocation: {endpoint}/other\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
    drop(socket);
    (worker.join().unwrap(), headers, body)
}

fn receive<R>(
    listener: &TcpListener,
    worker: &thread::JoinHandle<R>,
    expected: &str,
) -> (std::net::TcpStream, String, Value) {
    listener.set_nonblocking(true).unwrap();
    let start = std::time::Instant::now();
    let socket = loop {
        match listener.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                assert!(!worker.is_finished() && start.elapsed() < Duration::from_secs(5));
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("{e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
    }
    let headers = headers.to_ascii_lowercase();
    assert!(headers.starts_with(&format!("{} http/1.1\r\n", expected.to_ascii_lowercase())));
    let size = headers
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "));
    let body = if expected.starts_with("GET ") || expected.starts_with("CONNECT ") {
        assert!(size.is_none_or(|n| n == "0"));
        assert!(!headers.contains("transfer-encoding:"));
        assert!(!headers.contains("content-type:"));
        assert!(reader.buffer().is_empty());
        Value::Null
    } else {
        assert!(headers.contains("content-type: application/json\r\n"));
        let mut body = vec![0; size.unwrap().parse().unwrap()];
        reader.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    };
    (socket, headers, body)
}

#[test]
fn all_remote_operations_use_the_proxy_without_exposing_service_credentials() {
    // Reject the tunnel before TLS. No destination DNS, credentials or
    // document content should be needed to contact this loopback proxy.
    fn check(send: fn(Service, &AtomicBool) -> Result<(), &'static str>) {
        let (result, headers, _) = capture(
            "CONNECT provider.invalid:443",
            502,
            "",
            "private-key",
            move |mut config| {
                config.proxy = Proxy::manual(config.endpoint.trim_end_matches("/api")).unwrap();
                config.endpoint = "https://provider.invalid/v1/chat/completions".into();
                send(config, &AtomicBool::new(false))
            },
        );
        assert_eq!(result, Err(NETWORK));
        assert!(!headers.contains("authorization:"));
        assert!(!headers.contains("private-key"));
        assert!(!headers.contains("/v1/"));
    }
    check(|s, c| run(s, chat(), c).map(drop));
    check(|s, c| run_streaming(s, chat(), c, |_| {}).map(drop));
    check(|s, c| run(s, translate(false, "EN"), c).map(drop));
    check(|s, c| run(s, translate(true, "EN"), c).map(drop));
    check(|s, c| test_connection(s, false, c));
    check(|s, c| test_connection(s, true, c));
    check(|s, c| list_models(s, c).map(drop));
}

#[test]
fn a_manual_proxy_does_not_intercept_loopback_requests() {
    let (result, _, _) = capture(
        "POST /api",
        200,
        r#"{"choices":[{"message":{"content":"ok"}}]}"#,
        "",
        |mut config| {
            // A proxied HTTP request would use an absolute URL on this listener.
            config.proxy = Proxy::manual(config.endpoint.trim_end_matches("/api")).unwrap();
            run(config, chat(), &AtomicBool::new(false))
        },
    );
    assert_eq!(result.as_deref(), Ok("ok"));
}

fn catalog(status: u16, reply: &str, key: &str) -> Result<Vec<String>, &'static str> {
    let (result, headers, _) = capture("GET /api/v1/models", status, reply, key, |mut config| {
        config.endpoint.push_str("/v1/chat/completions");
        config.model.clear();
        list_models(config, &AtomicBool::new(false))
    });
    assert!(headers.contains("accept: application/json\r\n"));
    if key.is_empty() {
        assert!(!headers.contains("authorization:"));
    } else {
        assert!(headers.contains(&format!("authorization: bearer {key}\r\n")));
    }
    result
}

#[test]
fn model_discovery_needs_no_model_or_text_and_only_filters_explicit_capabilities() {
    let reply = json!({"data":[
        {"id":" vendor/Text:free "},
        {"id":"vendor/Text:free"},
        {"id":"a-1","modalities":{"output_modalities":["Text","image"]}},
        {"id":"embed","capabilities":{"completion_chat":false}},
        {"id":"tts","architecture":{"output_modalities":["audio"]}},
        {"id":"images","modalities":{"output_modalities":["image"]}},
        {"id":"speech","output_modalities":["voice"]},
        {"id":"invalid\nid"}, {"id":" "}, {"id":"x".repeat(513)}, {"id":42}, {}
    ]});
    assert_eq!(
        catalog(200, &reply.to_string(), "draft-key").unwrap(),
        ["a-1", "vendor/Text:free"]
    );
    assert_eq!(
        catalog(200, r#"{"data":[{"id":"local"}]}"#, "").unwrap(),
        ["local"]
    );
}

#[test]
fn catalog_rejects_bad_credentials_redirects_and_unusable_responses() {
    for (code, error) in [
        (200, INVALID_CATALOG),
        (302, ENDPOINT),
        (401, AUTH),
        (403, AUTH),
        (404, "pro.models.unsupported"),
        (405, "pro.models.unsupported"),
        (429, "pro.error.rate"),
        (503, "pro.error.service"),
    ] {
        assert_eq!(
            catalog(code, r#"{"error":"private"}"#, "test-key"),
            Err(error)
        );
    }
    assert_eq!(catalog(200, "not JSON", ""), Err(INVALID_CATALOG));
    assert_eq!(catalog(200, r#"{"data":[]}"#, ""), Err("pro.models.empty"));
    let mut remote = service("https://example.org/v1/chat/completions");
    remote.key.clear();
    assert_eq!(
        list_models(remote, &AtomicBool::new(false)),
        Err("pro.config.missing_key")
    );
    let local = service("http://127.0.0.1:1/v1/chat/completions");
    assert_eq!(list_models(local, &AtomicBool::new(true)), Err(CANCELLED));
}

#[test]
fn catalog_requests_only_app_defined_page_parameters() {
    let (result, _, _) = capture(
        "GET /api?capabilities=TG&page_size=100&page_no=2",
        200,
        "{}",
        "key",
        |config| get_models_page(&config, &AtomicBool::new(false), Some(2)),
    );
    assert_eq!(result, Ok(json!({})));
    let config = service("http://127.0.0.1:1/v1/models?key=bad");
    assert_eq!(
        get_models_page(&config, &AtomicBool::new(false), Some(1)),
        Err(ENDPOINT)
    );
}

#[test]
fn chat_probe_uses_only_the_configured_model_and_a_fixed_prompt() {
    let (result, headers, body) =
        probe(false, 200, r#"{"choices":[{"message":{"content":"OK"}}]}"#);
    assert_eq!(result, Ok(()));
    assert!(headers.contains("authorization: bearer draft-key\r\n"));
    assert_eq!(body["stream"], false);
    assert_eq!(body["model"], "local-test-model");
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[1], message("user", "Reply with OK only."));
    assert!(!body.to_string().contains("draft-key"));
}

#[test]
fn deepl_probe_uses_its_own_credentials_and_fixed_source() {
    let (result, headers, body) = probe(true, 200, r#"{"translations":[{"text":"你好"}]}"#);
    assert_eq!(result, Ok(()));
    assert!(headers.contains("authorization: deepl-auth-key draft-key\r\n"));
    assert_eq!(
        body,
        json!({"source_lang":"EN","target_lang":"ZH-HANS","text":["Hello"]})
    );
}

#[test]
fn connection_checks_require_usable_responses_and_keep_failures_private() {
    for deepl in [false, true] {
        for (status, key) in [
            (200, if deepl { RESPONSE } else { "pro.error.service" }),
            (302, ENDPOINT),
            (401, AUTH),
            (403, AUTH),
            (429, "pro.error.rate"),
            (503, "pro.error.service"),
        ] {
            assert_eq!(
                probe(deepl, status, r#"{"error":"echoed secret"}"#).0,
                Err(key)
            );
        }
        assert_eq!(probe(deepl, 200, "not JSON").0, Err(RESPONSE));
    }
    assert_eq!(probe(false, 404, "").0, Err("pro.config.unavailable"));
    assert_eq!(
        probe(true, 404, "").0,
        Err("pro.config.no_translation_endpoint")
    );
    assert_eq!(mock(chat(), 404, "", "key").0, Err(ENDPOINT));
    let mut remote = service("https://example.org/api");
    remote.key.clear();
    assert_eq!(
        test_connection(remote, false, &AtomicBool::new(false)),
        Err("pro.config.missing_key")
    );
    let service = service("http://127.0.0.1:1");
    assert_eq!(
        test_connection(service, false, &AtomicBool::new(true)),
        Err(CANCELLED)
    );
}

#[test]
fn accepts_https_and_local_services_only() {
    for raw in [
        "https://api.openai.com/v1/chat/completions",
        "https://api-free.deepl.com/v2/translate",
        "http://127.0.0.1:11434/v1/chat/completions",
        "http://[::1]:8080/",
        "http://localhost:8080/",
    ] {
        assert_eq!(validate(raw), Ok(()), "{raw}");
    }
    for raw in [
        "http://localhost.example.org",
        "http://localhost@service.example.org",
        "http://192.168.0.1",
        "https://key@api.example.org",
        "https://example.org/path?key=unsafe",
        "https://example.org/#key",
        "https://example.org:0",
        "file:///tmp/example",
        "",
    ] {
        assert_eq!(validate(raw), Err(ENDPOINT), "{raw}");
    }
}

#[test]
fn chat_sends_context_history_and_bearer_token() {
    let reply = r#"{"choices":[{"message":{"content":"  你好  "}}]}"#;
    let (result, headers, body) = mock(chat(), 200, reply, "chat-test");
    assert_eq!(result.as_deref(), Ok("你好"));
    assert!(headers.contains("authorization: bearer chat-test\r\n"));
    assert_eq!(body["model"], "local-test-model");
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    assert!(!messages[0]["content"].as_str().unwrap().contains("河流"));
    assert_eq!(messages[1], message("user", "first"));
    assert_eq!(messages[2], message("assistant", "prior answer"));
    assert_eq!(
        messages[3],
        message("user", "PDF excerpt:\n河流\n\nQuestion:\n继续")
    );
    assert_eq!(messages.len(), 4);
    assert!(!body.to_string().contains("chat-test"));
}

#[test]
fn ai_translation_uses_only_the_source_and_instructions() {
    let reply = r#"{"choices":[{"message":{"content":"阅读"}}]}"#;
    let (result, headers, body) = mock(translate(false, "EN"), 200, reply, "");
    assert_eq!(result.as_deref(), Ok("阅读"));
    assert!(!headers.contains("authorization:"));
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    assert!(
        messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("English to Simplified Chinese")
    );
    assert_eq!(messages[1], message("user", "Reading"));
}

#[test]
fn deepl_uses_separate_auth_and_omits_auto_source() {
    let reply = r#"{"translations":[{"text":"阅读"}]}"#;
    let (result, headers, body) = mock(translate(true, ""), 200, reply, "test:fx");
    assert_eq!(result.as_deref(), Ok("阅读"));
    assert!(headers.contains("authorization: deepl-auth-key test:fx\r\n"));
    assert_eq!(body, json!({"text":["Reading"],"target_lang":"ZH-HANS"}));
    assert_eq!(
        translate(true, "EN").payload("").unwrap()["source_lang"],
        "EN"
    );
}

#[test]
fn rejects_redirects_and_does_not_surface_service_error_text() {
    for (code, expected) in [
        (302, ENDPOINT),
        (403, AUTH),
        (429, "pro.error.rate"),
        (200, RESPONSE),
    ] {
        let (result, _, _) = mock(chat(), code, "echoed secret", "test");
        assert_eq!(result, Err(expected));
    }
}

#[test]
fn rejects_cancelled_requests_invalid_credentials_and_oversized_responses() {
    let mut config = service("https://example.org/api");
    config.key.clear();
    assert_eq!(run(config, chat(), &AtomicBool::new(false)), Err(AUTH));
    let mut config = service("http://127.0.0.1:1");
    config.key = "header\r\ninjection".into();
    assert_eq!(run(config, chat(), &AtomicBool::new(false)), Err(AUTH));
    let stop = AtomicBool::new(true);
    assert_eq!(
        run(service("http://127.0.0.1:1"), chat(), &stop),
        Err(CANCELLED)
    );
    assert!(
        Cancellable("text".as_bytes(), &stop)
            .read_to_end(&mut Vec::new())
            .is_err()
    );
    assert_eq!(answer(&vec![b' '; MAX_RESPONSE + 1], false), Err(LIMIT));
    assert_eq!(
        answer(
            br#"{"choices":[{"finish_reason":"length","message":{"content":"fragment"}}]}"#,
            false
        ),
        Err(LIMIT)
    );
}
