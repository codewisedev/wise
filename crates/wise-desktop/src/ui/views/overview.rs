//! The overview: what needs you, what is late, what is next, then activity and projects.
use super::overview_stats::*;
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::*;
use chrono::{Local, NaiveDateTime};
use iced::widget::{column, row};
use std::collections::HashSet;
use wise_domain::{StepState, WorkflowRunState};

const TILE_HEIGHT: f32 = 260.0;
/// Below this window width the grid has two columns instead of four.
const WIDE: f32 = 1100.0;
/// Rows shown in a list tile.
const ROWS: usize = 4;

/// Sums the values per name, largest first.
fn ranked(items: impl Iterator<Item = (String, u64)>) -> Vec<(String, u64)> {
    let mut by: Vec<(String, u64)> = vec![];
    for (name, n) in items {
        match by.iter_mut().find(|(have, _)| *have == name) {
            Some(entry) => entry.1 += n,
            None => by.push((name, n)),
        }
    }
    by.sort_by_key(|e| std::cmp::Reverse(e.1));
    by
}

/// One thing waiting for the user.
struct Need {
    key: String,
    title: String,
    reason: &'static str,
    level: Tone,
    open: Message,
}

/// An issue and one of its runs, compared by issue only.
#[derive(Clone, Copy)]
struct Key(Uuid, Uuid);

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// One scheduled job.
struct Job {
    at: NaiveDateTime,
    name: String,
    open: Message,
}

fn local(at: DateTime<Utc>) -> NaiveDateTime {
    at.with_timezone(&Local).naive_local()
}

fn compact(n: u64) -> String {
    match n {
        ..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

fn mono<'a>(value: impl Into<String>, size: f32) -> iced::widget::Text<'a> {
    text(value.into()).size(size).font(iced::Font::MONOSPACE)
}

/// A filled rounded block in a theme colour.
fn block<'a>(
    width: iced::Length,
    height: f32,
    color: impl Fn(&Theme) -> Color + 'a,
) -> Element<'a, Message> {
    container(widget::Space::new())
        .width(width)
        .height(height)
        .style(move |t: &Theme| container::Style {
            background: Some(color(t).into()),
            border: iced::border::rounded(3),
            ..Default::default()
        })
        .into()
}

/// A thin track filled to `part` of `whole`.
pub(crate) fn meter<'a>(part: u64, whole: u64, lead: bool) -> Element<'a, Message> {
    let filled = (part * 100 / whole.max(1)).min(100) as u16;
    let ink = move |t: &Theme| {
        if lead {
            tokens(t).accent
        } else {
            tokens(t).muted
        }
    };
    let mut bar = row![];
    if filled > 0 {
        bar = bar.push(block(iced::Length::FillPortion(filled), 3.0, ink));
    }
    if filled < 100 {
        bar = bar.push(block(
            iced::Length::FillPortion(100 - filled),
            3.0,
            |t: &Theme| tokens(t).active,
        ));
    }
    bar.width(Fill).into()
}

/// Label and note on top, the big figure under them, the detail pinned to the bottom.
fn tile<'a>(
    label: &'a str,
    note: Element<'a, Message>,
    figure: String,
    unit: &'a str,
    detail: Element<'a, Message>,
    share: u16,
) -> Element<'a, Message> {
    container(
        column![
            row![mono(label, 11.0).style(muted_text).width(Fill), note],
            row![mono(figure, 30.0), mono(unit, 12.0).style(muted_text)]
                .spacing(8)
                .align_y(iced::Alignment::End),
            widget::Space::new().height(Fill),
            detail,
        ]
        .spacing(10),
    )
    .padding(20)
    .width(iced::Length::FillPortion(share))
    .height(TILE_HEIGHT)
    .style(|t: &Theme| {
        let mut style = card(t);
        style.background = Some(tokens(t).raised.into());
        style.border.radius = 20.0.into();
        style
    })
    .into()
}

fn note<'a>(value: impl Into<String>) -> Element<'a, Message> {
    mono(value, 11.0).style(muted_text).into()
}

/// A dot, a name and a right-aligned value.
fn line<'a>(
    mark: Element<'a, Message>,
    name: impl Into<String>,
    value: impl Into<String>,
) -> Element<'a, Message> {
    row![mark, mono(name, 12.0).width(Fill), note(value)]
        .spacing(8)
        .align_y(iced::Center)
        .into()
}

/// A name, a meter and a right-aligned value.
fn measure<'a>(
    name: String,
    part: u64,
    whole: u64,
    lead: bool,
    value: String,
) -> Element<'a, Message> {
    row![
        container(mono(name, 12.0).wrapping(text::Wrapping::None))
            .width(iced::Length::FillPortion(2))
            .clip(true),
        container(meter(part, whole, lead)).width(iced::Length::FillPortion(3)),
        container(note(value)).width(48).align_right(48),
    ]
    .spacing(10)
    .align_y(iced::Center)
    .into()
}

/// A clickable list row: dot, short key, name cut to fit, then a right-aligned value.
fn entry<'a>(
    level: Tone,
    key: String,
    name: String,
    value: String,
    open: Message,
) -> Element<'a, Message> {
    let body = row![
        tone("●".into(), level).size(9),
        mono(key, 12.0).width(72),
        container(mono(name, 12.0).wrapping(text::Wrapping::None))
            .width(Fill)
            .clip(true),
        note(value),
    ]
    .spacing(10)
    .align_y(iced::Center);
    button(body)
        .on_press(open)
        .width(Fill)
        .padding([3, 0])
        .style(ghost)
        .into()
}

fn heat<'a>(cells: [[u32; 24]; HEAT_DAYS], now: NaiveDateTime) -> Element<'a, Message> {
    let most = cells.iter().flatten().copied().max().unwrap_or(0).max(1);
    let mut grid = column![].spacing(3);
    for (row_at, hours) in cells.into_iter().enumerate() {
        let back = (HEAT_DAYS - 1 - row_at) as u64;
        let day = if back == 0 {
            "Today".to_owned()
        } else {
            (now.date() - chrono::Days::new(back))
                .format("%a")
                .to_string()
        };
        let mut line = row![mono(day, 10.0).style(muted_text).width(40)]
            .spacing(3)
            .align_y(iced::Center);
        for count in hours {
            let strength = 0.35 + 0.65 * count as f32 / most as f32;
            line = line.push(block(Fill, 10.0, move |t: &Theme| {
                if count == 0 {
                    tokens(t).active
                } else {
                    tokens(t).second.scale_alpha(strength)
                }
            }));
        }
        grid = grid.push(line);
    }
    grid.push(row![
        widget::Space::new().width(43),
        mono("12AM", 10.0).style(muted_text).width(Fill),
        mono("6AM", 10.0).style(muted_text).width(Fill),
        mono("12PM", 10.0).style(muted_text).width(Fill),
        mono("6PM", 10.0).style(muted_text).width(Fill),
    ])
    .into()
}

fn outcome(state: RunState) -> Outcome {
    match state {
        RunState::Completed => Outcome::Ok,
        RunState::Failed => Outcome::Failed,
        RunState::Interrupted => Outcome::Interrupted,
        _ => Outcome::Other,
    }
}

impl Wise {
    /// Agent runs on the filtered issues plus this project's workflow runs.
    fn samples(&self, issues: &[&Issue]) -> Vec<Sample> {
        let agent = self
            .snapshot
            .runs
            .iter()
            .filter(|run| issues.iter().any(|i| i.id == run.issue_id))
            .map(|run| Sample {
                at: local(run.started_at),
                outcome: outcome(run.state),
            });
        let flows = self
            .snapshot
            .workflow_runs
            .iter()
            .filter(|r| self.show_all || Some(r.project_id) == self.project)
            .map(|run| Sample {
                at: local(run.started_at),
                outcome: match run.state {
                    WorkflowRunState::Completed => Outcome::Ok,
                    WorkflowRunState::Failed => Outcome::Failed,
                    WorkflowRunState::Interrupted => Outcome::Interrupted,
                    _ => Outcome::Other,
                },
            });
        agent.chain(flows).collect()
    }

    /// Everything waiting for the user, most urgent first, one row per issue.
    fn needs(&self, issues: &[&Issue]) -> Vec<Need> {
        let find = |id| issues.iter().find(|i| i.id == id);
        let mut seen = HashSet::new();
        let mut needs = vec![];
        let mut add = |issue: &Issue, reason, level, open, needs: &mut Vec<Need>| {
            if seen.insert(issue.id) {
                needs.push(Need {
                    key: format!("WISE-{}", issue.number),
                    title: issue.title.clone(),
                    reason,
                    level,
                    open,
                });
            }
        };
        for ask in &self.snapshot.permissions {
            let run = self.snapshot.runs.iter().find(|r| r.id == ask.run_id);
            if let Some((run, issue)) = run.and_then(|r| Some((r, find(r.issue_id)?))) {
                let open = Message::SelectRun(run.id);
                add(issue, "asks permission", Tone::Warn, open, &mut needs);
            }
        }
        // Only the live workflow can be acted on, so only it is listed.
        let flow = self
            .wf
            .run
            .as_ref()
            .map(|r| &r.record)
            .filter(|r| self.show_all || Some(r.project_id) == self.project);
        if let Some(record) = flow {
            let waiting = record.state == WorkflowRunState::Running
                && record.states.get(record.current) == Some(&StepState::Waiting);
            let failed = record.state == WorkflowRunState::Failed;
            if waiting || failed {
                needs.push(Need {
                    key: "flow".into(),
                    title: record.workflow.name.clone(),
                    reason: if waiting { "awaits approval" } else { "failed" },
                    level: if waiting { Tone::Active } else { Tone::Bad },
                    open: Message::ShowWorkflowRun,
                });
            }
        }
        let newest = latest(
            self.snapshot
                .runs
                .iter()
                .map(|r| (Key(r.issue_id, r.id), local(r.started_at), outcome(r.state))),
        );
        for (Key(issue, run), _, result) in newest {
            if let Some(issue) = find(issue).filter(|i| i.status != Status::Done)
                && result.is_error()
            {
                let open = Message::SelectRun(run);
                add(issue, "run failed", Tone::Bad, open, &mut needs);
            }
        }
        for board in &self.snapshot.boards {
            let shown = self.show_all || Some(board.project_id) == self.project;
            if shown && board.last.as_ref().is_some_and(|l| !l.ok) {
                needs.push(Need {
                    key: "sync".into(),
                    title: format!("{} sync", board.kind),
                    reason: "failed",
                    level: Tone::Bad,
                    open: Message::Page(Page::BoardSync),
                });
            }
        }
        for issue in issues.iter().filter(|i| i.status == Status::Review) {
            let open = Message::OpenIssue(issue.id);
            add(issue, "to review", Tone::Active, open, &mut needs);
        }
        needs
    }

    fn needs_tile<'a>(&self, issues: &[&Issue]) -> Element<'a, Message> {
        let needs = self.needs(issues);
        let total = needs.len();
        let mut list = column![].spacing(2);
        if total == 0 {
            list = list.push(note("Nothing is waiting for you."));
        }
        for need in needs.into_iter().take(ROWS) {
            list = list.push(entry(
                need.level,
                need.key,
                need.title,
                need.reason.to_owned(),
                need.open,
            ));
        }
        let more = if total > ROWS {
            format!("+{} more", total - ROWS)
        } else {
            String::new()
        };
        tile(
            "NEEDS YOU",
            note(more),
            total.to_string(),
            "",
            list.into(),
            2,
        )
    }

    fn due_tile<'a>(&self, issues: &[&Issue], now: NaiveDateTime) -> Element<'a, Message> {
        // A due day is stored as its last second in UTC, so its UTC date is the day picked.
        let due: Vec<_> = issues
            .iter()
            .filter(|i| i.status != Status::Done && !i.scheduled)
            .filter_map(|i| i.due_at.map(|d| d.date_naive()))
            .collect();
        let (overdue, days) = due_buckets(&due, now.date());
        let most = days.iter().copied().max().unwrap_or(0).max(1);
        let mut bars = row![].spacing(3).align_y(iced::alignment::Vertical::Bottom);
        for (i, count) in days.into_iter().enumerate() {
            let height = 8.0 + 52.0 * count as f32 / most as f32;
            bars = bars.push(
                container(widget::Space::new())
                    .width(Fill)
                    .height(height)
                    .style(move |t: &Theme| {
                        let color = match i {
                            _ if count == 0 => tokens(t).border,
                            0 => t.palette().danger,
                            1 => tokens(t).second,
                            _ => tokens(t).muted,
                        };
                        container::Style {
                            background: Some(color.into()),
                            border: iced::border::rounded(8),
                            ..Default::default()
                        }
                    }),
            );
        }
        let detail = column![
            bars,
            row![
                mono("late", 10.0).style(muted_text),
                mono("today", 10.0).style(muted_text).width(Fill),
                mono("+12d", 10.0).style(muted_text),
            ]
            .spacing(8),
        ]
        .spacing(6);
        tile(
            "DUE",
            note(format!("{} dated", due.len())),
            overdue.to_string(),
            "overdue",
            detail.into(),
            1,
        )
    }

    fn open_tile<'a>(&self, issues: &[&Issue]) -> Element<'a, Message> {
        let count =
            |wanted: &[Status]| issues.iter().filter(|i| wanted.contains(&i.status)).count();
        let done = count(&[Status::Done]);
        let rate = (done * 100)
            .checked_div(issues.len())
            .map_or_else(String::new, |r| format!("{r}% done"));
        let mut list = column![].spacing(10);
        for (name, n) in [
            ("To do", count(&[Status::Backlog, Status::Ready])),
            ("In progress", count(&[Status::Running])),
            ("In review", count(&[Status::Review])),
        ] {
            list = list.push(
                row![mono(name, 12.0).width(Fill), note(n.to_string())].align_y(iced::Center),
            );
        }
        tile(
            "OPEN WORK",
            note(rate),
            (issues.len() - done).to_string(),
            "issues",
            list.into(),
            1,
        )
    }

    fn coming_tile<'a>(&self, issues: &[&Issue], now: NaiveDateTime) -> Element<'a, Message> {
        let runs = self
            .snapshot
            .schedules
            .iter()
            .filter(|s| s.enabled)
            .filter_map(|s| {
                let issue = issues.iter().find(|i| i.id == s.issue_id)?;
                Some(Job {
                    at: local(s.next_at),
                    name: format!("WISE-{} {}", issue.number, issue.title),
                    open: Message::Page(Page::Schedules),
                })
            });
        let syncs = self
            .snapshot
            .boards
            .iter()
            .filter(|b| b.enabled && b.daily_minutes.is_some())
            .filter(|b| self.show_all || Some(b.project_id) == self.project)
            .filter_map(|b| {
                Some(Job {
                    at: local(b.next_at?),
                    name: format!("{} sync", b.kind),
                    open: Message::Page(Page::BoardSync),
                })
            });
        let mut jobs: Vec<Job> = runs.chain(syncs).collect();
        jobs.sort_by_key(|j| j.at);
        let next = jobs
            .first()
            .map_or_else(|| "—".to_owned(), |j| until(j.at, now));
        let total = jobs.len();
        let mut list = column![].spacing(2);
        if total == 0 {
            list = list.push(note("Nothing is scheduled."));
        }
        for job in jobs.into_iter().take(ROWS - 1) {
            let when = until(job.at, now);
            let body = row![
                container(mono(job.name, 12.0).wrapping(text::Wrapping::None))
                    .width(Fill)
                    .clip(true),
                note(when),
            ]
            .spacing(10);
            list = list.push(
                button(body)
                    .on_press(job.open)
                    .width(Fill)
                    .padding([3, 0])
                    .style(ghost),
            );
        }
        tile(
            "COMING UP",
            note(format!("{total} scheduled")),
            next,
            "next",
            list.into(),
            1,
        )
    }

    /// Runs, comments and issues you created. Imported issues are left out: one board sync
    /// would swamp everything else.
    fn activity_tile<'a>(
        &self,
        issues: &[&Issue],
        samples: &[Sample],
        now: NaiveDateTime,
    ) -> Element<'a, Message> {
        let comments = self
            .snapshot
            .comments
            .iter()
            .filter(|c| issues.iter().any(|i| i.id == c.issue_id))
            .map(|c| local(c.at));
        let created = issues
            .iter()
            .filter(|i| i.external.is_none())
            .map(|i| local(i.created_at));
        let times: Vec<NaiveDateTime> = samples
            .iter()
            .map(|s| s.at)
            .chain(comments)
            .chain(created)
            .collect();
        let (today, yesterday) = today_and_yesterday(&times, now);
        tile(
            "ACTIVITY TODAY",
            note(format!("{yesterday} by this time yesterday")),
            today.to_string(),
            "runs, comments, new issues",
            heat(heatmap(&times, now), now),
            2,
        )
    }

    fn health_tile<'a>(&self, samples: &[Sample], now: NaiveDateTime) -> Element<'a, Message> {
        let days = health(samples, now);
        let ok: u32 = days.iter().map(|d| d.0).sum();
        let bad: u32 = days.iter().map(|d| d.1).sum();
        let rate = (ok * 100)
            .checked_div(ok + bad)
            .map_or_else(|| "—".to_owned(), |r| format!("{r}%"));
        let errors = recent_errors(samples, now);
        let (summary, level) = match errors {
            0 => ("No errors in 24h".to_owned(), Tone::Good),
            1 => ("1 error in 24h".to_owned(), Tone::Warn),
            n => (format!("{n} errors in 24h"), Tone::Warn),
        };
        let mut bars = row![].spacing(2);
        for (ok, bad) in days {
            bars = bars.push(block(Fill, 26.0, move |t: &Theme| match (ok, bad) {
                (_, 1..) => t.palette().warning,
                (1.., 0) => t.palette().success,
                _ => tokens(t).border,
            }));
        }
        let detail = column![
            row![
                tone("●".into(), level).size(9),
                tone(summary, level).size(12).font(iced::Font::MONOSPACE),
            ]
            .spacing(8)
            .align_y(iced::Center),
            bars,
        ]
        .spacing(14);
        tile("RUN HEALTH", note("30d"), rate, "success", detail.into(), 1)
    }

    /// Progress of every project, the most unfinished first. It ignores the project filter;
    /// clicking one sets it.
    fn projects_tile<'a>(&self) -> Element<'a, Message> {
        let mut projects: Vec<_> = self
            .snapshot
            .projects
            .iter()
            .map(|p| {
                let all = self
                    .snapshot
                    .issues
                    .iter()
                    .filter(|i| i.project_id == p.id && !i.scheduled);
                let total = all.clone().count();
                let done = all.filter(|i| i.status == Status::Done).count();
                (p, done, total)
            })
            .collect();
        projects.sort_by_key(|p| std::cmp::Reverse(p.2 - p.1));
        let mut list = column![].spacing(6);
        if projects.is_empty() {
            list = list.push(note("No projects yet."));
        }
        for (i, (project, done, total)) in projects.into_iter().take(ROWS).enumerate() {
            let choice = Choice {
                id: project.id,
                label: project.name.clone(),
            };
            let line = measure(
                project.name.clone(),
                done as u64,
                total as u64,
                i == 0,
                format!("{done}/{total}"),
            );
            list = list.push(
                button(line)
                    .on_press(Message::Project(choice))
                    .width(Fill)
                    .padding([2, 0])
                    .style(ghost),
            );
        }
        tile(
            "PROJECTS",
            note("all projects · done/total"),
            self.snapshot.projects.len().to_string(),
            "",
            list.into(),
            2,
        )
    }

    /// Tokens per agent; a workflow is listed by its name, since its steps share one folder.
    fn tokens_tile<'a>(&self, issues: &[&Issue]) -> Element<'a, Message> {
        let used = self
            .snapshot
            .runs
            .iter()
            .filter(|run| issues.iter().any(|i| i.id == run.issue_id))
            .map(|run| {
                let agent = self
                    .snapshot
                    .agents
                    .iter()
                    .find(|a| a.id == run.agent_id)
                    .map_or_else(|| run.provider.to_string(), |a| a.name.clone());
                let (input, output) = self.tokens_of(run);
                (agent, input + output)
            })
            .chain(
                self.snapshot
                    .workflow_runs
                    .iter()
                    .filter(|r| self.show_all || Some(r.project_id) == self.project)
                    .filter_map(|r| {
                        let (input, output) = self.usage.get(&r.id)?;
                        Some((r.workflow.name.clone(), input + output))
                    }),
            )
            .filter(|(_, n)| *n > 0);
        let by = ranked(used);
        let total: u64 = by.iter().map(|e| e.1).sum();
        // The first series is solid accent, the rest fade, as in a single-hue legend.
        let shade = |i: usize| {
            move |t: &Theme| {
                tokens(t)
                    .accent
                    .scale_alpha(1.0 - 0.24 * i.min(ROWS - 1) as f32)
            }
        };
        let mut legend = column![].spacing(10);
        let mut pair = row![].spacing(20);
        let mut stacked = row![].spacing(3);
        for (i, (name, n)) in by.iter().take(ROWS).enumerate() {
            let part = (n * 100 / total.max(1)).max(1);
            pair = pair.push(
                container(line(
                    block(6.into(), 6.0, shade(i)),
                    name.clone(),
                    format!("{part}%"),
                ))
                .width(Fill),
            );
            if i % 2 == 1 {
                legend = legend.push(pair);
                pair = row![].spacing(20);
            }
            stacked = stacked.push(block(iced::Length::FillPortion(part as u16), 3.0, shade(i)));
        }
        if by.len().min(ROWS) % 2 == 1 {
            legend = legend.push(row![pair.width(Fill), widget::Space::new().width(Fill)]);
        }
        if total == 0 {
            legend = legend.push(note("No run has reported tokens yet."));
            stacked = stacked.push(block(Fill, 3.0, |t: &Theme| tokens(t).border));
        }
        let figure = if total == 0 {
            "—".to_owned()
        } else {
            compact(total)
        };
        tile(
            "TOKEN USAGE",
            note("by agent · includes cached input"),
            figure,
            "tokens",
            column![legend, stacked].spacing(14).into(),
            2,
        )
    }

    pub(crate) fn overview(&self) -> Element<'_, Message> {
        let issues = self.filtered_issues();
        // Scheduled tasks still count as activity, but are not open work on the board.
        let board: Vec<&Issue> = issues.iter().copied().filter(|i| !i.scheduled).collect();
        let now = local(Utc::now());
        let samples = self.samples(&issues);
        let tiles = [
            (2, self.needs_tile(&issues)),
            (1, self.due_tile(&issues, now)),
            (1, self.open_tile(&board)),
            (1, self.coming_tile(&issues, now)),
            (2, self.activity_tile(&issues, &samples, now)),
            (1, self.health_tile(&samples, now)),
            (2, self.projects_tile()),
            (2, self.tokens_tile(&issues)),
        ];
        let columns = if self.win_width < WIDE { 2 } else { 4 };
        let mut grid = column![].spacing(12);
        let mut line = row![].spacing(12);
        let mut used = 0;
        for (share, tile) in tiles {
            if used > 0 && used + share > columns {
                grid = grid.push(line);
                line = row![].spacing(12);
                used = 0;
            }
            line = line.push(tile);
            used += share;
        }
        grid = grid.push(line);
        scrollable(
            column![
                mono("OVERVIEW", 11.0).style(muted_text),
                text("Your work, at a glance.").size(28),
                grid
            ]
            .spacing(18)
            .padding(iced::Padding {
                right: 16.0,
                ..Default::default()
            }),
        )
        .height(Fill)
        .into()
    }
}
