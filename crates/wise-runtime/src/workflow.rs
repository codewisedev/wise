//! The command line for each workflow step.
//!
//! Agent steps run the real interactive `claude` in a terminal. Wise learns that Claude finished a
//! turn from a Stop hook passed through `--settings`: the hook touches a marker file in the run
//! directory, which the desktop app watches. Tool steps run a shell command that records its exit
//! code in a marker file. Nothing here starts a process; the terminal does.
use crate::{Error, Result};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use wise_domain::{Agent, RunExtra, Skill, Step};

/// What to run, where, and with which environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub cwd: PathBuf,
}

/// Everything a step needs from its run.
pub struct Context<'a> {
    /// The `claude` executable.
    pub claude: &'a str,
    pub run_dir: &'a Path,
    /// Where every step starts: the checkout, a folder inside it, or the user's own folder.
    pub worktree: &'a Path,
    /// Empty when the steps edit a folder directly.
    pub branch: &'a str,
    /// The folder is the user's own, not a Git checkout of it.
    pub in_place: bool,
    /// Where hand-off notes go: inside `worktree` normally; beside the run when the folder is the
    /// user's own, so nothing is left in it.
    pub notes: &'a Path,
    pub index: usize,
    pub task: &'a str,
    pub skills: &'a [Skill],
    /// The parsed `~/.claude.json`, the source of MCP server definitions.
    pub claude_config: Option<&'a Value>,
    /// The Claude conversation id of this step: given to a new session (`--session-id`) so it can
    /// be opened again, and reopened with `--resume` when `resume` is set.
    pub session: Option<Uuid>,
    /// Reopen the step's earlier conversation instead of starting a new one.
    pub resume: bool,
    /// The commit the run started from; empty when the folder has no Git history.
    pub base: &'a str,
    /// The task's other folders, which the steps may also work in, and the main one's title.
    pub extras: &'a [RunExtra],
    pub main_title: &'a str,
    /// The review comments the user chose to fix, when a Findings confirm before this step was
    /// approved.
    pub review: Option<&'a Path>,
    /// The closest earlier agent step (index, name, and whether a confirm step after it was
    /// approved): its notes are the result this step builds on.
    pub previous: Option<(usize, &'a str, bool)>,
}

/// Touched by the Stop hook each time Claude finishes a turn.
pub fn stop_marker(run_dir: &Path, index: usize) -> PathBuf {
    run_dir.join(format!("step-{index}.stop"))
}

/// Written by a tool step with its exit code.
pub fn exit_marker(run_dir: &Path, index: usize) -> PathBuf {
    run_dir.join(format!("step-{index}.exit"))
}

/// Hand-off notes live inside the worktree, so Claude can read and write them without the extra
/// "add a new directory" confirmation a directory outside it would trigger on every step.
pub fn notes_dir(worktree: &Path) -> PathBuf {
    worktree.join(".wise")
}

/// Creates the notes directory with a `.gitignore` that ignores everything in it (itself too),
/// so a later commit never picks the notes up and the user's repository settings stay untouched.
pub fn prepare_notes_dir(worktree: &Path) -> std::io::Result<()> {
    let dir = notes_dir(worktree);
    std::fs::create_dir_all(&dir)?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(ignore, "*\n")?;
    }
    Ok(())
}

/// Where an agent step is asked to leave its full result for the steps after it.
pub fn notes_file(notes_dir: &Path, index: usize, name: &str) -> PathBuf {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    notes_dir.join(format!("{:02}-{}.md", index + 1, slug.trim_matches('-')))
}

/// Where a tool step's command may save its output for a later confirm to show (`$WISE_OUTPUT`).
pub fn output_file(run_dir: &Path, index: usize) -> PathBuf {
    run_dir.join(format!("step-{index}.out"))
}

pub fn clear_markers(run_dir: &Path, index: usize) {
    let _ = std::fs::remove_file(stop_marker(run_dir, index));
    let _ = std::fs::remove_file(exit_marker(run_dir, index));
}

/// The exit code a tool step recorded, once it has exited.
pub fn exit_code(run_dir: &Path, index: usize) -> Option<i32> {
    std::fs::read_to_string(exit_marker(run_dir, index))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Single-quotes a string for `sh`.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Splits a comma- or newline-separated list, dropping blanks.
pub fn split_list(text: &str) -> Vec<String> {
    text.split([',', '\n'])
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The most of an approved earlier result that is copied into the next agent's prompt.
const MAX_RESULT_CHARS: usize = 20_000;

/// What the agent is told: the step's own instructions, the task, and where to hand off.
pub fn prompt(step: &Step, ctx: &Context) -> String {
    let notes = notes_file(ctx.notes, ctx.index, &step.name);
    let place = if ctx.in_place {
        format!(
            "You are working directly in the user's folder {}, which is not a Git repository: there is no isolated copy, so change files with care.",
            ctx.worktree.display()
        )
    } else {
        format!(
            "You are in an isolated Git working copy on branch `{}`.",
            ctx.branch
        )
    };
    let mut text = format!(
        "{}\n\n## Task\n{}\n\n## Hand-off\nThis is step \"{}\" of a Wise workflow. {place}",
        step.prompt.trim(),
        ctx.task.trim(),
        step.name,
    );
    if ctx.index > 0 {
        text.push_str(&format!(
            " Earlier steps left their notes in {}: read them first.",
            ctx.notes.display()
        ));
    }
    if let Some((index, name, approved)) = ctx.previous {
        let file = notes_file(ctx.notes, index, name);
        text.push_str(&if approved {
            format!(
                " The approved result of the earlier step \"{name}\" is {}: read it first and build on it.",
                file.display()
            )
        } else {
            format!(
                " The earlier step \"{name}\" left its result in {}: read it first and build on it.",
                file.display()
            )
        });
    }
    if let Some((index, name, true)) = ctx.previous
        && let Ok(result) = std::fs::read_to_string(notes_file(ctx.notes, index, name))
    {
        let copied: String = result.chars().take(MAX_RESULT_CHARS).collect();
        text.push_str(&format!(
            "\n\n## Approved result of \"{name}\"\n{}\n",
            copied.trim()
        ));
        // The whole prompt is one command argument, so a long result cannot all be copied in.
        if copied.len() < result.len() {
            text.push_str("\n(Cut off here. Read the file above for the rest before you start.)\n");
        }
    }
    text.push_str(&crate::place::extras_note(ctx.main_title, ctx.extras));
    if let Some(file) = ctx.review {
        text.push_str(&format!(
            " Fix only the review comments the user selected, listed in {}; change nothing else.",
            file.display()
        ));
    }
    text.push_str(&format!(
        " Before you stop, write your complete result to {}. If you made a plan, put the whole plan there, every step and detail; otherwise everything you did or found, the decisions and why, the files you touched, and any open questions. Do not summarize or shorten it: later steps see this file, not your conversation. Do not restate the task.",
        notes.display()
    ));
    text
}

/// The `--settings` value: a Stop hook that touches this step's marker file.
pub fn settings_json(run_dir: &Path, index: usize) -> String {
    let command = format!(
        "touch {}",
        shell_quote(&stop_marker(run_dir, index).to_string_lossy())
    );
    json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": command}]}]}}).to_string()
}

/// Writes the MCP configuration for the servers a step selected and returns its path.
fn write_mcp_config(step: &Step, ctx: &Context) -> Result<PathBuf> {
    let known = ctx
        .claude_config
        .and_then(|config| config["mcpServers"].as_object());
    let mut servers = serde_json::Map::new();
    for name in &step.mcp_servers {
        let definition = known.and_then(|map| map.get(name)).ok_or_else(|| {
            Error(format!(
                "MCP server \"{name}\" is not configured for Claude Code"
            ))
        })?;
        servers.insert(name.clone(), definition.clone());
    }
    let path = ctx.run_dir.join(format!("step-{}.mcp.json", ctx.index));
    std::fs::write(&path, json!({"mcpServers": servers}).to_string())?;
    Ok(path)
}

/// The step's own instructions followed by the instructions of each skill it uses.
fn system_text(step: &Step, ctx: &Context) -> Result<String> {
    let mut system = step.system_prompt.trim().to_owned();
    for id in &step.skill_ids {
        let skill = ctx
            .skills
            .iter()
            .find(|s| s.id == *id)
            .ok_or_else(|| Error("A skill used by this step no longer exists".into()))?;
        system.push_str(&format!(
            "\n\n## Skill: {}\n{}",
            skill.name,
            skill.instructions.trim()
        ));
    }
    Ok(system.trim().to_owned())
}

/// The interactive `codex` command for an agent step. Codex has no system-prompt flag, so the
/// step's instructions lead the prompt. It has no Stop hook flag either; its `notify` setting runs
/// a command when a turn ends, which touches the same marker file Claude's hook does. No sandbox
/// or approval flag is passed: Codex asks the user as it normally does. Its MCP servers come from
/// its own configuration.
pub fn codex_launch(step: &Step, ctx: &Context, program: &str, codex_home: &Path) -> Result<Launch> {
    let touch = format!(
        "touch {}",
        shell_quote(&stop_marker(ctx.run_dir, ctx.index).to_string_lossy())
    );
    // A JSON array of strings is also a TOML one, which is how `-c` reads its value.
    let notify = format!("notify={}", json!(["sh", "-c", touch, "wise"]));
    let mut args: Vec<String> = vec![];
    if ctx.resume {
        let id = crate::terminal::codex_session_in(codex_home, ctx.worktree)
            .ok_or_else(|| Error("This step has no saved Codex chat to reopen".into()))?;
        args.push("resume".into());
        args.extend(["-c".into(), notify]);
        if !step.model.trim().is_empty() {
            args.extend(["--model".into(), step.model.trim().to_owned()]);
        }
        args.push(id);
    } else {
        args.extend(["-c".into(), notify]);
        if !step.model.trim().is_empty() {
            args.extend(["--model".into(), step.model.trim().to_owned()]);
        }
        let system = system_text(step, ctx)?;
        let mut text = prompt(step, ctx);
        if !system.is_empty() {
            text = format!("## Instructions for this step\n{system}\n\n{text}");
        }
        // A prompt starting with `-` would be read as a flag.
        if text.starts_with('-') {
            text = format!("Task:\n{text}");
        }
        if text.len() > crate::terminal::MAX_PROMPT_BYTES {
            return Err(Error("The task is too long to pass on the command line".into()));
        }
        args.push(text);
    }
    Ok(Launch {
        program: program.to_owned(),
        args,
        env: HashMap::new(),
        cwd: ctx.worktree.to_owned(),
    })
}

/// The step as it runs when it has a saved agent: the agent's model, standing instructions,
/// skills, MCP servers and lean context are the starting point, and anything the step sets itself
/// wins (its model) or adds to them (its instructions, skills).
pub fn with_agent(step: &Step, agent: &Agent) -> Step {
    let mut out = step.clone();
    if out.model.trim().is_empty() {
        out.model.clone_from(&agent.model);
    }
    out.system_prompt = [agent.prompt.trim(), step.system_prompt.trim()]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n\n");
    for id in &agent.skill_ids {
        if !out.skill_ids.contains(id) {
            out.skill_ids.push(*id);
        }
    }
    if out.mcp_servers.is_empty() {
        out.mcp_servers.clone_from(&agent.mcp_servers);
    }
    out.lean_context |= agent.lean_context;
    out
}

/// The interactive `claude` command for an agent step. The prompt comes first: several flags take
/// a list and would swallow a prompt placed after them.
pub fn claude_launch(step: &Step, ctx: &Context) -> Result<Launch> {
    // Reopening a conversation sends no prompt: the user picks up where the agent left off.
    let resume = ctx.resume.then_some(ctx.session).flatten();
    let mut args = match resume {
        Some(id) => vec!["--resume".into(), id.to_string()],
        None => vec![prompt(step, ctx)],
    };
    args.extend([
        "--name".into(),
        format!("Wise · {}", step.name),
        "--settings".into(),
        settings_json(ctx.run_dir, ctx.index),
    ]);
    if resume.is_none()
        && let Some(id) = ctx.session
    {
        args.extend(["--session-id".into(), id.to_string()]);
    }
    let mut flag = |name: &str, value: &str| {
        if !value.trim().is_empty() {
            args.push(name.into());
            args.push(value.trim().to_owned());
        }
    };
    flag("--model", &step.model);
    flag("--permission-mode", &step.permission_mode);
    flag(
        "--allowed-tools",
        &split_list(&step.allowed_tools).join(","),
    );
    flag(
        "--disallowed-tools",
        &split_list(&step.disallowed_tools).join(","),
    );
    let system = system_text(step, ctx)?;
    flag("--append-system-prompt", system.trim());
    for dir in &step.plugin_dirs {
        flag("--plugin-dir", dir);
    }
    for dir in &step.add_dirs {
        flag("--add-dir", dir);
    }
    for extra in ctx.extras {
        flag("--add-dir", &extra.path.to_string_lossy());
    }
    if ctx.in_place {
        // The notes sit outside the user's folder, so Claude needs access to them.
        flag("--add-dir", &ctx.notes.to_string_lossy());
    }
    if step.disable_skills {
        args.push("--disable-slash-commands".into());
    }
    if step.lean_context {
        args.extend(["--setting-sources".into(), "project".into()]);
    }
    if !step.mcp_servers.is_empty() {
        let path = write_mcp_config(step, ctx)?;
        args.extend([
            "--mcp-config".into(),
            path.to_string_lossy().into_owned(),
            "--strict-mcp-config".into(),
        ]);
    }
    args.extend(step.extra_args.split_whitespace().map(str::to_owned));
    Ok(Launch {
        program: ctx.claude.to_owned(),
        args,
        env: HashMap::new(),
        cwd: ctx.worktree.to_owned(),
    })
}

/// A tool step: a login shell, so tools in `~/.local/bin` are found, that records its exit code.
/// The command runs in a subshell, so an `exit` inside it still lets the exit code be recorded.
pub fn tool_launch(step: &Step, ctx: &Context) -> Launch {
    let marker = shell_quote(&exit_marker(ctx.run_dir, ctx.index).to_string_lossy());
    let script = format!(
        "(\n{}\n) > >(tee -i {log}) 2>&1\ncode=$?\nprintf '%s' \"$code\" > {marker}\necho\necho \"[wise] {} exited with code $code\"\nexit $code",
        step.command.trim(),
        step.name.replace(['"', '$', '`', '\\'], ""),
        // Kept for the run's history; the terminal's own text is gone once Wise closes.
        log = shell_quote(
            &output_file(ctx.run_dir, ctx.index)
                .with_extension("log")
                .to_string_lossy()
        ),
    );
    Launch {
        program: "bash".into(),
        args: vec!["-lc".into(), script],
        // For commands that need the run's context, such as a code review of what it changed.
        env: HashMap::from([
            ("WISE_BASE".to_owned(), ctx.base.to_owned()),
            (
                "WISE_OUTPUT".to_owned(),
                output_file(ctx.run_dir, ctx.index)
                    .to_string_lossy()
                    .into_owned(),
            ),
        ]),
        cwd: ctx.worktree.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn ctx<'a>(dir: &'a Path, skills: &'a [Skill], config: Option<&'a Value>) -> Context<'a> {
        Context {
            claude: "claude",
            run_dir: dir,
            worktree: Path::new("/wt"),
            branch: "wise/wf-1",
            in_place: false,
            notes: Path::new("/wt/.wise"),
            index: 2,
            task: "  Add dark mode  ",
            skills,
            claude_config: config,
            session: None,
            resume: false,
            previous: None,
            base: "abc123",
            extras: &[],
            main_title: "",
            review: None,
        }
    }

    fn value_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|a| a == flag)
            .map(|i| args[i + 1].as_str())
    }

    #[test]
    fn a_codex_step_signals_its_turn_end_through_notify_and_leads_with_its_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let mut step = Step::agent("Plan", "Make a plan.", "");
        step.model = "gpt-x".into();
        step.system_prompt = "Be brief.".into();
        let home = tempfile::tempdir().unwrap();
        let launch =
            codex_launch(&step, &ctx(dir.path(), &[], None), "/opt/codex", home.path()).unwrap();
        assert_eq!(launch.program, "/opt/codex");
        assert_eq!(launch.args[0], "-c");
        let marker = stop_marker(dir.path(), 2).to_string_lossy().into_owned();
        let notify: Value =
            serde_json::from_str(launch.args[1].strip_prefix("notify=").unwrap()).unwrap();
        assert_eq!(notify[2], format!("touch '{marker}'"));
        assert_eq!(value_after(&launch.args, "--model"), Some("gpt-x"));
        let text = launch.args.last().unwrap();
        assert!(text.starts_with("## Instructions for this step\nBe brief."));
        assert!(text.contains("Make a plan."));
        // Reopening needs a saved Codex chat in the folder; none exists here.
        let mut reopen = ctx(dir.path(), &[], None);
        reopen.resume = true;
        assert!(codex_launch(&step, &reopen, "codex", home.path()).is_err());
    }

    #[test]
    fn a_steps_agent_supplies_defaults_the_step_can_override_or_add_to() {
        let skill = Uuid::new_v4();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "A".into(),
            provider: wise_domain::Provider::Claude,
            executable: "/opt/claude".into(),
            arguments: vec![],
            model: "sonnet".into(),
            prompt: "Be brief.".into(),
            service_skills: vec![],
            mcp_servers: vec!["gitnexus".into()],
            lean_context: true,
            avatar: Default::default(),
            skill_ids: vec![skill],
        };
        let mut step = Step::agent("Write", "Do it", "");
        let merged = with_agent(&step, &agent);
        assert_eq!(merged.model, "sonnet");
        assert_eq!(merged.system_prompt, "Be brief.");
        assert_eq!(merged.skill_ids, [skill]);
        assert_eq!(merged.mcp_servers, ["gitnexus"]);
        assert!(merged.lean_context);
        step.model = "opus".into();
        step.system_prompt = "Plan first.".into();
        let merged = with_agent(&step, &agent);
        assert_eq!(merged.model, "opus");
        assert_eq!(merged.system_prompt, "Be brief.\n\nPlan first.");
    }

    #[test]
    fn an_agent_command_puts_the_prompt_first_and_maps_options_onto_flags() {
        let dir = tempfile::tempdir().unwrap();
        let skill = Skill {
            id: Uuid::new_v4(),
            name: "Style".into(),
            instructions: " Keep it tidy. ".into(),
        };
        let mut step = Step::agent("Plan it", "Make a plan.", "plan");
        step.model = "opus".into();
        step.allowed_tools = "Read, Bash(git diff:*)\nGrep".into();
        step.disallowed_tools = "WebFetch".into();
        step.system_prompt = "Be brief.".into();
        step.skill_ids = vec![skill.id];
        step.plugin_dirs = vec!["/p1".into(), "/p2".into()];
        step.add_dirs = vec!["/extra".into()];
        step.disable_skills = true;
        step.lean_context = true;
        step.extra_args = "--effort high".into();
        let skills = [skill];

        let launch = claude_launch(&step, &ctx(dir.path(), &skills, None)).unwrap();

        assert_eq!(launch.program, "claude");
        assert_eq!(launch.cwd, Path::new("/wt"));
        let args = &launch.args;
        assert!(
            args[0].starts_with("Make a plan."),
            "prompt is first: {args:?}"
        );
        assert!(args[0].contains("## Task\nAdd dark mode\n"));
        assert!(args[0].contains("branch `wise/wf-1`"));
        assert!(
            args[0].contains("Earlier steps left their notes"),
            "step 3 reads earlier notes"
        );
        assert!(args[0].contains("03-plan-it.md"));
        assert_eq!(value_after(args, "--name"), Some("Wise · Plan it"));
        assert_eq!(value_after(args, "--model"), Some("opus"));
        assert_eq!(value_after(args, "--permission-mode"), Some("plan"));
        assert_eq!(
            value_after(args, "--allowed-tools"),
            Some("Read,Bash(git diff:*),Grep"),
            "one comma-joined value, so a list flag cannot swallow later arguments"
        );
        assert_eq!(value_after(args, "--disallowed-tools"), Some("WebFetch"));
        let system = value_after(args, "--append-system-prompt").unwrap();
        assert!(
            system.starts_with("Be brief.") && system.contains("## Skill: Style\nKeep it tidy.")
        );
        assert_eq!(args.iter().filter(|a| *a == "--plugin-dir").count(), 2);
        let dirs: Vec<_> = args
            .iter()
            .enumerate()
            .filter(|(_, a)| *a == "--add-dir")
            .map(|(i, _)| args[i + 1].as_str())
            .collect();
        assert_eq!(dirs, ["/extra"], "only the step's own directories");
        assert!(args.contains(&"--disable-slash-commands".to_owned()));
        let at = args
            .iter()
            .position(|a| a == "--setting-sources")
            .expect("lean flag");
        assert_eq!(
            args[at + 1],
            "project",
            "lean context limits settings to the project"
        );
        assert_eq!(
            &args[args.len() - 2..],
            ["--effort", "high"],
            "extra flags last"
        );
        assert!(!args.contains(&"--mcp-config".to_owned()));
    }

    #[test]
    fn empty_options_add_no_flags() {
        let dir = tempfile::tempdir().unwrap();
        let step = Step::agent("A", "Do it.", "");
        let launch = claude_launch(&step, &ctx(dir.path(), &[], None)).unwrap();
        let flags: Vec<_> = launch.args.iter().filter(|a| a.starts_with("--")).collect();
        assert_eq!(flags, ["--name", "--settings"]);
    }

    #[test]
    fn the_stop_hook_touches_the_marker_even_when_the_path_has_quotes_and_spaces() {
        let dir = PathBuf::from("/tmp/it's a dir");
        let settings: Value = serde_json::from_str(&settings_json(&dir, 4)).unwrap();
        let hook = &settings["hooks"]["Stop"][0]["hooks"][0];
        assert_eq!(hook["type"], "command");
        let command = hook["command"].as_str().unwrap();
        assert_eq!(command, r"touch '/tmp/it'\''s a dir/step-4.stop'");

        let real = tempfile::tempdir().unwrap().keep().join("it's here");
        std::fs::create_dir_all(&real).unwrap();
        let settings: Value = serde_json::from_str(&settings_json(&real, 4)).unwrap();
        let command = settings["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(
            std::process::Command::new("sh")
                .args(["-c", command])
                .status()
                .unwrap()
                .success()
        );
        assert!(
            stop_marker(&real, 4).is_file(),
            "the real shell ran the hook"
        );
        clear_markers(&real, 4);
        assert!(!stop_marker(&real, 4).exists());
    }

    #[test]
    fn selected_mcp_servers_are_written_to_a_strict_config_and_unknown_ones_are_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let config = json!({"mcpServers": {
            "github": {"type": "http", "url": "https://example/mcp"},
            "other": {"command": "x"}
        }});
        let mut step = Step::agent("A", "p", "");
        step.mcp_servers = vec!["github".into()];
        let launch = claude_launch(&step, &ctx(dir.path(), &[], Some(&config))).unwrap();
        let path = value_after(&launch.args, "--mcp-config").unwrap();
        assert!(launch.args.contains(&"--strict-mcp-config".to_owned()));
        let written: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            written["mcpServers"],
            json!({"github": {"type": "http", "url": "https://example/mcp"}})
        );

        step.mcp_servers = vec!["missing".into()];
        let error = claude_launch(&step, &ctx(dir.path(), &[], Some(&config))).unwrap_err();
        assert!(error.0.contains("\"missing\""));
        assert!(
            claude_launch(&step, &ctx(dir.path(), &[], None)).is_err(),
            "no Claude config at all"
        );
    }

    #[test]
    fn a_missing_skill_stops_the_launch_instead_of_silently_dropping_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut step = Step::agent("A", "p", "");
        step.skill_ids = vec![Uuid::new_v4()];
        assert!(claude_launch(&step, &ctx(dir.path(), &[], None)).is_err());
    }

    #[test]
    fn a_tool_step_records_its_exit_code_for_success_and_failure() {
        let dir = tempfile::tempdir().unwrap();
        for (command, expected) in [("echo hi", 0), ("exit 7", 7), ("false", 1)] {
            let mut step = Step::tool("Graph \"x\" $HOME", command);
            step.name = format!("{} `id`", step.name);
            let mut context = ctx(dir.path(), &[], None);
            context.worktree = dir.path();
            clear_markers(dir.path(), 2);
            assert_eq!(exit_code(dir.path(), 2), None, "no code before it runs");
            let launch = tool_launch(&step, &context);
            assert_eq!(launch.program, "bash");
            let output = std::process::Command::new(&launch.program)
                .args(&launch.args)
                .current_dir(&launch.cwd)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(expected), "{command}");
            assert_eq!(exit_code(dir.path(), 2), Some(expected));
            assert!(output_file(dir.path(), 2).with_extension("log").exists());
            let shown = String::from_utf8_lossy(&output.stdout);
            assert!(
                shown.contains(&format!("exited with code {expected}")),
                "{shown}"
            );
            assert!(!shown.contains("uid="), "a step name is never executed");
        }
    }

    #[test]
    fn lists_split_on_commas_and_newlines_and_drop_blanks() {
        assert_eq!(split_list(" a, b ,,\n c\n"), ["a", "b", "c"]);
        assert!(split_list("  \n ,").is_empty());
    }

    #[test]
    fn notes_live_in_an_ignored_folder_inside_the_worktree_and_never_show_in_git() {
        let tmp = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(tmp.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        git(&["init", "-q"]);
        prepare_notes_dir(tmp.path()).unwrap();
        prepare_notes_dir(tmp.path()).unwrap();
        let notes = notes_file(&notes_dir(tmp.path()), 0, "Plan");
        assert_eq!(notes, tmp.path().join(".wise/01-plan.md"));
        std::fs::write(&notes, "the plan").unwrap();
        assert_eq!(
            git(&["status", "--porcelain"]),
            "",
            "notes are invisible to git"
        );
        assert_eq!(
            std::fs::read_to_string(tmp.path().join(".wise/.gitignore")).unwrap(),
            "*\n"
        );
    }

    #[test]
    fn steps_pass_on_the_whole_result_and_say_when_the_prompt_copy_is_cut() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("notes");
        std::fs::create_dir(&notes).unwrap();
        let mut context = ctx(dir.path(), &[], None);
        context.notes = &notes;
        context.previous = Some((0, "Plan", true));
        context.index = 2;
        let step = Step::agent("Implement", "Build it.", "");
        let plan = notes_file(&notes, 0, "Plan");
        std::fs::write(&plan, "every step").unwrap();
        let whole = prompt(&step, &context);
        assert!(whole.contains("write your complete result") && !whole.contains("Cut off"));
        std::fs::write(&plan, "x".repeat(MAX_RESULT_CHARS + 1)).unwrap();
        assert!(prompt(&step, &context).contains("Cut off here. Read the file above"));
    }

    #[test]
    fn working_in_the_users_own_folder_keeps_notes_outside_it_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("notes");
        let mut context = ctx(dir.path(), &[], None);
        context.in_place = true;
        context.branch = "";
        context.notes = &notes;
        let launch = claude_launch(&Step::agent("Write", "Do it", ""), &context).unwrap();
        assert!(launch.args[0].contains("working directly in the user's folder"));
        assert!(!launch.args[0].contains("branch"));
        assert!(launch.args[0].contains(&notes.display().to_string()));
        assert_eq!(
            value_after(&launch.args, "--add-dir"),
            Some(notes.to_str().unwrap())
        );
    }

    #[test]
    fn a_step_names_the_approved_result_of_the_earlier_agent_and_keeps_its_own_session() {
        let dir = tempfile::tempdir().unwrap();
        let session = Uuid::new_v4();
        let mut context = ctx(dir.path(), &[], None);
        context.previous = Some((0, "Plan", true));
        context.session = Some(session);
        let step = Step::agent("Implement", "Build it.", "");
        let args = claude_launch(&step, &context).unwrap().args;
        assert!(
            args[0]
                .contains("approved result of the earlier step \"Plan\" is /wt/.wise/01-plan.md"),
            "{}",
            args[0]
        );
        assert_eq!(
            value_after(&args, "--session-id"),
            Some(session.to_string().as_str())
        );
        assert!(!args.contains(&"--resume".to_owned()));
        assert!(args[0].contains("read it first and build on it"));
        // The approved note itself is part of the prompt, so it is visible in the terminal too.
        std::fs::create_dir_all(dir.path().join("n")).unwrap();
        std::fs::write(dir.path().join("n/01-plan.md"), "Step one: do it.").unwrap();
        let notes = dir.path().join("n");
        context.notes = &notes;
        let shown = claude_launch(&step, &context).unwrap().args;
        assert!(shown[0].contains("## Approved result of \"Plan\"\nStep one: do it."));
        context.notes = Path::new("/wt/.wise");
        // With no approved gate in between, it is not called approved.
        context.previous = Some((0, "Plan", false));
        let loose = claude_launch(&step, &context).unwrap().args;
        assert!(
            loose[0].contains("left its result in /wt/.wise/01-plan.md"),
            "{}",
            loose[0]
        );
        assert!(!loose[0].contains("approved result"));
        // A first step has no earlier result to point at.
        context.previous = None;
        context.index = 0;
        assert!(!claude_launch(&step, &context).unwrap().args[0].contains("approved result"));
    }

    #[test]
    fn reopening_a_step_resumes_its_conversation_without_a_new_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let session = Uuid::new_v4();
        let mut context = ctx(dir.path(), &[], None);
        context.session = Some(session);
        context.resume = true;
        let mut step = Step::agent("Plan", "Make a plan.", "plan");
        step.model = "opus".into();
        let args = claude_launch(&step, &context).unwrap().args;
        assert_eq!(&args[..2], ["--resume".to_owned(), session.to_string()]);
        assert!(
            !args.iter().any(|a| a.contains("Make a plan.")),
            "no prompt is sent"
        );
        assert!(
            !args.contains(&"--session-id".to_owned()),
            "resume and session-id never mix"
        );
        assert_eq!(value_after(&args, "--model"), Some("opus"));
        assert!(
            value_after(&args, "--settings")
                .unwrap()
                .contains("step-2.stop"),
            "the Stop hook still fires"
        );
        // Without a stored session there is nothing to resume: start a new conversation.
        context.session = None;
        assert!(claude_launch(&step, &context).unwrap().args[0].starts_with("Make a plan."));
    }

    #[test]
    fn a_tool_step_gets_the_runs_base_commit_and_an_output_file_and_a_fix_step_the_chosen_comments()
    {
        let dir = tempfile::tempdir().unwrap();
        let mut context = ctx(dir.path(), &[], None);
        let tool = Step::coderabbit();
        let launch = tool_launch(&tool, &context);
        assert_eq!(launch.env["WISE_BASE"], "abc123");
        assert_eq!(
            launch.env["WISE_OUTPUT"],
            dir.path().join("step-2.out").to_string_lossy()
        );
        assert!(
            launch.args[1]
                .contains("coderabbit review --agent --fresh --base-commit \"$WISE_BASE\"")
        );
        assert!(launch.args[1].contains("tee \"$WISE_OUTPUT\""));

        let file = Path::new("/wt/.wise/04-review-selection.md");
        context.review = Some(file);
        let step = Step::agent("Fix", "Fix.", "");
        let prompt = &claude_launch(&step, &context).unwrap().args[0];
        assert!(
            prompt.contains("listed in /wt/.wise/04-review-selection.md; change nothing else"),
            "{prompt}"
        );
        context.review = None;
        assert!(!claude_launch(&step, &context).unwrap().args[0].contains("review comments"));
    }

    #[test]
    fn a_task_spanning_two_folders_gives_the_agent_the_second_one_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let extras = [RunExtra {
            title: "Frontend".into(),
            root: "/fe-copy".into(),
            path: "/fe-copy/app".into(),
            base: "abc".into(),
            in_place: false,
        }];
        let mut context = ctx(dir.path(), &[], None);
        context.extras = &extras;
        context.main_title = "Backend";
        let step = Step::agent("Build", "Build it.", "");
        let launch = claude_launch(&step, &context).unwrap();
        let at = launch
            .args
            .iter()
            .position(|a| a == "--add-dir")
            .expect("an extra folder");
        assert_eq!(launch.args[at + 1], "/fe-copy/app");
        let prompt = &launch.args[0];
        assert!(prompt.contains("spans more than one folder"), "{prompt}");
        assert!(
            prompt.contains("(Backend)")
                && prompt.contains("Frontend: /fe-copy/app (isolated copy)"),
            "{prompt}"
        );
        // One folder only: nothing is said about others.
        context.extras = &[];
        let single = &claude_launch(&step, &context).unwrap().args[0];
        assert!(!single.contains("more than one folder"));
    }
}
