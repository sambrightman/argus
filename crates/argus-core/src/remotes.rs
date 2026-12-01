//! What a fetch learns about a remote beyond its branches: where its HEAD
//! (its default branch) moved, and which of its branches it no longer has.
//!
//! argus's fetches (and pulls) follow the remote's HEAD, so the clone's
//! idea of the default branch (`refs/remotes/<remote>/HEAD`) stays the
//! remote's; local branches are never moved, renamed or created. Beside
//! the fetch, `git remote prune --dry-run` says which remote-tracking
//! branches the remote no longer has: a fetch alone doesn't (unless told
//! to prune them, which argus leaves to your config). Both are kept in
//! [`RECORD`] in the repo's git dir, for status to read: what's in it is
//! only shown, and checked against the refs there are.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the record is kept, in the repo's common git dir (shared by its
/// worktrees, as the remote-tracking refs are).
pub const RECORD: &str = "argus/remotes";

/// A remote's HEAD moved by one of argus's fetches: the branch the clone
/// took as the default, and the one it takes now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Moved {
    pub remote: String,
    pub from: String,
    pub to: String,
}

/// What the record holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// Remote-tracking refs (full names) whose branch the remote no longer
    /// has, as last asked.
    pub stale: Vec<String>,
    /// Each remote's last HEAD move seen.
    pub moved: Vec<Moved>,
}

impl Record {
    fn parse(text: &str) -> Self {
        let mut r = Record::default();
        for line in text.lines() {
            let words: Vec<&str> = line.split(' ').collect();
            match words.as_slice() {
                ["stale", name] => r.stale.push((*name).to_string()),
                ["moved", remote, from, to] => r.moved.push(Moved {
                    remote: (*remote).to_string(),
                    from: (*from).to_string(),
                    to: (*to).to_string(),
                }),
                _ => {}
            }
        }
        r
    }

    fn text(&self) -> String {
        let stale = self.stale.iter().map(|s| format!("stale {s}\n"));
        let moved =
            (self.moved.iter()).map(|m| format!("moved {} {} {}\n", m.remote, m.from, m.to));
        stale.chain(moved).collect()
    }
}

fn record_path(common_dir: &Path) -> PathBuf {
    common_dir.join(RECORD)
}

/// The record in `common_dir`; empty when there's none.
pub fn read(common_dir: &Path) -> Record {
    std::fs::read_to_string(record_path(common_dir))
        .map(|t| Record::parse(&t))
        .unwrap_or_default()
}

/// Writes `r`, or removes the record when it holds nothing.
fn write(common_dir: &Path, r: &Record) -> std::io::Result<()> {
    let path = record_path(common_dir);
    let text = r.text();
    if text.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

/// What a fetch in a repo is to do, from its config: which remotes' HEAD
/// it follows (those you haven't said how to treat), and which remote is
/// asked what it no longer has (the one `git fetch` fetches, unless it
/// prunes anyway).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// `-c` settings for the fetch: `remote.<name>.followRemoteHEAD=always`.
    pub config: Vec<String>,
    /// The remote `git fetch` fetches, for a dry run of pruning it.
    pub prune_dry_run: Option<String>,
    /// The remote fetched, when known: its HEAD is compared before and
    /// after.
    pub remote: Option<String>,
    common_dir: PathBuf,
}

/// The plan for a fetch in `cwd`; none when it isn't a repo argus can open.
pub fn plan(cwd: &Path) -> Option<Plan> {
    let repo = crate::isolation::open(cwd).ok()?;
    let cfg = repo.config_snapshot();
    let set = |key: &str| cfg.string(key).is_some();
    let remotes: Vec<String> = repo.remote_names().iter().map(|n| n.to_string()).collect();
    let config = if set("fetch.followRemoteHEAD") {
        vec![]
    } else {
        remotes
            .iter()
            .filter(|r| !set(&format!("remote.{r}.followRemoteHEAD")))
            .map(|r| format!("remote.{r}.followRemoteHEAD=always"))
            .collect()
    };
    let remote = repo
        .remote_default_name(gix::remote::Direction::Fetch)
        .map(|n| n.to_string())
        .filter(|r| remotes.contains(r));
    let prunes = |key: &str| cfg.boolean(key).unwrap_or(false);
    let prune_dry_run = remote
        .clone()
        .filter(|r| !prunes(&format!("remote.{r}.prune")) && !prunes("fetch.prune"));
    Some(Plan {
        config,
        prune_dry_run,
        remote,
        common_dir: repo.common_dir().to_path_buf(),
    })
}

/// The branch `refs/remotes/<remote>/HEAD` points to, if it's set.
fn head_of(cwd: &Path, remote: &str) -> Option<String> {
    let o = git_out(
        cwd,
        &[
            "symbolic-ref",
            "-q",
            "--short",
            &format!("refs/remotes/{remote}/HEAD"),
        ],
    )?;
    o.strip_prefix(&format!("{remote}/")).map(String::from)
}

fn git_out(cwd: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        // the dry run's lines are read, so in git's own words
        .env("LC_ALL", "C")
        .envs(crate::isolation::git_env().iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The remote-tracking refs (full names) `git remote prune --dry-run`
/// would delete; none when it couldn't ask.
fn would_prune(cwd: &Path, remote: &str) -> Option<Vec<String>> {
    let out = git_out(cwd, &["remote", "prune", "--dry-run", remote])?;
    Some(
        out.lines()
            .filter_map(|l| l.trim().strip_prefix("* [would prune] "))
            .map(|short| format!("refs/remotes/{short}"))
            .collect(),
    )
}

/// Runs `fetch` (a fetch or pull, given the plan's `-c` settings) with the
/// dry run beside it, and records what they found: the remote's HEAD
/// moved, and its branches gone (replacing what was recorded for it; kept
/// when the dry run couldn't ask). Whatever happens to the record, the
/// fetch's outcome is what's returned.
pub fn fetching<T>(cwd: &Path, plan: &Plan, fetch: impl FnOnce() -> T) -> T {
    let before = plan.remote.as_deref().and_then(|r| head_of(cwd, r));
    let (outcome, pruned) = std::thread::scope(|s| {
        let dry = plan
            .prune_dry_run
            .as_deref()
            .map(|r| s.spawn(move || would_prune(cwd, r)));
        let outcome = fetch();
        (outcome, dry.and_then(|d| d.join().ok().flatten()))
    });
    let mut record = read(&plan.common_dir);
    let mut changed = false;
    if let Some(remote) = &plan.remote {
        let prefix = format!("refs/remotes/{remote}/");
        // asked, or pruned by the fetch itself (your config): either way
        // what was recorded for the remote is replaced
        if pruned.is_some() || plan.prune_dry_run.is_none() {
            let before = record.stale.len();
            record.stale.retain(|r| !r.starts_with(&prefix));
            changed |= record.stale.len() != before;
        }
        if let Some(gone) = pruned.filter(|g| !g.is_empty()) {
            record.stale.extend(gone);
            changed = true;
        }
        let after = head_of(cwd, remote);
        if let (Some(from), Some(to)) = (before, after)
            && from != to
        {
            record.moved.retain(|m| m.remote != *remote);
            record.moved.push(Moved {
                remote: remote.clone(),
                from,
                to,
            });
            changed = true;
        }
    }
    if changed {
        // (only shown: a record that can't be written leaves things as
        // they'd be without one)
        let _ = write(&plan.common_dir, &record);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_reads_back_as_written_and_ignores_what_it_doesnt_know() {
        let r = Record {
            stale: vec![
                "refs/remotes/origin/master".into(),
                "refs/remotes/up/x".into(),
            ],
            moved: vec![Moved {
                remote: "origin".into(),
                from: "master".into(),
                to: "main".into(),
            }],
        };
        assert_eq!(Record::parse(&r.text()), r);
        let odd = format!("{}future words here\nstale\n", r.text());
        assert_eq!(Record::parse(&odd), r);
        assert_eq!(Record::default().text(), "");
    }
}
