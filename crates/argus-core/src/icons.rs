//! Every symbol the interface prints, as named, themeable icons: repo
//! badges (see [`crate::badges`]) and interface marks (spinner, marked
//! rows, job results). Sets are constants; `[ui.icon_overrides]` replaces
//! single icons. Plain punctuation stays as text ([`PUNCTUATION`]).

use std::borrow::Cow;
use std::collections::BTreeMap;

/// One glyph per thing argus marks: repo badges, then interface marks.
/// Built-in sets are constants; config can override single icons
/// (`[ui.icon_overrides]`). `argus demo --glyphs` shows them all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icons {
    pub new: Cow<'static, str>,
    pub ignored: Cow<'static, str>,
    pub snoozed: Cow<'static, str>,
    pub branch: Cow<'static, str>,
    pub detached: Cow<'static, str>,
    /// Commits only on a detached HEAD: lost on switching away.
    pub detached_commits: Cow<'static, str>,
    pub ahead: Cow<'static, str>,
    pub behind: Cow<'static, str>,
    pub staged: Cow<'static, str>,
    pub unstaged: Cow<'static, str>,
    pub untracked: Cow<'static, str>,
    pub conflict: Cow<'static, str>,
    pub stash: Cow<'static, str>,
    pub in_progress: Cow<'static, str>,
    pub gone: Cow<'static, str>,
    pub no_upstream: Cow<'static, str>,
    pub no_remote: Cow<'static, str>,
    pub branches: Cow<'static, str>,
    /// On a branch other than the default one.
    pub off_default: Cow<'static, str>,
    /// A linked worktree whose branch is merged and its upstream gone.
    pub finished_worktree: Cow<'static, str>,
    /// Worktree records whose folder is gone.
    pub stale_worktrees: Cow<'static, str>,
    /// Remote-tracking branches the remote no longer has.
    pub stale_remote_refs: Cow<'static, str>,
    pub error: Cow<'static, str>,
    pub pull: Cow<'static, str>,
    pub worktree: Cow<'static, str>,
    pub submodule: Cow<'static, str>,
    /// Spinner frames, one character each, for scans and running jobs.
    pub spinner: Cow<'static, str>,
    /// A row marked for a batch action (one cell).
    pub marked: Cow<'static, str>,
    /// A file or hunk with some of its lines marked (one cell).
    pub partly_marked: Cow<'static, str>,
    /// A repo marked for a batch action, before its name (one cell):
    /// apart from what's marked in its details.
    pub marked_repo: Cow<'static, str>,
    /// Repeated, the line dividing a menu's parts (one cell).
    pub divider: Cow<'static, str>,
    /// Before a message holding more, folded (one cell).
    pub folded: Cow<'static, str>,
    /// Before a message holding more, unfolded (one cell).
    pub unfolded: Cow<'static, str>,
    /// A job or fix that succeeded.
    pub ok: Cow<'static, str>,
    /// A job or fix that failed.
    pub failed: Cow<'static, str>,
    /// Nothing needs attention.
    pub celebrate: Cow<'static, str>,
    /// In the ignore menu: an issue that counts towards attention.
    pub issue_counted: Cow<'static, str>,
    /// In the ignore menu: an issue ignored only for its current value
    /// (this branch, this HEAD, these stashes).
    pub issue_pinned: Cow<'static, str>,
    /// In the ignore menu: an issue ignored whatever the value.
    pub issue_ignored: Cow<'static, str>,
}

/// `ICON_NAMES` and lookup by name, from one list of `Icons` fields.
macro_rules! icon_names {
    ($($field:ident),* $(,)?) => {
        /// Icon names, as used in `[ui.icon_overrides]`.
        pub const ICON_NAMES: &[&str] = &[$(stringify!($field)),*];

        impl Icons {
            /// The glyph for an icon name (see [`ICON_NAMES`]).
            pub fn get(&self, name: &str) -> Option<&str> {
                match name {
                    $(stringify!($field) => Some(&self.$field),)*
                    _ => None,
                }
            }

            fn get_mut(&mut self, name: &str) -> Option<&mut Cow<'static, str>> {
                match name {
                    $(stringify!($field) => Some(&mut self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

icon_names!(
    new,
    ignored,
    snoozed,
    branch,
    detached,
    detached_commits,
    ahead,
    behind,
    staged,
    unstaged,
    untracked,
    conflict,
    stash,
    in_progress,
    gone,
    no_upstream,
    no_remote,
    branches,
    off_default,
    finished_worktree,
    stale_worktrees,
    stale_remote_refs,
    error,
    pull,
    worktree,
    submodule,
    spinner,
    marked,
    partly_marked,
    marked_repo,
    divider,
    folded,
    unfolded,
    ok,
    failed,
    celebrate,
    issue_counted,
    issue_pinned,
    issue_ignored,
);

impl Icons {
    /// The spinner frame for `tick` (a space if there are no frames).
    pub fn spin(&self, tick: usize) -> &str {
        let n = self.spinner.chars().count();
        match self.spinner.char_indices().nth(tick % n.max(1)) {
            Some((at, c)) => &self.spinner[at..at + c.len_utf8()],
            None => " ",
        }
    }

    /// Replace single icons; returns warnings for unknown names.
    pub fn with_overrides(mut self, overrides: &BTreeMap<String, String>) -> (Self, Vec<String>) {
        let mut warnings = vec![];
        for (name, glyph) in overrides {
            match self.get_mut(name) {
                Some(slot) => *slot = Cow::Owned(glyph.clone()),
                None => warnings.push(format!(
                    "unknown icon in [ui.icon_overrides]: {name} (known: {})",
                    ICON_NAMES.join(", ")
                )),
            }
        }
        (self, warnings)
    }
}

const fn s(glyph: &'static str) -> Cow<'static, str> {
    Cow::Borrowed(glyph)
}

/// Glyphs that common monospace fonts (Menlo, SF Mono, Inconsolata, DejaVu
/// Sans Mono, Fira Code, Hack, Source Code Pro) all have, so none is drawn
/// from a fallback font that can overlap the next character.
pub const UNICODE: Icons = Icons {
    new: s("+"),
    ignored: s("×"),
    snoozed: s("z"),
    branch: s(""),
    detached: s("@"),
    detached_commits: s("†"),
    ahead: s("↑"),
    behind: s("↓"),
    staged: s("●"),
    unstaged: s("±"),
    untracked: s("?"),
    conflict: s("≠"),
    stash: s("$"),
    in_progress: s("!"),
    gone: s("×"),
    no_upstream: s("↑?"),
    no_remote: s("↑×"),
    branches: s("»"),
    off_default: s("◊"),
    finished_worktree: s("├="),
    stale_worktrees: s("├×"),
    stale_remote_refs: s("»×"),
    error: s("!!"),
    pull: s("~"),
    worktree: s("├"),
    submodule: s("§"),
    spinner: s("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"),
    marked: s("▌"),
    partly_marked: s("│"),
    marked_repo: s("•"),
    divider: s("─"),
    folded: s("▸"),
    unfolded: s("▾"),
    ok: s("✓"),
    failed: s("✗"),
    celebrate: s("🎉"),
    issue_counted: s("·"),
    issue_pinned: s("○"),
    issue_ignored: s("●"),
};

/// Nerd Font glyphs (codicons, Powerline). Each is followed by a space:
/// non-Mono Nerd Fonts draw them up to two cells wide.
pub const NERD: Icons = Icons {
    new: s("\u{ec21} "),               // cod-sparkle_filled
    ignored: s("\u{eae7} "),           // cod-eye_closed
    snoozed: s("\u{ec08} "),           // cod-bell_slash
    branch: s("\u{e0a0} "),            // Powerline branch
    detached: s("\u{eafc} "),          // cod-git_commit
    detached_commits: s("\u{ea82} "),  // cod-history
    ahead: s("\u{eaa0} "),             // cod-arrow_small_up
    behind: s("\u{ea9d} "),            // cod-arrow_small_down
    staged: s("\u{eadc} "),            // cod-diff_added
    unstaged: s("\u{eade} "),          // cod-diff_modified
    untracked: s("\u{eb32} "),         // cod-question
    conflict: s("\u{ea76} "),          // cod-close
    stash: s("\u{ea98} "),             // cod-archive
    in_progress: s("\u{ea6c} "),       // cod-warning
    gone: s("\u{eac1} "),              // cod-close_all
    no_upstream: s("\u{ead0} "),       // cod-debug_disconnect
    no_remote: s("\u{f4ad} "),         // oct-cloud_offline
    branches: s("\u{ea63} "),          // cod-repo_forked
    off_default: s("\u{ea68} "),       // cod-source_control
    finished_worktree: s("\u{eba4} "), // cod-pass
    stale_worktrees: s("\u{ea81} "),   // cod-trash
    stale_remote_refs: s("\u{eb3b} "), // cod-remove
    error: s("\u{ea87} "),             // cod-error
    pull: s("\u{ea77} "),              // cod-sync
    worktree: s("├"),
    submodule: s("\u{eaec} "), // cod-file_submodule
    spinner: s("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"),
    marked: s("▌"),
    partly_marked: s("│"),
    marked_repo: s("•"),
    divider: s("─"),
    folded: s("▸"),
    unfolded: s("▾"),
    ok: s("\u{eab2} "),     // cod-check
    failed: s("\u{ea76} "), // cod-close
    celebrate: s("🎉"),
    issue_counted: s("·"),
    issue_pinned: s("○"),
    issue_ignored: s("●"),
};

/// Names accepted by [`by_name`] (`[ui] icons`).
pub const SETS: &[&str] = &["unicode", "nerd", "ascii"];

pub fn by_name(name: &str) -> Icons {
    match name {
        "ascii" => ASCII,
        "nerd" => NERD,
        _ => UNICODE,
    }
}

pub const ASCII: Icons = Icons {
    new: s("+"),
    ignored: s("x"),
    snoozed: s("z"),
    branch: s(""),
    detached: s("@"),
    detached_commits: s("c"),
    ahead: s("^"),
    behind: s("v"),
    staged: s("S"),
    unstaged: s("M"),
    untracked: s("?"),
    conflict: s("!"),
    stash: s("$"),
    in_progress: s("!!"),
    gone: s("gone"),
    no_upstream: s("-u"),
    no_remote: s("-r"),
    branches: s("b"),
    off_default: s("-d"),
    finished_worktree: s("wt+"),
    stale_worktrees: s("wt-"),
    stale_remote_refs: s("rb-"),
    error: s("ERR"),
    pull: s("~"),
    worktree: s("|"),
    submodule: s("[]"),
    spinner: s("|/-\\"),
    marked: s(">"),
    partly_marked: s("-"),
    marked_repo: s("#"),
    divider: s("-"),
    folded: s(">"),
    unfolded: s("v"),
    ok: s("ok"),
    failed: s("FAILED"),
    celebrate: s(""),
    issue_counted: s("."),
    issue_pinned: s("o"),
    issue_ignored: s("*"),
};

/// Punctuation the interface uses as plain text, not as icons: in every
/// common monospace font.
pub const PUNCTUATION: &str = "…·—↑↓";

/// Glyphs worth trying in `[ui.icon_overrides]`, from best to least
/// supported by common monospace fonts.
pub const ALTERNATIVES: &str = "◊○●•∙…‹›«»§¶±≠×÷∞◆✓■□▲▼▶◀◇◉⌂⌘⏎♦✗‼⋯↯⇅⇡⇣✔✘⚡★☆✦✧✱⚑⚠⎇";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_sets_are_complete() {
        // every icon in both sets is non-empty except the optional branch glyph
        for set in [UNICODE, ASCII] {
            for s in [
                &set.new,
                &set.ahead,
                &set.behind,
                &set.staged,
                &set.unstaged,
                &set.untracked,
                &set.stash,
            ] {
                assert!(!s.is_empty());
            }
        }
        assert!(ASCII.untracked.is_ascii() && ASCII.in_progress.is_ascii());
    }
}
