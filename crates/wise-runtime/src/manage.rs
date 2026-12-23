//! Lists and edits the MCP servers and plugins of the installed Codex and Claude Code CLIs.
//! Everything goes through each CLI's own commands or config, never through a shell.
use serde_json::Value;
use std::{process::Stdio, time::Duration};
use tokio::process::Command;
use wise_domain::Provider;

const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq)]
pub struct McpServer {
    pub provider: Provider,
    pub name: String,
    /// Command line or URL.
    pub target: String,
    pub enabled: bool,
    /// `None` when Wise can remove it; otherwise why it can't (for example, it comes from a plugin).
    pub locked: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    pub id: String,
    pub version: String,
    pub enabled: bool,
    pub mcp_servers: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PluginAction {
    Install,
    Uninstall,
    Enable,
    Disable,
}

impl PluginAction {
    fn verb(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Uninstall => "uninstall",
            Self::Enable => "enable",
            Self::Disable => "disable",
        }
    }
}

fn describe(transport: &Value) -> String {
    if let Some(url) = transport["url"].as_str() {
        return url.to_owned();
    }
    let mut parts = vec![transport["command"].as_str().unwrap_or("?").to_owned()];
    parts.extend(
        transport["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_owned)),
    );
    parts.join(" ")
}

/// `codex mcp list --json`.
pub fn parse_codex_servers(json: &str) -> Vec<McpServer> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|item| {
            Some(McpServer {
                provider: Provider::Codex,
                name: item["name"].as_str()?.to_owned(),
                target: describe(&item["transport"]),
                enabled: item["enabled"].as_bool().unwrap_or(true),
                locked: None,
            })
        })
        .collect()
}

/// `~/.claude.json` (user scope) plus the servers that installed plugins bring along.
pub fn parse_claude_servers(config: &str, plugins: &str) -> Vec<McpServer> {
    let mut out = vec![];
    if let Ok(config) = serde_json::from_str::<Value>(config)
        && let Some(map) = config["mcpServers"].as_object()
    {
        for (name, server) in map {
            out.push(McpServer {
                provider: Provider::Claude,
                name: name.clone(),
                target: describe(server),
                enabled: true,
                locked: None,
            });
        }
    }
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(plugins) {
        for plugin in &items {
            let id = plugin["id"].as_str().unwrap_or("plugin");
            for (name, server) in plugin["mcpServers"].as_object().into_iter().flatten() {
                out.push(McpServer {
                    provider: Provider::Claude,
                    name: name.clone(),
                    target: describe(server),
                    enabled: plugin["enabled"].as_bool().unwrap_or(true),
                    locked: Some(format!("Part of plugin {id}")),
                });
            }
        }
    }
    out
}

pub fn parse_plugins(json: &str) -> Vec<Plugin> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|p| {
            Some(Plugin {
                id: p["id"].as_str()?.to_owned(),
                version: p["version"].as_str().unwrap_or("").to_owned(),
                enabled: p["enabled"].as_bool().unwrap_or(false),
                mcp_servers: p["mcpServers"].as_object().map_or(0, |m| m.len()),
            })
        })
        .collect()
}

async fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output = tokio::time::timeout(
        TIMEOUT,
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| format!("`{program}` did not answer within 60 seconds"))?
    .map_err(|e| format!("Could not start `{program}`: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr.into_owned()
        };
        Err(detail.trim().chars().take(400).collect())
    }
}

pub async fn list_mcp() -> Vec<McpServer> {
    let (codex, plugins) = tokio::join!(
        run("codex", &["mcp", "list", "--json"]),
        run("claude", &["plugin", "list", "--json"])
    );
    let (codex, plugins) = (codex.unwrap_or_default(), plugins.unwrap_or_default());
    let config = std::env::var_os("HOME")
        .and_then(|home| {
            std::fs::read_to_string(std::path::Path::new(&home).join(".claude.json")).ok()
        })
        .unwrap_or_default();
    let mut all = parse_codex_servers(&codex);
    all.extend(parse_claude_servers(&config, &plugins));
    all
}

/// The claude.ai connectors in `claude mcp list`, one `claude.ai NAME: URL - STATUS` per line.
pub fn parse_connectors(listing: &str) -> Vec<McpServer> {
    listing
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.strip_prefix("claude.ai ")?.split_once(": ")?;
            let (url, status) = rest.split_once(" - ")?;
            // Drop the CLI's mark and any error body: "✘ Failed to connect — HTTP 429: …".
            let status = status.split(" \u{2014} ").next().unwrap_or(status);
            let status = status.trim_start_matches(|c: char| !c.is_alphanumeric());
            Some(McpServer {
                provider: Provider::Claude,
                name: name.to_owned(),
                target: url.to_owned(),
                enabled: true,
                locked: Some(format!("claude.ai connector · {status}")),
            })
        })
        .collect()
}

pub async fn list_connectors() -> Vec<McpServer> {
    parse_connectors(&run("claude", &["mcp", "list"]).await.unwrap_or_default())
}

pub async fn list_plugins() -> Vec<Plugin> {
    parse_plugins(
        &run("claude", &["plugin", "list", "--json"])
            .await
            .unwrap_or_default(),
    )
}

/// Names of the servers defined in Codex's own `config.toml` (`[mcp_servers.name]` tables).
pub fn codex_config_servers(toml: &str) -> Vec<String> {
    let mut names: Vec<String> = toml
        .lines()
        .filter_map(|l| l.trim().strip_prefix("[mcp_servers."))
        .filter_map(|rest| rest.split(['.', ']']).next())
        .map(str::to_owned)
        .collect();
    names.dedup();
    names
}

/// Flags that switch off every Codex server the agent did not pick. Codex only accepts a bare
/// `enabled=false` for servers defined in `config.toml`; plugin-provided ones need a placeholder
/// command so the override parses (it never runs). Names that are not bare TOML keys are an
/// error: leaving such a server enabled would quietly grant it.
pub fn codex_disable_args(
    all: &[String],
    keep: &[String],
    in_config: &[String],
) -> Result<Vec<String>, String> {
    let mut args = vec![];
    for name in all.iter().filter(|name| !keep.contains(name)) {
        let bare = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        if !bare {
            return Err(format!(
                "Cannot switch off the Codex MCP server \"{name}\" for this agent: its name needs \
                 letters, digits, _ or - only. Rename it or tick it for this agent."
            ));
        }
        args.push("-c".to_owned());
        args.push(if in_config.contains(name) {
            format!("mcp_servers.{name}.enabled=false")
        } else {
            format!("mcp_servers.{name}={{command=\"true\",enabled=false}}")
        });
    }
    Ok(args)
}

/// Claude Code's `--mcp-config` body: only the picked user-scope servers from `~/.claude.json`.
pub fn claude_mcp_config(config: &str, keep: &[String]) -> String {
    let all = serde_json::from_str::<Value>(config)
        .ok()
        .and_then(|c| c["mcpServers"].as_object().cloned())
        .unwrap_or_default();
    let picked: serde_json::Map<String, Value> = all
        .into_iter()
        .filter(|(name, _)| keep.contains(name))
        .collect();
    serde_json::json!({ "mcpServers": picked }).to_string()
}

/// Flags that limit a run to the MCP servers its agent picked. Empty when none are picked, so the
/// CLI keeps all of its own servers. Fails rather than quietly granting every server.
pub async fn mcp_launch_args(
    agent: &wise_domain::Agent,
    dir: &std::path::Path,
    run_id: uuid::Uuid,
) -> Result<Vec<String>, String> {
    if agent.mcp_servers.is_empty() {
        return Ok(vec![]);
    }
    match agent.provider {
        Provider::Codex => {
            let exe = agent.program();
            let listing = run(exe, &["mcp", "list", "--json"])
                .await
                .map_err(|e| format!("Cannot apply this agent's MCP selection: {e}"))?;
            let all: Vec<String> = parse_codex_servers(&listing)
                .into_iter()
                .map(|s| s.name)
                .collect();
            let home = std::env::var_os("CODEX_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".codex"))
                })
                .ok_or("HOME is not set")?;
            let config = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
            let args =
                codex_disable_args(&all, &agent.mcp_servers, &codex_config_servers(&config))?;
            // Prove the flags load and really switch the others off before the run starts.
            let mut check: Vec<&str> = args.iter().map(String::as_str).collect();
            check.extend(["mcp", "list", "--json"]);
            let after = run(exe, &check)
                .await
                .map_err(|e| format!("Codex rejected this agent's MCP selection: {e}"))?;
            let still_on: Vec<_> = parse_codex_servers(&after)
                .into_iter()
                .filter(|s| s.enabled && !agent.mcp_servers.contains(&s.name))
                .map(|s| s.name)
                .collect();
            if !still_on.is_empty() {
                return Err(format!(
                    "Could not switch off these Codex MCP servers: {}",
                    still_on.join(", ")
                ));
            }
            Ok(args)
        }
        Provider::Claude => {
            let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
            let config = std::fs::read_to_string(std::path::Path::new(&home).join(".claude.json"))
                .map_err(|e| format!("Cannot apply this agent's MCP selection: {e}"))?;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let file = dir.join(format!("{run_id}.json"));
            write_private(&file, &claude_mcp_config(&config, &agent.mcp_servers))
                .map_err(|e| format!("Cannot write the MCP config: {e}"))?;
            Ok(vec![
                "--strict-mcp-config".into(),
                "--mcp-config".into(),
                file.display().to_string(),
            ])
        }
        _ => Ok(vec![]),
    }
}

/// The servers carry credentials copied from the CLI's config, so only the owner may read it.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(text.as_bytes())
}

/// Names and ids become CLI arguments, so they must never look like flags.
fn safe_token(value: &str, what: &str) -> Result<(), String> {
    let ok = !value.is_empty()
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '@' | ':' | '/'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{what} may only use letters, digits and _ . - @ : / and cannot start with -"
        ))
    }
}

/// `target` is an http(s) URL, or a command line split on spaces (no quoting).
pub async fn add_mcp(provider: Provider, name: &str, target: &str) -> Result<String, String> {
    safe_token(name, "The server name")?;
    let target = target.trim();
    let url = target.starts_with("http://") || target.starts_with("https://");
    let words: Vec<&str> = target.split_whitespace().collect();
    if words.is_empty() || words[0].starts_with('-') {
        return Err("Enter a URL or a command such as: npx -y some-mcp-server".into());
    }
    match (provider, url) {
        (Provider::Codex, true) => run("codex", &["mcp", "add", name, "--url", target]).await,
        (Provider::Codex, false) => {
            let mut args = vec!["mcp", "add", name, "--"];
            args.extend(&words);
            run("codex", &args).await
        }
        (Provider::Claude, true) => {
            run(
                "claude",
                &[
                    "mcp",
                    "add",
                    "--scope",
                    "user",
                    "--transport",
                    "http",
                    name,
                    target,
                ],
            )
            .await
        }
        (Provider::Claude, false) => {
            let mut args = vec!["mcp", "add", "--scope", "user", name, "--"];
            args.extend(&words);
            run("claude", &args).await
        }
        _ => Err("Only Codex and Claude Code are supported".into()),
    }
}

pub async fn remove_mcp(provider: Provider, name: &str) -> Result<String, String> {
    safe_token(name, "The server name")?;
    match provider {
        Provider::Codex => run("codex", &["mcp", "remove", name]).await,
        Provider::Claude => run("claude", &["mcp", "remove", "--scope", "user", name]).await,
        _ => Err("Only Codex and Claude Code are supported".into()),
    }
}

pub async fn plugin_action(action: PluginAction, id: &str) -> Result<String, String> {
    safe_token(id, "The plugin id")?;
    run("claude", &["plugin", action.verb(), id]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_ai_lines_become_connectors() {
        let found = parse_connectors(
            "Checking MCP server health…\n\nclaude.ai Gmail: https://g/mcp - ✔ Connected\n\
             claude.ai Weather: https://w/mcp - ✘ Failed to connect — HTTP 429: {\"a\": 1}\n\
             gitnexus: npx gitnexus - ✔ Connected\n",
        );
        let shown: Vec<_> = found
            .iter()
            .map(|s| (s.name.as_str(), s.locked.as_deref().unwrap()))
            .collect();
        assert_eq!(
            shown,
            [
                ("Gmail", "claude.ai connector · Connected"),
                ("Weather", "claude.ai connector · Failed to connect")
            ]
        );
    }

    #[test]
    fn parses_codex_stdio_and_http_servers() {
        let json = r#"[{"name":"a","enabled":true,"transport":{"type":"stdio","command":"npx","args":["-y","x"]}},
                       {"name":"b","enabled":false,"transport":{"type":"streamable_http","url":"https://h/mcp"}}]"#;
        let servers = parse_codex_servers(json);
        assert_eq!(servers[0].target, "npx -y x");
        assert_eq!(servers[1].target, "https://h/mcp");
        assert!(!servers[1].enabled);
        assert!(parse_codex_servers("garbage").is_empty());
    }

    #[test]
    fn claude_servers_combine_user_config_and_locked_plugin_servers() {
        let config = r#"{"mcpServers":{"mine":{"type":"http","url":"https://m"}}}"#;
        let plugins =
            r#"[{"id":"p@m","enabled":true,"mcpServers":{"s":{"command":"py","args":["a"]}}}]"#;
        let servers = parse_claude_servers(config, plugins);
        assert_eq!(servers.len(), 2);
        assert!(servers[0].locked.is_none());
        assert_eq!(servers[1].locked.as_deref(), Some("Part of plugin p@m"));
        assert_eq!(parse_plugins(plugins)[0].mcp_servers, 1);
    }

    #[tokio::test]
    async fn flag_shaped_names_and_targets_are_refused_before_any_cli_runs() {
        assert!(
            add_mcp(Provider::Codex, "--oops", "https://x")
                .await
                .is_err()
        );
        assert!(
            add_mcp(Provider::Claude, "ok", "--dangerous")
                .await
                .is_err()
        );
        assert!(add_mcp(Provider::Claude, "ok", "   ").await.is_err());
        assert!(remove_mcp(Provider::Codex, "-rf").await.is_err());
        assert!(plugin_action(PluginAction::Enable, "-x").await.is_err());
        assert!(plugin_action(PluginAction::Enable, "a b").await.is_err());
    }

    #[test]
    fn codex_switches_off_unpicked_servers_in_the_form_each_one_accepts() {
        let all = [
            "a".to_owned(),
            "from-config".to_owned(),
            "plugin_x".to_owned(),
        ];
        let in_config = ["from-config".to_owned()];
        assert_eq!(
            codex_disable_args(&all, &["a".to_owned()], &in_config).unwrap(),
            [
                "-c",
                "mcp_servers.from-config.enabled=false",
                "-c",
                "mcp_servers.plugin_x={command=\"true\",enabled=false}"
            ]
        );
        assert!(
            codex_disable_args(&all, &all, &in_config)
                .unwrap()
                .is_empty()
        );
        let odd = ["a".to_owned(), "b.c".to_owned()];
        assert!(
            codex_disable_args(&odd, &["a".to_owned()], &[]).is_err(),
            "an unpicked odd name fails closed"
        );
        assert!(
            codex_disable_args(&odd, &odd, &[]).unwrap().is_empty(),
            "a picked one needs no flag"
        );
    }

    #[test]
    fn codex_config_servers_come_from_table_headers_only() {
        let toml = "model = \"x\"\n[mcp_servers.figma]\nurl = \"u\"\n[mcp_servers.datagrip.env_http_headers]\nA=\"b\"\n[mcp_servers.node_repl]\n[other]\n";
        assert_eq!(
            codex_config_servers(toml),
            ["figma", "datagrip", "node_repl"]
        );
    }

    #[test]
    fn claude_config_holds_only_picked_user_servers() {
        let config = r#"{"mcpServers":{"a":{"command":"x"},"b":{"url":"https://y"}},"other":1}"#;
        let out: Value =
            serde_json::from_str(&claude_mcp_config(config, &["b".into(), "gone".into()])).unwrap();
        assert_eq!(out["mcpServers"].as_object().unwrap().len(), 1);
        assert_eq!(out["mcpServers"]["b"]["url"], "https://y");
        assert_eq!(
            claude_mcp_config("not json", &["a".into()]),
            r#"{"mcpServers":{}}"#
        );
    }
}
