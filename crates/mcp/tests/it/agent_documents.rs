//! Several agents on one app: whose step an undo takes, whose tab a close shuts, what a leaving
//! agent leaves behind, document ids given as text, and what `diagnostics` says of saving.

use std::cell::RefCell;
use std::rc::Rc;

use figcraft_mcp::{Backend, Headless, Server};
use serde_json::{Value, json};

/// One backend shared by several servers, each with a target of its own: the app with several agents.
struct Shared {
    app: Rc<RefCell<Headless>>,
    target: Option<Value>,
    memo: Option<Value>,
}

impl Backend for Shared {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.app.borrow_mut().call(method, params)
    }

    fn has_ui(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        "shared".into()
    }

    fn target(&self) -> Option<Value> {
        self.target.clone()
    }

    fn set_target(&mut self, doc: Option<Value>) {
        self.target = doc;
    }

    fn target_memo(&self) -> Option<Value> {
        self.memo.clone()
    }

    fn set_target_memo(&mut self, memo: Option<Value>) {
        self.memo = memo;
    }
}

/// The app, with one edit by someone else that lands right after the first revision read.
struct Racy {
    app: Rc<RefCell<Headless>>,
    slip: bool,
}

impl Backend for Racy {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let r = self.app.borrow_mut().call(method, params);
        if method == "doc.revision" && std::mem::take(&mut self.slip) {
            self.app.borrow_mut().call("engine.execute", json!({"command": "frame.create", "params": {"width": 5, "height": 5}})).unwrap();
        }
        r
    }

    fn has_ui(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        "racy".into()
    }
}

/// An initialized server on `app`; every agent is the client "Claude".
fn agent(app: &Rc<RefCell<Headless>>) -> Server {
    let mut s = Server::new(Box::new(Shared { app: app.clone(), target: None, memo: None }));
    rpc(&mut s, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Claude", "version": "1"}}));
    s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    s
}

fn rpc(s: &mut Server, method: &str, params: Value) -> Value {
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
    serde_json::from_str(&s.handle_line(&line).unwrap()).unwrap()
}

/// A tool call: whether it failed, and the text it returned.
fn tool(s: &mut Server, name: &str, args: Value) -> (bool, String) {
    let r = rpc(s, "tools/call", json!({"name": name, "arguments": args}));
    let r = &r["result"];
    (r["isError"] == true, r["content"][0]["text"].as_str().unwrap_or("").to_string())
}

fn ok(s: &mut Server, name: &str, args: Value) -> Value {
    let (failed, text) = tool(s, name, args);
    assert!(!failed, "{name} failed: {text}");
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

fn app() -> Rc<RefCell<Headless>> {
    Rc::new(RefCell::new(Headless::new()))
}

fn docs(s: &mut Server) -> Vec<Value> {
    ok(s, "run_command", json!({"command": "doc.list", "params": {}})).as_array().unwrap().clone()
}

#[test]
fn one_agent_cannot_undo_what_another_agent_of_the_same_client_did() {
    let app = app();
    let (mut a, mut b) = (agent(&app), agent(&app));
    ok(&mut a, "create_node", json!({"type": "frame", "name": "FromA"}));
    ok(&mut b, "create_node", json!({"type": "frame", "name": "FromB"}));
    let (failed, text) = tool(&mut a, "undo", json!({}));
    assert!(failed && text.contains("another client"), "{text}");
    assert_eq!(ok(&mut b, "undo", json!({}))["undone"], true);
    assert_eq!(ok(&mut a, "undo", json!({}))["undone"], true, "its own step is on top now");
}

#[test]
fn an_agent_cannot_close_a_file_another_agent_opened_and_the_error_names_it() {
    let app = app();
    let (mut a, mut b) = (agent(&app), agent(&app));
    ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": "Mine"}}));
    let id = docs(&mut a).last().unwrap()["id"].clone();
    let (failed, text) = tool(&mut b, "run_command", json!({"command": "file.close", "params": {}, "document": id}));
    assert!(failed && text.contains("Claude #") && text.contains("opened by another client"), "{text}");
    assert_eq!(docs(&mut b).len(), 2);
    // A numeric text id names the same file as the number.
    let by_text = ok(&mut b, "find_nodes", json!({"name": "x", "document": id.to_string()}));
    assert_eq!(by_text, ok(&mut b, "find_nodes", json!({"name": "x", "document": id})));
}

#[test]
fn a_document_name_shared_by_two_files_is_refused_with_both_ids() {
    let app = app();
    let mut a = agent(&app);
    ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": "Twin"}}));
    ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": "Twin"}}));
    let ids: Vec<String> = docs(&mut a).iter().filter(|d| d["name"] == "Twin").map(|d| d["id"].to_string()).collect();
    let (failed, text) = tool(&mut a, "use_document", json!({"document": "Twin"}));
    assert!(failed, "{text}");
    let e = tool(&mut a, "find_nodes", json!({"name": "x", "document": "Twin"})).1;
    assert!(ids.iter().all(|id| e.contains(id.as_str())), "{e}");
}

#[test]
fn an_agent_that_leaves_closes_the_clean_files_it_opened_and_keeps_the_rest() {
    let app = app();
    let (mut a, mut b) = (agent(&app), agent(&app));
    for name in ["Scratch", "Worked"] {
        ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": name}}));
    }
    let worked = docs(&mut a).iter().find(|d| d["name"] == "Worked").unwrap()["id"].clone();
    ok(&mut a, "create_node", json!({"type": "frame", "name": "Edit", "document": worked}));
    ok(&mut b, "run_command", json!({"command": "file.new", "params": {"name": "Bs"}}));
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Claude"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    ]
    .join("\n");
    // `a` serves a stream that ends at once: its own files go when it does.
    a.serve(std::io::Cursor::new(input), std::io::sink()).unwrap();
    let names: Vec<String> = docs(&mut b).iter().map(|d| d["name"].as_str().unwrap_or("").to_string()).collect();
    assert!(!names.iter().any(|n| n == "Scratch"), "{names:?}");
    assert!(names.iter().any(|n| n == "Worked") && names.iter().any(|n| n == "Bs"), "{names:?}");
    // The file it kept has no owner left, so a later connection is not refused for ever.
    let d = ok(&mut b, "diagnostics", json!({}));
    let kept = d["documents"].as_array().unwrap().iter().find(|d| d["name"] == "Worked").unwrap();
    assert!(kept["owner"].is_null(), "{kept}");
}

#[test]
fn an_agent_is_not_told_that_another_client_closed_the_file_it_closed() {
    let app = app();
    let mut a = agent(&app);
    ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": "Done"}}));
    let id = docs(&mut a).last().unwrap()["id"].clone();
    ok(&mut a, "run_command", json!({"command": "file.close", "params": {}, "document": id}));
    // `find_nodes` runs a command, `inspect_document` reads without one.
    for (name, args) in [("find_nodes", json!({"name": "x", "document": id})), ("inspect_document", json!({"document": id}))] {
        let (failed, text) = tool(&mut a, name, args);
        assert!(failed && text.contains("this client closed it"), "{name}: {text}");
    }
}

#[test]
fn diagnostics_says_when_a_file_has_no_path_for_auto_save() {
    let app = app();
    let mut a = agent(&app);
    let d = ok(&mut a, "diagnostics", json!({}));
    let first = &d["documents"][0];
    assert_eq!((first["untitled"].clone(), first["hasFile"].clone(), first["saved"].clone()), (json!(true), json!(false), json!(false)));
    ok(&mut a, "create_node", json!({"type": "frame", "name": "X"}));
    let first = ok(&mut a, "diagnostics", json!({}))["documents"][0].clone();
    assert!(first["autoSaveNote"].as_str().unwrap().contains("save_file"), "{first}");
}

#[test]
fn run_script_takes_a_time_budget() {
    let mut a = agent(&app());
    assert_eq!(ok(&mut a, "run_script", json!({"code": "1 + 1", "timeoutMs": 60_000}))["value"], 2);
}

#[test]
fn a_target_closed_by_the_user_says_who_closed_it() {
    let app = app();
    let mut a = agent(&app);
    ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": "Gone"}}));
    let id = docs(&mut a).last().unwrap()["id"].clone();
    ok(&mut a, "use_document", json!({"document": id}));
    app.borrow_mut().call("engine.execute", json!({"command": "file.close", "params": {"force": true}, "document": id})).unwrap();
    let (failed, text) = tool(&mut a, "find_nodes", json!({"name": "x"}));
    assert!(failed && text.contains("closed by the user"), "{text}");
}

/// Every text block of a tool call, and whether it failed.
fn blocks(s: &mut Server, name: &str, args: Value) -> (bool, Vec<String>) {
    let r = rpc(s, "tools/call", json!({"name": name, "arguments": args}));
    let r = &r["result"];
    let texts = r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).map(str::to_string).collect();
    (r["isError"] == true, texts)
}

fn frames(app: &Rc<RefCell<Headless>>) -> usize {
    let doc = app.borrow_mut().call("document.inspect", json!({"depth": 1})).unwrap();
    doc["pages"][0]["children"].as_array().map_or(0, Vec::len)
}

#[test]
fn a_write_after_the_chosen_target_vanished_is_refused_once_and_a_read_goes_on_with_a_notice() {
    let app = app();
    let mut a = agent(&app);
    ok(&mut a, "run_command", json!({"command": "file.new", "params": {"name": "Gone"}}));
    let id = docs(&mut a).last().unwrap()["id"].clone();
    ok(&mut a, "use_document", json!({"document": id}));
    app.borrow_mut().call("engine.execute", json!({"command": "file.close", "params": {"force": true}, "document": id})).unwrap();
    let (failed, text) = tool(&mut a, "find_nodes", json!({"name": "x"}));
    assert!(failed && text.contains("next write is refused once"), "{text}");
    // A read goes on in the file in front, with a notice naming the lost file.
    let (failed, texts) = blocks(&mut a, "inspect_document", json!({"depth": 1}));
    assert!(!failed && texts.iter().any(|t| t.contains("Gone") && t.contains("is gone")), "{texts:?}");
    // The write is refused, nothing is created, and the refusal says how to go on.
    let before = frames(&app);
    let (failed, text) = tool(&mut a, "create_node", json!({"type": "frame", "name": "Stray"}));
    assert!(failed && text.contains("Gone") && text.contains("use_document") && text.contains("open_file") && text.contains("`document`"), "{text}");
    assert_eq!(frames(&app), before);
    // Once: the next write acts on the file in front, as it always did.
    ok(&mut a, "create_node", json!({"type": "frame", "name": "Front"}));
    assert_eq!(frames(&app), before + 1);
}

#[test]
fn a_target_that_never_was_chosen_writes_to_the_file_in_front() {
    let app = app();
    let mut a = agent(&app);
    ok(&mut a, "create_node", json!({"type": "frame", "name": "Front"}));
    assert_eq!(frames(&app), 1);
}

#[test]
fn an_edit_that_slips_in_after_the_ifrev_check_is_refused_with_the_stale_message() {
    let app = app();
    let mut reader = agent(&app);
    let seen = ok(&mut reader, "inspect_document", json!({"depth": 1}))["rev"].as_u64().unwrap();
    // This backend makes another edit right after the revision is read for the `ifRev` check.
    let mut s = Server::new(Box::new(Racy { app: app.clone(), slip: true }));
    rpc(&mut s, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Claude", "version": "1"}}));
    s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let before = frames(&app);
    let (failed, text) = tool(&mut s, "create_node", json!({"type": "frame", "name": "Mine", "ifRev": seen}));
    assert!(failed && text.contains("stale") && text.contains("nothing was changed"), "{text}");
    assert_eq!(frames(&app), before + 1, "only the other edit landed");
}
