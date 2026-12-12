//! User configuration (hand-edited TOML). Machine-written data lives in
//! [`crate::state`] so this file is never rewritten behind the user's back.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::fix::FixKind;
use crate::paths::expand_tilde;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "argus settings: a table of keys"
)]
pub struct Config {
    /// Config files this one builds on, e.g. `["~/.config/argus/work.toml",
    /// "conf.d/*.toml"]`: read first, in order (later ones win), then this
    /// file's settings override theirs, wherever this line is. Paths are
    /// relative to this file, `~` allowed, `*` etc. in the file name
    /// (matching nothing is fine). Lists of tables (`[[track]]`) add up.
    /// Separately, any list setting also takes `extend_<name>` to add to
    /// the list rather than replace it, e.g. `extend_exclude_paths =
    /// ["build-cache"]`.
    pub extend: Vec<String>,
    /// Directories scanned (recursively) for repositories. When empty, the
    /// current directory is scanned, and the repo it's in from that repo's
    /// top. Manage with `argus root add|remove|list`.
    #[schemars(example = vec!["~/dev"])]
    pub roots: Vec<PathBuf>,
    /// Directories never descended into (roots are always scanned). Like
    /// gitignore: a pattern without `/` is a directory name at any depth
    /// (`node_modules`, `*.egg-info`); one starting with `/` or `~` is a full
    /// path (`~/dev/archive`, `~/src/*/third_party`); any other with `/` is
    /// below each root (`go/pkg`). Globs: `*` (within one level), `**`, `?`,
    /// `[ab]`, `{a,b}`. Unlike `ignore`, which hides repos, repos there
    /// aren't scanned at all.
    pub exclude_paths: Vec<String>,
    /// Maximum directory depth below a root; deeper directories are skipped
    /// (with a warning). 0: no limit.
    pub max_depth: usize,
    /// Skip directories whose name starts with `.`; add one as a root to
    /// scan it.
    pub skip_hidden: bool,
    /// Keep scanning inside each repo's work tree for repos nested in it
    /// (not submodules: those are found from their parent either way).
    /// Slower: every work tree is walked, so keep `exclude_paths` up to date.
    pub scan_inside_repos: bool,
    /// Follow symlinks to directories (`-L`). Cycles are cut and a repo
    /// reachable by several paths is listed once.
    pub follow_symlinks: bool,
    /// Stay on each root's filesystem (`-x`): don't enter other mounts
    /// (network shares, external disks) below a root, or follow links to
    /// them. Unix only.
    pub one_file_system: bool,
    /// How much runs at once.
    pub concurrency: Concurrency,
    /// How many commits back to look for a tag to describe a detached HEAD
    /// by (`v1.2-3-g1a2b3c4`, as `git describe --tags`). Opening the repo's
    /// details looks all the way back. 0: only when the details open.
    pub describe_limit: usize,
    /// Protocol for new clones; unset asks the forge (`gh config get git_protocol`).
    #[schemars(example = crate::forge::Protocol::Ssh)]
    pub clone_protocol: Option<crate::forge::Protocol>,
    /// Tags, each a table: `favourite` (sort points 1, `f` in the Tag
    /// menu) and any of your own, `[tags.<name>]`, a word of letters,
    /// digits, `-` and `_`. They show in the flag column and filter (`/`
    /// with `#name`, `argus status --tag name`). Two do something:
    /// `pull` is the repos `argus pull` pulls (a tracked owner's are,
    /// unless an entry turns one off: `"!acme/huge-monorepo"`), and
    /// `ignore` the repos hidden and left out of pulls, clones and bulk
    /// operations, with `[tags.ignore.issues]` for what not to flag in
    /// repos that stay listed.
    #[schemars(example = example_tags())]
    pub tags: IndexMap<String, TagDef>,
    /// Forge owners (orgs/users/teams) whose repos should all be cloned and
    /// pulled. Their repos are pulled unless `pull` turns them off.
    #[serde(rename = "track")]
    pub tracks: Vec<Track>,
    /// Auto-fix behaviour.
    pub fix: FixConfig,
    /// Defaults for stashing: the `z` menu, `argus stash`, the stash fix.
    pub stash: StashConfig,
    /// External programs.
    pub tools: Tools,
    /// Appearance and startup view of the TUI.
    pub ui: UiConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            extend: vec![],
            roots: vec![],
            exclude_paths: [
                "node_modules",
                "target",
                ".venv",
                "venv",
                "__pycache__",
                ".tox",
                "vendor",
                "dist",
                "build",
                ".cache",
                ".direnv",
                ".terraform",
                "Library",
                "go/pkg",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            max_depth: 6,
            skip_hidden: true,
            scan_inside_repos: false,
            follow_symlinks: false,
            one_file_system: false,
            concurrency: Concurrency::default(),
            describe_limit: DESCRIBE_LIMIT,
            clone_protocol: None,
            tags: IndexMap::from([
                ("favourite".to_string(), TagDef::favourite()),
                (PULL.to_string(), TagDef::pull()),
                (IGNORE.to_string(), TagDef::ignore()),
            ]),
            tracks: vec![],
            fix: FixConfig::default(),
            stash: StashConfig::default(),
            tools: Tools::default(),
            ui: UiConfig::default(),
        }
    }
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum CloneMode {
    /// Clone repos missing locally during `argus pull` (flagged as new).
    #[default]
    Auto,
    /// Only report repos missing locally.
    Notify,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(
    deny_unknown_fields,
    expecting = "a [[track]] table with owner and its options"
)]
pub struct Track {
    /// Forge kind: `github`, or `dir` for a directory of repos (mirrors, a
    /// file server): a directory per owner, holding bare or plain repos.
    #[serde(default = "default_forge")]
    pub forge: String,
    /// Forge host (GitHub Enterprise: your host; `dir`: the directory).
    #[serde(default = "default_host")]
    pub host: String,
    /// Org or user.
    #[schemars(example = &"my-org")]
    pub owner: String,
    /// Restrict to an org team's repositories (team slug).
    #[schemars(example = &"platform")]
    pub team: Option<String>,
    /// Where new clones go; unset means `<first root>/<owner>`.
    #[schemars(example = &"~/dev/my-org")]
    pub into: Option<PathBuf>,
    /// What `argus pull` does with repos missing locally.
    #[serde(default)]
    pub clone: CloneMode,
    /// Pull this owner's repos with `argus pull`.
    #[serde(default = "yes")]
    pub pull: bool,
    /// Also clone archived repos.
    #[serde(default)]
    pub include_archived: bool,
    /// Also clone forks.
    #[serde(default = "yes")]
    pub include_forks: bool,
}

impl Track {
    /// Stable key used in state.
    pub fn key(&self) -> String {
        match &self.team {
            Some(t) => format!("{}/{}#{}", self.host, self.owner, t),
            None => format!("{}/{}", self.host, self.owner),
        }
    }
}

fn default_forge() -> String {
    "github".into()
}
fn default_host() -> String {
    "github.com".into()
}
fn yes() -> bool {
    true
}
fn example_icon_overrides() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([("pull", "⇣")])
}

fn example_colors() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([("tag.favourite", "yellow"), ("branch", "bold magenta")])
}

fn example_tags() -> IndexMap<String, TagDef> {
    IndexMap::from([(
        "work".to_string(),
        TagDef {
            key: Some('w'),
            icon: Some(TagIcon::One("W".into())),
            color: Some("cyan".into()),
            sort: 0,
            repos: vec!["acme/*".into(), "!acme/legacy".into()],
            issues: IgnoreIssues::default(),
        },
    )])
}

/// A tag (`[tags.<name>]`): which repos have it, and how it looks and
/// sorts.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [tags.<name>] with its options"
)]
pub struct TagDef {
    /// Its key in the TUI's Tag menu (`t`), one character.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<char>,
    /// Its icon in the flag column: one for every icon set, or by set
    /// (`{ unicode = "◆", nerd = "…", ascii = "*" }`; unicode stands in
    /// for one left out). None: the name's first letter (pull and
    /// ignore: the icon set's, as `[ui] icon_overrides` has them).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<TagIcon>,
    /// Its colour, as in `[ui] colors`. Coming first: `[ui] colors`
    /// naming it (`"tag.<name>"`), then the theme's own for it. (An
    /// ignored repo takes `[ui] colors` `hidden`, not this.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Sort points: repos sort by the sum of their tags' (after needing
    /// attention, before severity). A tag with points gives way to
    /// ignoring a repo, and stops it being ignored; one without (a label)
    /// doesn't. (Ignore's own aren't counted: it hides.)
    pub sort: i32,
    /// Repos with the tag. Each entry is a repo or a pattern, matched
    /// against its identity (`github.com/acme/app`), `owner/name` or path
    /// (`~/dev/x`); `*` stays within one level, `**` crosses them. Later
    /// entries win, and `!` turns it off again: `["acme/*",
    /// "!acme/legacy"]`. Tagging from the TUI or `argus tag` edits it.
    pub repos: Vec<String>,
    /// `[tags.ignore]` only: issues not to flag, each in the repos its
    /// list names (the Ignore menu and `argus ignore-issue` edit them).
    #[serde(skip_serializing_if = "IgnoreIssues::is_empty")]
    pub issues: IgnoreIssues,
}

/// The tag whose repos `argus pull` pulls.
pub const PULL: &str = "pull";
/// The tag whose repos are hidden, with the issues not to flag.
pub const IGNORE: &str = "ignore";

/// Whether `name` is a tag argus acts on (pull, ignore), which shows as
/// a state, not among the labels.
pub fn acts(name: &str) -> bool {
    name == PULL || name == IGNORE
}

impl TagDef {
    /// The built-in `favourite`: sorted above others in their group.
    pub fn favourite() -> Self {
        Self {
            key: Some('f'),
            icon: Some(TagIcon::BySet {
                unicode: Some("◆".into()),
                nerd: Some("\u{eb59} ".into()), // cod-star_full
                ascii: Some("*".into()),
            }),
            color: None,
            sort: 1,
            repos: vec![],
            issues: IgnoreIssues::default(),
        }
    }

    /// The built-in `pull`: its icon and colour are the icon set's and
    /// the theme's unless given here.
    pub fn pull() -> Self {
        Self {
            key: Some('p'),
            ..Self::default()
        }
    }

    /// The built-in `ignore`, likewise.
    pub fn ignore() -> Self {
        Self {
            key: Some('I'),
            issues: IgnoreIssues::builtin(),
            ..Self::default()
        }
    }
}

/// A tag's icon: one for every icon set, or by set.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(untagged)]
pub enum TagIcon {
    One(String),
    BySet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unicode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nerd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ascii: Option<String>,
    },
}

/// `[tags.ignore.issues]`: an issue, and the repos not to flag it in.
/// Entries as for a tag's `repos` (a repo or a pattern, matched against
/// identity, `owner/name` or path; the last match wins, `!` turns it off).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [tags.ignore.issues] with a list of repos per issue"
)]
pub struct IgnoreIssues {
    /// Repos normally on a branch other than the default. `repo@branch`
    /// ignores only that branch (glob allowed), so another is flagged.
    #[schemars(example = vec!["acme/legacy@release-*"])]
    pub non_default_branch: Vec<String>,
    /// Repos normally on a detached HEAD. `repo@value` ignores only that:
    /// a tag on HEAD, its describe (`v1.2-3-g1a2b3c4`) or its commit id
    /// (7 characters or all of it); glob allowed.
    #[schemars(example = vec!["acme/pinned-dep@v1.2.0"])]
    pub detached: Vec<String>,
    /// Repos with no remote.
    pub no_remote: Vec<String>,
    /// Repos whose branch has no upstream. `repo@branch` as for
    /// `non_default_branch`.
    pub no_upstream: Vec<String>,
    /// Repos with stashes, stash by stash: `repo@message` covers stashes
    /// whose message (after git's `On <branch>: `) matches (glob allowed).
    /// By default, every stash but those argus's stash fix made.
    pub stashes: Vec<String>,
    /// Repos with other local branches holding unpushed commits.
    pub unpushed_branches: Vec<String>,
    /// Repos behind their upstream.
    pub behind: Vec<String>,
}

impl IgnoreIssues {
    /// What's ignored unless config says otherwise: every stash but
    /// those argus's stash fix made.
    pub fn builtin() -> Self {
        Self {
            stashes: vec!["**".into(), format!("!**@{} *", crate::ops::STASH_PREFIX)],
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [concurrency] with disk, network and threading_per_repo"
)]
pub struct Concurrency {
    /// Discovery and status: file system calls on this machine, mostly
    /// answered from memory. Beyond a point they slow each other down in
    /// the kernel. 0: automatic, i.e. the performance-core count where
    /// cores differ (Apple silicon), else half the CPUs.
    pub disk: usize,
    /// Network operations (fetch/pull/push/clone). 0: automatic, i.e.
    /// git's `fetch.parallel` if set above 0, else the CPU count up to 8
    /// (forges and ssh limit simultaneous connections).
    pub network: usize,
    /// Threads each repo's status may use to check its files, when many
    /// repos are read at once (a scan, a refresh of many): the repos run
    /// side by side already, `disk` of them. (gix also runs two threads of
    /// its own for each status, whichever.) A repo read alone always uses
    /// what gix likes.
    pub threading_per_repo: RepoThreads,
}

/// How many threads a repo's status checks its files on, read with others.
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum RepoThreads {
    /// One each: the statuses run side by side already, and more only
    /// wait on each other. A repo read alone is still left to gix.
    Single,
    /// gix's default: as many as it likes, every core for a big repo. With
    /// repos read side by side, that's for each of them: threads times
    /// `disk`.
    Default,
    /// By size: the biggest repos read first, each with threads in
    /// proportion to its share of all the repos' files (its index's), up
    /// to `disk`; most get one. For a batch whose slowest repo is big, so
    /// it isn't left last on one thread with the rest done. A repo read
    /// alone is still left to gix. The default.
    #[default]
    Adaptive,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [stash] with untracked, keep_index and message"
)]
pub struct StashConfig {
    /// Include untracked files.
    pub untracked: bool,
    /// Leave staged changes in the index after stashing them (`--keep-index`).
    pub keep_index: bool,
    /// In the TUI's stash menu: ask for a message before stashing (else
    /// `argus <date> <time>`).
    pub message: bool,
}

impl Default for StashConfig {
    fn default() -> Self {
        Self {
            untracked: true,
            keep_index: false,
            message: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [fix] with its options"
)]
pub struct FixConfig {
    /// Fixes an auto-fix action may apply, highest priority first. Each
    /// action applies one: the first in this list that the repo needs.
    pub auto: Vec<FixKind>,
}

impl FixConfig {
    /// What's wrong with `auto` that isn't an error: kinds listed that are
    /// never automatic, so are left out.
    pub fn warnings(&self) -> Vec<String> {
        let manual: Vec<&str> = self
            .auto
            .iter()
            .filter(|k| k.manual())
            .map(|k| k.name())
            .collect();
        if manual.is_empty() {
            return vec![];
        }
        vec![format!(
            "[fix] auto lists {}, which need input or confirmation, so are never automatic: \
             they're left out (choose them from the TUI's menus, or `argus fix -k` for abort, delete-branches, remove-worktree and prune-remote-refs)",
            manual.join(", ")
        )]
    }
}

impl Default for FixConfig {
    fn default() -> Self {
        Self {
            auto: vec![
                FixKind::Push,
                FixKind::PushBranches,
                FixKind::SwitchDefault,
                FixKind::Reattach,
                // (branches not checked out: never the work tree)
                FixKind::FastForward,
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [tools] with its options"
)]
pub struct Tools {
    /// Shell for "drop to shell"; unset means `$SHELL`.
    #[schemars(example = &"/bin/zsh")]
    pub shell: Option<String>,
    /// Command for a full git UI, run in the repo dir, e.g. `lazygit` or
    /// `emacsclient -t -e '(magit-status)'`.
    #[schemars(example = &"lazygit")]
    pub git_ui: Option<String>,
    /// Editor for opening a repo; unset means `$VISUAL`, then `$EDITOR`.
    #[schemars(example = &"code --wait")]
    pub editor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(
    default,
    deny_unknown_fields,
    expecting = "a table: [ui] with its options"
)]
pub struct UiConfig {
    /// Built-in theme name (`terminal`, `dark`, `light`, `mono`).
    pub theme: String,
    /// Per-role colour overrides: a name, `#rrggbb`, 0-255, optionally with
    /// modifiers and background, e.g. `"bold black on #ffcc00"`.
    #[schemars(example = example_colors())]
    pub colors: BTreeMap<String, String>,
    /// Icon set: `unicode` (default), `nerd` (Nerd Font glyphs) or `ascii`.
    pub icons: String,
    /// Per-icon overrides on top of the set, by name: favourite, new,
    /// ignored, snoozed, branch, detached, detached_commits, ahead, behind, staged, unstaged,
    /// untracked, conflict, stash, in_progress, gone, no_upstream, no_remote, branches, off_default,
    /// finished_worktree, stale_worktrees, stale_remote_refs,
    /// error, pull, worktree, submodule; and in the interface: spinner (one
    /// frame per character), marked, partly_marked, marked_repo, divider (repeated, between a menu's parts), folded and unfolded (before a message holding more), ok, failed, celebrate, and the ignore
    /// menu's issue states issue_counted, issue_pinned, issue_ignored.
    #[schemars(example = example_icon_overrides())]
    pub icon_overrides: BTreeMap<String, String>,
    /// Show only repos needing attention at startup (`a` toggles).
    pub attention_only: bool,
    /// Highlight the changed words in diffs: in every hunk, only the hunk
    /// under the cursor, or none.
    pub refine: Refine,
    /// Look up a repo's pull requests and open issues on its forge when
    /// its details are opened, to show there (GitHub, with the token `gh`
    /// or `GH_TOKEN` gives).
    pub forge_info: bool,
    /// The order repos are listed in (`v o` cycles it): `severity`, as
    /// they need it most, `folder` (the repo folder's own name), `path`,
    /// `full_name` (`owner/name`) or `name` (the repo's own, which may
    /// differ from its folder's). Which are listed is the filter's
    /// (`attention_only`); worktrees and submodules stay under their repo.
    pub sort: RepoOrder,
    /// Open the shell (`!`, `o s`) in a popup over the list, as a terminal
    /// inside argus; `false` hands the terminal over to it instead, as `o
    /// S` always does (the popup can't show images, pass a clipboard write
    /// on, or take every key a terminal can send).
    pub shell_popup: bool,
    /// With the popup, start the shell ahead (bash 4.4 and later: its
    /// login files run in the background when argus starts, its history
    /// read from a copy, kept in a folder only you can read), so its prompt
    /// shows at once; `false` starts it when it's opened.
    pub preload_shell: bool,
    /// Where the shell popup is, as it was left (`C-]` then arrows resize
    /// it, Shift-arrows move it, `z` maximises it): its width and height as
    /// percentages of the screen's, then where it is as percentages of the
    /// room left (50, the middle); `max ` before it when maximised.
    #[schemars(example = &"90x85+50+50")]
    pub shell_popup_place: String,
}

/// The order repos are listed in ([`UiConfig::sort`]).
#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RepoOrder {
    /// Those needing attention first, then by tags' sort points, how much
    /// is wrong, how much has changed, and name.
    #[default]
    Severity,
    /// By the repo folder's own name.
    Folder,
    /// By the full path.
    Path,
    /// By `owner/name` (then host); a repo with no remote by its path.
    FullName,
    /// By the repo's own name (its remote's, else its folder's).
    Name,
}

impl RepoOrder {
    /// Each, in the order `v o` goes through them.
    pub const ALL: [RepoOrder; 5] = [
        RepoOrder::Severity,
        RepoOrder::Folder,
        RepoOrder::Path,
        RepoOrder::FullName,
        RepoOrder::Name,
    ];

    /// As the config spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            RepoOrder::Severity => "severity",
            RepoOrder::Folder => "folder",
            RepoOrder::Path => "path",
            RepoOrder::FullName => "full_name",
            RepoOrder::Name => "name",
        }
    }

    /// The one after (back to the first after the last).
    pub fn next(self) -> RepoOrder {
        let at = Self::ALL.iter().position(|o| *o == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Refine {
    #[default]
    All,
    Selected,
    Off,
}

impl UiConfig {
    /// The icon set with overrides applied, plus warnings for unknown names.
    pub fn icons(&self) -> (crate::icons::Icons, Vec<String>) {
        crate::icons::by_name(&self.icons).with_overrides(&self.icon_overrides)
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "terminal".into(),
            colors: BTreeMap::new(),
            icons: "unicode".into(),
            icon_overrides: BTreeMap::new(),
            attention_only: true,
            refine: Refine::All,
            forge_info: true,
            sort: RepoOrder::Severity,
            shell_popup: true,
            preload_shell: true,
            shell_popup_place: "90x85+50+50".into(),
        }
    }
}

/// Config files merged as TOML, before becoming a [`Config`]: the defaults,
/// then each file after the files it extends. Tables merge key by key; values and
/// lists replace, lists of tables add up, and `extend_<list>` appends.
pub(crate) struct Layers {
    pub table: toml::Table,
    /// The main file's own `extend`.
    pub main_extends: Vec<String>,
    /// The files read, in the order merged: a file after those it extends, so
    /// the main file last.
    pub files: Vec<PathBuf>,
}

impl Layers {
    fn defaults() -> Self {
        let table = toml::Table::try_from(Config::default()).expect("defaults serialize");
        Self {
            table,
            main_extends: vec![],
            files: vec![],
        }
    }

    /// The defaults, then `path` with the files it extends (read first).
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut layers = Self::defaults();
        layers.main_extends = layers.read(path, &mut vec![])?;
        Ok(layers)
    }

    /// Merge `path`, after the files it extends; returns its own `extend`.
    fn read(&mut self, path: &Path, chain: &mut Vec<PathBuf>) -> Result<Vec<String>, ConfigError> {
        let io = |source| ConfigError::Io {
            path: path.into(),
            source,
        };
        let real = std::fs::canonicalize(path).map_err(io)?;
        if chain.contains(&real) {
            let names: Vec<String> = chain
                .iter()
                .chain([&real])
                .map(|p| p.display().to_string())
                .collect();
            return Err(ConfigError::ExtendFile {
                path: path.into(),
                what: format!("cycle: {}", names.join(" -> ")),
            });
        }
        let text = std::fs::read_to_string(path).map_err(io)?;
        let mut layer: toml::Table =
            toml::from_str(&text).map_err(|source| ConfigError::Parse {
                path: path.into(),
                source,
            })?;
        let bases = take_extend(&mut layer, path)?;
        moved_keys(&layer, Some(path))?;
        renamed_keys(&layer, Some(path))?;
        misplaced_keys(&layer, Some(path))?;
        chain.push(real);
        let dir = path.parent().unwrap_or(Path::new("."));
        for inc in &bases {
            for file in resolve_extend(dir, inc, path)? {
                self.read(&file, chain)?;
            }
        }
        chain.pop();
        self.merge(layer)?;
        self.files.push(path.to_path_buf());
        Ok(bases)
    }

    fn merge(&mut self, layer: toml::Table) -> Result<(), ConfigError> {
        merge_table(&mut self.table, layer, "")
    }
}

/// Remove and return `extend` from a file's table.
fn take_extend(layer: &mut toml::Table, path: &Path) -> Result<Vec<String>, ConfigError> {
    let bad = || ConfigError::ExtendFile {
        path: path.into(),
        what: "must be a list of paths".into(),
    };
    match layer.remove("extend") {
        None => Ok(vec![]),
        Some(toml::Value::Array(a)) => a
            .into_iter()
            .map(|v| v.as_str().map(String::from).ok_or_else(bad))
            .collect(),
        Some(_) => Err(bad()),
    }
}

/// The files `inc` names, relative to `dir`: one path, or the files a glob
/// in its last component matches (sorted; none is fine).
fn resolve_extend(dir: &Path, inc: &str, from: &Path) -> Result<Vec<PathBuf>, ConfigError> {
    let err = |what: String| ConfigError::ExtendFile {
        path: from.into(),
        what,
    };
    let full = dir.join(expand_tilde(Path::new(inc)));
    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = full.parent().unwrap_or(Path::new("."));
    let glob_chars = ['*', '?', '[', '{'];
    if parent.to_string_lossy().contains(glob_chars) {
        return Err(err(format!("{inc:?}: wildcards only in the file name")));
    }
    if !name.contains(glob_chars) {
        if !full.is_file() {
            return Err(err(format!("{inc:?}: no such file ({})", full.display())));
        }
        return Ok(vec![full]);
    }
    let matcher = globset::Glob::new(&name)
        .map_err(|e| err(format!("{inc:?}: {e}")))?
        .compile_matcher();
    let mut files: Vec<PathBuf> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| matcher.is_match(e.file_name()) && e.path().is_file())
        .map(|e| e.path())
        .collect();
    files.sort();
    Ok(files)
}

fn dotted(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{prefix}.{key}")
    }
}

fn is_tables(a: &[toml::Value]) -> bool {
    !a.is_empty() && a.iter().all(|v| v.is_table())
}

fn merge_table(
    base: &mut toml::Table,
    layer: toml::Table,
    prefix: &str,
) -> Result<(), ConfigError> {
    let (extends, plain): (Vec<_>, Vec<_>) = layer
        .into_iter()
        .partition(|(k, _)| k.starts_with("extend_"));
    for (k, v) in plain {
        let key = dotted(prefix, &k);
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(l)) => merge_table(b, l, &key)?,
            (Some(toml::Value::Array(b)), toml::Value::Array(l))
                if is_tables(&l) || is_tables(b) =>
            {
                b.extend(l);
            }
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
    for (k, v) in extends {
        let target = &k["extend_".len()..];
        let err = |reason| ConfigError::Extend {
            key: dotted(prefix, &k),
            reason,
        };
        match (base.get_mut(target), v) {
            (Some(toml::Value::Array(b)), toml::Value::Array(l)) => b.extend(l),
            (Some(toml::Value::Array(_)), _) => return Err(err("must be a list")),
            (Some(_), _) => return Err(err("only a list setting can be extended")),
            (None, _) => return Err(err("no such setting to extend")),
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parsing {path}: {}", plain(source))]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("invalid pattern {pattern:?}: {source}")]
    Pattern {
        pattern: String,
        source: globset::Error,
    },
    #[error("config: {}", plain(.0))]
    Toml(#[from] toml::de::Error),
    #[error("{path} (with the files it extends): {}", plain(source))]
    Invalid {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("{key}: {reason}")]
    Extend { key: String, reason: &'static str },
    #[error("[tags.ignore.issues] {list}: {entry:?}: {reason}")]
    IgnoreEntry {
        list: &'static str,
        entry: String,
        reason: &'static str,
    },
    #[error("{path}: extend {what}")]
    ExtendFile { path: PathBuf, what: String },
    #[error("[tags.{0}]: a tag's name is letters, digits, - and _")]
    TagName(String),
    #[error("[tags.{0}] issues: only [tags.ignore] has issues not to flag")]
    TagIssues(String),
    #[error("{key} is now `{to}`: move its entries there")]
    Moved { key: String, to: String },
    #[error(
        "{key} is under [{section}]: it's a top-level setting, so move it above the first [section]"
    )]
    Misplaced { key: String, section: String },
}

/// A top-level setting (or its `extend_` form) found in a section, said
/// plainly instead of "unknown field": TOML gives a line below a
/// `[section]` header to that section, so one written there by mistake,
/// or uncommented below a table, is the section's. `file` names where.
fn misplaced_keys(layer: &toml::Table, file: Option<&Path>) -> Result<(), ConfigError> {
    fn top_level() -> &'static Vec<String> {
        static TOP: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        TOP.get_or_init(crate::configfile::top_level_settings)
    }
    fn find(t: &toml::Table, section: &str) -> Option<(String, String)> {
        for (k, v) in t {
            let plain = k.strip_prefix("extend_").unwrap_or(k);
            if !section.is_empty() && top_level().iter().any(|top| top == plain) {
                return Some((k.clone(), section.to_string()));
            }
            if let Some(inner) = v.as_table()
                && let Some(found) = find(inner, &dotted(section, k))
            {
                return Some(found);
            }
        }
        None
    }
    match find(layer, "") {
        Some((key, section)) => Err(ConfigError::Misplaced {
            key: match file {
                Some(f) => format!("{}: `{key}`", f.display()),
                None => format!("`{key}`"),
            },
            section,
        }),
        None => Ok(()),
    }
}

/// Settings that moved, said plainly instead of "unknown field"; `file`
/// names where, if it's a file.
fn moved_keys(layer: &toml::Table, file: Option<&Path>) -> Result<(), ConfigError> {
    let ignore = "[tags.ignore] repos`, its issue lists `[tags.ignore.issues]";
    let moved = [
        ("favourite", "[tags.favourite] repos"),
        ("extend_favourite", "[tags.favourite] extend_repos"),
        ("pull", "[tags.pull] repos"),
        ("extend_pull", "[tags.pull] extend_repos"),
        ("ignore", ignore),
    ];
    match moved.into_iter().find(|(k, _)| layer.contains_key(*k)) {
        Some((k, to)) => Err(moved_error(file, k, to)),
        None => Ok(()),
    }
}

fn moved_error(file: Option<&Path>, key: &str, to: &str) -> ConfigError {
    ConfigError::Moved {
        key: match file {
            Some(f) => format!("{}: `{key}`", f.display()),
            None => format!("`{key}`"),
        },
        to: to.into(),
    }
}

/// The name a `[ui] colors` key had when tags were marks, as it is now:
/// `mark` and `mark.<name>`.
fn renamed_color(key: &str) -> Option<String> {
    match key.strip_prefix("mark") {
        Some("") => Some("tag".into()),
        Some(rest) if rest.starts_with('.') => Some(format!("tag{rest}")),
        _ => None,
    }
}

/// Names from before tags were tags, said plainly: `[marks]` (0.2.0's
/// `[tags]`) and the `mark`, `mark.<name>` colours.
fn renamed_keys(layer: &toml::Table, file: Option<&Path>) -> Result<(), ConfigError> {
    if layer.contains_key("marks") {
        return Err(moved_error(file, "marks", "[tags]"));
    }
    let colors = layer
        .get("ui")
        .and_then(|ui| ui.get("colors"))
        .and_then(|c| c.as_table());
    let old = colors
        .into_iter()
        .flat_map(|c| c.keys())
        .find_map(|k| Some((k, renamed_color(k)?)));
    match old {
        Some((key, to)) => Err(moved_error(file, &format!("[ui] colors` `{key}"), &to)),
        None => Ok(()),
    }
}

/// A TOML or type error in plain words: Rust's type names (`usize`,
/// "a sequence") mean nothing to someone editing a config file.
fn plain(e: &toml::de::Error) -> String {
    let mut s = e.to_string();
    for (rust, words) in [
        ("expected usize", "expected a whole number, 0 or more"),
        ("expected u64", "expected a whole number, 0 or more"),
        ("expected i64", "expected a whole number"),
        ("expected a sequence", "expected a list"),
        ("expected a boolean", "expected true or false"),
    ] {
        s = s.replace(rust, words);
    }
    s
}

impl Config {
    /// Load from `path`, with the files it extends; a missing file yields the
    /// default config.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        crate::trace::timed(
            "config",
            |_| format!("config {}", crate::paths::contract_tilde(path)),
            || Self::read(path),
        )
    }

    fn read(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let layers = Layers::load(path)?;
        let main_extends = layers.main_extends.clone();
        let mut c: Config = toml::Value::Table(layers.table)
            .try_into()
            .map_err(|source| ConfigError::Invalid {
                path: path.into(),
                source,
            })?;
        c.extend = main_extends;
        c.normalize()?;
        Ok(c)
    }

    /// Parse one file's text over the defaults (`extend_*` applies; any
    /// `extend` is kept but not read).
    pub fn parse(s: &str) -> Result<Self, ConfigError> {
        let mut layer: toml::Table = toml::from_str(s)?;
        let extend = take_extend(&mut layer, Path::new("config"))?;
        moved_keys(&layer, None)?;
        renamed_keys(&layer, None)?;
        misplaced_keys(&layer, None)?;
        let mut layers = Layers::defaults();
        layers.merge(layer)?;
        let mut c: Config = toml::Value::Table(layers.table).try_into()?;
        c.extend = extend;
        c.normalize()?;
        Ok(c)
    }

    fn normalize(&mut self) -> Result<(), ConfigError> {
        if let Some(bad) = self.tags.keys().find(|n| {
            n.is_empty()
                || !n
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        }) {
            return Err(ConfigError::TagName(bad.clone()));
        }
        if let Some((name, _)) = self
            .tags
            .iter()
            .find(|(n, d)| *n != IGNORE && !d.issues.is_empty())
        {
            return Err(ConfigError::TagIssues(name.clone()));
        }
        for r in &mut self.roots {
            *r = expand_tilde(r);
        }
        for t in &mut self.tracks {
            if let Some(p) = &mut t.into {
                *p = expand_tilde(p);
            }
        }
        Ok(())
    }

    /// Tag `name`'s icon in the icon set `set` (`unicode`, `nerd`,
    /// `ascii`): its own for the set, else for unicode, else its name's
    /// first letter.
    pub fn tag_icon(&self, name: &str, set: &str) -> String {
        let first = || name.chars().next().map(String::from).unwrap_or_default();
        match self.tags.get(name).and_then(|m| m.icon.as_ref()) {
            Some(TagIcon::One(s)) => s.clone(),
            Some(TagIcon::BySet {
                unicode,
                nerd,
                ascii,
            }) => match set {
                "nerd" => nerd.as_ref(),
                "ascii" => ascii.as_ref(),
                _ => None,
            }
            .or(unicode.as_ref())
            .cloned()
            .unwrap_or_else(first),
            None => first(),
        }
    }

    /// The issues not to flag, and where (`[tags.ignore.issues]`).
    pub fn ignore_issues(&self) -> &IgnoreIssues {
        &self.tags[IGNORE].issues
    }

    pub fn ignore_issues_mut(&mut self) -> &mut IgnoreIssues {
        &mut self.tags[IGNORE].issues
    }

    /// The icons: the configured set with its overrides, then the pull
    /// and ignore tags' own icons, if they're given one; plus warnings
    /// for unknown names.
    pub fn icons(&self) -> (crate::icons::Icons, Vec<String>) {
        let (mut icons, warnings) = self.ui.icons();
        if self.tags[PULL].icon.is_some() {
            icons.pull = self.tag_icon(PULL, &self.ui.icons).into();
        }
        if self.tags[IGNORE].icon.is_some() {
            icons.ignored = self.tag_icon(IGNORE, &self.ui.icons).into();
        }
        (icons, warnings)
    }

    /// Each tag's name and icon in the configured icon set, in order.
    pub fn tag_icons(&self) -> Vec<(String, String)> {
        self.tags
            .keys()
            .map(|n| (n.clone(), self.tag_icon(n, &self.ui.icons)))
            .collect()
    }

    /// How many network operations to run at once: see `concurrency.network`.
    pub fn network_jobs(&self) -> usize {
        if self.concurrency.network > 0 {
            return self.concurrency.network;
        }
        let fetch_parallel = gix::config::File::from_globals()
            .ok()
            .and_then(|f| f.integer("fetch.parallel").ok().flatten());
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        auto_jobs(fetch_parallel, cpus)
    }

    /// What status should do, as configured.
    pub fn status_options(&self) -> crate::status::StatusOptions {
        crate::status::StatusOptions {
            describe_limit: self.describe_limit,
            // (the workspace reads each submodule's status anyway)
            submodule_content_from_own: true,
            ..Default::default()
        }
    }

    /// How many threads discovery and status use: see `concurrency.disk`.
    pub fn disk_jobs(&self) -> usize {
        if self.concurrency.disk > 0 {
            return self.concurrency.disk;
        }
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        auto_disk_jobs(performance_cores(), cpus)
    }

    /// The kind of forge at `host` that can be asked about a repo: what a
    /// `[[track]]` of that host says, `github` for github.com; none for a
    /// host nothing is known of, or a directory.
    pub fn forge_kind(&self, host: &str) -> Option<&str> {
        let tracked = self
            .tracks
            .iter()
            .find(|t| t.host.eq_ignore_ascii_case(host));
        match tracked {
            Some(t) => Some(t.forge.as_str()).filter(|k| *k != crate::forge::DIR),
            None => host.eq_ignore_ascii_case("github.com").then_some("github"),
        }
    }

    /// Identities for clones of the directory forges tracked.
    pub fn local_forges(&self) -> crate::forge::LocalForges {
        crate::forge::LocalForges::new(
            self.tracks
                .iter()
                .filter(|t| t.forge == crate::forge::DIR)
                .map(|t| t.host.as_str()),
        )
    }

    /// Directory new clones for `track` land in.
    pub fn clone_dir(&self, track: &Track) -> Option<PathBuf> {
        track
            .into
            .clone()
            .or_else(|| self.roots.first().map(|r| r.join(&track.owner)))
    }
}

/// Upper bound for automatic concurrency: OpenSSH allows 10 sessions per
/// multiplexed connection by default, and forges throttle parallel clones.
pub const AUTO_MAX_JOBS: usize = 8;

/// Automatic concurrency: git's `fetch.parallel` when positive (0 there
/// also means "pick a default"), otherwise the CPU count up to
/// [`AUTO_MAX_JOBS`].
pub fn auto_jobs(fetch_parallel: Option<i64>, cpus: usize) -> usize {
    match fetch_parallel {
        Some(n) if n > 0 => n as usize,
        _ => cpus.clamp(1, AUTO_MAX_JOBS),
    }
}

/// Default for `describe_limit`: about 2.4 ms at worst without a
/// commit-graph file (measured: `describe, no reachable tag` benchmark).
pub const DESCRIBE_LIMIT: usize = 1000;

/// Automatic disk concurrency: the performance cores when known, else
/// half the CPUs; at least one. Measured on an M-series Mac with 4
/// performance cores of 10: discovery was fastest with 4 threads, 30%
/// slower with 5 and 40% slower with 10, with kernel time tripling.
pub fn auto_disk_jobs(performance_cores: Option<usize>, cpus: usize) -> usize {
    performance_cores
        .filter(|&n| n > 0)
        .unwrap_or(cpus / 2)
        .max(1)
}

/// The fastest kind of core's count, when cores come in kinds.
#[cfg(target_os = "macos")]
fn performance_cores() -> Option<usize> {
    use sysctl::Sysctl;
    let read = |name: &str| -> Option<usize> {
        sysctl::Ctl::new(name)
            .ok()?
            .value_string()
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    fastest_kind(read("hw.nperflevels"), || read("hw.perflevel0.logicalcpu"))
}

/// With cores of several kinds (`kinds` above 1), how many of the fastest
/// kind there are (`count`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn fastest_kind(kinds: Option<usize>, count: impl FnOnce() -> Option<usize>) -> Option<usize> {
    if kinds? < 2 {
        return None;
    }
    count()
}

#[cfg(not(target_os = "macos"))]
fn performance_cores() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_default() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(Config::parse("rootz = []").is_err());
        assert!(
            Config::parse("[[rule]]\nmatch='x'\nfavorite=true").is_err(),
            "US spelling is a typo here"
        );
    }

    #[test]
    fn track_defaults_and_key() {
        let c = Config::parse("roots=['/r']\n[[track]]\nowner='acme'\n[[track]]\nowner='acme'\nteam='core'\nclone='notify'\npull=false").unwrap();
        assert_eq!(c.tracks[0].host, "github.com");
        assert_eq!(c.tracks[0].clone, CloneMode::Auto);
        assert!(c.tracks[0].pull);
        assert_eq!(c.tracks[0].key(), "github.com/acme");
        assert_eq!(c.tracks[1].key(), "github.com/acme#core");
        assert_eq!(c.tracks[1].clone, CloneMode::Notify);
        assert!(!c.tracks[1].pull);
        assert_eq!(c.clone_dir(&c.tracks[0]), Some(PathBuf::from("/r/acme")));
    }

    #[test]
    fn concurrency_zero_is_automatic() {
        assert_eq!(
            Config::default().concurrency.network,
            0,
            "automatic by default"
        );
        let c = Config::parse("[concurrency]\nnetwork = 3").unwrap();
        assert_eq!(c.network_jobs(), 3);
        assert!(Config::default().network_jobs() >= 1);
        // git's fetch.parallel when positive (0 there also means "pick one"),
        // else the CPU count, capped for forge/ssh connection limits
        for (fetch_parallel, cpus, want) in [
            (None, 4, 4),
            (None, 32, 8),
            (Some(0), 32, 8),
            (Some(-1), 2, 2),
            (Some(20), 4, 20),
            (None, 0, 1),
        ] {
            assert_eq!(
                auto_jobs(fetch_parallel, cpus),
                want,
                "{fetch_parallel:?} {cpus}"
            );
        }
    }

    /// Each order is spelt in the config as `as_str` says, and `next`
    /// goes through them all in turn, back to the first.
    #[test]
    fn repo_orders_spell_as_parsed_and_cycle() {
        for o in RepoOrder::ALL {
            let c = Config::parse(&format!("[ui]\nsort = '{}'", o.as_str())).unwrap();
            assert_eq!(c.ui.sort, o, "{}", o.as_str());
        }
        let mut seen = vec![RepoOrder::default()];
        for _ in 1..RepoOrder::ALL.len() {
            seen.push(seen.last().unwrap().next());
        }
        assert_eq!(seen, RepoOrder::ALL);
        assert_eq!(RepoOrder::ALL[4].next(), RepoOrder::ALL[0]);
    }

    #[test]
    fn threading_per_repo_is_adaptive_unless_set() {
        assert_eq!(
            Config::default().concurrency.threading_per_repo,
            RepoThreads::Adaptive
        );
        let c = Config::parse("[concurrency]\nthreading_per_repo = 'default'").unwrap();
        assert_eq!(c.concurrency.threading_per_repo, RepoThreads::Default);
        let c = Config::parse("[concurrency]\nthreading_per_repo = 'single'").unwrap();
        assert_eq!(c.concurrency.threading_per_repo, RepoThreads::Single);
        let c = Config::parse("[concurrency]\nthreading_per_repo = 'adaptive'").unwrap();
        assert_eq!(c.concurrency.threading_per_repo, RepoThreads::Adaptive);
        // inverse: what isn't one of them is refused
        assert!(Config::parse("[concurrency]\nthreading_per_repo = 'many'").is_err());
    }

    #[test]
    fn disk_concurrency_zero_is_the_performance_cores() {
        assert_eq!(
            Config::default().concurrency.disk,
            0,
            "automatic by default"
        );
        let c = Config::parse("[concurrency]\ndisk = 3").unwrap();
        assert_eq!((c.disk_jobs(), c.concurrency.network), (3, 0));
        assert!(Config::default().disk_jobs() >= 1);
        // the performance cores when known, else half the CPUs
        for (perf, cpus, want) in [
            (Some(4), 10, 4),
            (Some(12), 16, 12),
            (None, 10, 5),
            (None, 16, 8),
            (Some(0), 10, 5),
            (None, 3, 1),
            (None, 1, 1),
            (None, 0, 1),
        ] {
            assert_eq!(auto_disk_jobs(perf, cpus), want, "{perf:?} {cpus}");
        }
    }

    // Apple silicon has core kinds, but a virtual machine (as on CI)
    // reports one: the command is the second opinion either way.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn performance_cores_agree_with_sysctl() {
        let sysctl = |name: &str| -> usize {
            let out = std::process::Command::new("sysctl")
                .args(["-n", name])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
        };
        let cpus = std::thread::available_parallelism().unwrap().get();
        let p = performance_cores();
        if sysctl("hw.nperflevels") < 2 {
            assert_eq!(p, None);
            assert_eq!(Config::default().disk_jobs(), (cpus / 2).max(1));
        } else {
            let p = p.expect("core kinds");
            assert!(p >= 1 && p < cpus, "{p} of {cpus}");
            assert_eq!(p, sysctl("hw.perflevel0.logicalcpu"));
            assert_eq!(Config::default().disk_jobs(), p);
        }
    }

    #[test]
    fn paths_in_the_config_expand_a_tilde() {
        let c = Config::parse("roots = ['~/dev', '/abs']\n[[track]]\nowner = 'o'\ninto = '~/o'")
            .unwrap();
        let home = crate::paths::home().expect("tests run with a HOME");
        assert_eq!(c.roots, [home.join("dev"), PathBuf::from("/abs")]);
        assert_eq!(c.tracks[0].into, Some(home.join("o")));
    }

    #[test]
    fn cores_of_one_kind_have_no_fastest_kind() {
        assert_eq!(fastest_kind(Some(2), || Some(4)), Some(4));
        assert_eq!(fastest_kind(Some(3), || Some(6)), Some(6));
        assert_eq!(fastest_kind(Some(1), || Some(8)), None);
        assert_eq!(fastest_kind(None, || Some(8)), None);
        assert_eq!(fastest_kind(Some(2), || None), None);
    }

    #[test]
    fn an_empty_list_adds_no_tables_and_replaces_values() {
        let t = |s: &str| -> toml::Table { toml::from_str(s).unwrap() };
        let mut base = t("roots = [\"a\"]\n[[track]]\nowner = \"o\"");
        merge_table(&mut base, t("track = []\nroots = []"), "").unwrap();
        assert_eq!(base, t("roots = []\n[[track]]\nowner = \"o\""));
        // and tables add to tables
        merge_table(&mut base, t("[[track]]\nowner = \"p\""), "").unwrap();
        assert_eq!(base["track"].as_array().unwrap().len(), 2);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn cores_come_in_one_kind_elsewhere() {
        assert_eq!(performance_cores(), None);
    }

    #[test]
    fn a_misused_section_says_what_it_expects() {
        for (key, toml) in [
            ("concurrency", "concurrency = 3"),
            ("stash", "stash = 3"),
            ("fix", "fix = 3"),
            ("tools", "tools = 3"),
            ("ui", "ui = 3"),
            ("[track]", "track = [3]"),
        ] {
            let e = Config::parse(toml).unwrap_err().to_string();
            assert!(e.contains(&format!("[{key}]")), "{toml}: {e}");
            assert!(!e.contains("struct"), "{toml}: {e}");
        }
        // the top level too
        let e = toml::Value::Integer(3).try_into::<Config>().unwrap_err();
        assert!(!e.to_string().contains("struct"), "{e}");
    }

    #[test]
    fn type_errors_are_in_plain_words() {
        for (toml, want) in [
            ("max_depth = 'deep'", "expected a whole number, 0 or more"),
            (
                "[concurrency]\ndisk = -1",
                "expected a whole number, 0 or more",
            ),
            ("roots = '~/dev'", "expected a list"),
            ("skip_hidden = 'yes'", "expected true or false"),
        ] {
            let e = Config::parse(toml).unwrap_err().to_string();
            assert!(e.contains(want), "{toml}: {e}");
            assert!(
                !e.contains("usize") && !e.contains("sequence"),
                "{toml}: {e}"
            );
        }
    }

    #[test]
    fn old_setting_names_are_errors_not_silently_ignored() {
        for old in [
            "skip = ['x']",
            "skip_dirs = ['x']",
            "extend_skip = ['x']",
            "exclude = ['x']",
            "concurrency = 3",
            "status_concurrency = 3",
            "include = ['x.toml']",
            "sync = ['a/b']",
            "extend_sync = ['a/b']",
            "[[track]]\nowner = 'acme'\nsync = false",
            "[tags.ignore.issues]\noff_default = ['a/b']",
            "[tags.ignore.issues]\nextend_off_default = ['a/b']",
        ] {
            assert!(Config::parse(old).is_err(), "{old}");
        }
        // settings that moved say where to
        for (old, to) in [
            ("pull = ['a/b']", "`pull` is now `[tags.pull] repos`"),
            (
                "extend_pull = ['a/b']",
                "`extend_pull` is now `[tags.pull] extend_repos`",
            ),
            (
                "[ignore]\nrepos = ['a/b']",
                "`ignore` is now `[tags.ignore] repos`, its issue lists `[tags.ignore.issues]`",
            ),
            (
                "ignore.stashes = []",
                "`ignore` is now `[tags.ignore] repos`, its issue lists `[tags.ignore.issues]`",
            ),
            (
                "favourite = ['a/b']",
                "`favourite` is now `[tags.favourite] repos`",
            ),
        ] {
            let e = Config::parse(old).unwrap_err().to_string();
            assert!(e.starts_with(to), "{old}: {e}");
        }
        // a top-level setting below a section header is that section's in
        // TOML: said, with where it belongs
        for (text, said) in [
            (
                "[ui]\ntheme = 'terminal'\nextend_exclude_paths = ['x']",
                "`extend_exclude_paths` is under [ui]: it's a top-level setting, \
                 so move it above the first [section]",
            ),
            (
                "[ui]\nclone_protocol = 'ssh'",
                "`clone_protocol` is under [ui]: it's a top-level setting, \
                 so move it above the first [section]",
            ),
            (
                "[tags.favourite]\nrepos = []\nexclude_paths = ['x']",
                "`exclude_paths` is under [tags.favourite]: it's a top-level setting, \
                 so move it above the first [section]",
            ),
        ] {
            let e = Config::parse(text).unwrap_err().to_string();
            assert_eq!(e, said, "{text}");
        }
        // a key no section has stays unknown
        let e = Config::parse("[ui]\nnot_a_setting = 1")
            .unwrap_err()
            .to_string();
        assert!(!e.contains("top-level"), "{e}");
        // inverse: the new names
        let c = Config::parse("[tags.ignore.issues]\nnon_default_branch = ['a/b']").unwrap();
        assert_eq!(c.ignore_issues().non_default_branch, ["a/b"]);
        let c = Config::parse(
            "exclude_paths = ['x']\ntags.ignore.repos = ['a/b']\n[concurrency]\ndisk = 2\nnetwork = 5",
        )
        .unwrap();
        assert_eq!(
            (c.exclude_paths, c.tags["ignore"].repos.clone()),
            (vec!["x".into()], vec!["a/b".into()])
        );
        assert_eq!(
            c.concurrency,
            Concurrency {
                disk: 2,
                network: 5,
                threading_per_repo: RepoThreads::Adaptive,
            }
        );
        let c = Config::parse(
            "tags.pull.repos = ['a/b']\ntags.pull.extend_repos = ['c/d']\n[[track]]\nowner = 'acme'\npull = false",
        )
        .unwrap();
        assert_eq!(c.tags["pull"].repos, ["a/b", "c/d"]);
        assert!(!c.tracks[0].pull);
    }

    /// Tags were `[marks]` in 0.2.0, their colours `mark` and
    /// `mark.<name>`: said, not guessed at.
    #[test]
    fn marks_from_before_they_were_tags_are_pointed_to_tags() {
        let said = |text: &str| Config::parse(text).unwrap_err().to_string();
        for text in ["marks.pull.repos = ['a/b']", "[marks.work]\nkey = 'w'\n"] {
            assert_eq!(
                said(text),
                "`marks` is now `[tags]`: move its entries there"
            );
        }
        assert_eq!(
            said("[ui.colors]\n'mark.work' = 'red'\n"),
            "`[ui] colors` `mark.work` is now `tag.work`: move its entries there"
        );
        assert_eq!(
            said("[ui.colors]\nmark = 'blue'\n"),
            "`[ui] colors` `mark` is now `tag`: move its entries there"
        );
        // inverse: `marked` is the marked rows' colour, and stays
        let c = Config::parse("[ui.colors]\nmarked = 'green'\ntag = 'blue'\n").unwrap();
        assert_eq!(c.ui.colors.len(), 2);
    }

    #[test]
    fn missing_file_is_default() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            Config::load(&d.path().join("nope.toml")).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn the_forge_to_ask_about_a_repo_goes_by_its_host() {
        let c = Config::parse(
            "[[track]]\nforge = 'github'\nhost = 'GHE.corp'\nowner = 'o'\n\
             [[track]]\nforge = 'dir'\nhost = '/srv/git'\nowner = 'o'\n",
        )
        .unwrap();
        assert_eq!(c.forge_kind("github.com"), Some("github"));
        assert_eq!(c.forge_kind("GitHub.com"), Some("github"));
        assert_eq!(c.forge_kind("ghe.corp"), Some("github"));
        // a directory has nothing to say, nor has a host nothing tracks
        assert_eq!(c.forge_kind("/srv/git"), None);
        assert_eq!(c.forge_kind("gitlab.com"), None);
        assert!(c.ui.forge_info, "on unless turned off");
        assert!(
            !Config::parse("ui.forge_info = false")
                .unwrap()
                .ui
                .forge_info
        );
    }
}
