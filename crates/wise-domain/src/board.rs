//! Task boards (ClickUp, Trello) a user can pull their own tasks from. Nothing secret lives here:
//! tokens are kept in the OS keychain by the runtime.
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

/// A late tick beyond this is reported as missed instead of run.
const GRACE_SECONDS: i64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoardKind {
    ClickUp,
    Trello,
}

impl BoardKind {
    pub const ALL: [Self; 2] = [Self::ClickUp, Self::Trello];
    pub fn label(self) -> &'static str {
        match self {
            Self::ClickUp => "ClickUp",
            Self::Trello => "Trello",
        }
    }
}

impl fmt::Display for BoardKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Where an imported issue came from, so the next sync updates it instead of duplicating it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalRef {
    pub source: BoardKind,
    pub id: String,
    pub url: String,
    /// Hash of the title and description as last imported; a local edit survives until it changes.
    pub remote_hash: String,
    /// The board's id of the task this one is a subtask of, whether or not that task was imported.
    #[serde(default)]
    pub parent: Option<String>,
}

/// One of the user's tasks as the board reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTask {
    pub id: String,
    pub title: String,
    pub description: String,
    pub url: String,
    /// The board's id of the parent task, for a subtask.
    pub parent: Option<String>,
}

impl RemoteTask {
    /// FNV-1a over title and description: stable across releases, unlike `DefaultHasher`.
    pub fn hash(&self) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in self
            .title
            .bytes()
            .chain(std::iter::once(0))
            .chain(self.description.bytes())
        {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncCounts {
    pub created: usize,
    pub updated: usize,
    pub unchanged: usize,
}

impl fmt::Display for SyncCounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} new, {} updated, {} unchanged",
            self.created, self.updated, self.unchanged
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncOutcome {
    pub at: DateTime<Utc>,
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardConnection {
    pub id: Uuid,
    pub kind: BoardKind,
    /// Wise project that receives the imported issues.
    pub project_id: Uuid,
    /// ClickUp workspace id, or an optional Trello board id (empty means every board).
    pub scope: String,
    /// Daily sync time as minutes after local midnight; `None` means manual only.
    pub daily_minutes: Option<u16>,
    pub enabled: bool,
    pub next_at: Option<DateTime<Utc>>,
    pub last: Option<SyncOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Idle,
    Due,
    /// Wise was not running at the scheduled time; nothing is run, the next one is set.
    Missed,
}

/// The first `minutes`-after-midnight moment in `tz` that is strictly after `now`.
pub fn next_daily<Tz: TimeZone>(tz: &Tz, minutes: u16, now: DateTime<Utc>) -> DateTime<Utc> {
    let minutes = minutes.min(1439);
    let time = NaiveTime::from_hms_opt(u32::from(minutes / 60), u32::from(minutes % 60), 0)
        .unwrap_or_default();
    let mut date = now.with_timezone(tz).date_naive();
    for _ in 0..3 {
        // A time skipped by a clock change resolves to the first valid instant after it.
        let local = date.and_time(time);
        let candidate = tz.from_local_datetime(&local).earliest().or_else(|| {
            tz.from_local_datetime(&(local + Duration::hours(1)))
                .earliest()
        });
        if let Some(c) = candidate.map(|c| c.with_timezone(&Utc))
            && c > now
        {
            return c;
        }
        date = date.succ_opt().unwrap_or(date);
    }
    now + Duration::days(1)
}

impl BoardConnection {
    pub fn schedule_after(&mut self, now: DateTime<Utc>) {
        self.next_at = match (self.enabled, self.daily_minutes) {
            (true, Some(m)) => Some(next_daily(&Local, m, now)),
            _ => None,
        };
    }

    /// A late tick never silently catches up: it reports the miss and sets the next time.
    pub fn tick(&mut self, now: DateTime<Utc>) -> Tick {
        let Some(at) = self.next_at.filter(|_| self.enabled) else {
            return Tick::Idle;
        };
        if now < at {
            return Tick::Idle;
        }
        let late = (now - at).num_seconds();
        self.schedule_after(now);
        if late > GRACE_SECONDS {
            Tick::Missed
        } else {
            Tick::Due
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn at(h: u32, m: u32, day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, h, m, 0).unwrap()
    }
    fn plus7() -> FixedOffset {
        FixedOffset::east_opt(7 * 3600).unwrap()
    }

    #[test]
    fn next_daily_is_the_next_local_time_strictly_after_now() {
        // 09:00 at UTC+7 is 02:00 UTC.
        assert_eq!(
            next_daily(&plus7(), 540, at(1, 0, 13)),
            at(2, 0, 13),
            "before today's time"
        );
        assert_eq!(
            next_daily(&plus7(), 540, at(2, 0, 13)),
            at(2, 0, 14),
            "exactly at it moves on"
        );
        assert_eq!(
            next_daily(&plus7(), 540, at(5, 0, 13)),
            at(2, 0, 14),
            "after today's time"
        );
        // Late evening UTC is already the next local day.
        assert_eq!(next_daily(&plus7(), 540, at(20, 0, 13)), at(2, 0, 14));
        assert_eq!(next_daily(&plus7(), 0, at(16, 59, 13)), at(17, 0, 13));
    }

    #[test]
    fn a_time_skipped_by_a_clock_change_still_resolves() {
        // Utc has no gaps; this pins the fallback path's invariant: always strictly after now.
        for m in [0, 539, 1439, 5000] {
            assert!(next_daily(&Utc, m, at(12, 0, 13)) > at(12, 0, 13));
        }
    }

    fn connection(enabled: bool, next: Option<DateTime<Utc>>) -> BoardConnection {
        BoardConnection {
            id: Uuid::new_v4(),
            kind: BoardKind::Trello,
            project_id: Uuid::new_v4(),
            scope: String::new(),
            daily_minutes: Some(540),
            enabled,
            next_at: next,
            last: None,
        }
    }

    #[test]
    fn tick_runs_on_time_reports_a_long_miss_and_never_catches_up() {
        let mut c = connection(true, Some(at(2, 0, 13)));
        assert_eq!(c.tick(at(1, 59, 13)), Tick::Idle);
        assert_eq!(c.tick(at(2, 0, 13)), Tick::Due);
        assert!(c.next_at.unwrap() > at(2, 0, 13));

        let mut c = connection(true, Some(at(2, 0, 13)));
        assert_eq!(c.tick(at(8, 0, 15)), Tick::Missed, "two days late");
        assert!(
            c.next_at.unwrap() > at(8, 0, 15),
            "the next one is in the future"
        );

        let mut off = connection(false, Some(at(2, 0, 13)));
        assert_eq!(off.tick(at(9, 0, 13)), Tick::Idle);
        assert_eq!(connection(true, None).tick(at(9, 0, 13)), Tick::Idle);
    }

    #[test]
    fn hash_changes_with_title_or_description_and_is_stable() {
        let t = |title: &str, desc: &str| RemoteTask {
            id: "1".into(),
            title: title.into(),
            description: desc.into(),
            url: String::new(),
            parent: None,
        };
        assert_eq!(t("a", "b").hash(), t("a", "b").hash());
        assert_ne!(t("a", "b").hash(), t("a", "c").hash());
        assert_ne!(
            t("ab", "").hash(),
            t("a", "b").hash(),
            "the boundary counts"
        );
    }
}
