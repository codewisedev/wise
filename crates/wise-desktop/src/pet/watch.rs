//! What Wise tells the pet, read from the same snapshot the pages show, and what a click does.
use super::{Colors, Mood, Note, Reply, State, short};
use crate::ui::{
    components::Tone,
    theme::{self, tokens},
    views::inbox,
};
use crate::*;

/// Longest text that fits the speech bubble.
const WORDS: usize = 96;

/// Where the pet stands with this window: its process, and what it was told.
pub struct Watch {
    pub host: super::Host,
    /// Notices up to here are known; the pet only tells newer ones.
    since: DateTime<Utc>,
    note: Option<Note>,
    /// "Hide pet" was chosen but the setting could not be saved yet.
    hiding: bool,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            host: super::Host::default(),
            since: Utc::now(),
            note: None,
            hiding: false,
        }
    }
}

fn verdict(text: &str) -> Mood {
    match inbox::level(text) {
        Tone::Good => Mood::Happy,
        Tone::Bad => Mood::Sad,
        _ => Mood::Alert,
    }
}

/// "Run 1a2b3c4d: Failed — why" and "Terminal run 1a2b3c4d: Completed" name a run by the start of
/// its id; the pet names the task instead.
fn told(notice: &Notice, snapshot: &Snapshot) -> (Mood, String) {
    let text = &notice.text;
    let about_run = text
        .strip_prefix("Run ")
        .or_else(|| text.strip_prefix("Terminal run "))
        .and_then(|rest| rest.split_once(": "));
    if let Some((id, state)) = about_run
        && let Some(run) = snapshot
            .runs
            .iter()
            .find(|r| r.id.to_string().starts_with(id))
        && let Some(issue) = snapshot.issues.iter().find(|i| i.id == run.issue_id)
    {
        let (mood, word) = match state.split_whitespace().next() {
            Some("Completed") => (Mood::Happy, "Finished"),
            Some("Failed") => (Mood::Sad, "Failed"),
            Some("Cancelled") => (Mood::Alert, "Stopped"),
            _ => (Mood::Alert, "Interrupted"),
        };
        return (mood, short(&format!("{word}: {}", issue.title), WORDS));
    }
    (verdict(text), short(text, WORDS))
}

impl Wise {
    /// What the pet should act out now; `None` when there should be no pet.
    fn pet_state(&self) -> Option<State> {
        let settings = &self.snapshot.settings;
        if !settings.pet || self.quitting || self.pet.hiding {
            return None;
        }
        let title = |id: Uuid| {
            let issue = self.snapshot.issues.iter().find(|i| i.id == id);
            issue.map_or("a task", |i| i.title.as_str())
        };
        let flow = self.wf.live_record();
        let mut work: Vec<&str> = self
            .snapshot
            .runs
            .iter()
            .filter(|r| !r.state.terminal())
            .map(|r| title(r.issue_id))
            .collect();
        work.extend(flow.map(|r| r.task.as_str()));
        let asked = self.snapshot.permissions.first().map(|p| p.title.as_str());
        let gate = flow.filter(|r| {
            r.states
                .contains(&wise_domain::workflow::StepState::Waiting)
        });
        let (mood, say) = if let Some(what) = asked.or(gate.map(|r| r.task.as_str())) {
            (Mood::Waiting, format!("Waiting for your approval: {what}"))
        } else {
            match work.as_slice() {
                [] => {
                    let unread = self.snapshot.notices.iter().filter(|n| !n.read).count();
                    let say = if unread > 0 {
                        format!("{unread} unread in your inbox.")
                    } else {
                        "Nothing running. Click me to open Wise.".into()
                    };
                    (Mood::Idle, say)
                }
                [one] => (Mood::Working, format!("Working on: {one}")),
                many => (Mood::Working, format!("Working on {} tasks.", many.len())),
            }
        };
        Some(State {
            mood,
            say: short(&say, WORDS),
            note: self.pet.note.clone(),
            stay: settings.pet_stays,
            colors: self.pet_colors(),
        })
    }
    pub(crate) fn pet_colors(&self) -> Colors {
        let settings = &self.snapshot.settings;
        let theme = theme::build(settings.dark_mode, settings.color_theme);
        let (palette, k) = (theme.palette(), tokens(&theme));
        let rgb = |c: Color| {
            let [r, g, b, _] = c.into_rgba8();
            [r, g, b]
        };
        // Wise's own two themes have one colour; the robot needs a second for its body.
        let second = if k.second == k.accent {
            palette.warning
        } else {
            k.second
        };
        let (ink, text) = if settings.dark_mode {
            (palette.background, palette.text)
        } else {
            (palette.text, palette.background)
        };
        Colors {
            main: rgb(k.accent),
            second: rgb(second),
            ink: rgb(ink),
            text: rgb(text),
        }
    }
    /// The newest unread notice since the last look becomes the pet's next announcement.
    fn pet_reads_notices(&mut self) {
        let since = self.pet.since;
        let new = self.snapshot.notices.iter().filter(|n| n.at > since);
        let (mut newest, mut unread): (Option<&Notice>, usize) = (None, 0);
        let mut seen = since;
        for notice in new {
            seen = seen.max(notice.at);
            if notice.read {
                continue;
            }
            unread += 1;
            if newest.is_none_or(|n| notice.at > n.at) {
                newest = Some(notice);
            }
        }
        if let Some(notice) = newest {
            let (mood, mut text) = told(notice, &self.snapshot);
            if unread > 1 {
                text = format!("{} (+{} more)", short(&text, WORDS - 12), unread - 1);
            }
            self.pet.note = Some(Note {
                id: notice.id.to_string(),
                mood,
                text,
            });
        }
        self.pet.since = seen;
    }
    /// Called on every tick: keeps the pet up to date and carries out what a click on it asked.
    pub(crate) fn pet_tick(&mut self) -> Option<Task<Message>> {
        self.pet_reads_notices();
        let state = self.pet_state();
        self.pet.host.sync(self.engine.root(), state.as_ref());
        if self.pet.hiding && !self.busy {
            self.pet.hiding = false;
            return Some(self.update(Message::Pet(false)));
        }
        Some(match self.pet.host.take_reply()? {
            Reply::Open => self.show_window(),
            Reply::Runs => {
                // An approval of a workflow is on the workflow's own panel of the Runs page.
                self.show_workflow = self.wf.has_live_run();
                Task::batch([self.update(Message::Page(Page::Runs)), self.show_window()])
            }
            Reply::Inbox => {
                Task::batch([self.update(Message::Page(Page::Inbox)), self.show_window()])
            }
            Reply::Hide => {
                self.pet.hiding = true;
                Task::none()
            }
        })
    }
    /// Forgets where the pet was dragged to, so it comes back in the corner.
    pub(crate) fn pet_home(&mut self) {
        match std::fs::remove_file(super::place_file(self.engine.root())) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                self.error = format!("Could not move the pet: {e}");
            }
            _ => self.pet.host.stop(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(text: &str) -> Notice {
        Notice {
            id: Uuid::new_v4(),
            text: text.into(),
            read: false,
            at: Utc::now(),
            issue_id: None,
        }
    }

    #[test]
    fn a_notice_about_something_else_keeps_its_words_and_gets_a_fitting_face() {
        let empty = Snapshot::default();
        let mood = |text| told(&notice(text), &empty).0;
        assert_eq!(mood("Run 1a2b3c4d: Completed"), Mood::Happy);
        assert_eq!(mood("Run 1a2b3c4d: Failed — no such file"), Mood::Sad);
        assert_eq!(mood("Reminder: call Sam"), Mood::Alert);
        assert_eq!(
            told(&notice("Reminder: call Sam"), &empty).1,
            "Reminder: call Sam"
        );
    }

    fn app() -> (tempfile::TempDir, Wise, Uuid) {
        let tmp = tempfile::tempdir().unwrap();
        let engine = Engine::open(tmp.path().into(), tokio::runtime::Handle::current()).unwrap();
        let (mut app, _) = Wise::boot(engine, tray::TrayState::default(), false);
        app.snapshot.settings.pet = true;
        let issue = Uuid::new_v4();
        app.snapshot.issues.push(Issue {
            id: issue,
            project_id: Uuid::new_v4(),
            number: 1,
            title: "Fix the login".into(),
            description: String::new(),
            status: Status::Running,
            labels: vec![],
            agent_id: None,
            due_at: None,
            remind_at: None,
            created_at: Utc::now(),
            position: 0.0,
            external: None,
            parent_id: None,
            resource_ids: vec![],
            scheduled: false,
        });
        (tmp, app, issue)
    }
    fn run(issue_id: Uuid) -> Run {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "issue_id": issue_id, "agent_id": Uuid::new_v4(),
            "provider": Provider::Fixture, "state": RunState::Running, "prompt": "",
            "worktree": "", "base_commit": "", "started_at": Utc::now(), "finished_at": null,
            "session_id": null, "error": null, "input_tokens": 0, "output_tokens": 0,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn the_pet_follows_runs_and_approvals_and_is_away_when_switched_off() {
        let (_tmp, mut app, issue) = app();
        assert_eq!(app.pet_state().unwrap().mood, Mood::Idle);
        app.snapshot.runs.push(run(issue));
        let state = app.pet_state().unwrap();
        assert_eq!(state.mood, Mood::Working);
        assert_eq!(state.say, "Working on: Fix the login");
        app.snapshot.runs.push(run(issue));
        assert_eq!(app.pet_state().unwrap().say, "Working on 2 tasks.");
        app.snapshot.permissions.push(PermissionRequest {
            id: Uuid::new_v4(),
            run_id: app.snapshot.runs[0].id,
            title: "Run the tests".into(),
            details: String::new(),
            options: vec![],
        });
        let state = app.pet_state().unwrap();
        assert_eq!(
            state.mood,
            Mood::Waiting,
            "an approval comes before the work"
        );
        assert!(state.say.ends_with("Run the tests"));
        app.snapshot.settings.pet = false;
        assert_eq!(app.pet_state(), None);
    }

    #[tokio::test]
    async fn only_new_unread_notices_are_told_by_the_name_of_the_task() {
        let (_tmp, mut app, issue) = app();
        let mut old = notice("Skipped a schedule");
        old.at = Utc::now() - chrono::Duration::hours(1);
        app.snapshot.notices.push(old);
        app.pet_reads_notices();
        assert_eq!(app.pet.note, None, "old news is not told at the start");
        let run = run(issue);
        let id = run.id.to_string();
        app.snapshot.runs.push(run);
        app.snapshot
            .notices
            .push(notice(&format!("Run {}: Completed", &id[..8])));
        app.pet_reads_notices();
        let note = app.pet.note.clone().unwrap();
        assert_eq!(
            (note.mood, note.text.as_str()),
            (Mood::Happy, "Finished: Fix the login")
        );
        app.pet_reads_notices();
        assert_eq!(app.pet.note, Some(note), "and it is told once");
    }

    #[tokio::test]
    async fn the_robot_has_two_colours_in_every_theme() {
        let (_tmp, mut app, _) = app();
        for dark in [true, false] {
            for theme in [ColorTheme::Wise, ColorTheme::Turquoise, ColorTheme::Pink] {
                app.snapshot.settings.dark_mode = dark;
                app.snapshot.settings.color_theme = theme;
                let colors = app.pet_colors();
                assert_ne!(colors.main, colors.second);
                assert_ne!(colors.ink, colors.text);
            }
        }
    }
}
