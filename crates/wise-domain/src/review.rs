//! CodeRabbit's `coderabbit review --agent` output: one JSON object per line.
//! See <https://docs.coderabbit.ai/cli/agent-mode>.
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Critical,
    Major,
    Minor,
    Trivial,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::Major => "Major",
            Self::Minor => "Minor",
            Self::Trivial => "Trivial",
            Self::Info => "Info",
        }
    }
    fn parse(text: &str) -> Self {
        match text {
            "critical" => Self::Critical,
            "major" => Self::Major,
            "minor" => Self::Minor,
            "trivial" => Self::Trivial,
            _ => Self::Info,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub file: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub title: String,
    /// What a person reads.
    pub comment: String,
    /// What an agent is told to do; empty when CodeRabbit sent none.
    pub instructions: String,
}

impl Finding {
    /// `src/a.rs:12-14`, `src/a.rs:12`, or just the file.
    pub fn place(&self) -> String {
        match (self.start_line, self.end_line) {
            (Some(a), Some(b)) if b > a => format!("{}:{a}-{b}", self.file),
            (Some(a), _) => format!("{}:{a}", self.file),
            _ => self.file.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Review {
    pub findings: Vec<Finding>,
    /// The text of an `error` event, when the review failed.
    pub error: Option<String>,
    /// A `complete` event arrived: the review ran to its end.
    pub complete: bool,
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().trim().to_owned()
}

/// Reads the stream line by line. Lines that are not JSON (a shell message, a half-written last
/// line) and event types this does not know are skipped. Findings come most severe first, in the
/// order CodeRabbit sent them otherwise.
pub fn parse(output: &str) -> Review {
    let mut review = Review::default();
    for line in output.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        match event["type"].as_str() {
            Some("finding") => {
                let comment = text(&event, "comment");
                let instructions = text(&event, "codegenInstructions");
                let title = text(&event, "title");
                let title = if title.is_empty() {
                    [&comment, &instructions]
                        .iter()
                        .find_map(|t| t.lines().next().filter(|l| !l.is_empty()))
                        .unwrap_or("Review comment")
                        .to_owned()
                } else {
                    title
                };
                review.findings.push(Finding {
                    severity: Severity::parse(event["severity"].as_str().unwrap_or("info")),
                    file: text(&event, "fileName"),
                    start_line: event["startLine"].as_u64().map(|n| n as u32),
                    end_line: event["endLine"].as_u64().map(|n| n as u32),
                    title,
                    comment: if comment.is_empty() {
                        instructions.clone()
                    } else {
                        comment
                    },
                    instructions,
                });
            }
            Some("complete") => review.complete = true,
            Some("error") => {
                let message = ["message", "error", "errorType"]
                    .iter()
                    .map(|k| text(&event, k))
                    .find(|t| !t.is_empty())
                    .unwrap_or_else(|| "The review failed.".into());
                review.error = Some(message);
            }
            _ => {}
        }
    }
    review.findings.sort_by_key(|f| f.severity);
    review
}

/// What the next agent is told to fix: the chosen findings, one section each. Nothing chosen
/// gives an instruction to change nothing, so a run is never blocked by an empty selection.
pub fn selection_text(chosen: &[&Finding]) -> String {
    if chosen.is_empty() {
        return "No review items were selected: make no changes and stop.\n".into();
    }
    let mut out = format!(
        "# Review comments to fix ({})\n\nFix only these, and change nothing else.\n",
        chosen.len()
    );
    for (i, f) in chosen.iter().enumerate() {
        out.push_str(&format!(
            "\n## {}. [{}] {}\n\nWhere: `{}`\n\n{}\n",
            i + 1,
            f.severity.label(),
            f.title,
            f.place(),
            f.comment
        ));
        if !f.instructions.is_empty() && f.instructions != f.comment {
            out.push_str(&format!("\nHow to fix it:\n\n{}\n", f.instructions));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAM: &str = "{\"type\":\"review_context\",\"workingDirectory\":\"/w\"}\n{\"type\":\"heartbeat\"}\nnot json at all\n{\"type\":\"finding\",\"severity\":\"minor\",\"fileName\":\"b.rs\",\"title\":\"Rename\",\"comment\":\"Use a better name.\",\"startLine\":3,\"endLine\":3}\n{\"type\":\"finding\",\"severity\":\"critical\",\"fileName\":\"a.rs\",\"codegenInstructions\":\"Check for None.\",\"startLine\":10,\"endLine\":12}\n{\"type\":\"status\",\"phase\":\"x\"}\n{\"type\":\"complete\",\"reused\":false}\n{\"type\":\"finding\"";

    #[test]
    fn findings_come_most_severe_first_and_noise_is_skipped() {
        let review = parse(STREAM);
        assert!(review.complete && review.error.is_none());
        assert_eq!(
            review.findings.len(),
            2,
            "heartbeat, status, junk and the cut-off line are skipped"
        );
        let first = &review.findings[0];
        assert_eq!(
            (first.severity, first.place().as_str()),
            (Severity::Critical, "a.rs:10-12")
        );
        assert_eq!(
            first.comment, "Check for None.",
            "falls back to the instructions"
        );
        assert_eq!(first.title, "Check for None.");
        assert_eq!(review.findings[1].place(), "b.rs:3");
    }

    #[test]
    fn an_error_event_or_a_missing_complete_event_is_visible() {
        let review = parse("{\"type\":\"error\",\"errorType\":\"interrupted\"}\n");
        assert_eq!(review.error.as_deref(), Some("interrupted"));
        assert!(!review.complete && review.findings.is_empty());
        assert!(!parse("").complete);
    }

    #[test]
    fn the_selection_lists_only_the_chosen_findings_and_an_empty_one_says_to_stop() {
        let review = parse(STREAM);
        let text = selection_text(&[&review.findings[1]]);
        assert!(
            text.contains("(1)")
                && text.contains("Use a better name.")
                && text.contains("`b.rs:3`")
        );
        assert!(!text.contains("Check for None."));
        assert!(selection_text(&[]).contains("make no changes and stop"));
        let both = selection_text(&[&review.findings[0], &review.findings[1]]);
        assert!(both.find("a.rs:10-12").unwrap() < both.find("b.rs:3").unwrap());
    }
}
