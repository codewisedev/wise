//! Token counts of runs that opened in a terminal, read from the logs both CLIs keep per working
//! folder. Input includes cached input, as Codex already counts it.
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// `(input, output)` for each id whose folders have any logged usage. The folders must be private to
/// that run: everything logged in them is counted.
pub fn of_dirs(home: &Path, runs: &[(Uuid, Vec<PathBuf>)]) -> HashMap<Uuid, (u64, u64)> {
    let mut totals: HashMap<Uuid, (u64, u64)> = HashMap::new();
    let mut add = |id: Uuid, input: u64, output: u64| {
        let total = totals.entry(id).or_default();
        total.0 += input;
        total.1 += output;
    };
    // Claude Code: one folder of transcripts per working directory.
    let mut seen = HashSet::new();
    for (id, dirs) in runs {
        for dir in dirs {
            let slug: String = dir
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            for file in logs(&home.join(".claude/projects").join(slug)) {
                // A reply is logged once per part, each repeating its usage: keep the last.
                let mut replies = HashMap::new();
                for line in lines(&file) {
                    let usage = &line["message"]["usage"];
                    if let Some(reply) = line["message"]["id"].as_str()
                        && usage.is_object()
                    {
                        replies.insert(reply.to_owned(), usage.clone());
                    }
                }
                for (reply, usage) in replies {
                    // A resumed chat copies earlier replies into its new file.
                    if seen.insert(reply) {
                        let n = |key: &str| usage[key].as_u64().unwrap_or(0);
                        let input = n("input_tokens")
                            + n("cache_creation_input_tokens")
                            + n("cache_read_input_tokens");
                        add(*id, input, n("output_tokens"));
                    }
                }
            }
        }
    }
    // Codex: every session in one tree; the first line names its working directory.
    for file in logs(&home.join(".codex/sessions")) {
        let mut session = lines(&file);
        let Some(cwd) = session
            .next()
            .and_then(|first| first["payload"]["cwd"].as_str().map(PathBuf::from))
        else {
            continue;
        };
        let Some((id, _)) = runs
            .iter()
            .find(|(_, dirs)| dirs.iter().any(|d| cwd.starts_with(d)))
        else {
            continue;
        };
        // The counter is cumulative, so the last one is the session's total.
        if let Some(total) = session
            .filter(|l| l["payload"]["type"] == "token_count")
            .filter_map(|l| {
                let total = &l["payload"]["info"]["total_token_usage"];
                Some((
                    total["input_tokens"].as_u64()?,
                    total["output_tokens"].as_u64()?,
                ))
            })
            .last()
        {
            add(*id, total.0, total.1);
        }
    }
    totals.retain(|_, (input, output)| *input + *output > 0);
    totals
}

fn logs(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind)
                    if kind.is_file() && entry.path().extension() == Some("jsonl".as_ref()) =>
                {
                    found.push(entry.path())
                }
                _ => {}
            }
        }
    }
    found
}

fn lines(file: &Path) -> impl Iterator<Item = Value> {
    std::fs::File::open(file)
        .ok()
        .into_iter()
        .flat_map(|f| std::io::BufReader::new(f).lines().map_while(Result::ok))
        .filter_map(|l| serde_json::from_str(&l).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, lines: &[&str]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, lines.join("\n")).unwrap();
    }

    #[test]
    fn both_clis_are_counted_once_per_reply_and_session() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let reply = r#"{"message":{"id":"m1","usage":{"input_tokens":1,"cache_read_input_tokens":9,"output_tokens":2}}}"#;
        write(
            home.join(".claude/projects/-w-a-b/s.jsonl"),
            &[reply, reply],
        );
        let count = |n: u64| {
            format!(
                r#"{{"payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{n},"output_tokens":1}}}}}}}}"#
            )
        };
        write(
            home.join(".codex/sessions/2026/x.jsonl"),
            &[r#"{"payload":{"cwd":"/w/c/sub"}}"#, &count(5), &count(40)],
        );
        let (claude, codex, idle) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let found = of_dirs(
            home,
            &[
                (claude, vec!["/w/a.b".into()]),
                (codex, vec!["/w/c".into()]),
                (idle, vec!["/w/none".into()]),
            ],
        );
        assert_eq!(found, HashMap::from([(claude, (10, 2)), (codex, (40, 1))]));
    }
}
