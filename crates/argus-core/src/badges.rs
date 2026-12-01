//! Succinct, UI-agnostic summary of an entry as a list of badges: each an
//! icon (see [`crate::icons`]) with the repo's data (a count, branch or tag
//! name) and a colour [`Role`]. Front-ends map roles to colours/styles; the
//! text is already compact.

use serde::Serialize;

use crate::attention::Issue;
use crate::icons::Icons;
use crate::status::Head;
use crate::workspace::Entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    /// The tag at this place in `[tags]`.
    Tag(usize),
    New,
    Hidden,
    Branch,
    DefaultBranch,
    Detached,
    Ahead,
    Behind,
    Staged,
    Unstaged,
    Untracked,
    Conflict,
    Stash,
    Warning,
    Error,
    Dim,
    DiffAdd,
    DiffRemove,
    DiffHunk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Badge {
    pub role: Role,
    pub text: String,
}

/// Flag badges, shown before the name: the repo's tags (`tags`: each
/// tag's name and icon, in config order, as [`crate::Config::tag_icons`]
/// gives them), then new, hidden and pull.
pub fn flags(e: &Entry, i: &Icons, tags: &[(String, String)]) -> Vec<Badge> {
    let mut v = vec![];
    let b = |role, text: &str| Badge {
        role,
        text: text.to_string(),
    };
    for (n, (name, icon)) in tags.iter().enumerate() {
        // (pull and ignore show as states, below)
        if !crate::config::acts(name) && e.flags.has(name) {
            v.push(b(Role::Tag(n), icon));
        }
    }
    if e.flags.new {
        v.push(b(Role::New, &i.new));
    }
    if e.flags.ignored {
        v.push(b(Role::Hidden, &i.ignored));
    } else if e.flags.snoozed {
        v.push(b(Role::Hidden, &i.snoozed));
    }
    // (never with ignored: ignore excludes pull)
    if e.flags.pull {
        // (a tag like the others, shown here among the states)
        let at = tags.iter().position(|(n, _)| n == crate::config::PULL);
        v.push(b(Role::Tag(at.unwrap_or(usize::MAX)), &i.pull));
    }
    v
}

/// Branch badge.
pub fn branch(e: &Entry, i: &Icons) -> Option<Badge> {
    let s = e.status()?;
    Some(match &s.head {
        Head::Branch(b) | Head::Unborn(b) => Badge {
            role: if s.on_default() {
                Role::DefaultBranch
            } else {
                Role::Branch
            },
            text: format!("{}{b}", i.branch),
        },
        // A tag says more than the commit id: the one HEAD is on, else
        // where it is relative to the nearest one.
        Head::Detached(id) => Badge {
            role: Role::Detached,
            text: match (s.tags.as_slice(), &s.describe) {
                ([t], _) => format!("{}{t}", i.detached),
                ([t, rest @ ..], _) => format!("{}{t} (& {} more)", i.detached, rest.len()),
                ([], Some(d)) => format!("{}{d}", i.detached),
                ([], None) => format!("{}{id}", i.detached),
            },
        },
    })
}

/// The icon that says a repo has `issue`. Every issue has one, shown in
/// the row: a repo is never listed as needing attention without its row
/// saying why. (No wildcard here: a new issue can't be added without
/// choosing its icon.) Uncommitted paths show by kind (staged, unstaged,
/// untracked); this is the first of them.
pub fn issue_icon<'a>(issue: &Issue, i: &'a Icons) -> &'a str {
    match issue {
        Issue::Conflicts(_) => &i.conflict,
        Issue::InProgress => &i.in_progress,
        Issue::Dirty(_) => &i.unstaged,
        Issue::Unpushed(_) => &i.ahead,
        Issue::UpstreamGone => &i.gone,
        Issue::NoUpstream => &i.no_upstream,
        Issue::UnpushedBranches(_) => &i.branches,
        Issue::Detached => &i.detached,
        Issue::DetachedCommits(_) => &i.detached_commits,
        Issue::NonDefaultBranch => &i.off_default,
        Issue::Stashes(_) => &i.stash,
        Issue::Behind(_) => &i.behind,
        Issue::NoRemote => &i.no_remote,
        Issue::StaleWorktrees(_) => &i.stale_worktrees,
        Issue::FinishedWorktree => &i.finished_worktree,
        Issue::StaleRemoteRefs(_) => &i.stale_remote_refs,
    }
}

/// State badges after the branch: ahead/behind, changes, stashes, problems.
///
/// A badge stating a fact about the repo (a count, where HEAD is) shows
/// whether or not its issue is ignored: it's still true. One that exists
/// only to warn (no upstream, unpushed branches) comes from the issues
/// still counted, so ignoring it removes it.
pub fn state(e: &Entry, i: &Icons) -> Vec<Badge> {
    let mut v = vec![];
    if let Some(err) = e.error() {
        let first = err.lines().next().unwrap_or(err);
        v.push(Badge {
            role: Role::Error,
            text: format!("{} {first}", i.error.trim_end()),
        });
        return v;
    }
    let Some(s) = e.status() else { return v };
    let mut push = |role, text: String| v.push(Badge { role, text });
    if let Some(op) = s.in_progress {
        push(
            Role::Conflict,
            format!("{} {}", i.in_progress.trim_end(), op.label()),
        );
    }
    if s.changes.conflicted > 0 {
        push(
            Role::Conflict,
            format!("{}{}", i.conflict, s.changes.conflicted),
        );
    }
    if let Some(t) = &s.upstream {
        if t.gone {
            push(Role::Warning, i.gone.to_string());
        }
        if t.ahead > 0 {
            push(Role::Ahead, format!("{}{}", i.ahead, t.ahead));
        }
        if t.behind > 0 {
            push(Role::Behind, format!("{}{}", i.behind, t.behind));
        }
    }
    if e.issues.contains(&Issue::NoRemote) {
        push(Role::Warning, i.no_remote.to_string());
    }
    if e.issues.contains(&Issue::NoUpstream) {
        push(Role::Warning, i.no_upstream.to_string());
    }
    if s.changes.staged > 0 {
        push(Role::Staged, format!("{}{}", i.staged, s.changes.staged));
    }
    if s.changes.unstaged > 0 {
        push(
            Role::Unstaged,
            format!("{}{}", i.unstaged, s.changes.unstaged),
        );
    }
    if s.changes.untracked > 0 {
        push(
            Role::Untracked,
            format!("{}{}", i.untracked, s.changes.untracked),
        );
    }
    if !s.stashes.is_empty() {
        push(Role::Stash, format!("{}{}", i.stash, s.stashes.len()));
    }
    for issue in &e.issues {
        let icon = issue_icon(issue, i);
        match issue {
            Issue::UnpushedBranches(n) => push(Role::Warning, format!("{icon}{n}")),
            Issue::DetachedCommits(n) => push(Role::Conflict, format!("{icon}{n}")),
            Issue::NonDefaultBranch => push(Role::Branch, icon.to_string()),
            Issue::FinishedWorktree => push(Role::Branch, icon.to_string()),
            Issue::StaleWorktrees(n) => push(Role::Warning, format!("{icon}{n}")),
            Issue::StaleRemoteRefs(n) => push(Role::Warning, format!("{icon}{n}")),
            // shown above, from the status
            _ => {}
        }
    }
    v
}
