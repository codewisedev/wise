//! Prints the MCP servers and plugins Wise finds, for a quick terminal check.
use wise_runtime::manage;

#[tokio::main]
async fn main() {
    for s in manage::list_mcp().await {
        println!(
            "mcp {:?} {} -> {} (enabled {}, locked {:?})",
            s.provider, s.name, s.target, s.enabled, s.locked
        );
    }
    for p in manage::list_plugins().await {
        println!(
            "plugin {} {} enabled={} mcp={}",
            p.id, p.version, p.enabled, p.mcp_servers
        );
    }
}
