//! One agent run in a real terminal: Wise prepares the folder, prompt, model, MCP servers, skills
//! and attached files, then opens the actual `claude` or `codex` CLI for the user to work in.
use super::{Message, Wise};
use iced::{Subscription, Task};
use iced_term::{
    Command as TermCommand, Terminal, TerminalView,
    settings::{BackendSettings, FontSettings, Settings},
};
use uuid::Uuid;
use wise_domain::RunState;
use wise_runtime::workflow::Launch;

/// Terminal ids share iced_term's namespace with the workflow terminals, which count up from 1.
const FIRST_ID: u64 = 1_000_000;

#[derive(Debug, Clone)]
pub enum Msg {
    /// The engine prepared the run; open its terminal.
    Started(Result<(Uuid, Launch), String>),
    Term(iced_term::Event),
    /// Close the terminal of this run (hangs up its process).
    Close(Uuid),
}

pub struct Session {
    pub run_id: Uuid,
    pub terminal: Terminal,
    /// The process has exited; the screen stays readable until the tab is closed.
    pub ended: bool,
    /// The exit code the CLI reported just before the terminal closed.
    pub exit_code: Option<i32>,
}

#[derive(Default)]
pub struct State {
    pub list: Vec<Session>,
    next_id: u64,
}

/// Builds a terminal for `launch`; shared with the workflow terminals.
pub fn spawn_terminal(id: u64, launch: &Launch) -> Result<Terminal, String> {
    let mut env = launch.env.clone();
    env.insert("TERM".into(), "xterm-256color".into());
    env.insert("COLORTERM".into(), "truecolor".into());
    Terminal::new(
        id,
        Settings {
            font: FontSettings {
                size: 13.0,
                ..FontSettings::default()
            },
            backend: BackendSettings {
                program: launch.program.clone(),
                args: launch.args.clone(),
                env,
                working_directory: Some(launch.cwd.clone()),
            },
            ..Settings::default()
        },
    )
    .map_err(|e| e.to_string())
}

impl State {
    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch(self.list.iter().map(|s| {
            s.terminal
                .subscription()
                .map(|e| Message::Session(Msg::Term(e)))
        }))
    }
    pub fn get(&self, run: Uuid) -> Option<&Session> {
        self.list.iter().find(|s| s.run_id == run)
    }
    pub fn view(&self, run: Uuid) -> Option<iced::Element<'_, Message>> {
        let session = self.get(run)?;
        Some(TerminalView::show(&session.terminal).map(|e| Message::Session(Msg::Term(e))))
    }
    /// Processes still running in a terminal: closing the window must not end them.
    pub fn has_live(&self) -> bool {
        self.list.iter().any(|s| !s.ended)
    }
    /// On Quit: dropping the terminals hangs up their processes. Returns their runs.
    pub fn close_all(&mut self) -> Vec<Uuid> {
        self.list.drain(..).map(|s| s.run_id).collect()
    }
}

impl Wise {
    pub(super) fn session_update(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Started(Err(error)) => {
                self.busy = false;
                self.error = error;
                Task::none()
            }
            Msg::Started(Ok((run_id, launch))) => {
                self.busy = false;
                // A tab left open for this run is replaced by the reopened chat.
                self.sessions.list.retain(|s| s.run_id != run_id);
                self.sessions_next_id();
                let id = FIRST_ID + self.sessions.next_id;
                match spawn_terminal(id, &launch) {
                    Ok(terminal) => {
                        let focus = TerminalView::focus(terminal.widget_id().clone());
                        self.sessions.list.push(Session {
                            run_id,
                            terminal,
                            ended: false,
                            exit_code: None,
                        });
                        self.show_terminal(run_id);
                        Task::batch([focus, self.refresh_snapshot()])
                    }
                    Err(error) => {
                        self.error = format!("Could not open the terminal: {error}");
                        self.finish_session(run_id, RunState::Failed, Some(error))
                    }
                }
            }
            Msg::Term(iced_term::Event::BackendCall(id, command)) => {
                let Some(session) = self.sessions.list.iter_mut().find(|s| s.terminal.id == id)
                else {
                    return Task::none();
                };
                if let iced_term::BackendCommand::ProcessAlacrittyEvent(
                    iced_term::AlacrittyEvent::ChildExit(code),
                ) = &command
                {
                    session.exit_code = Some(*code);
                }
                let action = session
                    .terminal
                    .handle(TermCommand::ProxyToBackend(command));
                if action == iced_term::actions::Action::Shutdown && !session.ended {
                    session.ended = true;
                    let run_id = session.run_id;
                    // A CLI that errors out (a refused flag, a usage limit) is not a success.
                    let (state, error) = match session.exit_code {
                        Some(0) => (RunState::Completed, None),
                        Some(code) => (
                            RunState::Failed,
                            Some(format!("The agent exited with code {code}")),
                        ),
                        None => (
                            RunState::Interrupted,
                            Some("The agent ended without an exit code".into()),
                        ),
                    };
                    return self.finish_session(run_id, state, error);
                }
                Task::none()
            }
            Msg::Close(run_id) => {
                let Some(at) = self.sessions.list.iter().position(|s| s.run_id == run_id) else {
                    return Task::none();
                };
                let session = self.sessions.list.remove(at);
                if self.terminal_run == Some(run_id) {
                    self.terminal_run = None;
                }
                if session.ended {
                    return Task::none();
                }
                // Dropping the terminal hangs up the process; closing early is a user stop.
                drop(session);
                self.finish_session(run_id, RunState::Cancelled, None)
            }
        }
    }
    fn sessions_next_id(&mut self) {
        self.sessions.next_id += 1;
    }
    fn show_terminal(&mut self, run_id: Uuid) {
        self.terminal_run = Some(run_id);
        self.show_workflow = false;
        self.run = Some(run_id);
        self.page = super::Page::Runs;
        self.close_modal();
    }
    fn finish_session(
        &mut self,
        run_id: Uuid,
        state: RunState,
        error: Option<String>,
    ) -> Task<Message> {
        let engine = self.engine.clone();
        Task::perform(
            async move {
                let _ = engine.finish_terminal(run_id, state, error).await;
            },
            |_| Message::Tick,
        )
    }
    fn refresh_snapshot(&self) -> Task<Message> {
        let engine = self.engine.clone();
        Task::perform(
            async move { engine.snapshot().await.map_err(|e| e.0) },
            Message::Snapshot,
        )
    }
    /// Opens the issue's agent run in a terminal instead of the background.
    pub(super) fn open_terminal(&mut self) -> Task<Message> {
        let (Some(issue_id), Some(agent_id)) = (self.issue, self.assigned_agent) else {
            self.error = "Select an issue and agent first".into();
            return Task::none();
        };
        let issue = self.current_issue().cloned();
        let project = issue.as_ref().map(|i| i.project_id).unwrap_or_default();
        let resource_id = issue
            .as_ref()
            .map_or_else(|| self.default_place(project), |i| self.issue_places(i).0);
        let conflict = match &issue {
            Some(issue) => self.issue_conflict(issue),
            None => self.folder_conflict(project, resource_id),
        };
        if let Some(message) = conflict {
            self.error = message;
            return Task::none();
        }
        if self.busy {
            return Task::none();
        }
        self.busy = true;
        let engine = self.engine.clone();
        let prompt = self.prompt.clone();
        Task::perform(
            async move {
                engine
                    .start_terminal(issue_id, agent_id, prompt, resource_id)
                    .await
                    .map_err(|e| e.0)
            },
            |r| Message::Session(Msg::Started(r)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::TrayState;
    use wise_domain::*;

    /// iced_term's event proxy blocks on a channel, which tokio forbids on a runtime worker.
    /// The task `update` returns is run to the end, as the real app's runtime would.
    async fn send(app: &mut Wise, msg: Message) {
        let task = tokio::task::block_in_place(|| app.update(msg));
        if let Some(mut stream) = iced_runtime::task::into_stream(task) {
            use iced::futures::StreamExt;
            while stream.next().await.is_some() {}
        }
    }

    async fn harness(script: &str) -> (tempfile::TempDir, Wise, Uuid, Uuid) {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("agent.sh");
        std::fs::write(&exe, script).unwrap();
        std::process::Command::new("chmod")
            .arg("+x")
            .arg(&exe)
            .status()
            .unwrap();
        let engine =
            wise_runtime::Engine::open(tmp.path().join("data"), tokio::runtime::Handle::current())
                .unwrap();
        engine
            .execute(Command::CreateProject {
                name: "Marketing".into(),
                description: String::new(),
                color: String::new(),
            })
            .await
            .unwrap();
        let project_id = engine.snapshot().await.unwrap().projects[0].id;
        engine
            .execute(Command::CreateIssue {
                project_id,
                title: "Write the launch post".into(),
                description: "Short and friendly".into(),
                labels: vec![],
                due_at: None,
                remind_at: None,
            })
            .await
            .unwrap();
        let agent = Agent {
            id: Uuid::new_v4(),
            name: "Writer".into(),
            provider: Provider::Claude,
            executable: exe.to_string_lossy().into_owned(),
            arguments: vec![],
            model: "sonnet".into(),
            prompt: "Be brief.".into(),
            service_skills: vec![],
            mcp_servers: vec![],
            lean_context: false,
            avatar: Default::default(),
            skill_ids: vec![],
        };
        let agent_id = agent.id;
        engine.execute(Command::SaveAgent(agent)).await.unwrap();
        let snapshot = engine.snapshot().await.unwrap();
        let issue = snapshot.issues[0].id;
        let (mut app, _) = Wise::boot(engine, TrayState::default(), false);
        app.polling = false;
        app.snapshot = snapshot;
        app.issue = Some(issue);
        app.assigned_agent = Some(agent_id);
        (tmp, app, issue, agent_id)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_started_run_opens_its_terminal_and_the_process_ending_finishes_the_run() {
        let (tmp, mut app, _issue, _) = harness(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/argv.txt\"\nsleep 30\n",
        )
        .await;
        // What the Run agent button does, then what its task reports back.
        let (run_id, launch) = app
            .engine
            .start_terminal(
                app.issue.unwrap(),
                app.assigned_agent.unwrap(),
                String::new(),
                None,
            )
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        assert_eq!(app.terminal_run, Some(run_id));
        assert_eq!(app.page, crate::Page::Runs);
        assert!(app.sessions.has_live());
        assert!(
            app.has_background_work(),
            "closing the window must not kill a live agent"
        );

        // The stand-in really received the prompt, model and attached-file folder as the CLI would.
        let argv = loop {
            if let Ok(text) = std::fs::read_to_string(tmp.path().join("argv.txt")) {
                break text;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        assert!(argv.starts_with("Be brief."), "{argv}");
        assert!(argv.contains("Write the launch post") && argv.contains("Short and friendly"));
        assert!(argv.contains("--model\nsonnet"), "{argv}");

        // Its process exits cleanly: the run is finished once and the issue goes to review.
        exit_with(&mut app, run_id, Some(0)).await;
        assert!(!app.sessions.has_live());
        let state = loop {
            let run = app.engine.snapshot().await.unwrap().runs.remove(0);
            if run.state.terminal() {
                break run.state;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        assert_eq!(state, RunState::Completed);

        // The tab stays readable until closed, and closing it leaves the record alone.
        assert!(app.sessions.view(run_id).is_some());
        send(&mut app, Message::Session(Msg::Close(run_id))).await;
        assert!(app.sessions.list.is_empty() && app.terminal_run.is_none());
        assert_eq!(
            app.engine.snapshot().await.unwrap().runs[0].state,
            RunState::Completed
        );
        app.engine.shutdown().await.unwrap();
    }

    /// True once the process is gone (a zombie counts: it can no longer run).
    fn gone(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|stat| {
                stat.rsplit(')')
                    .next()
                    .unwrap_or("")
                    .trim_start()
                    .starts_with('Z')
            })
            .unwrap_or(true)
    }

    async fn pid_file(dir: &std::path::Path) -> String {
        loop {
            if let Ok(text) = std::fs::read_to_string(dir.join("pid"))
                && !text.trim().is_empty()
            {
                return text.trim().to_owned();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn finished(app: &Wise) -> Run {
        loop {
            let run = app.engine.snapshot().await.unwrap().runs.remove(0);
            if run.state.terminal() {
                return run;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_live_tab_really_stops_the_agent_process() {
        let (tmp, mut app, issue, agent_id) =
            harness("#!/bin/sh\necho $$ > \"$(dirname \"$0\")/pid\"\nexec sleep 30\n").await;
        let (run_id, launch) = app
            .engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        let pid = pid_file(tmp.path()).await;
        assert!(!gone(&pid), "the agent is running while its tab is open");
        send(&mut app, Message::Session(Msg::Close(run_id))).await;
        assert_eq!(finished(&app).await.state, RunState::Cancelled);
        for _ in 0..60 {
            if gone(&pid) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            gone(&pid),
            "closing the tab must end the process, not only the record"
        );
        assert!(!app.sessions.has_live());
        app.engine.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn quitting_closes_the_terminal_and_the_agent_process_dies() {
        let (tmp, mut app, issue, agent_id) =
            harness("#!/bin/sh\necho $$ > \"$(dirname \"$0\")/pid\"\nexec sleep 30\n").await;
        let (run_id, launch) = app
            .engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        let pid = pid_file(tmp.path()).await;
        // What Quit does: drop every terminal, then the engine shuts down.
        assert_eq!(app.sessions.close_all(), vec![run_id]);
        app.engine.shutdown().await.unwrap();
        assert_eq!(finished(&app).await.state, RunState::Interrupted);
        for _ in 0..60 {
            if gone(&pid) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(gone(&pid), "quitting must not leave the agent running");
    }

    async fn exit_with(app: &mut Wise, run_id: Uuid, code: Option<i32>) {
        let id = app.sessions.get(run_id).unwrap().terminal.id;
        let call = |event| {
            Message::Session(Msg::Term(iced_term::Event::BackendCall(
                id,
                iced_term::BackendCommand::ProcessAlacrittyEvent(event),
            )))
        };
        if let Some(code) = code {
            send(app, call(iced_term::AlacrittyEvent::ChildExit(code))).await;
        }
        send(app, call(iced_term::AlacrittyEvent::Exit)).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_that_exits_with_an_error_is_a_failed_run_not_a_completed_one() {
        let (_tmp, mut app, issue, agent_id) = harness("#!/bin/sh\nsleep 30\n").await;
        let (run_id, launch) = app
            .engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        exit_with(&mut app, run_id, Some(2)).await;
        let run = finished(&app).await;
        assert_eq!(run.state, RunState::Failed);
        assert_eq!(run.error.as_deref(), Some("The agent exited with code 2"));
        app.engine.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_that_ends_without_an_exit_code_is_interrupted() {
        let (_tmp, mut app, issue, agent_id) = harness("#!/bin/sh\nsleep 30\n").await;
        let (run_id, launch) = app
            .engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        exit_with(&mut app, run_id, None).await;
        assert_eq!(finished(&app).await.state, RunState::Interrupted);
        app.engine.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn keys_typed_into_a_live_agent_do_not_trigger_wise_shortcuts() {
        let (_tmp, mut app, issue, agent_id) = harness("#!/bin/sh\nsleep 30\n").await;
        let (run_id, launch) = app
            .engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        let ctrl = iced::keyboard::Modifiers::COMMAND;
        let key = |c: &str| iced::keyboard::Key::Character(c.into());
        for (c, mods) in [("k", ctrl), ("1", ctrl), ("q", ctrl)] {
            send(&mut app, Message::Key(key(c), mods)).await;
            assert_eq!(app.page, crate::Page::Runs, "Ctrl+{c} went to Wise");
            assert!(!app.quitting, "Ctrl+{c} quit Wise under the agent");
        }
        // Once the agent has exited, the shortcuts work again.
        exit_with(&mut app, run_id, Some(0)).await;
        send(&mut app, Message::Key(key("1"), ctrl)).await;
        assert_ne!(app.page, crate::Page::Runs);
        app.engine.shutdown().await.unwrap();
    }

    /// Like `send`, but also feeds back the messages the returned tasks produce.
    async fn pump(app: &mut Wise, first: Message) {
        let mut queue = vec![first];
        while let Some(msg) = queue.pop() {
            let task = tokio::task::block_in_place(|| app.update(msg));
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                use iced::futures::StreamExt;
                while let Some(action) = stream.next().await {
                    if let iced_runtime::Action::Output(next) = action {
                        queue.push(next);
                    }
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_finished_chat_reopens_in_a_terminal_with_the_saved_session() {
        let (tmp, mut app, issue, agent_id) = harness(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/argv.txt\"\nsleep 30\n",
        )
        .await;
        let (run_id, launch) = app
            .engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        exit_with(&mut app, run_id, Some(0)).await;
        assert_eq!(finished(&app).await.state, RunState::Completed);
        assert!(!app.sessions.has_live());
        // Let the first launch finish writing its arguments before they are cleared.
        while !std::fs::read_to_string(tmp.path().join("argv.txt")).is_ok_and(|t| !t.is_empty()) {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        std::fs::remove_file(tmp.path().join("argv.txt")).unwrap();
        app.snapshot = app.engine.snapshot().await.unwrap();

        pump(&mut app, Message::ReopenChat(run_id)).await;
        assert!(app.sessions.has_live(), "the chat is open again");
        assert_eq!(app.terminal_run, Some(run_id));
        assert_eq!(app.sessions.list.len(), 1, "the old tab was replaced");
        let argv = loop {
            if let Ok(text) = std::fs::read_to_string(tmp.path().join("argv.txt"))
                && !text.is_empty()
            {
                break text;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        assert!(argv.starts_with(&format!("--resume\n{run_id}\n")), "{argv}");
        assert_eq!(
            app.engine.snapshot().await.unwrap().runs[0].state,
            RunState::Running
        );
        // A second click while it is open does nothing harmful.
        pump(&mut app, Message::ReopenChat(run_id)).await;
        assert!(app.error.contains("still active"), "{}", app.error);
        send(&mut app, Message::Session(Msg::Close(run_id))).await;
        app.engine.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn export_takes_a_picked_path_and_reports_where_it_went() {
        let (tmp, mut app, _, _) = harness("#!/bin/sh\n").await;
        let path = tmp.path().join("out.txt");
        send(&mut app, Message::ExportPicked(Some(path.clone()))).await;
        assert_eq!(app.form.source, path.display().to_string());
        send(&mut app, Message::ExportPicked(None)).await;
        assert_eq!(
            app.form.source,
            path.display().to_string(),
            "cancel keeps the path"
        );
        // A run to export, with one recorded event.
        let (run_id, launch) = app
            .engine
            .start_terminal(
                app.issue.unwrap(),
                app.assigned_agent.unwrap(),
                String::new(),
                None,
            )
            .await
            .unwrap();
        send(
            &mut app,
            Message::Session(Msg::Started(Ok((run_id, launch)))),
        )
        .await;
        app.run = Some(run_id);
        pump(&mut app, Message::Export).await;
        assert!(path.is_file(), "the transcript file was written");
        assert!(app.status.contains("Exported to"), "{}", app.status);
        // An existing file is never overwritten, and the reason is shown.
        pump(&mut app, Message::Export).await;
        assert!(!app.error.is_empty());
        send(&mut app, Message::Session(Msg::Close(run_id))).await;
        app.engine.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_start_shows_the_reason_and_opens_no_terminal() {
        let (_tmp, mut app, _, _) = harness("#!/bin/sh\n").await;
        app.busy = true;
        send(
            &mut app,
            Message::Session(Msg::Started(Err("No such agent".into()))),
        )
        .await;
        assert_eq!(app.error, "No such agent");
        assert!(!app.busy && app.sessions.list.is_empty() && app.terminal_run.is_none());
    }
}
