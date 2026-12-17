use std::path::{Path, PathBuf};
use tokio::process::Command;
use wise_domain::{Error, Result};

async fn git(repo: &Path, args: &[&str]) -> Result<String> {
    git_with_index(repo, args, None).await
}
/// `git`, optionally with its own index file, so a snapshot never touches the user's staging area.
async fn git_with_index(repo: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    #[cfg(unix)]
    command.process_group(0);
    let child = command.spawn()?;
    let _guard = crate::ProcessGuard::new(
        child
            .id()
            .ok_or_else(|| Error("Missing Git process ID".into()))?,
    );
    let output = child.wait_with_output().await?;
    if !output.status.success() {
        return Err(Error(String::from_utf8_lossy(&output.stderr).trim().into()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
/// The Git checkout a folder belongs to: the nearest ancestor holding a `.git` entry. A plain
/// file-system check, so the interface can label folders without starting a process.
pub fn toplevel(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|a| a.join(".git").exists())
        .map(Path::to_path_buf)
}
/// A private repository for work that needs no existing folder: an empty first commit gives it a
/// base to diff against, and agents that refuse to run outside a repository still start.
pub async fn scratch(dir: &Path, branch: Option<&str>) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    git(dir, &["init", "-q"]).await?;
    git(
        dir,
        &[
            "-c",
            "user.name=Wise",
            "-c",
            "user.email=wise@localhost.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Start",
        ],
    )
    .await?;
    if let Some(branch) = branch {
        git(dir, &["switch", "-q", "-c", branch]).await?;
    }
    Ok(git(dir, &["rev-parse", "HEAD"]).await?.trim().to_owned())
}
pub async fn verify(repo: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(
        git(repo, &["rev-parse", "--show-toplevel"]).await?.trim(),
    ))
}
/// The commit a copy starts from: `HEAD`. A repository with no commits yet has none, so its first
/// commit is made out of the files in the folder (never touching its index or branch): the copy is
/// not empty, and "what the run changed" is measured from it.
async fn start_commit(repo: &Path) -> Result<String> {
    if let Ok(head) = git(repo, &["rev-parse", "--verify", "-q", "HEAD"]).await {
        return Ok(head.trim().to_owned());
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let index = std::env::temp_dir().join(format!("wise-index-{}-{nanos}", std::process::id()));
    let made = async {
        git_with_index(repo, &["add", "-A"], Some(&index)).await?;
        let tree = git_with_index(repo, &["write-tree"], Some(&index)).await?;
        git(
            repo,
            &[
                "-c",
                "user.name=Wise",
                "-c",
                "user.email=wise@localhost.invalid",
                "commit-tree",
                tree.trim(),
                "-m",
                "Wise: the files in the folder when the run started",
            ],
        )
        .await
    }
    .await;
    let _ = std::fs::remove_file(&index);
    Ok(made?.trim().to_owned())
}
pub async fn prepare(repo: &Path, worktree: &Path) -> Result<String> {
    let base = start_commit(repo).await?;
    let path = worktree
        .to_str()
        .ok_or_else(|| Error("Worktree path is not valid Unicode".into()))?;
    git(repo, &["worktree", "add", "--detach", path, &base]).await?;
    Ok(base)
}
/// Like `prepare`, but on a new branch, so work can be committed and pushed.
pub async fn prepare_branch(repo: &Path, worktree: &Path, branch: &str) -> Result<String> {
    let base = start_commit(repo).await?;
    let path = worktree
        .to_str()
        .ok_or_else(|| Error("Worktree path is not valid Unicode".into()))?;
    git(repo, &["worktree", "add", "-b", branch, path, &base]).await?;
    Ok(base)
}
pub async fn diff(worktree: &Path, base: &str) -> Result<String> {
    if base.is_empty() {
        return Err(Error("This run has no worktree yet".into()));
    }
    let mut output = git(
        worktree,
        &["diff", "--no-ext-diff", "--no-color", base, "--"],
    )
    .await?;
    let untracked = git(
        worktree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )
    .await?;
    for file in untracked.split('\0').filter(|s| !s.is_empty()) {
        let path = worktree.join(file);
        output.push_str(&format!("\n--- /dev/null\n+++ {file}\n"));
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || metadata.len() > 1024 * 1024 {
            output.push_str("[symlink or file larger than 1 MiB; inspect in worktree]\n");
            continue;
        }
        match std::fs::read_to_string(path) {
            Ok(text) => {
                for line in text.lines() {
                    output.push('+');
                    output.push_str(line);
                    output.push('\n');
                }
            }
            Err(_) => output.push_str("[binary file]\n"),
        }
    }
    if output.is_empty() {
        output = "No changes in this worktree.".into();
    }
    Ok(output)
}
