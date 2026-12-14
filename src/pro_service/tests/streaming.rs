use super::*;

fn delta(text: &str) -> String {
    format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"content":text}}]})
    )
}

fn complete(service: Service, task: Task) -> Result<String, &'static str> {
    run_streaming(service, task, &AtomicBool::new(false), |_| {
        panic!("unexpected partial answer")
    })
}

#[test]
fn chat_publishes_a_delta_before_the_server_finishes() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = service(&format!("http://{}/api", listener.local_addr().unwrap()));
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        run_streaming(config, chat(), &AtomicBool::new(false), |s| {
            tx.send(s.to_owned()).unwrap()
        })
    });
    let (mut socket, headers, body) = receive(&listener, &worker, "POST /api");
    assert_eq!(body["stream"], true);
    assert!(headers.contains("accept: text/event-stream"));
    assert!(headers.contains("authorization: bearer local-test-key"));
    let first = delta("第一段");
    let rest = delta("\n\n**第二段**") + "data: [DONE]\n\n";
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}", first.len()+rest.len()).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "第一段");
    socket.write_all(rest.as_bytes()).unwrap();
    drop(socket);
    assert_eq!(worker.join().unwrap().unwrap(), "第一段\n\n**第二段**");
    assert_eq!(rx.into_iter().collect::<Vec<_>>(), ["\n\n**第二段**"]);
}

#[test]
fn json_fallback_and_translation_do_not_emit_partial_text() {
    for (task, expected) in [(chat(), true), (translate(false, "EN"), false)] {
        let (answer, _, body) = capture(
            "POST /api",
            200,
            "{\n  \"choices\": [{\"message\":{\"content\":\"ok\"}}]\n}",
            "",
            move |s| complete(s, task),
        );
        assert_eq!(body["stream"], expected);
        assert_eq!(answer.as_deref(), Ok("ok"));
    }
}

fn retry(
    status: u16,
    rejection: &str,
    second_status: u16,
    send: impl FnOnce(Service) -> Result<String, &'static str> + Send + 'static,
) -> (Result<String, &'static str>, Value, Value) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = service(&format!("http://{}/api", listener.local_addr().unwrap()));
    let worker = thread::spawn(move || send(config));
    let (mut socket, _, first) = receive(&listener, &worker, "POST /api");
    write!(
        socket,
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{rejection}",
        rejection.len()
    )
    .unwrap();
    drop(socket);
    let (mut socket, headers, second) = receive(&listener, &worker, "POST /api");
    drop(listener); // An unexpected third request would become a network error.
    assert!(headers.contains("accept: application/json"));
    let reply = if second_status == 200 {
        r#"{"choices":[{"message":{"content":"ok"}}]}"#
    } else {
        rejection
    };
    write!(
        socket,
        "HTTP/1.1 {second_status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    )
    .unwrap();
    drop(socket);
    (worker.join().unwrap(), first, second)
}

#[test]
fn explicit_stream_rejections_distinguish_the_field_from_its_value() {
    for (status, rejection, omit) in [
        (400, "Streaming is not supported.", false),
        (
            400,
            r#"{"error":{"code":"unsupported_parameter","param":"stream"}}"#,
            true,
        ),
        (
            400,
            r#"{"error":{"code":"unknown_parameter","param":"stream"}}"#,
            true,
        ),
        (
            400,
            r#"{"error":{"code":"unsupported_value","param":"stream"}}"#,
            false,
        ),
        (
            400,
            r#"{"error":{"message":"Unsupported parameter: 'stream'."}}"#,
            true,
        ),
        (
            400,
            r#"{"error":{"message":"This model does not support streaming."}}"#,
            false,
        ),
        (
            422,
            r#"{"detail":[{"type":"extra_forbidden","loc":["body","stream"]}]}"#,
            true,
        ),
    ] {
        let (result, mut body, second) = retry(status, rejection, 200, |s| complete(s, chat()));
        assert_eq!(result.as_deref(), Ok("ok"));
        assert_eq!(body["stream"], true);
        if omit {
            body.as_object_mut().unwrap().remove("stream");
        } else {
            body["stream"] = false.into();
        }
        assert_eq!(second, body);
    }
}

#[test]
fn strict_schemas_can_also_reject_stream_false_on_probes_and_translations() {
    let rejection = r#"{"detail":[{"type":"extra_forbidden","loc":["body","stream"]}]}"#;
    for probe in [true, false] {
        let (result, mut body, second) = retry(422, rejection, 200, move |s| {
            if probe {
                test_connection(s, false, &AtomicBool::new(false)).map(|_| "ok".into())
            } else {
                complete(s, translate(false, "EN"))
            }
        });
        assert_eq!(result.as_deref(), Ok("ok"));
        assert_eq!(body["stream"], false);
        body.as_object_mut().unwrap().remove("stream");
        assert_eq!(second, body);
    }
    let (result, _, _) = retry(422, rejection, 422, |s| complete(s, chat()));
    assert_eq!(result, Err("pro.error.service"));
    let (result, _, _) = mock(translate(true, "EN"), 422, rejection, "");
    assert_eq!(result, Err("pro.error.service"));
}

#[test]
fn unrelated_failures_do_not_replay_requests() {
    for (code, raw, expected) in [
        (
            400,
            r#"{"error":{"message":"upstream is not supported"}}"#,
            "pro.error.service",
        ),
        (
            422,
            r#"{"error":{"message":"unsupported parameter: stream_options"}}"#,
            "pro.error.service",
        ),
        (
            400,
            r#"{"error":{"param":"model","message":"Streaming is not supported."}}"#,
            "pro.error.service",
        ),
        (
            400,
            r#"{"choices":[{"message":{"content":"fragment"}}],"error":"Streaming is not supported."}"#,
            "pro.error.service",
        ),
        (
            401,
            r#"{"error":{"message":"streaming not supported"}}"#,
            AUTH,
        ),
        (
            200,
            "data: {\"error\":{\"message\":\"private\"}}\n\n",
            "pro.error.service",
        ),
        (200, "data: invalid\n\n", RESPONSE),
    ] {
        let (result, _, _) = capture("POST /api", code, raw, "", |s| complete(s, chat()));
        assert_eq!(result, Err(expected));
    }
}

#[test]
fn json_and_streaming_reject_the_same_abnormal_terminal_states() {
    for (reason, expected) in [
        (json!("length"), LIMIT),
        (json!("content_filter"), RESPONSE),
        (json!("tool_calls"), RESPONSE),
        (json!("error"), "pro.error.service"),
        (json!(false), RESPONSE),
    ] {
        let frame = json!({"choices":[{
            "finish_reason":reason,
            "message":{"content":"fragment"},
            "delta":{"content":"fragment"}
        }]});
        for raw in [
            frame.to_string(),
            format!("data: {frame}\n\ndata: [DONE]\n\n"),
        ] {
            let (result, _, _) = capture("POST /api", 200, &raw, "", |s| complete(s, chat()));
            assert_eq!(result, Err(expected));
        }
    }
    let mut body = json!({"choices":[{"message":{"content":"ok"},"finish_reason":null}]});
    assert_eq!(
        answer(body.to_string().as_bytes(), false).as_deref(),
        Ok("ok")
    );
    body["choices"][0]["finish_reason"] = "stop".into();
    assert_eq!(
        answer(body.to_string().as_bytes(), false).as_deref(),
        Ok("ok")
    );
    for field in ["/choices/0", ""] {
        let mut failed = body.clone();
        failed.pointer_mut(field).unwrap()["error"] = json!({"message":"private"});
        assert_eq!(
            answer(failed.to_string().as_bytes(), false),
            Err("pro.error.service")
        );
    }
}

#[test]
fn utf8_survives_split_reads_and_only_content_is_visible() {
    struct Fragmented(&'static [u8]);
    impl Read for Fragmented {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.0.read(&mut out[..1])
        }
    }
    let input = concat!(
        "\u{feff}: ping\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":null}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"private\"}}]}\n\n",
        "data: {\"choices\":[]}\n\n",
        "event: message\r\ndata: {\"choices\":\r\ndata: [{\"delta\":{\"content\":\"🌊河流\"},\"finish_reason\":\"stop\"}]}\r\n\r\n"
    );
    let mut visible = String::new();
    let result = stream::parse(
        Fragmented(input.as_bytes()),
        &AtomicBool::new(false),
        &mut |s| visible.push_str(s),
    );
    assert_eq!(result.unwrap(), "🌊河流");
    assert_eq!(visible, "🌊河流");
}

#[test]
fn cancellation_truncation_and_size_limits_do_not_commit_partial_answers() {
    let cancelled = AtomicBool::new(false);
    let input = delta("first") + &delta("late") + "data: [DONE]\n\n";
    let mut visible = String::new();
    let result = stream::parse(input.as_bytes(), &cancelled, &mut |s| {
        visible.push_str(s);
        cancelled.store(true, Ordering::Release);
    });
    assert_eq!(visible, "first");
    assert_eq!(result, Err(CANCELLED));
    let parse = |input: &[u8]| stream::parse(input, &AtomicBool::new(false), &mut |_| {});
    assert_eq!(parse(delta("unfinished").as_bytes()), Err(RESPONSE));
    assert_eq!(parse(b"data: \xff\n\n"), Err(RESPONSE));
    assert_eq!(parse(b"data: [DONE]\n\n"), Err(RESPONSE));
    assert_eq!(
        parse(b"data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n\n"),
        Err(LIMIT)
    );
    assert_eq!(parse(&vec![b'x'; MAX_RESPONSE + 1]), Err(LIMIT));
    let part = delta(&"z".repeat(MAX_RESPONSE / 2 + 1));
    assert_eq!(parse(part.repeat(2).as_bytes()), Err(LIMIT));
}
