use std::time::Duration;

#[test]
fn send_posts_to_endpoint_with_all_fields() {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let addr = server.server_addr();
    let port = addr.to_ip().expect("expected IP addr").port();
    let url = format!("http://127.0.0.1:{}", port);

    let received = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let received_clone = received.clone();
    std::thread::spawn(move || {
        if let Ok(mut req) = server.recv() {
            let mut body = String::new();
            req.as_reader().read_to_string(&mut body).ok();
            *received_clone.lock().unwrap() = Some(body);
            let _ = req.respond(tiny_http::Response::empty(204));
        }
    });

    let exe = env!("CARGO_BIN_EXE_agent-toast-send");
    let status = std::process::Command::new(exe)
        .args([
            "--url",
            &url,
            "--event",
            "task_complete",
            "--message",
            "integration test",
            "--hostname",
            "test-box",
        ])
        .status()
        .unwrap();
    assert!(status.success());

    std::thread::sleep(Duration::from_millis(200));
    let body = received.lock().unwrap().clone().expect("no body received");
    assert!(body.contains(r#""event":"task_complete""#));
    assert!(body.contains(r#""hostname":"test-box""#));
    assert!(body.contains(r#""message":"integration test""#));
}

/// Runs the CLI against a local server with `hook_json` on stdin and returns
/// the request body, or `None` when nothing was posted.
fn send_with_stdin(hook_json: &str) -> Option<String> {
    use std::io::Write;

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server
        .server_addr()
        .to_ip()
        .expect("expected IP addr")
        .port();
    let url = format!("http://127.0.0.1:{}", port);

    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_agent-toast-send"))
        .args(["--url", &url, "--event", "task_complete", "--dynamic"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(hook_json.as_bytes())
        .unwrap();

    // The CLI blocks on the response, so the server answers on its own thread.
    // The body is stored before the response goes out, so once the CLI has
    // exited, an empty slot means it posted nothing.
    let received = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let slot = received.clone();
    std::thread::spawn(move || {
        if let Ok(mut req) = server.recv() {
            let mut text = String::new();
            req.as_reader().read_to_string(&mut text).ok();
            *slot.lock().unwrap() = Some(text);
            let _ = req.respond(tiny_http::Response::empty(204));
        }
    });
    assert!(child.wait().unwrap().success());
    let body = received.lock().unwrap().clone();
    body
}

#[test]
fn send_posts_the_last_message_from_stdin() {
    let body =
        send_with_stdin(r#"{"last_assistant_message":"Build done"}"#).expect("no body received");
    assert!(body.contains(r#""message":"Build done""#));
}

#[test]
fn send_skips_a_silent_reply() {
    assert_eq!(
        send_with_stdin(r#"{"last_assistant_message":"NO_REPLY"}"#),
        None
    );
}

#[test]
fn send_returns_zero_when_server_unreachable() {
    // Use a port that's certainly not listening
    let exe = env!("CARGO_BIN_EXE_agent-toast-send");
    let status = std::process::Command::new(exe)
        .args([
            "--url",
            "http://127.0.0.1:1", // reserved/unlikely port
            "--event",
            "task_complete",
            "--timeout-ms",
            "500",
            "--quiet",
        ])
        .status()
        .unwrap();
    // exit 0 per spec even on failure — hook must not be blocked
    assert!(status.success());
}
