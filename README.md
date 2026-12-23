![Wise: hand off the work, keep the final say. The Wise robot beside a finished task that waits for approval](docs/cover.png)

# Wise

A native Rust workspace for projects, issues, and coding agents on one computer.

Wise stores application data locally and launches installed agents in isolated Git worktrees, in a folder you pick, or in private scratch space. It has no application server, account system, telemetry, or dependency on Multica services. Provider CLIs may use the internet and their existing accounts.

![Overview: what needs you, due dates, activity, run health and token usage](docs/screenshots/overview.png)

## Run

Requirements: Rust 1.95 or newer, Git, and a working desktop session. Linux needs X11 or Wayland and system fonts. SQLite is bundled; GTK is not required. A StatusNotifierItem-compatible system tray is used on Linux (GNOME may require an AppIndicator extension).

```sh
cargo run --locked --release -p wise-desktop
```

Use `--release` for everyday use. Wise draws on the GPU (wgpu) and runs animations at your display's refresh rate; with no usable GPU it falls back to a CPU renderer, which is slower, especially in an unoptimized debug build. Wise prefers the low-power (integrated) GPU; set `WGPU_POWER_PREF=high` to use the discrete one. Set `ICED_BACKEND=tiny-skia` to force the CPU renderer. (Debug builds optimize dependencies, so they are usable, just not as fast.)

Packaged releases use the slower, more heavily optimized `dist` profile (`scripts/package-linux.sh`); everyday `--release` builds link in seconds.

Authenticate Codex or Claude Code using its own CLI before running it through Wise. The Fixture agent provides a deterministic, offline execution test without contacting a provider. No agent CLI is downloaded automatically.

1. Under **Projects**, create a project with a title and description, then optionally add resources: folders (Git repositories or not), GitHub/GitLab repositories, links and documents. None is required; a marketing or media project can have no folder at all.
2. Select the project and create an issue under Issues.
3. Select the issue, choose **One agent** or **Workflow**, choose where to work (tick one folder, or several for a task that spans a backend and a frontend; a Git folder runs in an isolated copy, a plain folder is edited directly; **No folder** uses a private scratch space), and click Run.
4. Open the run to inspect its transcript and Git diff. For a Git folder or scratch space, changes remain in the displayed worktree until you decide what to do with them. A plain folder is edited directly, so it has no diff: that is the one choice that touches your real files, and Wise refuses it if another run is already editing the same folder or if the folder holds Wise's own data.

Codex runs with its workspace-write sandbox. Claude retains its default permission mode. Wise adds no bypass flags. A denied or unavailable permission is reported through the provider transcript. Built-in adapters deliberately ignore custom extra argv flags; use Custom CLI only for an explicitly configured executable. Custom CLIs receive the prompt on stdin; arguments are a JSON array, never a shell command string.

## Workflows

Auto → Workflows chains agent, confirm and tool steps as a flowchart (start from the Engineering template: plan, implement, review, pull request, then `graphify update .`, each agent step followed by a confirmation). A workflow is global: it has no project or folder of its own. Open a task, choose the workflow and where the task works, and press Run workflow; it works in the task's folders (all of them when the task ticks several), or private scratch space. A project needs no repository. Runs lists earlier workflow runs; open one to step through what each step left behind.

**Lean context.** Agents and workflow steps can opt in to Claude Code's `--setting-sources project`: it reads only the project's own settings and skips your user-level plugins, hooks, global instructions and permission allows. In one measured short prompt this took input from about 104k to about 20k tokens (same model). It is off by default, and plugin skills you picked do not load under it. Wise only orchestrates: every agent runs as the real interactive `claude` in a terminal inside Wise, with the flags, MCP servers, skills and plugins you set on the step, and every tool runs as a shell command there too. Each run gets its own Git worktree and branch, so your working copy is untouched.

- Claude asks to trust a folder it hasn't seen (answer in the terminal; the default is "No, exit", which ends the step). Claude's own prompt says trusting a folder in a repository covers the whole repository, so worktrees of a repository you already trust should not ask again; I have not watched that second run.
- A plan summary's text and each CodeRabbit comment are editable at the gate; what you leave there is what the next agent reads. A code diff is read-only, but each file has **Open in VS Code** (it runs `code`; set `WISE_EDITOR` to use another editor).
- A confirm step waits for you and shows one of three things, set on the step under "What the user reviews": **Plan summary** (the agent's written result), **Code changes** (changed files on the left, a red and green diff of each on the right, measured against the commit the run started from) or **Review findings** (CodeRabbit's comments, each with a checkbox; Approve sends only the ticked ones to the next agent). Request changes returns to the previous agent's terminal; when it stops again the gate reopens.
- The Engineering template runs CodeRabbit (`coderabbit review --agent`) after the review agent, then a findings gate, then an agent that fixes only the chosen comments. CodeRabbit uploads the diff to its service and uses your account's review quota; sign in first with `coderabbit auth login`. Add it to your own workflows with **+ CodeRabbit review**. A findings gate has no Request changes (the comments come from a tool, not a chat): untick what you do not want fixed, or press None.
- Workflows you saved earlier keep plain summary gates; switch a gate's "What the user reviews" to get the diff or findings view.
- The pull-request step pushes and opens a pull request for real, so keep its confirmation in place.
- Closing the window keeps a running workflow alive in the tray; Quit hangs up its terminals and marks the run interrupted. A run is never restarted automatically.

## Desktop pet

Settings → Appearance → Desktop pet puts a small robot on your desktop. It types while agents work, waves when something waits for your approval, and tells you each notification. Click it to open Wise at the right page, drag it anywhere, right-click it to hide it. It stays only while Wise runs (also from the tray). On a Wayland desktop it needs XWayland, which GNOME and KDE include; without it the pet cannot stay on top or remember its place.

## Data and backups

Data lives in the OS application-data directory (Linux: `~/.local/share/wise`) or the directory set by `WISE_DATA_DIR`. The Settings screen shows the exact path. Only one Wise instance may own a data directory.

ClickUp and Trello sync is optional and the only feature that contacts a service by itself: connect in Settings → Services, then set it up under Auto → Board sync. Tokens live in the system keychain, not in Wise's data or backups. Without a connection nothing leaves the computer.

Create a backup from Settings using a new destination filename. Preserve both the database file and its sibling `.attachments` directory. Backups cover application records, transcripts, and attachment files. They do **not** copy repositories, retained Git worktrees, provider-managed sessions, or credentials. Restored run history keeps the original worktree paths; review and resume require those original paths and provider sessions to remain available.

Restore with Wise closed into a fresh data directory:

```sh
WISE_DATA_DIR=/new/data/directory cargo run --locked -p wise-desktop -- --restore-backup /path/backup.db
```

Unfinished runs become Interrupted on restart and are never silently rerun. After an abrupt OS/application failure, inspect retained worktrees (and any folder a run was editing directly) and any surviving tools before explicitly retrying. Orderly cancellation and Quit stop owned process groups; Linux also tracks observed descendants. This is process supervision, not a security sandbox for arbitrary third-party CLIs.

Closing the window keeps Wise running when its tray is available. If tray registration fails, Wise keeps the window visible so work remains accessible. Quit cancels runs and waits for durable final state. Schedules run only while Wise is alive. Missed occurrences after sleep/downtime are reported and skipped.

## Verification

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Default tests use only deterministic fixtures, temporary repositories, and local processes. Opt-in live tests use installed provider accounts:

```sh
WISE_RUN_LIVE_AGENTS=1 cargo test -p wise-runtime --test local_flows live_ -- --ignored --nocapture
```

Generate original demo data in a new directory:

```sh
cargo run -p wise-runtime --example seed_demo -- /tmp/wise-demo
WISE_DATA_DIR=/tmp/wise-demo cargo run -p wise-desktop
```

See [feature inventory](docs/FEATURES.md), [architecture](docs/ARCHITECTURE.md), and [verification record](docs/VERIFICATION.md) for precise implementation and verification boundaries.
