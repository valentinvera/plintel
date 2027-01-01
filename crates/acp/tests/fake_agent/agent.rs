//! A separate stdio peer. Check the wire format independently of the SDK.
use std::{
  env,
  fs::File,
  io::{self, BufRead, Write},
  process,
};

use serde_json::{Value, json};

fn read() -> Value {
  let mut line = String::new();
  io::stdin().read_line(&mut line).unwrap();
  let message: Value = serde_json::from_str(&line).unwrap();
  assert_eq!(message["jsonrpc"], "2.0");
  message
}

fn send(mut message: Value) {
  message["jsonrpc"] = json!("2.0");
  println!("{message}");
  io::stdout().flush().unwrap();
}

fn update(update: Value) {
  send(json!({"method":"session/update","params":{"sessionId":"session","update":update}}));
}

fn chunk(kind: &str, text: &str) {
  update(json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}));
}

fn request_permission(id: u64) {
  send(json!({
    "id": id, "method": "session/request_permission",
    "params": {
      "sessionId": "session", "toolCall": {"toolCallId":"tool","title":"Write file"},
      "options": [
        {"optionId":"deny","name":"No","kind":"reject_once"},
        {"optionId":"allow","name":"Yes","kind":"allow_once"}
      ]
    }
  }));
}

fn initialize() {
  let init = read();
  assert_eq!(init["method"], "initialize");
  assert_eq!(init["params"]["protocolVersion"], 1);
  let caps = &init["params"]["clientCapabilities"];
  assert_eq!(caps["fs"]["readTextFile"], false);
  assert_eq!(caps["fs"]["writeTextFile"], false);
  assert_eq!(caps["terminal"], false);
  send(json!({"id":init["id"],"result":{
    "protocolVersion":1, "agentCapabilities":{},
    "agentInfo":{"name":"Fake","version":"1.0"},
    "authMethods":[{"id":"login","name":"Log in"}]
  }}));

  let new = read();
  assert_eq!(new["method"], "session/new");
  assert_eq!(new["params"]["cwd"], json!(env::temp_dir()));
  assert_eq!(new["params"]["mcpServers"], json!([]));
  send(json!({"id":new["id"],"result":{"sessionId":"session"}}));
}

fn full_turn() {
  update(json!({"sessionUpdate": "_future_update"}));
  chunk("user_message_chunk", "ignored");
  chunk("agent_thought_chunk", "thinking");
  chunk("agent_message_chunk", "hello ");
  update(json!({
    "sessionUpdate":"tool_call",
    "toolCallId":"tool",
    "title":"List",
    "kind":"search",
    "status":"in_progress",
    "locations":[{"path":"/workspace/src"},{"path":"/workspace/Cargo.toml"}],
    "rawInput":{"command":"ls -la"},
    "content":[{"type":"diff","path":"/workspace/new.txt","newText":"created\n"}]
  }));
  update(json!({
    "sessionUpdate":"tool_call_update",
    "toolCallId":"tool",
    "rawInput":{"command":17}
  }));
  update(json!({
    "sessionUpdate":"tool_call_update",
    "toolCallId":"tool",
    "title":"List files",
    "kind":"read",
    "status":"completed",
    "locations":[{"path":"/workspace/src/main.rs"}],
    "rawInput":{"command":"cat Cargo.toml"},
    "content":[
      {"type":"content","content":{"type":"text","text":"ignored"}},
      {"type":"diff","path":"/workspace/src/main.rs","oldText":"old\n","newText":"new\n"}
    ]
  }));
  chunk("agent_message_chunk", "world");
}

fn delayed_answer() {
  request_permission(41);
  chunk("agent_message_chunk", "still running");
  let reply = read();
  assert_eq!(reply["id"], 41);
  assert_eq!(
    reply["result"]["outcome"],
    json!({"outcome":"selected","optionId":"allow"})
  );
}

fn check_cancellations(cancel_turn: bool) {
  request_permission(51);
  request_permission(52);
  let mut ids = Vec::new();
  let mut cancelled = false;
  while ids.len() < 2 || (cancel_turn && !cancelled) {
    let message = read();
    if message["method"] == "session/cancel" {
      assert_eq!(message["params"]["sessionId"], "session");
      cancelled = true;
    } else {
      assert_eq!(message["result"]["outcome"]["outcome"], "cancelled");
      ids.push(message["id"].as_u64().unwrap());
    }
  }
  ids.sort_unstable();
  assert_eq!(ids, [51, 52]);
}

pub fn run() {
  let lock = File::options()
    .write(true)
    .open(super::lock_path())
    .unwrap();
  lock.try_lock().unwrap();
  initialize();
  let prompt = read();
  assert_eq!(prompt["method"], "session/prompt");
  assert_eq!(prompt["params"]["sessionId"], "session");
  let content = &prompt["params"]["prompt"][0];
  assert_eq!(content["type"], "text");
  let id = &prompt["id"];
  match content["text"].as_str().unwrap() {
    "full" => full_turn(),
    "permission" => delayed_answer(),
    "cancel" => {
      check_cancellations(true);
      send(json!({"id":id,"result":{"stopReason":"cancelled"}}));
    }
    "drop" => check_cancellations(false),
    "env" => chunk(
      "agent_message_chunk",
      &env::var("PLINTEL_TEST_ENV").unwrap_or_default(),
    ),
    "auth" => send(json!({"id":id,"error":{"code":-32000,"message":"Log in first"}})),
    "exit" => {
      chunk("agent_message_chunk", "partial");
      // Ensure the partial output has been dispatched before the abrupt exit.
      request_permission(61);
      let reply = read();
      assert_eq!(reply["id"], 61);
      assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
      eprintln!("private diagnostic");
      process::exit(17);
    }
    _ => panic!("unexpected test prompt"),
  }
  if matches!(
    content["text"].as_str(),
    Some("full" | "permission" | "env")
  ) {
    send(json!({"id":id,"result":{"stopReason":"end_turn"}}));
  }
  // Wait for the SDK to close stdin. A dropped prompt can also send $/cancel_request.
  for line in io::stdin().lock().lines() {
    let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
    assert_eq!(message["method"], "$/cancel_request");
  }
}
