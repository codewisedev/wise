//! The numbers behind the overview tiles. Times are local, and `now` is passed in.
use chrono::{Duration, NaiveDate, NaiveDateTime, Timelike};

pub(crate) const HEAT_DAYS: usize = 5;
pub(crate) const HEALTH_DAYS: usize = 30;
/// Overdue, today, then the twelve days after it.
pub(crate) const DUE_BARS: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ok,
    Failed,
    Interrupted,
    /// Still going, or cancelled by the user: neither a success nor an error.
    Other,
}

impl Outcome {
    pub fn is_error(self) -> bool {
        matches!(self, Self::Failed | Self::Interrupted)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub at: NaiveDateTime,
    pub outcome: Outcome,
}

/// Days before today, or `None` for a future time.
fn age(at: NaiveDateTime, now: NaiveDateTime) -> Option<usize> {
    usize::try_from((now.date() - at.date()).num_days()).ok()
}

/// Events per hour; row 0 is the oldest day and the last row is today.
pub(crate) fn heatmap(times: &[NaiveDateTime], now: NaiveDateTime) -> [[u32; 24]; HEAT_DAYS] {
    let mut cells = [[0; 24]; HEAT_DAYS];
    for at in times {
        if let Some(age) = age(*at, now).filter(|a| *a < HEAT_DAYS) {
            cells[HEAT_DAYS - 1 - age][at.hour() as usize] += 1;
        }
    }
    cells
}

/// Events today, and yesterday up to this time of day, so a morning is not compared with a
/// whole day.
pub(crate) fn today_and_yesterday(times: &[NaiveDateTime], now: NaiveDateTime) -> (usize, usize) {
    let on = |day, until: NaiveDateTime| {
        times
            .iter()
            .filter(|at| age(**at, now) == Some(day) && at.time() <= until.time())
            .count()
    };
    let end = now.date().and_hms_opt(23, 59, 59).unwrap_or(now);
    (on(0, end), on(1, now))
}

/// Unfinished work by due day: `(overdue, bars)`, where bar 0 is everything overdue, bar 1 is
/// today and the rest are the days after. Later dates are not shown.
pub(crate) fn due_buckets(due: &[NaiveDate], today: NaiveDate) -> (usize, [u32; DUE_BARS]) {
    let mut bars = [0; DUE_BARS];
    for date in due {
        let ahead = (*date - today).num_days();
        let bar = if ahead < 0 { 0 } else { ahead as usize + 1 };
        if let Some(count) = bars.get_mut(bar) {
            *count += 1;
        }
    }
    (bars[0] as usize, bars)
}

/// The newest run of each key, so a failure that was later retried stops counting.
pub(crate) fn latest<K: PartialEq + Copy>(
    runs: impl Iterator<Item = (K, NaiveDateTime, Outcome)>,
) -> Vec<(K, NaiveDateTime, Outcome)> {
    let mut newest: Vec<(K, NaiveDateTime, Outcome)> = vec![];
    for run in runs {
        match newest.iter_mut().find(|n| n.0 == run.0) {
            Some(have) if run.1 > have.1 => *have = run,
            Some(_) => {}
            None => newest.push(run),
        }
    }
    newest
}

/// `(succeeded, errored)` per day for the last 30 days, oldest first.
pub(crate) fn health(samples: &[Sample], now: NaiveDateTime) -> [(u32, u32); HEALTH_DAYS] {
    let mut days = [(0, 0); HEALTH_DAYS];
    for s in samples {
        if let Some(age) = age(s.at, now).filter(|a| *a < HEALTH_DAYS) {
            let day = &mut days[HEALTH_DAYS - 1 - age];
            if s.outcome == Outcome::Ok {
                day.0 += 1;
            } else if s.outcome.is_error() {
                day.1 += 1;
            }
        }
    }
    days
}

/// Failed or interrupted runs started in the last 24 hours.
pub(crate) fn recent_errors(samples: &[Sample], now: NaiveDateTime) -> usize {
    samples
        .iter()
        .filter(|s| s.outcome.is_error() && s.at <= now && now - s.at <= Duration::hours(24))
        .count()
}

/// "now", "45m", "5h 10m" or "3d" until `at`.
pub(crate) fn until(at: NaiveDateTime, now: NaiveDateTime) -> String {
    let minutes = (at - now).num_minutes();
    match minutes {
        ..1 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, day).unwrap()
    }
    fn at(d: u32, hour: u32) -> NaiveDateTime {
        day(d).and_hms_opt(hour, 0, 0).unwrap()
    }

    #[test]
    fn activity_is_compared_up_to_the_same_time() {
        let times = [at(10, 9), at(10, 11), at(9, 8), at(9, 23), at(11, 0)];
        let now = at(10, 12);
        assert_eq!(today_and_yesterday(&times, now), (2, 1));
        assert_eq!(heatmap(&times, now)[HEAT_DAYS - 1][9], 1);
        assert_eq!(heatmap(&times, now)[HEAT_DAYS - 2][23], 1);
    }

    #[test]
    fn work_due_today_is_not_overdue() {
        let due = [day(9), day(1), day(10), day(11), day(30)];
        let (overdue, bars) = due_buckets(&due, day(10));
        assert_eq!(overdue, 2);
        assert_eq!(bars[..3], [2, 1, 1]);
        assert_eq!(bars.iter().sum::<u32>(), 4, "the far date is left out");
    }

    #[test]
    fn only_the_newest_run_of_an_issue_counts() {
        let runs = [
            (1, at(1, 0), Outcome::Failed),
            (1, at(2, 0), Outcome::Ok),
            (2, at(2, 0), Outcome::Ok),
            (2, at(3, 0), Outcome::Interrupted),
        ];
        let failing: Vec<_> = latest(runs.into_iter())
            .into_iter()
            .filter(|r| r.2.is_error())
            .map(|r| r.0)
            .collect();
        assert_eq!(failing, [2]);
    }

    #[test]
    fn health_errors_and_countdowns() {
        let run = |d, hour, outcome| Sample {
            at: at(d, hour),
            outcome,
        };
        let samples = [
            run(10, 9, Outcome::Ok),
            run(10, 9, Outcome::Failed),
            run(9, 23, Outcome::Interrupted),
            run(1, 0, Outcome::Failed),
        ];
        let now = at(10, 12);
        assert_eq!(health(&samples, now)[HEALTH_DAYS - 1], (1, 1));
        assert_eq!(recent_errors(&samples, now), 2);
        assert_eq!(until(now, now), "now");
        assert_eq!(until(at(10, 17), now), "5h 0m");
        assert_eq!(until(at(13, 12), now), "3d");
    }
}
