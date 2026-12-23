//! The attached backend against a fake app: a loopback control server answering with a headless
//! session, speaking the desktop app's JSON-lines protocol.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use figcraft_mcp::{Attached, Backend, Headless, Server};
use serde_json::{Value, json};

const TOKEN: &str = "test_control_token_with_32_chars";

fn connect_with_token(addr: &str) -> std::io::Result<Attached> {
    Attached::connect(addr).map(|a| a.with_token(TOKEN))
}

fn attach(port: u16) -> Attached {
    connect_with_token(&format!("127.0.0.1:{port}")).unwrap()
}

fn fake_app() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut h = Headless::new();
        for stream in listener.incoming().flatten() {
            let mut out = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                assert_eq!(v["token"], "test_control_token_with_32_chars");
                let method = v["method"].as_str().unwrap_or("");
                let reply = match h.call(method, v["params"].clone()) {
                    Ok(r) => json!({"id": v["id"], "ok": true, "result": r}),
                    Err(e) => json!({"id": v["id"], "ok": false, "error": e}),
                };
                if writeln!(out, "{reply}").is_err() {
                    break;
                }
            }
        }
    });
    port
}

fn call(s: &mut Server, tool: &str, args: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}).to_string();
    let r: Value = serde_json::from_str(&s.handle_line(&line).unwrap()).unwrap();
    r["result"].clone()
}

#[test]
fn attached_backend_forwards_everything() {
    let port = fake_app();
    let backend = attach(port);
    assert!(backend.describe().contains(&port.to_string()));
    let mut s = Server::new(Box::new(backend));
    let r = call(&mut s, "create_node", json!({"type": "frame", "width": 64, "height": 32, "props": {"fill": "#FF0000"}}));
    assert_eq!(r["isError"], false, "{r}");
    let created: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    let id = created["id"].clone();
    // Render through ui.render + a temp file.
    let shot = call(&mut s, "screenshot", json!({}));
    assert_eq!(shot["content"][0]["type"], "image", "{shot}");
    let shot = call(&mut s, "screenshot", json!({"ids": [id], "scale": 2}));
    assert_eq!(shot["isError"], false, "{shot}");
    // Window capture through ui.screenshot.
    let win = call(&mut s, "screenshot", json!({"window": true}));
    assert_eq!(win["content"][0]["type"], "image", "{win}");
    let e = call(&mut s, "export", json!({"ids": [id]}));
    assert_eq!(e["content"][0]["mimeType"], "image/png");
    assert!(call(&mut s, "key", json!({"key": "Delete"}))["isError"] == false);
    let doc = call(&mut s, "inspect_document", json!({}));
    assert!(!doc["content"][0]["text"].as_str().unwrap().contains("\"Frame"));
    let err = call(&mut s, "run_command", json!({"command": "nope"}));
    assert_eq!(err["isError"], true);
}

#[test]
fn remote_destinations_are_rejected_before_connecting() {
    let result = connect_with_token("192.0.2.1:7979");
    let error = match result {
        Ok(_) => panic!("remote destination unexpectedly accepted"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains("loopback"));
}

#[test]
fn attached_inspection_forwards_compact_options_to_the_app() {
    let mut s = Server::new(Box::new(attach(fake_app())));
    let created = call(&mut s, "create_node", json!({"type": "text", "text": "界".repeat(121), "name": "Title"}));
    let id = serde_json::from_str::<Value>(created["content"][0]["text"].as_str().unwrap()).unwrap()["id"].clone();
    let r = call(&mut s, "get_node", json!({"id": id, "outline": true}));
    assert_eq!(r["isError"], false, "{r}");
    let outline: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(outline["characters"], format!("{}...", "界".repeat(120)));
    assert_eq!(outline["visible"], true);
    assert!(outline.get("fontSize").is_none());
    let r = call(&mut s, "inspect_document", json!({"fields": [], "outline": false}));
    assert_eq!(r["isError"], false, "{r}");
    let compact: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(compact["pages"][0]["children"][0], json!({"id": id}));
    assert!(compact["pages"][0].get("name").is_none());
}

#[test]
fn an_attached_agent_comments_under_its_own_name() {
    let mut s = Server::new(Box::new(attach(fake_app())));
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Claude", "version": "1"}}});
    assert!(s.handle_line(&init.to_string()).is_some());
    let run = |s: &mut Server, command: &str, params: Value| {
        let r = call(s, "run_command", json!({"command": command, "params": params}));
        assert_eq!(r["isError"], false, "{r}");
        serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    run(&mut s, "comment.add", json!({"x": 10, "y": 10, "text": "Done"}));
    let t = run(&mut s, "comment.list", json!({}))["comments"][0].clone();
    assert_eq!((t["author"].clone(), t["agent"].clone()), (json!("Claude (agent)"), json!(true)), "{t}");
}

#[test]
fn attached_to_nothing_fails_cleanly() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    assert!(connect_with_token(&format!("127.0.0.1:{port}")).is_err());
}

#[test]
fn lost_mutation_reply_is_not_replayed_and_next_call_reconnects() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = std::thread::spawn(move || {
        let mut h = Headless::new();
        let mut methods = Vec::new();
        for lose_reply in [true, false] {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["token"], "test_control_token_with_32_chars");
            let method = request["method"].as_str().unwrap();
            methods.push(method.to_string());
            let result = h.call(method, request["params"].clone()).unwrap();
            if !lose_reply {
                writeln!(stream, "{}", json!({"id": request["id"], "ok": true, "result": result})).unwrap();
            }
        }
        methods
    });
    let mut backend = attach(port);
    let result = backend.call("engine.execute", json!({"command": "shape.rectangle", "params": {"width": 64, "height": 32}}));
    assert!(result.is_err(), "a lost reply must not turn into a successful replay: {result:?}");
    let error = result.unwrap_err();
    assert!(error.contains("may have completed"), "{error}");
    assert!(error.contains("before retrying"), "{error}");
    let doc = backend.call("document.inspect", json!({"depth": 1})).unwrap();
    assert_eq!(doc["pages"][0]["children"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(app.join().unwrap(), ["engine.execute", "document.inspect"]);
}

#[test]
fn a_connection_the_app_closed_while_idle_is_replaced_before_sending() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    let app = std::thread::spawn(move || {
        let mut h = Headless::new();
        let mut methods = Vec::new();
        // Each connection answers one request, then the app drops it as it does an idle one.
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["token"], "test_control_token_with_32_chars");
            let method = request["method"].as_str().unwrap();
            methods.push(method.to_string());
            let result = h.call(method, request["params"].clone()).unwrap();
            writeln!(stream, "{}", json!({"id": request["id"], "ok": true, "result": result})).unwrap();
            drop(stream);
            closed_tx.send(()).unwrap();
        }
        methods
    });
    let mut backend = attach(port);
    backend.call("engine.execute", json!({"command": "shape.rectangle", "params": {"width": 64, "height": 32}})).unwrap();
    closed_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(100));
    // No error, nothing sent twice: the request goes out once, on a fresh connection.
    let doc = backend.call("document.inspect", json!({"depth": 1})).unwrap();
    assert_eq!(doc["pages"][0]["children"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(app.join().unwrap(), ["engine.execute", "document.inspect"]);
}

#[test]
fn reconnect_failure_reports_request_not_sent() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut backend = attach(listener.local_addr().unwrap().port());
    drop(listener);
    assert!(backend.call("document.inspect", json!({})).is_err());
    let error = backend.call("document.inspect", json!({})).unwrap_err();
    assert!(error.contains("request was not sent"), "{error}");
}

#[test]
fn a_tool_call_naming_its_document_edits_that_file_and_not_the_one_in_front() {
    let mut s = Server::new(Box::new(attach(fake_app())));
    let text = |r: &Value| -> Value { serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap() };
    let back = text(&call(&mut s, "inspect_document", json!({"depth": 0})))["id"].clone();
    assert!(back.is_u64(), "inspect_document names the file: {back}");
    assert_eq!(call(&mut s, "run_command", json!({"command": "file.new", "params": {"name": "Front"}}))["isError"], false);
    let r = call(&mut s, "create_node", json!({"type": "rectangle", "document": back}));
    assert_eq!(r["isError"], false, "{r}");
    let list = text(&call(&mut s, "run_command", json!({"command": "doc.list"})));
    assert_eq!((list[0]["id"].clone(), list[0]["active"].clone(), list[1]["active"].clone()), (back.clone(), json!(false), json!(true)));
    let front = text(&call(&mut s, "inspect_document", json!({"depth": 1})));
    assert_eq!((front["name"].as_str(), front["pages"][0]["children"].as_array().map_or(0, Vec::len)), (Some("Front"), 0));
    let behind = text(&call(&mut s, "inspect_document", json!({"depth": 1, "document": back})));
    assert_eq!(behind["pages"][0]["children"].as_array().map_or(0, Vec::len), 1, "{behind}");
    let e = call(&mut s, "inspect_document", json!({"document": 999_999}));
    assert_eq!(e["isError"], true);
    assert_eq!(call(&mut s, "pointer", json!({"x": 0, "y": 0, "document": back}))["isError"], true, "pointer takes no `document`");
}

#[test]
fn save_file_says_when_the_window_had_unsaved_changes() {
    let port = fake_app();
    let mut s = Server::new(Box::new(attach(port)));
    let text = |r: &Value| -> Value { serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap() };
    call(&mut s, "create_node", json!({"type": "frame", "name": "Hero"}));
    let dir = std::env::temp_dir().join(format!("figcraft-mcp-unsaved-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("hero.figcraft");
    let first = text(&call(&mut s, "save_file", json!({"path": path.to_string_lossy()})));
    assert_eq!(first["unsavedBefore"], true, "{first}");
    let again = text(&call(&mut s, "save_file", json!({})));
    assert!(again.get("unsavedBefore").is_none() && again.get("changedOnDisk").is_none(), "{again}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn selection_and_diagnostics_tools_work_through_an_attached_app() {
    let port = fake_app();
    let mut s = Server::new(Box::new(attach(port)));
    let text = |r: &Value| -> Value { serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap() };
    let made = text(&call(&mut s, "create_node", json!({"type": "frame", "name": "Hero", "width": 80, "height": 40})));
    let selected = text(&call(&mut s, "get_selection", json!({})));
    assert_eq!(
        (selected["count"].clone(), selected["selection"][0]["id"].clone(), selected["selection"][0]["name"].clone()),
        (json!(1), made["id"].clone(), json!("Hero"))
    );
    let picked = text(&call(&mut s, "select", json!({"where": {"name": "hero"}})));
    assert_eq!((picked["matched"].clone(), picked["ids"].clone()), (json!(1), json!([made["id"].clone()])));
    let d = text(&call(&mut s, "diagnostics", json!({})));
    assert_eq!(d["attached"], true);
    assert!(d["backend"].as_str().unwrap().contains(&port.to_string()), "{d}");
    assert_eq!((d["documents"].as_array().unwrap().len(), d["documents"][0]["dirty"].clone()), (1, json!(true)));
}

type Requests = std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>;

/// A fake app that remembers every request. It answers `file.open` with the id 7 and everything
/// aimed at document 7 with a canned reply, and passes the rest on to a headless session.
fn recording_app() -> (u16, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = log.clone();
    std::thread::spawn(move || {
        let mut h = Headless::new();
        for stream in listener.incoming().flatten() {
            let mut out = stream.try_clone().unwrap();
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                let (method, params) = (v["method"].as_str().unwrap_or("").to_string(), v["params"].clone());
                seen.lock().unwrap().push((method.clone(), params.clone()));
                let result = if method == "engine.execute" && params["command"] == "file.open" {
                    Ok(json!({"id": 7}))
                } else if params["document"] == 7 {
                    Ok(json!({"ids": [], "total": 0, "canned": true}))
                } else {
                    h.call(&method, params)
                };
                let reply = match result {
                    Ok(r) => json!({"id": v["id"], "ok": true, "result": r}),
                    Err(e) => json!({"id": v["id"], "ok": false, "error": e}),
                };
                if writeln!(out, "{reply}").is_err() {
                    break;
                }
            }
        }
    });
    (port, log)
}

#[test]
fn open_file_in_an_attached_app_opens_in_the_background_and_makes_the_file_the_target() {
    let (port, log) = recording_app();
    let mut s = Server::new(Box::new(attach(port)));
    let text = |r: &Value| -> Value { serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap() };
    let requests = || log.lock().unwrap().clone();
    let last_open = || requests().into_iter().rev().find(|(m, p)| m == "engine.execute" && p["command"] == "file.open").unwrap().1;

    let opened = call(&mut s, "open_file", json!({"path": "screen.figcraft"}));
    assert_eq!(opened["isError"], false, "{opened}");
    let out = text(&opened);
    assert_eq!(out["note"], "opened in the background as document 7; later calls act on it (pass `document` to act on another tab)");
    // The app resolves a relative path against its own folder, so it gets this server's absolute one.
    let absolute = std::path::absolute("screen.figcraft").unwrap().to_string_lossy().into_owned();
    assert_eq!(last_open()["params"], json!({"path": absolute, "activate": false}));
    // The summary is read from the opened file, not from the tab in front.
    assert_eq!(requests().last().map(|(m, p)| (m.clone(), p["document"].clone())), Some(("document.inspect".to_string(), json!(7))));
    assert_eq!(text(&call(&mut s, "diagnostics", json!({})))["target"], 7);

    // A call without `document` goes to the target; one with `document` goes where it says.
    call(&mut s, "find_nodes", json!({"name": "Card"}));
    let (method, params) = requests().last().cloned().unwrap();
    assert_eq!((method.as_str(), params["command"].clone(), params["document"].clone()), ("engine.execute", json!("node.find"), json!(7)));
    call(&mut s, "find_nodes", json!({"name": "Card", "document": 3}));
    assert_eq!(requests().last().unwrap().1["document"], 3);
    // The canvas drivers act on the tab in front.
    call(&mut s, "key", json!({"key": "Escape"}));
    assert!(requests().last().unwrap().1.get("document").is_none());

    // `focus` leaves the window to the file, and the file stays the target.
    let focused = call(&mut s, "open_file", json!({"path": "screen.figcraft", "focus": true}));
    assert!(last_open()["params"].get("activate").is_none(), "{}", last_open());
    assert!(text(&focused).get("note").is_none());
    call(&mut s, "find_nodes", json!({"name": "Card"}));
    assert_eq!(requests().last().unwrap().1["document"], 7);

    // Clearing the target sends calls to the tab in front again.
    assert_eq!(text(&call(&mut s, "use_document", json!({"document": null})))["target"], Value::Null);
    call(&mut s, "find_nodes", json!({"name": "Card"}));
    assert!(requests().last().unwrap().1.get("document").is_none());
}

#[test]
fn relative_paths_reach_the_app_absolute_and_links_stay_as_they_are() {
    let (port, log) = recording_app();
    let mut s = Server::new(Box::new(attach(port)));
    let sent = |command: &str| {
        log.lock().unwrap().iter().rev().find(|(m, p)| m == "engine.execute" && p["command"] == command).map(|(_, p)| p["params"].clone()).unwrap()
    };
    let absolute = |p: &str| std::path::absolute(p).unwrap().to_string_lossy().into_owned();
    call(&mut s, "export_many", json!({"dir": "out/assets"}));
    assert_eq!(sent("file.exportMany")["dir"], absolute("out/assets"));
    call(&mut s, "export", json!({"path": "out/a.png"}));
    assert_eq!(sent("file.export")["path"], absolute("out/a.png"));
    call(&mut s, "save_file", json!({"path": "work/a.figcraft"}));
    assert_eq!(sent("file.save")["path"], absolute("work/a.figcraft"));
    call(&mut s, "open_file", json!({"path": "https://example.com/a.figcraft"}));
    assert_eq!(sent("file.open")["path"], "https://example.com/a.figcraft");
    call(&mut s, "open_file", json!({"path": "figcraft://file/abc"}));
    assert_eq!(sent("file.open")["path"], "figcraft://file/abc");
}

#[test]
fn documents_all_in_an_attached_app_sends_one_request_per_open_file() {
    let (port, log) = recording_app();
    let mut s = Server::new(Box::new(attach(port)));
    call(&mut s, "run_command", json!({"command": "file.new", "params": {"name": "Second"}}));
    log.lock().unwrap().clear();
    let r = call(&mut s, "find_nodes", json!({"name": "Card", "documents": "all"}));
    assert_eq!(r["isError"], false, "{r}");
    let finds: Vec<Value> = log.lock().unwrap().iter().filter(|(_, p)| p["command"] == "node.find").map(|(_, p)| p["document"].clone()).collect();
    assert_eq!(finds.len(), 2, "{finds:?}");
    assert!(finds.iter().all(Value::is_u64) && finds[0] != finds[1]);
}
