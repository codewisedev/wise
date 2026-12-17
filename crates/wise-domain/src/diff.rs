//! A unified diff split into files and lines, for a GitHub-style "files changed" view.
//!
//! The input is `git diff` output, optionally followed by blocks for untracked files that start
//! with `--- /dev/null` and have no `diff --git` line (see `wise_runtime::git::diff`).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

impl FileStatus {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// An `@@ … @@` header.
    Hunk,
    Add,
    Del,
    Context,
    /// A remark such as "Binary files differ"; never a line of the file.
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// Where a renamed file came from.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub additions: usize,
    pub deletions: usize,
    pub lines: Vec<DiffLine>,
}

impl FileDiff {
    fn new(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            old_path: None,
            status: FileStatus::Modified,
            additions: 0,
            deletions: 0,
            lines: vec![],
        }
    }
}

/// `a/x y` or `"a/x"` to `x y`: removes git's prefix and quotes.
fn strip_prefix(name: &str) -> &str {
    let name = name.trim_matches('"');
    name.strip_prefix("a/")
        .or_else(|| name.strip_prefix("b/"))
        .unwrap_or(name)
}

/// The file name in a `--- ` or `+++ ` line, or `None` for `/dev/null`.
fn side_name(rest: &str) -> Option<&str> {
    let name = rest.split('\t').next().unwrap_or(rest);
    (name != "/dev/null").then(|| strip_prefix(name))
}

/// Where a hunk is: the next old and new line numbers, and how many lines of each side remain.
struct Hunk {
    old: u32,
    new: u32,
    old_left: u32,
    new_left: u32,
}

/// `@@ -12,3 +14,4 @@` to a hunk starting at old line 12 and new line 14.
fn hunk(header: &str) -> Hunk {
    let mut sides = header.split_whitespace().skip(1).take(2).map(|part| {
        let mut numbers = part.trim_start_matches(['-', '+']).split(',');
        let start = numbers.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let count = numbers.next().and_then(|n| n.parse().ok()).unwrap_or(1);
        (start, count)
    });
    let (old, old_left) = sides.next().unwrap_or((0, 0));
    let (new, new_left) = sides.next().unwrap_or((0, 0));
    Hunk {
        old,
        new,
        old_left,
        new_left,
    }
}

pub fn parse(diff: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = vec![];
    let mut at: Option<Hunk> = None;
    // True from a file's first header line until its first hunk or body line.
    let mut header = false;
    // The current file's `+++` line was seen: a further `---` starts another file.
    let mut named = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // "a/x b/x": the second half is the new name, which is what we show. A name with a
            // space in it is ambiguous here, so `+++` or `rename to` corrects it below.
            let name = rest
                .rsplit_once(" b/")
                .map(|(_, new)| new)
                .or_else(|| rest.split_whitespace().last())
                .unwrap_or(rest);
            files.push(FileDiff::new(strip_prefix(name)));
            at = None;
            header = true;
            named = false;
            continue;
        }
        if at.is_none() {
            // Outside a hunk: a file header, an untracked file's body, or a remark.
            if let Some(rest) = line.strip_prefix("--- ") {
                // An untracked block has no `diff --git` line: it starts here.
                if !header || named {
                    files.push(FileDiff::new(""));
                    header = true;
                    named = false;
                }
                let file = files.last_mut().expect("a file");
                match side_name(rest) {
                    Some(name) => file.path = name.to_owned(),
                    None => file.status = FileStatus::Added,
                }
                continue;
            }
            let Some(file) = files.last_mut() else {
                continue;
            };
            if header {
                if let Some(rest) = line.strip_prefix("+++ ") {
                    named = true;
                    match side_name(rest) {
                        Some(name) => file.path = name.to_owned(),
                        None => file.status = FileStatus::Deleted,
                    }
                    continue;
                } else if line.starts_with("new file mode") {
                    file.status = FileStatus::Added;
                    continue;
                } else if line.starts_with("deleted file mode") {
                    file.status = FileStatus::Deleted;
                    continue;
                } else if let Some(from) = line.strip_prefix("rename from ") {
                    file.status = FileStatus::Renamed;
                    file.old_path = Some(from.to_owned());
                    continue;
                } else if let Some(to) = line.strip_prefix("rename to ") {
                    file.path = to.to_owned();
                    continue;
                } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch")
                {
                    file.lines
                        .push(note("Binary file: no text changes to show"));
                    continue;
                }
            }
            if line.starts_with("@@") {
                header = false;
                let h = hunk(line);
                // A hunk of zero lines on both sides is just its header.
                at = (h.old_left + h.new_left > 0).then_some(h);
                file.lines.push(DiffLine {
                    kind: LineKind::Hunk,
                    old: None,
                    new: None,
                    text: line.to_owned(),
                });
            } else if let Some(text) = line.strip_prefix('+') {
                // The body of an untracked file.
                header = false;
                file.additions += 1;
                let number = file.additions as u32;
                file.lines.push(DiffLine {
                    kind: LineKind::Add,
                    old: None,
                    new: Some(number),
                    text: text.to_owned(),
                });
            } else if line.starts_with('\\') {
                file.lines.push(note(line.trim_start_matches('\\').trim()));
            } else if line.starts_with('[') {
                file.lines.push(note(line.trim_matches(['[', ']'])));
            }
            continue;
        }
        let (Some(file), Some(h)) = (files.last_mut(), at.as_mut()) else {
            continue;
        };
        if line.starts_with("@@") {
            *h = hunk(line);
            file.lines.push(DiffLine {
                kind: LineKind::Hunk,
                old: None,
                new: None,
                text: line.to_owned(),
            });
            continue;
        }
        let (kind, text) = match line.chars().next() {
            Some('+') => (LineKind::Add, &line[1..]),
            Some('-') => (LineKind::Del, &line[1..]),
            Some('\\') => {
                file.lines.push(note(line.trim_start_matches('\\').trim()));
                continue;
            }
            // A blank context line may have lost its leading space.
            Some(' ') => (LineKind::Context, &line[1..]),
            _ => (LineKind::Context, line),
        };
        let (old, new) = match kind {
            LineKind::Add => {
                file.additions += 1;
                h.new_left = h.new_left.saturating_sub(1);
                h.new += 1;
                (None, Some(h.new - 1))
            }
            LineKind::Del => {
                file.deletions += 1;
                h.old_left = h.old_left.saturating_sub(1);
                h.old += 1;
                (Some(h.old - 1), None)
            }
            _ => {
                h.old_left = h.old_left.saturating_sub(1);
                h.new_left = h.new_left.saturating_sub(1);
                h.old += 1;
                h.new += 1;
                (Some(h.old - 1), Some(h.new - 1))
            }
        };
        file.lines.push(DiffLine {
            kind,
            old,
            new,
            text: text.to_owned(),
        });
        if h.old_left == 0 && h.new_left == 0 {
            at = None;
        }
    }
    files.retain(|f| !f.path.is_empty());
    files
}

fn note(text: &str) -> DiffLine {
    DiffLine {
        kind: LineKind::Note,
        old: None,
        new: None,
        text: text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIT: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,4 @@ fn main\n one\n-two\n+TWO\n+three\n four\n\\ No newline at end of file\ndiff --git a/new.txt b/new.txt\nnew file mode 100644\nindex 0..3\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+a\n+b\ndiff --git a/old.txt b/old.txt\ndeleted file mode 100644\nindex 4..0\n--- a/old.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\ndiff --git a/x.rs b/y.rs\nsimilarity index 90%\nrename from x.rs\nrename to y.rs\ndiff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n";

    #[test]
    fn git_blocks_become_files_with_status_counts_and_line_numbers() {
        let files = parse(GIT);
        let names: Vec<_> = files.iter().map(|f| (f.path.as_str(), f.status)).collect();
        assert_eq!(
            names,
            [
                ("src/a.rs", FileStatus::Modified),
                ("new.txt", FileStatus::Added),
                ("old.txt", FileStatus::Deleted),
                ("y.rs", FileStatus::Renamed),
                ("img.png", FileStatus::Modified),
            ]
        );
        let a = &files[0];
        assert_eq!((a.additions, a.deletions), (2, 1));
        let numbered: Vec<_> = a.lines.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(
            numbered,
            [
                (LineKind::Hunk, None, None),
                (LineKind::Context, Some(1), Some(1)),
                (LineKind::Del, Some(2), None),
                (LineKind::Add, None, Some(2)),
                (LineKind::Add, None, Some(3)),
                (LineKind::Context, Some(3), Some(4)),
                (LineKind::Note, None, None),
            ]
        );
        assert_eq!(files[2].deletions, 1);
        assert_eq!(files[3].old_path.as_deref(), Some("x.rs"));
        assert!(files[3].lines.is_empty(), "a pure rename has no lines");
        assert_eq!(files[4].lines[0].kind, LineKind::Note);
    }

    #[test]
    fn untracked_blocks_without_a_git_header_are_added_files() {
        let text = "diff --git a/m.rs b/m.rs\n--- a/m.rs\n+++ b/m.rs\n@@ -1 +1 @@\n-a\n+b\n\n--- /dev/null\n+++ notes/todo.md\n+one\n+two\n\n--- /dev/null\n+++ big.bin\n[symlink or file larger than 1 MiB; inspect in worktree]\n\n--- /dev/null\n+++ bin.dat\n[binary file]\n";
        let files = parse(text);
        assert_eq!(files.len(), 4, "{files:#?}");
        assert_eq!(
            (files[1].path.as_str(), files[1].status),
            ("notes/todo.md", FileStatus::Added)
        );
        assert_eq!(files[1].additions, 2);
        assert_eq!(files[1].lines[1].new, Some(2));
        assert_eq!(files[2].lines[0].kind, LineKind::Note);
        assert_eq!(files[3].lines[0].text, "binary file");
        assert_eq!(
            files[0].additions, 1,
            "the tracked file is unchanged by what follows"
        );
    }

    #[test]
    fn no_changes_and_garbage_give_no_files() {
        assert!(parse("").is_empty());
        assert!(parse("No changes in this worktree.").is_empty());
    }

    #[test]
    fn a_file_name_with_a_space_is_named_by_its_plus_line() {
        let files = parse(
            "diff --git a/my file.rs b/my file.rs\n--- a/my file.rs\n+++ b/my file.rs\n@@ -1 +1 @@\n-x\n+y\n",
        );
        assert_eq!(files[0].path, "my file.rs");
    }
}
