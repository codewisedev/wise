//! Deterministic ACP agent for tests; never packaged with Wise.
use serde_json::{Value, json};
use std::io::{BufRead, Write};
fn send(value: Value) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}
fn main() {
    let mode = std::env::args().nth(1).expect("Fixture mode required");
    assert!(matches!(mode.as_str(), "--permission" | "--malformed"));
    let mut lines = std::io::stdin().lock().lines();
    let init: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(init["method"], "initialize");
    send(
        json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}),
    );
    let session: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    send(json!({"jsonrpc":"2.0","id":session["id"],"result":{"sessionId":"wise-fixture-session"}}));
    let prompt: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    if mode == "--malformed" {
        println!("not json");
        return;
    }
    send(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"wise-fixture-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello from the ACP fixture"}}}}),
    );
    send(
        json!({"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{"sessionId":"wise-fixture-session","toolCall":{"title":"Fixture asks to read a file"},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"},{"optionId":"reject","name":"Reject once","kind":"reject_once"}]}}),
    );
    let permission: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    send(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"wise-fixture-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("Permission response: {}",permission["result"]["outcome"])}}}}),
    );
    send(json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}}));
    std::thread::sleep(std::time::Duration::from_secs(60));
}
