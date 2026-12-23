//! Prints the flags Wise would add to a Codex or Claude Code run that is limited to the MCP
//! servers named on the command line, after proving them against the installed CLI.
//! Usage: check_mcp_args <codex|claude> <server>...
use wise_domain::{Agent, Provider};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let provider = match args.next().as_deref() {
        Some("claude") => Provider::Claude,
        _ => Provider::Codex,
    };
    let agent = Agent {
        id: uuid::Uuid::new_v4(),
        name: "check".into(),
        provider,
        executable: provider.executable().into(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: args.collect(),
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let dir = std::env::temp_dir().join("wise-check-mcp");
    match wise_runtime::manage::mcp_launch_args(&agent, &dir, uuid::Uuid::new_v4()).await {
        Ok(flags) => println!("OK: {flags:#?}"),
        Err(e) => println!("REFUSED: {e}"),
    }
}
