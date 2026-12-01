//! `argus`: the command-line front-end. With no subcommand it starts the TUI.

/// `println!` for output that may carry text from outside (names, commit
/// subjects, git's own words): only the colours and links argus writes
/// reach the terminal, never an escape sequence that came with the text.
macro_rules! println {
    () => { std::println!() };
    ($($t:tt)*) => {
        std::println!("{}", argus_core::text::terminal_safe(&format!($($t)*)))
    };
}

/// `eprintln!`, likewise.
macro_rules! eprintln {
    ($($t:tt)*) => {
        std::eprintln!("{}", argus_core::text::terminal_safe(&format!($($t)*)))
    };
}

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use argus_core::attention::Issue;
use argus_core::badges::{self, Badge, Role};
use argus_core::fix::{self, FixKind};
use argus_core::icons::{self, Icons};
use argus_core::pull;
use argus_core::rules::{IssueList, Tag};
use argus_core::runner::{self, Event};
use argus_core::trace;
use argus_core::{Config, State, ViewFilter, Workspace, configfile, paths, plural};
use clap::{Args, Parser, Subcommand};
use unicode_width::UnicodeWidthStr;

#[derive(Parser)]
#[command(
    name = "argus",
    version,
    about = "Overview, clean up and pull many git clones"
)]
struct Cli {
    /// Config file [default: $XDG_CONFIG_HOME/argus/config.toml]
    #[arg(long, global = true, env = "ARGUS_CONFIG")]
    config: Option<PathBuf>,
    /// State file [default: $XDG_STATE_HOME/argus/state.toml]
    #[arg(long, global = true, env = "ARGUS_STATE")]
    state: Option<PathBuf>,
    /// Scan this root instead of the configured ones (repeatable).
    #[arg(long = "root", global = true, value_name = "DIR")]
    roots: Vec<PathBuf>,
    /// Scan this many directory levels below each root instead of
    /// `max_depth` (0: no limit).
    #[arg(long, global = true, value_name = "N")]
    max_depth: Option<usize>,
    /// Follow symlinks to directories (cycles are cut; a repo reached by
    /// several paths is listed once).
    #[arg(long, short = 'L', global = true)]
    follow_symlinks: bool,
    /// Stay on each root's filesystem: don't enter other mounts below a
    /// root, or follow links to them.
    #[arg(long, short = 'x', global = true)]
    one_file_system: bool,
    /// Print one JSON document on stdout instead of text (messages and
    /// progress still go to stderr). Not for the TUI or completions.
    #[arg(long, global = true)]
    json: bool,
    /// Say each step taken (scans, each repo's status, every git command,
    /// forge requests…) and how long it took: on stderr, or in the TUI's
    /// message history (`v m`).
    #[arg(long, short = 'v', global = true)]
    verbose: bool,
    /// Proceed with permanently destructive operations without asking
    /// (otherwise they ask on the terminal, or refuse without one).
    #[arg(long, short = 'y', global = true)]
    yes: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Interactive TUI (default).
    Tui,
    /// Print repositories needing attention (`--all`: clean ones too).
    Status {
        #[command(flatten)]
        view: View,
        /// Only repos matching this, as `/` does in the TUI: `#work` has
        /// the tag, `!#work` hasn't, space is AND, `|` is OR between
        /// tags; other words match the name fuzzily.
        #[arg(long, value_name = "QUERY")]
        filter: Option<String>,
        /// Only repos with this tag; repeatable (all of them).
        #[arg(long, value_name = "TAG", add = tag_completer())]
        tag: Vec<String>,
        /// Under each repo, what the TUI's details show: where it is, its
        /// issues, the fixes on offer, its branches, changes and stashes.
        #[arg(long)]
        details: bool,
        /// With the details, what each repo's forge says: its open issues
        /// and pull requests, and the pull request of each branch. Asks
        /// the forge now, once per repo listed (GitHub, with the token
        /// `gh` or `GH_TOKEN` gives).
        #[arg(long)]
        forge: bool,
        /// After the status, refresh the index of each repo whose files it
        /// found stale (their times changed, their content not), as `git
        /// status` does, so the next status needn't read them again.
        #[arg(long)]
        write: bool,
    },
    /// Pull the repos tagged for pull; list tracked owners and clone their
    /// new repos.
    Pull {
        /// Show what would happen.
        #[arg(long, short = 'n')]
        dry_run: bool,
        /// Don't query forges or clone; only pull.
        #[arg(long)]
        no_clone: bool,
        /// Only these repos (glob on name/key/path).
        #[arg(add = repo_completer())]
        patterns: Vec<String>,
    },
    /// Apply safe fixes (default: those in `[fix] auto`), one per repo per
    /// run. `-k abort` and `-k delete-branches` apply every one they find,
    /// after asking (or with --yes).
    Fix {
        /// Fix kinds to apply instead of `[fix] auto`; comma-separated,
        /// repeatable.
        #[arg(long = "kind", short = 'k', value_parser = fix_kinds(), value_delimiter = ',')]
        kinds: Vec<FixKind>,
        /// Show what would be fixed.
        #[arg(long, short = 'n')]
        dry_run: bool,
        /// Keep fixing each repo until nothing more applies, instead of
        /// one fix each: its status is read again after every fix, and a
        /// fix that fails ends it there.
        #[arg(long)]
        auto: bool,
        /// Fetch the selected repos first, so "behind" and conflict
        /// predictions are current (with --dry-run too).
        #[arg(long, short = 'F')]
        fetch: bool,
        /// Repos to fix (glob on name/key/path); default all visible.
        #[arg(add = repo_completer())]
        patterns: Vec<String>,
    },
    /// Tag repos with TAG, whatever patterns in config say: one of
    /// `[tags]` (favourite, or one of your own), `pull` (pulled by `argus
    /// pull`) or `ignore` (hidden, left out of pulls and bulk actions).
    /// Edits that list in config.
    Tag(TagArgs),
    /// Untag repos, whatever patterns in config say; `--all`: drop the
    /// repos' own entries from every tag and end their snoozes.
    Untag(UntagArgs),
    /// Hide repos for a while, or with `--issue` just that issue of them.
    Snooze(SnoozeArgs),
    /// End snoozes early: the repos' and all their issues', or with
    /// `--issue` just that one.
    Unsnooze(UnsnoozeArgs),
    /// Ignore one issue for some repos (`[tags.ignore.issues] <issue>`).
    IgnoreIssue(IgnoreIssueArgs),
    /// Stop ignoring an issue for some repos.
    UnignoreIssue(UnignoreIssueArgs),
    /// Acknowledge "new" repos (all, or matching patterns).
    Ack {
        /// Repos (glob on name/key/path).
        #[arg(add = repo_completer())]
        patterns: Vec<String>,
    },
    /// Forge queries.
    Forge {
        #[command(subcommand)]
        cmd: ForgeCmd,
    },
    /// Manage the directories scanned for repositories.
    Root {
        #[command(subcommand)]
        cmd: RootCmd,
    },
    /// Print config and state file locations.
    Paths,
    /// Print a shell completion script, e.g. `argus completions zsh >
    /// ~/.zfunc/_argus` or `argus completions fish | source`.
    Completions {
        /// bash, zsh, fish, elvish or powershell.
        shell: clap_complete::Shell,
    },
    /// Open the TUI on sample repos in every state (deleted on quit), to see
    /// the whole UI and try themes and icons (`v t`, `v i`; `?` legend).
    Demo {
        /// Theme to start with [default: `[ui] theme`].
        #[arg(long, value_name = "NAME")]
        theme: Option<String>,
        /// Icon set to start with: unicode, nerd or ascii [default: `[ui] icons`].
        #[arg(long, value_name = "SET")]
        icons: Option<String>,
        /// Print every icon and some alternatives between markers, to see
        /// which overlap their neighbours in this terminal and font.
        #[arg(long)]
        glyphs: bool,
    },
}

#[derive(Args, Clone, Copy)]
struct View {
    /// Include clean repos.
    #[arg(long, short = 'a')]
    all: bool,
    /// Include ignored and snoozed repos.
    #[arg(long)]
    hidden: bool,
}

impl From<View> for ViewFilter {
    fn from(v: View) -> Self {
        ViewFilter {
            attention_only: !v.all,
            show_hidden: v.hidden,
        }
    }
}

#[derive(Args)]
struct TagArgs {
    /// One of `[tags]` (favourite, or one of your own), `pull` or
    /// `ignore`.
    #[arg(add = tag_completer())]
    tag: String,
    /// Repos (glob on name/key/path).
    #[arg(required = true, add = repo_completer())]
    patterns: Vec<String>,
    /// The repos' owners as a whole instead (their `github.com/acme/*`
    /// pattern).
    #[arg(long)]
    owner: bool,
}

#[derive(Args)]
struct UntagArgs {
    /// Every tag (the repos' own entries; what patterns give stays, and
    /// is noted), and their snoozes. Then there's no TAG.
    #[arg(long)]
    all: bool,
    /// The repos' owners as a whole instead (their `github.com/acme/*`
    /// pattern).
    #[arg(long, conflicts_with = "all")]
    owner: bool,
    /// TAG (as for `tag`), unless `--all`; then the repos (glob on
    /// name/key/path).
    #[arg(value_name = "[TAG] PATTERNS", required = true, add = tag_or_repo_completer())]
    args: Vec<String>,
}

#[derive(Args)]
struct SnoozeArgs {
    /// Repos (glob on name/key/path).
    #[arg(required = true, add = repo_completer())]
    patterns: Vec<String>,
    /// How long: `90m`, `12h`, `3d`, `2w`.
    #[arg(long = "for", value_name = "DURATION", required = true)]
    duration: String,
    /// Just this issue of them (`dirty`, `unpushed`, `behind`, `stashes`…),
    /// which doesn't count until the snooze ends; repeatable.
    #[arg(long, value_name = "ISSUE", value_parser = issue_name)]
    issue: Vec<Issue>,
}

#[derive(Args)]
struct UnsnoozeArgs {
    /// Repos (glob on name/key/path).
    #[arg(required = true, add = repo_completer())]
    patterns: Vec<String>,
    /// Just this issue's snooze; repeatable.
    #[arg(long, value_name = "ISSUE", value_parser = issue_name)]
    issue: Vec<Issue>,
}

#[derive(Args)]
struct IgnoreIssueArgs {
    /// non-default-branch, detached, no-remote, no-upstream, stashes,
    /// unpushed-branches, behind. Pinned to the current branch, tag or
    /// commit where the list pins those; stashes aren't pinned unless
    /// `--pin` says so.
    #[arg(value_parser = issue_list, add = issue_list_completer())]
    issue: IssueList,
    /// Repos (glob on name/key/path).
    #[arg(required = true, add = repo_completer())]
    patterns: Vec<String>,
    /// Pin to the current value(s), e.g. each stash's message, so a new
    /// one is flagged again.
    #[arg(long, overrides_with = "no_pin")]
    pin: bool,
    /// Don't pin, so the issue stays ignored whatever the branch, HEAD or
    /// stashes become.
    #[arg(long)]
    no_pin: bool,
}

#[derive(Args)]
struct UnignoreIssueArgs {
    /// As for `ignore-issue`.
    #[arg(value_parser = issue_list, add = issue_list_completer())]
    issue: IssueList,
    /// Repos (glob on name/key/path).
    #[arg(required = true, add = repo_completer())]
    patterns: Vec<String>,
}

#[derive(Subcommand)]
enum RootCmd {
    /// Add directories (default: the current directory).
    Add {
        /// Existing directories; stored as `~/…` where possible.
        dirs: Vec<PathBuf>,
    },
    /// Remove directories.
    Remove {
        /// Configured roots (they need not exist any more).
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
    },
    /// List configured roots, flagging any that no longer exist.
    List,
}

#[derive(Subcommand)]
enum ForgeCmd {
    /// List an org's or user's repositories.
    List {
        /// Org or user.
        owner: String,
        /// Only this org team's repositories (team slug).
        #[arg(long)]
        team: Option<String>,
        /// Forge host (GitHub Enterprise: your host; `dir`: the directory).
        #[arg(long, default_value = "github.com")]
        host: String,
        /// Forge kind: `github`, or `dir` for a directory of repos.
        #[arg(long, default_value = "github")]
        forge: String,
    },
    /// Change the default branch on the forge (GitHub) of the repos named:
    /// to another branch the remote has, renamed (`--rename`), or a new
    /// branch at the default's commit (`--create`). Asks first (`--yes`).
    /// Each is fetched after, to follow it; local branches stay.
    Default {
        /// The branch to be the default.
        name: String,
        /// Repos (glob on name/key/path); at least one.
        #[arg(required = true, add = repo_completer())]
        patterns: Vec<String>,
        /// Rename the default branch to NAME (GitHub moves its pull
        /// requests and branch protection along).
        #[arg(long, conflicts_with = "create")]
        rename: bool,
        /// Create NAME on the forge, then make it the default: at the
        /// commit of `--from`.
        #[arg(long)]
        create: bool,
        /// With `--create`: where it starts: one of your branches (pushed
        /// to its own name first when the remote hasn't its commit), or
        /// the remote's (`origin/x`) [default: the current branch].
        #[arg(long, value_name = "BRANCH", requires = "create")]
        from: Option<String>,
        /// Push your local NAME first when it's ahead of the remote's (not
        /// behind), so the default has your commits.
        #[arg(long, conflicts_with_all = ["rename", "create"])]
        push: bool,
        /// Move the open pull requests into the old default into the new
        /// one (GitHub doesn't, unless it's renamed). Without it, they're
        /// listed before asking.
        #[arg(long, conflicts_with = "rename")]
        move_pulls: bool,
    },
    /// Log in to a GitHub host with gh (`gh auth login`), for argus to use
    /// its token: gh asks how.
    Login {
        /// GitHub host (GitHub Enterprise: your host).
        #[arg(long, default_value = "github.com")]
        host: String,
    },
}

/// The fix kinds `-k` takes, by name: those that need nothing typed.
fn fix_kinds() -> impl clap::builder::TypedValueParser<Value = FixKind> {
    use clap::builder::TypedValueParser;
    let kinds = || FixKind::ALL.into_iter().filter(|k| !k.needs_input());
    clap::builder::PossibleValuesParser::new(kinds().map(FixKind::name))
        .map(move |name| kinds().find(|k| k.name() == name).expect("one of them"))
}

struct Ctx {
    config_path: PathBuf,
    state_path: PathBuf,
}

// The allocator, if a feature names one (see Cargo.toml): with both,
// mimalloc.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;
#[cfg(all(feature = "jemalloc", not(feature = "mimalloc")))]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
// (both: jemalloc's crate built but unused, said to be on purpose)
#[cfg(all(feature = "jemalloc", feature = "mimalloc"))]
use tikv_jemallocator as _;

fn main() {
    // When the shell asks for completions (`COMPLETE=<shell>`), answer and
    // exit.
    clap_complete::CompleteEnv::with_factory(<Cli as clap::CommandFactory>::command).complete();
    if let Err(e) = run() {
        eprintln!("argus: {}", report(&e));
        std::process::exit(1);
    }
}

/// `e` and its causes, leaving out a cause whose text is already in the
/// message: many errors include their cause in their own message.
fn report(e: &anyhow::Error) -> String {
    let mut msg = e.to_string();
    for cause in e.chain().skip(1) {
        let c = cause.to_string();
        if !msg.contains(&c) {
            msg = format!("{msg}: {c}");
        }
    }
    msg
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    // the TUI takes over the terminal: its steps until then are kept for it
    let early_steps: Arc<Mutex<Vec<trace::Step>>> = Arc::default();
    let tui = matches!(
        cli.cmd,
        None | Some(Cmd::Tui | Cmd::Demo { glyphs: false, .. })
    );
    if cli.verbose {
        let into = early_steps.clone();
        // (the TUI's messages hold each step whole; -v says each by itself)
        trace::set_sink(Some(if tui {
            let sink: trace::Sink = Arc::new(move |s| into.lock().unwrap().push(s));
            (trace::Form::Whole, sink)
        } else {
            let sink: trace::Sink = Arc::new(|s| eprintln!("argus: {s}"));
            (trace::Form::Each, sink)
        }));
    }
    let early_steps = || std::mem::take(&mut *early_steps.lock().unwrap());
    // the TUI's startup, as a step: until its first scan's rows are in
    let mut startup = tui.then(|| trace::begin("startup", || "startup".into()));
    let ctx = Ctx {
        config_path: cli.config.clone().unwrap_or_else(paths::config_file),
        state_path: cli.state.clone().unwrap_or_else(paths::state_file),
    };
    let writes_nothing = matches!(cli.cmd, Some(Cmd::Paths | Cmd::Completions { .. }));
    if !writes_nothing && configfile::ensure_exists(&ctx.config_path)? {
        eprintln!(
            "argus: created {} (every setting listed with its default, commented out)",
            paths::contract_tilde(&ctx.config_path)
        );
    }
    if !writes_nothing {
        // (without it, each run works the answers out again)
        argus_core::remember::keep_in(&paths::repos_cache());
    }
    let json = cli.json;
    if json {
        match &cli.cmd {
            None | Some(Cmd::Tui) => bail!("--json isn't available for the TUI"),
            Some(Cmd::Completions { .. }) => bail!("--json isn't available for completions"),
            Some(Cmd::Demo { glyphs: false, .. }) => {
                bail!("--json isn't available for the demo TUI (try demo --glyphs)")
            }
            _ => {}
        }
    }
    match cli.cmd {
        Some(Cmd::Root { cmd }) => return root_cmd(&ctx, cmd, json),
        Some(Cmd::Paths) => {
            if json {
                return print_json(&serde_json::json!({
                    "config": ctx.config_path,
                    "state": ctx.state_path,
                    "cache": paths::repos_cache(),
                }));
            }
            println!("config: {}", ctx.config_path.display());
            println!("state:  {}", ctx.state_path.display());
            println!("cache:  {}", paths::repos_cache().display());
            return Ok(());
        }
        Some(Cmd::Forge { cmd }) if !matches!(cmd, ForgeCmd::Default { .. }) => {
            return forge_cmd(cmd, json);
        }
        Some(Cmd::Completions { shell }) => {
            // The shell code asks `argus` for candidates as you type; source it
            // fresh at shell startup, so it always matches the installed argus.
            let name = shell.to_string();
            let shells = clap_complete::env::Shells::builtins();
            let completer = shells
                .completer(&name)
                .with_context(|| format!("no completions for {name}"))?;
            completer.write_registration(
                "COMPLETE",
                "argus",
                "argus",
                "argus",
                &mut std::io::stdout(),
            )?;
            return Ok(());
        }
        Some(Cmd::Demo { glyphs: true, .. }) => return demo_glyphs(&ctx, json),
        Some(Cmd::Demo { theme, icons, .. }) => {
            argus_tui::check_terminal().map_err(|e| anyhow::anyhow!(e))?;
            return demo(
                &ctx,
                theme,
                icons,
                cli.verbose,
                early_steps(),
                startup.take(),
            );
        }
        None | Some(Cmd::Tui) => argus_tui::check_terminal().map_err(|e| anyhow::anyhow!(e))?,
        _ => {}
    }
    // (git is asked for its installation config alongside what follows)
    argus_core::installation::start();
    let (mut ws, notices) = load(&ctx, &cli.roots, cli.max_depth)?;
    if cli.follow_symlinks {
        ws.config.follow_symlinks = true;
    }
    if cli.one_file_system {
        ws.config.one_file_system = true;
    }
    if !tui {
        for n in &notices {
            eprintln!("argus: {n}");
        }
    }
    match cli.cmd.unwrap_or(Cmd::Tui) {
        Cmd::Tui => {
            let opts = argus_tui::Options {
                state_path: ctx.state_path.clone(),
                config_path: ctx.config_path.clone(),
                forge_factory: forge_factory(),
                notices,
                opener: argus_tui::default_opener().into(),
                start_in: std::env::current_dir().and_then(std::fs::canonicalize).ok(),
                verbose: cli.verbose,
                early_steps: early_steps(),
                startup: startup.take(),
            };
            argus_tui::run(ws, opts).map_err(|e| anyhow::anyhow!(e))?;
        }
        Cmd::Status {
            view,
            filter,
            tag,
            details,
            forge,
            write,
        } => {
            if forge && json {
                bail!("--forge isn't part of --json output yet: leave one of them out");
            }
            scan(&mut ws);
            for m in &tag {
                tag_named(&ws, m)?;
            }
            let query = tag
                .iter()
                .map(|m| format!("#{m}"))
                .chain(filter)
                .collect::<Vec<_>>()
                .join(" ");
            status(&ws, view.into(), &query, json, details || forge, forge)?;
            stale_indexes(&ws, write);
        }
        Cmd::Pull {
            dry_run,
            no_clone,
            patterns,
        } => {
            scan(&mut ws);
            pull_cmd(&mut ws, &ctx, dry_run, no_clone, &patterns, json, cli.yes)?;
        }
        Cmd::Fix {
            kinds,
            dry_run,
            auto,
            fetch,
            patterns,
        } => {
            scan(&mut ws);
            let kinds: Vec<FixKind> = if kinds.is_empty() {
                ws.config.fix.auto.clone()
            } else {
                kinds
            };
            if fetch {
                fetch_selected(&mut ws, &patterns);
            }
            fix_cmd(&mut ws, &kinds, dry_run, auto, &patterns, json, cli.yes)?;
        }
        Cmd::Tag(m) => {
            scan(&mut ws);
            set_tag(&mut ws, &ctx, &m.tag, &m.patterns, m.owner, true, json)?;
        }
        Cmd::Untag(m) if m.all => {
            scan(&mut ws);
            untag_all(&mut ws, &ctx, &m.args, json, cli.yes)?;
            save_state(&mut ws, &ctx)?;
        }
        Cmd::Untag(m) => {
            scan(&mut ws);
            let (tag, patterns) = m.args.split_first().expect("required");
            if patterns.is_empty() {
                bail!("which repos? `argus untag {tag} PATTERNS…`");
            }
            set_tag(&mut ws, &ctx, tag, patterns, m.owner, false, json)?;
        }
        Cmd::Snooze(a) => {
            scan(&mut ws);
            snooze(&mut ws, &a.patterns, Some(&a.duration), &a.issue, json)?;
            save_state(&mut ws, &ctx)?;
        }
        Cmd::Unsnooze(a) => {
            scan(&mut ws);
            snooze(&mut ws, &a.patterns, None, &a.issue, json)?;
            save_state(&mut ws, &ctx)?;
        }
        Cmd::IgnoreIssue(a) => {
            scan(&mut ws);
            let pin = (a.pin || a.no_pin).then_some(a.pin);
            ignore_issue(&mut ws, &ctx, a.issue, &a.patterns, true, pin, json)?;
        }
        Cmd::UnignoreIssue(a) => {
            scan(&mut ws);
            ignore_issue(&mut ws, &ctx, a.issue, &a.patterns, false, None, json)?;
        }
        Cmd::Forge {
            cmd:
                ForgeCmd::Default {
                    name,
                    patterns,
                    rename,
                    create,
                    from,
                    push,
                    move_pulls,
                },
        } => {
            scan(&mut ws);
            let how = match (rename, create) {
                (true, _) => DefaultHow::Rename,
                (_, true) => DefaultHow::Create(from),
                _ => DefaultHow::Use { push },
            };
            default_cmd(&ws, &name, &patterns, how, move_pulls, json, cli.yes)?;
        }
        Cmd::Ack { patterns } => {
            scan(&mut ws);
            let sel = ws.select(
                &patterns,
                ViewFilter {
                    show_hidden: true,
                    ..Default::default()
                },
            );
            let acked: Vec<String> = sel
                .iter()
                .map(|&i| &ws.entries[i])
                .filter(|e| ws.state.new.contains(&e.key))
                .map(|e| e.display_name())
                .collect();
            let keys: Vec<String> = sel.iter().map(|&i| ws.entries[i].key.clone()).collect();
            ws.state.new.retain(|k| !keys.contains(k));
            if json {
                print_json(&serde_json::json!({ "acknowledged": acked }))?;
            } else {
                println!("acknowledged {}", acked.len());
            }
            save_state(&mut ws, &ctx)?;
        }
        Cmd::Root { .. }
        | Cmd::Paths
        | Cmd::Forge { .. }
        | Cmd::Demo { .. }
        | Cmd::Completions { .. } => unreachable!(),
    }
    Ok(())
}

/// Load config and state. With no roots configured (and none given), the
/// current directory is scanned, and the repo it's in ([`default_roots`]);
/// the returned notices say so.
fn load(
    ctx: &Ctx,
    roots: &[PathBuf],
    max_depth: Option<usize>,
) -> Result<(Workspace, Vec<String>)> {
    let mut config = Config::load(&ctx.config_path)?;
    let mut notices = config.fix.warnings();
    if let Some(d) = max_depth {
        config.max_depth = d;
    }
    if !roots.is_empty() {
        config.roots = roots.iter().map(|r| paths::expand_tilde(r)).collect();
    }
    if config.roots.is_empty() {
        let cwd = std::env::current_dir().context("current directory")?;
        config.roots = default_roots(cwd);
        notices.push(match &config.roots[..] {
            [_, repo] => format!(
                "no roots configured; scanning the current directory and {}, \
                 the repo it's in (save them with `argus root add`)",
                paths::contract_tilde(repo)
            ),
            _ => "no roots configured; scanning the current directory \
                  (save it with `argus root add`)"
                .to_string(),
        });
    }
    let state = State::load(&ctx.state_path)?;
    if let Some(lines) = state.old_marks_as_config() {
        notices.push(format!(
            "{} has marks from an older argus, no longer used: they're set in config now. \
             Copy what you want into {}, then delete the [marks] tables from the state file:\n{lines}",
            paths::contract_tilde(&ctx.state_path),
            paths::contract_tilde(&ctx.config_path),
        ));
    }
    // (run out since they were saved: gone from here, and so from the
    // file at the next save, the workspace having read them)
    let mut ws = Workspace::new(config, state)?;
    ws.state.expire_snoozes(jiff::Timestamp::now());
    Ok((ws, notices))
}

/// Scan, warning about directories skipped because of `max_depth`, and
/// folders walked for nothing.
fn scan(ws: &mut Workspace) {
    ws.scan();
    for w in [ws.truncation_warning(), ws.barren_warning()]
        .into_iter()
        .flatten()
    {
        eprintln!("argus: {w}");
    }
}

fn save_state(ws: &mut Workspace, ctx: &Ctx) -> Result<()> {
    ws.save_state(&ctx.state_path).context("saving state")
}

/// Whether someone at the terminal says yes to `what`: never asked of a
/// dry run, of JSON output, or with no terminal to ask at.
fn agreed_at_terminal(what: &str, dry_run: bool, json: bool) -> bool {
    !dry_run && !json && std::io::stdin().is_terminal() && confirm(what, false).is_ok()
}

/// Ask before a permanently destructive operation: proceed with `--yes`,
/// else ask on the terminal; without one, refuse.
fn confirm(what: &str, yes: bool) -> Result<()> {
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    confirm_with(
        what,
        yes,
        interactive,
        &mut std::io::stdin().lock(),
        &mut std::io::stderr(),
    )
}

fn confirm_with(
    what: &str,
    yes: bool,
    interactive: bool,
    input: &mut dyn std::io::BufRead,
    out: &mut dyn Write,
) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !interactive {
        bail!("{what}: needs confirmation; pass --yes to proceed");
    }
    write!(out, "argus: {what}? [y/N] ")?;
    out.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    match answer.trim().to_lowercase().as_str() {
        "y" | "yes" => Ok(()),
        _ => bail!("cancelled"),
    }
}

/// The values of option `name` on the command line being completed (the
/// shell runs `argus -- argus <words…>`), as `--name v` or `--name=v`.
fn line_values(name: &str) -> Vec<String> {
    let words: Vec<String> = std::env::args().skip(3).collect();
    let prefix = format!("{name}=");
    let mut values = vec![];
    let mut it = words.iter();
    while let Some(w) = it.next() {
        if w == name {
            values.extend(it.next().cloned());
        } else if let Some(v) = w.strip_prefix(&prefix) {
            values.push(v.to_string());
        }
    }
    values
}

/// The config completion sees: `--config` on the line, else
/// `$ARGUS_CONFIG`'s, else the default file's; `--root` on the line
/// replacing its roots, as when argus runs.
fn completion_config() -> Config {
    let path = line_values("--config")
        .pop()
        .map(|p| paths::expand_tilde(Path::new(&p)))
        .or_else(|| std::env::var_os("ARGUS_CONFIG").map(PathBuf::from))
        .unwrap_or_else(paths::config_file);
    let mut c = Config::load(&path).unwrap_or_default();
    let roots = line_values("--root");
    if !roots.is_empty() {
        c.roots = roots
            .iter()
            .map(|r| paths::expand_tilde(Path::new(r)))
            .collect();
    }
    c
}

/// Completes `names` that start with what's typed.
fn starting(
    names: Vec<String>,
    current: &std::ffi::OsStr,
) -> Vec<clap_complete::CompletionCandidate> {
    let Some(current) = current.to_str() else {
        return vec![];
    };
    names
        .into_iter()
        .filter(|n| n.starts_with(current))
        .map(clap_complete::CompletionCandidate::new)
        .collect()
}

/// Tag names: `[tags]`, pull and ignore among them.
fn tag_names() -> Vec<String> {
    let c = completion_config();
    c.tags.keys().cloned().collect()
}

fn tag_completer() -> clap_complete::ArgValueCompleter {
    clap_complete::ArgValueCompleter::new(|current: &std::ffi::OsStr| {
        starting(tag_names(), current)
    })
}

/// `untag`'s arguments: a tag, then repos (or repos alone, with --all).
fn tag_or_repo_completer() -> clap_complete::ArgValueCompleter {
    clap_complete::ArgValueCompleter::new(|current: &std::ffi::OsStr| {
        let mut names = tag_names();
        names.extend(repo_names());
        starting(names, current)
    })
}

fn issue_list_completer() -> clap_complete::ArgValueCompleter {
    clap_complete::ArgValueCompleter::new(|current: &std::ffi::OsStr| {
        let names = IssueList::ALL
            .iter()
            .map(|l| l.name().replace('_', "-"))
            .collect();
        starting(names, current)
    })
}

/// The roots with none configured: the current directory, and the
/// outermost repo it's in if that's elsewhere (the current directory is
/// below its top, or it's a submodule), so that repo is listed too.
fn default_roots(cwd: PathBuf) -> Vec<PathBuf> {
    let repo = argus_core::discover::containing_repo(&cwd)
        .filter(|r| std::fs::canonicalize(&cwd).ok().as_ref() != Some(r));
    std::iter::once(cwd).chain(repo).collect()
}

/// Every repo's name, as completion offers them.
fn repo_names() -> Vec<String> {
    let mut config = completion_config();
    if config.roots.is_empty()
        && let Ok(cwd) = std::env::current_dir()
    {
        config.roots = default_roots(cwd);
    }
    Workspace::new(config, State::default())
        .map(|ws| ws.repo_names())
        .unwrap_or_default()
}

fn repo_completer() -> clap_complete::ArgValueCompleter {
    clap_complete::ArgValueCompleter::new(|current: &std::ffi::OsStr| {
        starting(repo_names(), current)
    })
}

/// `--json` output: one pretty-printed document on stdout.
fn print_json(v: &impl serde::Serialize) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, v)?;
    writeln!(out)?;
    Ok(())
}

fn root_cmd(ctx: &Ctx, cmd: RootCmd, json: bool) -> Result<()> {
    let path = &ctx.config_path;
    match cmd {
        RootCmd::Add { dirs } => {
            let dirs = if dirs.is_empty() {
                vec![std::env::current_dir()?]
            } else {
                dirs
            };
            let r = configfile::add_roots(path, &dirs)?;
            let shown = |f: &std::path::Path| paths::contract_tilde(f);
            if json {
                return print_json(&serde_json::json!({
                    "added": r.added,
                    "file": shown(&r.file),
                    "already": r.already.iter().map(|(root, f)| serde_json::json!({
                        "root": root, "file": shown(f),
                    })).collect::<Vec<_>>(),
                    "replaces": r.replaces.iter().map(|f| shown(f)).collect::<Vec<_>>(),
                }));
            }
            // the file is named only when it isn't the main one
            let other = |f: &std::path::Path, word: &str| {
                if f == path.as_path() {
                    String::new()
                } else {
                    format!(" ({word} {})", shown(f))
                }
            };
            for (root, f) in &r.already {
                println!("{root} is already configured{}", other(f, "in"));
            }
            for a in &r.added {
                println!("added {a}{}", other(&r.file, "to"));
            }
            for f in &r.replaces {
                eprintln!(
                    "argus: note: roots in {} have no effect: those in {} replace them",
                    shown(f),
                    shown(&r.file)
                );
            }
        }
        RootCmd::Remove { dirs } => {
            let r = configfile::remove_roots(path, &dirs)?;
            let shown = |f: &std::path::Path| paths::contract_tilde(f);
            if json {
                return print_json(&serde_json::json!({
                    "removed": r.removed.iter().map(|x| serde_json::json!({
                        "root": x.root,
                        "files": x.files.iter().map(|f| shown(f)).collect::<Vec<_>>(),
                        "no_effect": x.no_effect.iter().map(|f| shown(f)).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                    "not_roots": r.not_roots,
                }));
            }
            for x in &r.removed {
                let from = if x.files == [path.clone()] {
                    String::new()
                } else {
                    let names: Vec<String> = x.files.iter().map(|f| shown(f)).collect();
                    format!(" from {}", names.join(", "))
                };
                println!("removed {}{from}", x.root);
                for f in &x.no_effect {
                    eprintln!(
                        "argus: note: removing it from {} had no effect: a higher file's roots replace those",
                        shown(f)
                    );
                }
            }
            for n in &r.not_roots {
                eprintln!("argus: {n} is not configured as a root");
            }
        }
        RootCmd::List => {
            let config = Config::load(path)?;
            if json {
                let roots: Vec<_> = config
                    .roots
                    .iter()
                    .map(|r| serde_json::json!({ "path": paths::contract_tilde(r), "exists": r.is_dir() }))
                    .collect();
                return print_json(&roots);
            }
            if config.roots.is_empty() {
                println!(
                    "no roots configured (the current directory is scanned, and the repo it's in)"
                );
            }
            for r in &config.roots {
                let missing = if r.is_dir() { "" } else { "  (missing)" };
                println!("{}{missing}", paths::contract_tilde(r));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DefaultHow {
    /// `push`: the local branch of the name first, when it's ahead.
    Use {
        push: bool,
    },
    Rename,
    /// At the remote's branch named, else the current branch's there,
    /// else the default.
    Create(Option<String>),
}

/// The change making `name` the default of the repo `e`, as `how` says;
/// else why it's left out.
fn default_change(
    e: &argus_core::workspace::Entry,
    name: &str,
    how: &DefaultHow,
) -> std::result::Result<
    (
        argus_core::forge::DefaultChange,
        Option<argus_core::ops::Op>,
        Option<String>,
    ),
    String,
> {
    use argus_core::forge::DefaultChange;
    let s = e.status().ok_or("no status")?;
    let (Some(remote), Some(default)) = (&s.remote, &s.default_branch) else {
        return Err("no default branch known here: fetch first".into());
    };
    if default == name {
        return Err(format!("{name} is the default already"));
    }
    let branches =
        argus_core::status::remote_branches(&e.path, remote).map_err(|e| e.to_string())?;
    let tip = |b: &str| {
        branches
            .iter()
            .find(|(n, _)| n == b)
            .map(|(_, at)| at.clone())
    };
    // a local branch ahead of its same-named remote one (not behind):
    // pushed first, it's where a new one can start
    let ahead = |b: &str| {
        let theirs = format!("{remote}/{b}");
        s.branches.iter().find(|l| {
            l.name == b
                && l.upstream
                    .as_ref()
                    .is_some_and(|t| t.name == theirs && !t.gone && t.ahead > 0 && t.behind == 0)
        })
    };
    let yours_ahead = ahead(name)
        .and_then(|l| l.upstream.as_ref())
        .map(|t| t.ahead);
    if let (DefaultHow::Use { push: true }, Some(_)) = (how, yours_ahead) {
        let push = argus_core::ops::Op::PushTo {
            remote: remote.clone(),
            branch: name.into(),
        };
        let change = DefaultChange::Use {
            branch: name.into(),
        };
        return Ok((change, Some(push), None));
    }
    Ok((
        match how {
            DefaultHow::Use { .. } if tip(name).is_none() => {
                return Err(format!(
                    "{remote} has no {name} here: fetch, or --create it"
                ));
            }
            DefaultHow::Use { .. } => DefaultChange::Use {
                branch: name.into(),
            },
            DefaultHow::Rename => DefaultChange::Rename {
                from: default.clone(),
                to: name.into(),
            },
            DefaultHow::Create(from) => {
                let prefix = format!("{remote}/");
                // yours (its commit pushed to its own name first when the
                // remote hasn't it), or the remote's: the forge creates it
                // there. `origin/x` is the remote's, a bare name yours if
                // you have it
                let current = match &s.head {
                    argus_core::status::Head::Branch(b) => Some(b.as_str()),
                    _ => None,
                };
                let local = |b: &str| s.branches.iter().find(|l| l.name == b);
                let start = from.as_deref().or(current).unwrap_or(default);
                match start.strip_prefix(&prefix) {
                    None if let Some(l) = local(start) => {
                        let push = argus_core::ops::push_first(l, remote)?;
                        let change = DefaultChange::Create {
                            branch: name.into(),
                            at: l.tip.clone(),
                        };
                        return Ok((change, push, None));
                    }
                    theirs => {
                        let b = theirs.unwrap_or(start);
                        DefaultChange::Create {
                            branch: name.into(),
                            at: tip(b)
                                .ok_or_else(|| format!("{remote}/{b} isn't here: fetch first"))?,
                        }
                    }
                }
            }
        },
        None,
        // GitHub's as it is: said, with how to have yours
        match (how, yours_ahead) {
            (DefaultHow::Use { push: false }, Some(n)) => Some(format!(
                "as {remote} has it: your {name}'s {n} commit(s) ahead aren't pushed (--push to)"
            )),
            _ => None,
        },
    ))
}

/// Said in place of the open pull requests into `was` when they couldn't
/// be listed: whether there are any isn't known, and none are moved.
fn unlisted(was: &str, why: &str, move_pulls: bool) -> String {
    let moved = match move_pulls {
        true => ", so none will be moved",
        false => "",
    };
    format!("couldn't check for open pull requests into {was}{moved}: {why}")
}

/// A change `argus forge default` plans for a repo.
struct PlannedDefault {
    repo: String,
    path: PathBuf,
    id: argus_core::identity::RepoId,
    change: argus_core::forge::DefaultChange,
    push: Option<argus_core::ops::Op>,
    note: Option<String>,
    /// The default before, and the open pull requests into it (none
    /// looked for on a rename: GitHub moves them then), or why they
    /// couldn't be listed.
    was: String,
    pulls: Result<Vec<argus_core::forge::OpenPull>, String>,
}

/// `argus forge default`: the changes planned (with the open pull requests
/// into each old default, read now), asked about, then made on each repo's
/// forge, each repo fetched after to follow it; with `move_pulls`, those
/// pull requests moved into the new default.
fn default_cmd(
    ws: &Workspace,
    name: &str,
    patterns: &[String],
    how: DefaultHow,
    move_pulls: bool,
    json: bool,
    yes: bool,
) -> Result<()> {
    let p = Paint::detect();
    let ic = icons(ws);
    let mut clients = pull::Clients::default();
    let mut planned = vec![];
    for i in ws.select(patterns, ViewFilter::default()) {
        let e = &ws.entries[i];
        let repo = e.display_name();
        let kind = e.id.as_ref().and_then(|id| ws.config.forge_kind(&id.host));
        let (Some(id), Some("github")) = (&e.id, kind) else {
            eprintln!("{repo}: left out: not on a GitHub host argus knows");
            continue;
        };
        let (change, push, note) = match default_change(e, name, &how) {
            Ok(planned) => planned,
            Err(why) => {
                eprintln!("{repo}: left out: {why}");
                continue;
            }
        };
        let was = (e.status())
            .and_then(|s| s.default_branch.clone())
            .unwrap_or_default();
        let pulls = match &change {
            argus_core::forge::DefaultChange::Rename { .. } => Ok(vec![]),
            _ => {
                let client = clients.get(forge_factory(), "github", &id.host);
                client.and_then(|f| f.open_pulls_into(id, &was).map_err(|e| e.to_string()))
            }
        };
        planned.push(PlannedDefault {
            repo,
            path: e.path.clone(),
            id: id.clone(),
            change,
            push,
            note,
            was,
            pulls,
        });
    }
    if planned.is_empty() {
        bail!("nothing to change");
    }
    if !yes {
        for d in &planned {
            let first = match &d.push {
                Some(op) => format!("{}, then ", op.label()),
                None => String::new(),
            };
            let note = d
                .note
                .as_ref()
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            eprintln!(
                "  {}: {first}on {}, {}{note}",
                d.repo,
                d.id.host,
                d.change.label()
            );
            match &d.pulls {
                Ok(pulls) if pulls.is_empty() => {}
                Ok(pulls) => {
                    let what = match move_pulls {
                        true => format!("moved into {}", d.change.branch()),
                        false => "staying there (--move-pulls to move them)".to_string(),
                    };
                    eprintln!(
                        "    {} open pull request(s) into {}, {what}:",
                        pulls.len(),
                        d.was
                    );
                    for pr in pulls {
                        eprintln!("      {}", pr.line());
                    }
                }
                Err(e) => eprintln!("    {}", unlisted(&d.was, e, move_pulls)),
            }
        }
    } else {
        for d in &planned {
            if let Err(e) = &d.pulls {
                eprintln!("{}: {}", d.repo, unlisted(&d.was, e, move_pulls));
            }
        }
    }
    confirm(
        &format!(
            "change the default branch of the {} repo(s) above on their forge, for everyone's clones",
            planned.len()
        ),
        yes,
    )?;
    let mut records = vec![];
    let mut failed = false;
    for d in planned {
        let PlannedDefault {
            repo,
            path,
            id,
            change,
            push,
            pulls,
            ..
        } = d;
        let pushed = match &push {
            Some(op) => {
                let o = argus_core::ops::run(&path, op);
                match o.success {
                    true => Ok(()),
                    false => Err(format!(
                        "{} failed, so nothing changed: {}",
                        op.label(),
                        o.output
                    )),
                }
            }
            None => Ok(()),
        };
        let client = clients.get(forge_factory(), "github", &id.host);
        let done = pushed.and_then(|()| {
            client
                .clone()
                .and_then(|f| f.change_default(&id, &change).map_err(|e| e.to_string()))
        });
        // followed at once: the clone's default is the forge's again
        let fetched = done
            .is_ok()
            .then(|| argus_core::ops::run(&path, &argus_core::ops::Op::Fetch));
        // the pull requests into the old default, into the new
        let moved: Vec<(u64, Result<(), String>)> = match (&done, move_pulls, &pulls) {
            (Ok(()), true, Ok(pulls)) => pulls
                .iter()
                .map(|pr| {
                    let to = change.branch();
                    let r = client.clone().and_then(|f| {
                        f.retarget_pull(&id, pr.number, to)
                            .map_err(|e| e.to_string())
                    });
                    (pr.number, r)
                })
                .collect(),
            _ => vec![],
        };
        failed |= done.is_err() || moved.iter().any(|(_, r)| r.is_err());
        if json {
            records.push(serde_json::json!({
                "repo": repo, "path": path, "change": change,
                "ok": done.is_ok(), "error": done.as_ref().err(),
                "fetched": fetched.as_ref().map(|o| o.success),
                "pulls": pulls.as_ref().ok(),
                "pulls_error": pulls.as_ref().err(),
                "moved": moved.iter().map(|(n, r)| serde_json::json!({
                    "number": n, "ok": r.is_ok(), "error": r.as_ref().err(),
                })).collect::<Vec<_>>(),
            }));
            continue;
        }
        match &done {
            Ok(()) => println!(
                "{repo}: {} {}{}",
                p.role(Role::Ahead, ic.ok.trim_end()),
                change.label(),
                match &fetched {
                    Some(o) if !o.success => format!(" (fetching after failed: {})", o.output),
                    _ => String::new(),
                }
            ),
            Err(e) => println!(
                "{repo}: {} {}: {e}",
                p.role(Role::Error, ic.failed.trim_end()),
                change.label()
            ),
        }
        for (n, r) in &moved {
            match r {
                Ok(()) => println!(
                    "{repo}: {} moved #{n} into {}",
                    p.role(Role::Ahead, ic.ok.trim_end()),
                    change.branch()
                ),
                Err(e) => println!(
                    "{repo}: {} moving #{n}: {e}",
                    p.role(Role::Error, ic.failed.trim_end())
                ),
            }
        }
    }
    if json {
        print_json(&records)?;
    }
    if failed {
        bail!("not every change was made");
    }
    Ok(())
}

fn forge_factory() -> pull::ForgeFactory<'static> {
    &|kind, host| argus_forge::for_track(kind, host)
}

// ---------- output ----------

struct Paint {
    color: bool,
    /// Each tag's colour code, in config order (see [`Paint::tags`]).
    tags: Vec<String>,
    /// Whether text can carry links (OSC 8): a terminal, coloured or not.
    links: bool,
}

impl Paint {
    fn detect() -> Self {
        Self {
            color: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
            tags: vec![],
            links: std::io::stdout().is_terminal(),
        }
    }

    /// A details line: each part in its colour, the linked ones as links.
    fn line(&self, l: &argus_tui::details::DetailLine) -> String {
        let part = |(n, (role, text)): (usize, &(Option<Role>, String))| {
            let text = match role {
                Some(r) => self.role(*r, text),
                None => argus_core::text::printable(text).into_owned(),
            };
            match l.links.iter().find(|(at, _)| *at == n) {
                Some((_, url)) => self.link(&text, url),
                None => text,
            }
        };
        l.parts.iter().enumerate().map(part).collect()
    }

    /// `s` as a link to `url`, where the output can carry one.
    fn link(&self, s: &str, url: &str) -> String {
        match argus_core::text::web_url(url).filter(|_| self.links) {
            Some(url) => format!("\x1b]8;;{url}\x1b\\{s}\x1b]8;;\x1b\\"),
            None => s.to_string(),
        }
    }

    /// With `c`'s tags' colours: each one's `[ui] colors` `tag.<name>`,
    /// else its `color`, as far as the terminal's 16 colours and bold or
    /// dim go; else yellow (blue for pull).
    fn tags(mut self, c: &argus_core::Config) -> Self {
        self.tags = c
            .tags
            .iter()
            .map(|(name, def)| {
                let spec =
                    c.ui.colors
                        .get(&format!("tag.{name}"))
                        .or(def.color.as_ref());
                let own = if name == argus_core::config::PULL {
                    "34"
                } else {
                    "33"
                };
                spec.and_then(|s| ansi(s)).unwrap_or_else(|| own.into())
            })
            .collect();
        self
    }

    fn role(&self, role: Role, s: &str) -> String {
        // (text from outside is shown as text, whatever it has in it)
        let s = &*argus_core::text::printable(s);
        if !self.color {
            return s.to_string();
        }
        let code = match role {
            Role::Tag(i) => self.tags.get(i).map_or("33", String::as_str),
            Role::New => "1;36",
            Role::Hidden | Role::Dim => "2",
            Role::Branch => "35",
            Role::DefaultBranch => "2;35",
            Role::Detached => "1;35",
            Role::Ahead => "32",
            Role::Behind => "36",
            Role::Staged => "32",
            Role::Unstaged => "33",
            Role::Untracked => "2",
            Role::Conflict | Role::Error => "1;31",
            Role::Stash => "34",
            Role::Warning => "31",
            Role::DiffAdd => "32",
            Role::DiffRemove => "31",
            Role::DiffHunk => "36",
        };
        format!("\x1b[{code}m{s}\x1b[0m")
    }

    fn badges(&self, b: &[Badge]) -> String {
        b.iter()
            .map(|b| self.role(b.role, &b.text))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn pad(s: &str, width: usize) -> String {
    let w = UnicodeWidthStr::width(s);
    format!("{s}{}", " ".repeat(width.saturating_sub(w)))
}

/// An ANSI code for a colour as `[ui] colors` writes it, if it uses only
/// the 16 colours' names and bold or dim (`"bold cyan"`); else `None`.
fn ansi(spec: &str) -> Option<String> {
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let codes: Option<Vec<String>> = spec
        .split_whitespace()
        .map(|w| match w {
            "bold" => Some("1".into()),
            "dim" => Some("2".into()),
            c => NAMES
                .iter()
                .position(|n| *n == c)
                .map(|n| (30 + n).to_string()),
        })
        .collect();
    codes.filter(|c| !c.is_empty()).map(|c| c.join(";"))
}

fn icons(ws: &Workspace) -> Icons {
    let (icons, warnings) = ws.config.icons();
    for w in warnings {
        eprintln!("argus: config: {w}");
    }
    icons
}

/// The repos to list, in order, less those `query` (as `/` takes it)
/// leaves out; with `details`, each one's details under its row.
fn status(
    ws: &Workspace,
    filter: ViewFilter,
    query: &str,
    json: bool,
    details: bool,
    forge: bool,
) -> Result<()> {
    let (tags, text) = argus_core::rules::TagFilter::parse(query);
    let mut fuzzy = (!text.is_empty()).then(|| argus_tui::fuzzy::Fuzzy::new(&text));
    let mut order = ws.ordered(filter);
    order.retain(|&i| {
        let e = &ws.entries[i];
        tags.matches(&e.flags)
            && fuzzy
                .as_mut()
                .is_none_or(|f| f.score(&e.display_name()).is_some() || f.score(&e.key).is_some())
    });
    if json {
        let v: Vec<_> = order.iter().map(|&i| &ws.entries[i]).collect();
        return print_json(&v);
    }
    let p = Paint::detect().tags(&ws.config);
    let ic = icons(ws);
    let tags = ws.config.tag_icons();
    let hints = argus_tui::details::Hints::Commands {
        describe_limit: ws.config.describe_limit,
    };
    let asked = match forge && ws.config.ui.forge_info {
        true => ask_forges(ws, &order),
        false => Default::default(),
    };
    /// Text as printed (with its colours), and how wide it shows.
    struct Cell {
        text: String,
        width: usize,
    }
    impl Cell {
        /// Padded to `width` columns.
        fn padded(&self, width: usize) -> String {
            format!(
                "{}{}",
                self.text,
                " ".repeat(width.saturating_sub(self.width))
            )
        }
    }
    struct StatusRow {
        flags: Cell,
        name: Cell,
        branch: Cell,
        state: String,
        details: Vec<String>,
    }
    let rows: Vec<StatusRow> = order
        .iter()
        .map(|&i| {
            let e = &ws.entries[i];
            // flags side by side as the TUI has them, padded below to the
            // row with the most
            let flags = badges::flags(e, &ic, &tags);
            let width = |t: &str| UnicodeWidthStr::width(t);
            let flags = Cell {
                text: flags.iter().map(|b| p.role(b.role, &b.text)).collect(),
                width: flags.iter().map(|b| width(&b.text)).sum(),
            };
            let indent = "  ".repeat(ws.depth(i));
            let name = format!("{indent}{}", e.display_name());
            let branch = badges::branch(e, &ic);
            StatusRow {
                flags,
                name: Cell {
                    width: width(&name),
                    text: name,
                },
                branch: Cell {
                    text: branch
                        .as_ref()
                        .map(|b| p.role(b.role, &b.text))
                        .unwrap_or_default(),
                    width: branch.as_ref().map_or(0, |b| width(&b.text)),
                },
                state: p.badges(&badges::state(e, &ic)),
                details: if details {
                    let (fix, stash) = (&ws.config.fix.auto, &ws.config.stash);
                    let said = asked.get(&e.path).and_then(|r| match r {
                        Ok(Some(info)) => Some(argus_tui::details::ForgeView::Info(info)),
                        Ok(None) => None,
                        Err(why) => Some(argus_tui::details::ForgeView::Failed(why)),
                    });
                    argus_tui::details::details(e, fix, stash, &ic, &ws.state, hints, said)
                        .iter()
                        .map(|l| {
                            // (a blank line stays blank)
                            let text = format!("{indent}    {}", p.line(l));
                            text.trim_end().to_string()
                        })
                        .collect()
                } else {
                    vec![]
                },
            }
        })
        .collect();
    // each column as wide as its widest
    let widest =
        |cell: fn(&StatusRow) -> &Cell| rows.iter().map(|r| cell(r).width).max().unwrap_or(0);
    let (flags_w, name_w, br_w) = (
        widest(|r| &r.flags),
        widest(|r| &r.name),
        widest(|r| &r.branch),
    );
    let mut out = std::io::stdout().lock();
    for r in rows {
        let row = format!(
            "{} {}  {}  {}",
            r.flags.padded(flags_w),
            r.name.padded(name_w),
            r.branch.padded(br_w),
            r.state
        );
        writeln!(out, "{}", argus_core::text::terminal_safe(&row))?;
        for l in r.details {
            writeln!(out, "{}", argus_core::text::terminal_safe(&l))?;
        }
    }
    let mut summary = status_summary(ws, filter);
    if !query.trim().is_empty() {
        summary += &format!(
            "; {} {} the filter",
            order.len(),
            plural(order.len(), "matches", "match")
        );
    }
    let summary = p.role(Role::Dim, &summary);
    writeln!(out, "{}", argus_core::text::terminal_safe(&summary))?;
    Ok(())
}

/// What a forge said of a repo, or why it didn't.
type Said = std::result::Result<Option<argus_core::forge::RepoInfo>, String>;

/// What the forges say of the repos at `order`, each asked once, several
/// at a time; none for a repo with no forge to ask.
fn ask_forges(ws: &Workspace, order: &[usize]) -> HashMap<PathBuf, Said> {
    let questions: Vec<_> = order
        .iter()
        .filter_map(|&i| {
            let e = &ws.entries[i];
            let (id, s) = (e.id.as_ref()?, e.status()?);
            let kind = ws.config.forge_kind(&id.host)?;
            let branches = argus_core::forge::branches_to_ask(s);
            let owners = argus_core::forge::head_owners(id, s);
            Some((&e.path, kind, id, branches, owners))
        })
        .collect();
    // one client per forge, so its token is found once
    let mut clients = argus_core::pull::Clients::default();
    let questions: Vec<_> = questions
        .into_iter()
        .map(|(path, kind, id, branches, owners)| {
            let client = clients.get(forge_factory(), kind, &id.host);
            (path, client, id, branches, owners)
        })
        .collect();
    // a few at a time: workers taking the next question until none is left
    let next = std::sync::atomic::AtomicUsize::new(0);
    let said = std::sync::Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for _ in 0..ws.config.network_jobs().clamp(1, questions.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some((path, client, id, branches, owners)) = questions.get(n) else {
                        break;
                    };
                    let ask = |f: &std::sync::Arc<dyn argus_core::forge::Forge>| {
                        f.info(id, branches, owners).map_err(|e| e.to_string())
                    };
                    let answer = client.as_ref().map_err(String::clone).and_then(ask);
                    if let Ok(mut said) = said.lock() {
                        said.insert((*path).clone(), answer);
                    }
                }
            });
        }
    });
    said.into_inner().unwrap_or_default()
}

/// Footer counts, naming the flag that shows whatever the filter left out.
/// The repos whose statuses found their indexes stale: with `write`,
/// refreshed (saying which couldn't be), else named, with how to refresh
/// them.
fn stale_indexes(ws: &Workspace, write: bool) {
    let stale = ws.stale();
    if stale.is_empty() {
        return;
    }
    if write {
        for (p, e) in ws.refresh_stale() {
            eprintln!(
                "argus: couldn't refresh the index of {}: {e}",
                paths::contract_tilde(&p)
            );
        }
        return;
    }
    let count = |p: &PathBuf| {
        ws.get(p)
            .and_then(|e| e.status())
            .map_or(0, |s| s.changes.stale)
    };
    let files = |n: usize| format!("{n} {}", plural(n, "file", "files"));
    match &stale[..] {
        [one] => {
            let repo = paths::contract_tilde(one);
            eprintln!(
                "argus: stale index in {repo} ({}); use argus status --write or \
                 git -C {repo} status to update",
                files(count(one))
            );
        }
        many => {
            eprintln!(
                "argus: stale indexes in {} repos ({}); use argus status --write or \
                 individual git status commands to update:",
                many.len(),
                files(many.iter().map(count).sum())
            );
            for p in many {
                let repo = paths::contract_tilde(p);
                eprintln!(
                    "argus:   {repo} ({}): git -C {repo} status",
                    files(count(p))
                );
            }
        }
    }
}

fn status_summary(ws: &Workspace, filter: ViewFilter) -> String {
    let shown = |e: &&argus_core::Entry| filter.show_hidden || !e.flags.hidden();
    let total = ws.entries.iter().filter(shown).count();
    let attention = ws
        .entries
        .iter()
        .filter(shown)
        .filter(|e| e.needs_attention())
        .count();
    let fine = total - attention;
    let mut s = if filter.attention_only && fine > 0 {
        format!(
            "{attention} of {total} {} {} attention; {fine} not shown {} no attention (--all)",
            plural(total, "repo", "repos"),
            plural(attention, "needs", "need"),
            plural(fine, "needs", "need"),
        )
    } else {
        format!(
            "{total} {}, {attention} {} attention",
            plural(total, "repo", "repos"),
            plural(attention, "needs", "need"),
        )
    };
    let hidden = ws.entries.len() - total;
    if hidden > 0 {
        s += &format!("; {hidden} hidden (--hidden)");
    }
    s
}

// ---------- pull ----------

fn pull_cmd(
    ws: &mut Workspace,
    ctx: &Ctx,
    dry_run: bool,
    no_clone: bool,
    patterns: &[String],
    json: bool,
    yes: bool,
) -> Result<()> {
    let p = Paint::detect();
    let mut jobs = vec![];
    let mut tracks = pull::PullPlan::default();
    if !no_clone && !ws.config.tracks.is_empty() {
        let listings = pull::list_tracks(ws, forge_factory());
        for (k, e) in &listings.errors {
            eprintln!("{} {k}: {e}", p.role(Role::Error, "forge error"));
        }
        tracks = pull::plan_tracks(ws, &listings.repos, listings.protocol);
        pull::locate_orphans(&mut tracks, forge_factory());
        jobs.extend(tracks.jobs.iter().cloned());
    }
    // a renamed repo's remote is pointed at its new name only when asked:
    // --yes, or yes at the terminal
    let renames = pull::follow_renames(ws, &tracks.orphans);
    let what = format!("point {} remote(s) at the new names", renames.len());
    let follow = !renames.is_empty() && (yes || agreed_at_terminal(&what, dry_run, json));
    if follow {
        jobs.extend(renames);
    }
    let mut updates = pull::plan_updates(ws);
    if !patterns.is_empty() {
        let sel: Vec<PathBuf> = ws
            .select(patterns, ViewFilter::default())
            .into_iter()
            .map(|i| ws.entries[i].path.clone())
            .collect();
        updates.retain(|j| sel.contains(&j.path));
    }
    jobs.extend(updates);

    let new_on_forge: Vec<String> = tracks.missing.iter().map(|r| r.id.slug()).collect();
    let orphans: Vec<serde_json::Value> = tracks
        .orphans
        .iter()
        .map(|o| {
            serde_json::json!({
                "path": paths::contract_tilde(&o.path),
                "repo": o.id.slug(),
                "found": o.describe(),
                "now": match &o.state {
                    pull::OrphanState::Renamed(to) => Some(to.slug()),
                    _ => None,
                },
            })
        })
        .collect();
    let job_json = |j: &pull::Job, outcome: &str, output: Option<&str>| {
        serde_json::json!({
            "label": j.label,
            "path": j.path,
            "outcome": outcome,
            "output": output,
        })
    };
    if json && dry_run {
        return print_json(&serde_json::json!({
            "dry_run": true,
            "new_on_forge": new_on_forge,
            "orphans": orphans,
            "jobs": jobs.iter().map(|j| job_json(j, "planned", None)).collect::<Vec<_>>(),
        }));
    }
    print_forge_news(&p, &tracks, &[], json, follow);
    if dry_run {
        for j in &jobs {
            println!("would {}", j.label);
        }
        return Ok(());
    }
    let total = jobs.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let tty = std::io::stderr().is_terminal();
    let results = runner::run_jobs(
        &jobs,
        ws.config.network_jobs(),
        &AtomicBool::new(false),
        &|ev| {
            if let Event::Finished { index, outcome } = ev {
                if !outcome.success {
                    eprintln!(
                        "{} {}\n{}",
                        p.role(Role::Error, "failed:"),
                        jobs[index].label,
                        indent(&outcome.output)
                    );
                }
                progress(&done, total, &jobs[index].label, tty && outcome.success);
            }
        },
    );
    if tty {
        eprint!("\r\x1b[K");
    }
    let added = pull::record_clones(ws, &jobs, &results);
    print_forge_news(&p, &pull::PullPlan::default(), &added, json, follow);
    if !json {
        let followed = jobs.iter().zip(&results).filter(|(j, r)| {
            matches!(j.op, argus_core::ops::Op::SetRemoteUrl { .. })
                && r.as_ref().is_some_and(|o| o.success)
        });
        for (j, _) in followed {
            println!("{}", j.label);
        }
    }
    let failed = results
        .iter()
        .filter(|r| r.as_ref().is_some_and(|o| !o.success))
        .count();
    let skipped = results.iter().filter(|r| r.is_none()).count();
    if json {
        let done: Vec<_> = jobs
            .iter()
            .zip(&results)
            .map(|(j, r)| match r {
                Some(o) if o.success => job_json(j, "ok", Some(&o.output)),
                Some(o) => job_json(j, "failed", Some(&o.output)),
                None => job_json(j, "skipped", None),
            })
            .collect();
        print_json(&serde_json::json!({
            "dry_run": false,
            "new_on_forge": new_on_forge,
            "orphans": orphans,
            "jobs": done,
            "cloned": added,
            "summary": {
                "total": total,
                "ok": total - failed - skipped,
                "failed": failed,
                "skipped": skipped,
            },
        }))?;
    } else {
        println!(
            "{total} jobs: {} ok, {failed} failed, {skipped} skipped",
            total - failed - skipped
        );
    }
    ws.state.last_pull = Some(jiff::Timestamp::now());
    save_state(ws, ctx)?;
    if failed > 0 {
        std::process::exit(2);
    }
    Ok(())
}

/// Count a finished job and, if `show`, overwrite the progress line on the
/// terminal with it.
fn progress(done: &std::sync::atomic::AtomicUsize, total: usize, label: &str, show: bool) {
    let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if show {
        eprint!("{}", progress_line(n, total, label));
    }
}

/// The progress line for job `n` of `total`, written over the one before.
/// The label (a repo's name, from a forge or a folder) is shown as text.
fn progress_line(n: usize, total: usize, label: &str) -> String {
    let label = argus_core::text::printable(label);
    format!("\r\x1b[K[{n}/{total}] {label}")
}

/// What the forge listings found (repos not cloned, clones no longer
/// listed) and what was cloned, for people (JSON has its own fields).
fn print_forge_news(
    p: &Paint,
    tracks: &pull::PullPlan,
    cloned: &[PathBuf],
    json: bool,
    follow: bool,
) {
    if json {
        return;
    }
    for r in &tracks.missing {
        println!(
            "{} {} (not cloned)",
            p.role(Role::New, "new on forge:"),
            r.id.slug()
        );
    }
    for o in &tracks.orphans {
        // what can be done about it: never anything to the clone itself
        let hint = match &o.state {
            pull::OrphanState::Renamed(_) if !follow => {
                " (argus pull --yes points its remote there)".to_string()
            }
            pull::OrphanState::Gone => {
                format!(" (to hide it: argus tag ignore {})", o.id.slug())
            }
            _ => String::new(),
        };
        println!(
            "{} {}: {}{hint}",
            p.role(Role::Warning, "orphan:"),
            paths::contract_tilde(&o.path),
            o.describe()
        );
    }
    for a in cloned {
        println!(
            "{} {}",
            p.role(Role::New, "cloned:"),
            paths::contract_tilde(a)
        );
    }
}

fn indent(s: &str) -> String {
    s.lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------- demo ----------

fn demo(
    ctx: &Ctx,
    theme: Option<String>,
    icons: Option<String>,
    verbose: bool,
    early_steps: Vec<trace::Step>,
    startup: Option<trace::Begun>,
) -> Result<()> {
    eprintln!("argus: building sample repos…");
    let d = argus_core::demo::build();
    let config = demo_config(&d.root, Config::load(&ctx.config_path).ok(), theme, icons);
    let mut ws = Workspace::new(config, State::default())?;
    ws.scan();
    d.apply_tags(&mut ws);
    let state_path = d.sandbox.path("state.toml");
    ws.save_state(&state_path)?;
    let opts = argus_tui::Options {
        state_path,
        config_path: d.sandbox.path("config.toml"),
        forge_factory: forge_factory(),
        notices: vec![format!(
            "demo repos in {} (deleted on quit) · v t: theme · v i: icons · ?: legend",
            d.root.display()
        )],
        opener: argus_tui::default_opener().into(),
        start_in: None,
        verbose,
        early_steps,
        startup,
    };
    argus_tui::run(ws, opts).map_err(|e| anyhow::anyhow!(e))
}

/// The demo's config: its own repos, every one shown, in the user's look
/// (`yours`' `[ui]`) unless `theme` or `icons` say otherwise.
fn demo_config(
    root: &std::path::Path,
    yours: Option<Config>,
    theme: Option<String>,
    icons: Option<String>,
) -> Config {
    let mut config = Config {
        roots: vec![root.to_path_buf()],
        ui: yours.map(|c| c.ui).unwrap_or_default(),
        ..Config::default()
    };
    config.ui.attention_only = false;
    // its repos are on no forge
    config.ui.forge_info = false;
    if let Some(t) = theme {
        config.ui.theme = t;
    }
    if let Some(i) = icons {
        config.ui.icons = i;
    }
    config
}

/// One glyph as `|g|MgM`, with `*` if it takes two cells in CJK mode.
fn glyph_cell(g: &str) -> String {
    let wide = UnicodeWidthStr::width_cjk(g) > UnicodeWidthStr::width(g);
    format!("|{g}|M{g}M{}", if wide { "*" } else { " " })
}

fn demo_glyphs(ctx: &Ctx, json: bool) -> Result<()> {
    let c = Config::load(&ctx.config_path).unwrap_or_default();
    let (yours, warnings) = c.icons();
    for w in warnings {
        eprintln!("argus: config: {w}");
    }
    // the icons, then each tag's (`tag.<name>`)
    let names: Vec<String> = icons::ICON_NAMES
        .iter()
        .map(|n| n.to_string())
        .chain(c.tags.keys().map(|n| format!("tag.{n}")))
        .collect();
    // a glyph by name in a set (by its name: `yours` is the configured one)
    let glyph = |set: &str, i: &Icons, name: &str| -> String {
        match name.strip_prefix("tag.") {
            Some(m) => c.tag_icon(m, if set == "yours" { &c.ui.icons } else { set }),
            None => i.get(name).unwrap_or_default().to_string(),
        }
    };
    if json {
        let set = |name: &str, i: &Icons| -> serde_json::Map<String, serde_json::Value> {
            names
                .iter()
                .map(|n| (n.clone(), glyph(name, i, n).into()))
                .collect()
        };
        let mut sets: serde_json::Map<String, serde_json::Value> = icons::SETS
            .iter()
            .map(|n| (n.to_string(), set(n, &icons::by_name(n)).into()))
            .collect();
        sets.insert("yours".into(), set("yours", &yours).into());
        return print_json(&serde_json::json!({
            "sets": sets,
            "punctuation": icons::PUNCTUATION,
            "alternatives": icons::ALTERNATIVES,
        }));
    }
    println!("Each glyph is shown between bars and between letters. One drawn from a");
    println!("fallback font (missing from yours) may run into its neighbours.");
    println!("*: two cells wide where ambiguous-width characters are (CJK mode).\n");
    let sets: Vec<(&str, Icons)> = icons::SETS
        .iter()
        .map(|&n| (n, icons::by_name(n)))
        .chain([("yours", yours)])
        .collect();
    let cells: Vec<Vec<String>> = names
        .iter()
        .map(|n| {
            sets.iter()
                .map(|(set, i)| glyph_cell(&glyph(set, i, n)))
                .collect()
        })
        .collect();
    let width = |col: usize| {
        cells
            .iter()
            .map(|r| UnicodeWidthStr::width(r[col].as_str()))
            .chain([sets[col].0.len()])
            .max()
            .unwrap_or(0)
            + 2
    };
    let widths: Vec<usize> = (0..sets.len()).map(width).collect();
    let header: String = sets
        .iter()
        .zip(&widths)
        .map(|((n, _), &w)| pad(n, w))
        .collect();
    let name_w = names.iter().map(|n| n.len()).max().unwrap_or(0) + 2;
    println!("{}{}", pad("icon", name_w), header.trim_end());
    for (name, row) in names.iter().zip(&cells) {
        let line: String = row.iter().zip(&widths).map(|(c, &w)| pad(c, w)).collect();
        println!("{}{}", pad(name, name_w), line.trim_end());
    }
    let row = |c: char, what: &str| {
        let cell = glyph_cell(&c.to_string());
        let line = format!("{c}  U+{:04X}  {}{what}", c as u32, pad(&cell, 10));
        println!("{}", line.trim_end());
    };
    println!("\npunctuation (not icons)");
    for c in icons::PUNCTUATION.chars() {
        row(c, "used as text");
    }
    println!("\nalternatives ([ui.icon_overrides])");
    for c in icons::ALTERNATIVES.chars() {
        row(c, "");
    }
    Ok(())
}

// ---------- fix ----------

/// Fetch the repos `patterns` select and refresh their status. Failures are
/// reported; planning continues with what is known.
fn fetch_selected(ws: &mut Workspace, patterns: &[String]) {
    let p = Paint::detect();
    let sel = ws.select(patterns, ViewFilter::default());
    let jobs = pull::plan_fetches(ws, &sel);
    let tty = std::io::stderr().is_terminal();
    let done = std::sync::atomic::AtomicUsize::new(0);
    runner::run_jobs(
        &jobs,
        ws.config.network_jobs(),
        &AtomicBool::new(false),
        &|ev| {
            if let Event::Finished { index, outcome } = ev {
                if !outcome.success {
                    eprintln!(
                        "{} {}\n{}",
                        p.role(Role::Error, "fetch failed:"),
                        jobs[index].label.trim_start_matches("fetch "),
                        indent(&outcome.output)
                    );
                }
                progress(
                    &done,
                    jobs.len(),
                    &jobs[index].label,
                    tty && outcome.success,
                );
            }
        },
    );
    if tty {
        eprint!("\r\x1b[K");
    }
    for i in sel {
        let path = ws.entries[i].path.clone();
        ws.refresh(&path);
    }
}

fn fix_json(f: &fix::Fix) -> serde_json::Value {
    serde_json::json!({
        "kind": f.kind.name(),
        "op": f.op.label(),
        "reason": f.reason,
        "blocked": f.blocked,
    })
}

/// Every fix of the destructive `kinds` in the selected repos: listed, then
/// applied once confirmed (`yes`, or asked). Returns whether there were
/// any, and the JSON records.
fn destructive_fixes(
    ws: &Workspace,
    kinds: &[FixKind],
    dry_run: bool,
    patterns: &[String],
    json: bool,
    yes: bool,
) -> Result<(bool, Vec<serde_json::Value>)> {
    let p = Paint::detect();
    let ic = icons(ws);
    let mut found = vec![];
    for i in ws.select(patterns, ViewFilter::default()) {
        let e = &ws.entries[i];
        let Some(s) = e.status() else { continue };
        for f in fix::plan(s, &ws.config.stash) {
            if kinds.contains(&f.kind) && f.blocked.is_none() {
                found.push((e.display_name(), e.path.clone(), f));
            }
        }
    }
    if found.is_empty() {
        return Ok((false, vec![]));
    }
    if dry_run {
        let mut records = vec![];
        for (name, path, f) in &found {
            if json {
                records.push(serde_json::json!({
                    "repo": name, "path": path, "planned": fix_json(f), "asks": true,
                }));
            } else {
                println!(
                    "{name}: would {} ({}), after asking",
                    f.op.label(),
                    f.reason
                );
            }
        }
        return Ok((true, records));
    }
    if !yes {
        for (name, _, f) in &found {
            eprintln!("  {name}: {} ({})", f.op.label(), f.reason);
        }
    }
    confirm(&format!("run the {} fix(es) above", found.len()), yes)?;
    let mut records = vec![];
    for (name, path, f) in found {
        let out = argus_core::ops::run(&path, &f.op);
        if json {
            records.push(serde_json::json!({
                "repo": name, "path": path, "applied": fix_json(&f),
                "ok": out.success, "output": out.output,
            }));
        } else if out.success {
            println!(
                "{name}: {} {}",
                p.role(Role::Ahead, ic.ok.trim_end()),
                f.op.label()
            );
        } else {
            println!(
                "{name}: {} {}\n{}",
                p.role(Role::Error, ic.failed.trim_end()),
                f.op.label(),
                indent(&out.output)
            );
        }
    }
    Ok((true, records))
}

fn fix_cmd(
    ws: &mut Workspace,
    kinds: &[FixKind],
    dry_run: bool,
    auto: bool,
    patterns: &[String],
    json: bool,
    yes: bool,
) -> Result<()> {
    let p = Paint::detect();
    let ic = icons(ws);
    let stash = ws.config.stash;
    let (destructive, kinds): (Vec<FixKind>, Vec<FixKind>) =
        kinds.iter().partition(|k| k.needs_confirmation());
    let (mut any, mut records) = destructive_fixes(ws, &destructive, dry_run, patterns, json, yes)?;
    let kinds = kinds.as_slice();
    let sel = if kinds.is_empty() {
        vec![]
    } else {
        ws.select(patterns, ViewFilter::default())
    };
    for i in sel {
        let e = &ws.entries[i];
        let Some(s) = e.status() else { continue };
        let name = e.display_name();
        let path = e.path.clone();
        if dry_run {
            // The fix this run would apply, the chain later runs would
            // continue with, then other fixes available now.
            let fix::Preview {
                chain,
                alternatives,
            } = fix::preview(s, &e.fix_kinds(kinds), &stash);
            if chain.is_empty() && alternatives.is_empty() {
                continue;
            }
            any = true;
            if json {
                records.push(serde_json::json!({
                    "repo": name,
                    "path": path,
                    "planned": chain.first().map(fix_json),
                    "then": chain.iter().skip(1).map(fix_json).collect::<Vec<_>>(),
                    "alternatives": alternatives.iter().map(|f| {
                        let mut v = fix_json(f);
                        v["needs_kind"] = (!kinds.contains(&f.kind)).into();
                        v
                    }).collect::<Vec<_>>(),
                }));
                continue;
            }
            match chain.first() {
                Some(f) => println!("{name}: would {} ({})", f.op.label(), f.reason),
                None => println!("{name}: nothing automatic"),
            }
            for f in chain.iter().skip(1) {
                println!("  then: {} ({})", f.op.label(), f.reason);
            }
            for f in alternatives {
                let hint = if let Some(why) = &f.blocked {
                    format!("; not automatic: {why}")
                } else if kinds.contains(&f.kind) {
                    String::new()
                } else {
                    format!(", with -k {}", f.kind.name())
                };
                println!("  alternative: {} ({}){hint}", f.op.label(), f.reason);
            }
            continue;
        }
        // one fix, or with `auto` one after another, each chosen from the
        // repo's status as the last one left it
        let mut done: Vec<fix::Fix> = vec![];
        while let Some(e) = ws.get(&path) {
            let Some(s) = e.status() else { break };
            let Some(f) = fix::choose(s, &e.fix_kinds(kinds), &stash) else {
                break;
            };
            if fix::repeats(&done, &f) {
                break;
            }
            let outcome = argus_core::ops::run(&path, &f.op);
            any = true;
            if json {
                records.push(serde_json::json!({
                    "repo": name,
                    "path": path,
                    "applied": fix_json(&f),
                    "ok": outcome.success,
                    "output": outcome.output,
                }));
            } else if outcome.success {
                println!(
                    "{name}: {} {}",
                    p.role(Role::Ahead, ic.ok.trim_end()),
                    f.op.label()
                );
            } else {
                println!(
                    "{name}: {} {}\n{}",
                    p.role(Role::Error, ic.failed.trim_end()),
                    f.op.label(),
                    indent(&outcome.output)
                );
            }
            if !auto || !outcome.success {
                break;
            }
            done.push(f);
            ws.refresh(&path);
        }
    }
    if json {
        print_json(&records)?;
    } else if !any {
        println!("nothing to fix");
    }
    Ok(())
}

// ---------- tag ----------

/// An `[tags.ignore.issues]` issue list by name (`non-default-branch` or `non_default_branch`).
fn issue_list(s: &str) -> std::result::Result<IssueList, String> {
    IssueList::from_name(s).ok_or_else(|| {
        let names: Vec<String> = IssueList::ALL
            .iter()
            .map(|l| l.name().replace('_', "-"))
            .collect();
        format!(
            "{s:?} isn't an issue that can be ignored; these can: {}",
            names.join(", ")
        )
    })
}

/// Any issue by name (`non-default-branch` or `non_default_branch`).
fn issue_name(s: &str) -> std::result::Result<Issue, String> {
    Issue::from_name(s).ok_or_else(|| {
        let names: Vec<String> = Issue::ALL
            .iter()
            .map(|i| i.name().replace('_', "-"))
            .collect();
        format!("{s:?} isn't an issue; these are: {}", names.join(", "))
    })
}

/// The repos `patterns` match, hidden ones included; an error if none.
fn matching(ws: &Workspace, patterns: &[String]) -> Result<Vec<usize>> {
    let sel = ws.select(patterns, ViewFilter::default());
    if sel.is_empty() {
        bail!("no repos match {patterns:?}");
    }
    Ok(sel)
}

/// A tag by name: one of `[tags]`, `pull` or `ignore`.
fn tag_named(ws: &Workspace, name: &str) -> Result<Tag> {
    Tag::label(&ws.config, name).with_context(|| {
        let names: Vec<&str> = ws.config.tags.keys().map(String::as_str).collect();
        format!(
            "{name:?} isn't a tag; these are: {} (yours go in [tags.<name>])",
            names.join(", ")
        )
    })
}

/// What `tag`, `untag`, `snooze` and the issue commands print for the
/// repos at `sel`: names, or with `--json` each one's tags and snoozes.
fn print_tags(ws: &Workspace, sel: &[usize], json: bool) -> Result<()> {
    if !json {
        for &i in sel {
            println!("{}", ws.entries[i].display_name());
        }
        return Ok(());
    }
    let records: Vec<serde_json::Value> = sel
        .iter()
        .map(|&i| {
            let e = &ws.entries[i];
            serde_json::json!({
                "repo": e.display_name(),
                "key": e.key,
                "tags": e.flags.tags,
                "pull": e.flags.pull,
                "ignore": e.flags.ignored,
                "ignored_issues": e.ignored_issues.iter()
                    .filter_map(|i| IssueList::of(*i).map(|l| l.name()))
                    .collect::<Vec<_>>(),
                "snoozed_until": ws.state.snoozed.get(&e.key),
                "snoozed_issues": ws.state.snoozed_issues.get(&e.key).cloned().unwrap_or_default(),
            })
        })
        .collect();
    print_json(&records)
}

/// `tag` (`on`) and `untag`: the repos, or with `owner` their owners.
fn set_tag(
    ws: &mut Workspace,
    ctx: &Ctx,
    name: &str,
    patterns: &[String],
    owner: bool,
    on: bool,
    json: bool,
) -> Result<()> {
    let m = tag_named(ws, name)?;
    let sel = matching(ws, patterns)?;
    let before = ws.config.clone();
    if owner {
        ws.set_owner_tag(&sel, m, on)?;
    } else {
        ws.set_tag(&sel, m, on)?;
    }
    configfile::update_tag_lists(&ctx.config_path, &before, &ws.config)?;
    print_tags(ws, &sel, json)
}

/// `untag --all`: the repos' own entries go from every tag, and their
/// snoozes; what patterns (or a tracked owner) still give is noted.
fn untag_all(
    ws: &mut Workspace,
    ctx: &Ctx,
    patterns: &[String],
    json: bool,
    yes: bool,
) -> Result<()> {
    let sel = matching(ws, patterns)?;
    let n = ws.tagged_count(&sel);
    if n > 1 {
        confirm(&format!("clear tags of {n} repos"), yes)?;
    }
    let before = ws.config.clone();
    ws.clear_tags(&sel)?;
    for &i in &sel {
        let tags = ws.remaining_tags(i);
        if !tags.is_empty() {
            eprintln!(
                "{}: still {}",
                ws.entries[i].display_name(),
                tags.join(", ")
            );
        }
        let key = ws.entries[i].key.clone();
        ws.state.unsnooze_all(&key);
    }
    configfile::update_tag_lists(&ctx.config_path, &before, &ws.config)?;
    ws.resolve_flags();
    print_tags(ws, &sel, json)
}

/// `snooze` (`duration`) and `unsnooze` (`None`): the repos, or just
/// `issues` of them.
fn snooze(
    ws: &mut Workspace,
    patterns: &[String],
    duration: Option<&str>,
    issues: &[Issue],
    json: bool,
) -> Result<()> {
    let until = match duration {
        Some(d) => {
            let secs = argus_core::state::parse_duration(d)
                .with_context(|| format!("bad duration {d:?} (try 90m, 12h, 3d, 2w)"))?;
            Some(jiff::Timestamp::now() + jiff::SignedDuration::from_secs(secs))
        }
        None => None,
    };
    let sel = matching(ws, patterns)?;
    for &i in &sel {
        let key = ws.entries[i].key.clone();
        match (until, issues) {
            (Some(t), []) => {
                ws.state.snoozed.insert(key, t);
            }
            (Some(t), issues) => issues
                .iter()
                .for_each(|&is| ws.state.snooze_issue(&key, is, t)),
            (None, []) => ws.state.unsnooze_all(&key),
            (None, issues) => issues
                .iter()
                .for_each(|&is| ws.state.unsnooze_issue(&key, is)),
        }
    }
    ws.resolve_flags();
    print_tags(ws, &sel, json)
}

/// `ignore-issue` (`on`) and `unignore-issue`.
fn ignore_issue(
    ws: &mut Workspace,
    ctx: &Ctx,
    list: IssueList,
    patterns: &[String],
    on: bool,
    pin: Option<bool>,
    json: bool,
) -> Result<()> {
    let sel = matching(ws, patterns)?;
    let before = ws.config.clone();
    ws.set_issue_ignored(&sel, list, on, pin)?;
    configfile::update_tag_lists(&ctx.config_path, &before, &ws.config)?;
    print_tags(ws, &sel, json)
}

// ---------- forge ----------

fn forge_cmd(cmd: ForgeCmd, json: bool) -> Result<()> {
    match cmd {
        ForgeCmd::List {
            owner,
            team,
            host,
            forge,
        } => {
            let f = argus_forge::for_track(&forge, &host)?;
            let repos = f.list(&owner, team.as_deref())?;
            if json {
                print_json(&repos)?;
            } else {
                for r in repos {
                    let tags = [(r.archived, " [archived]"), (r.fork, " [fork]")]
                        .iter()
                        .filter(|t| t.0)
                        .map(|t| t.1)
                        .collect::<String>();
                    println!("{}{tags}", r.id.slug());
                }
            }
        }
        // (needs the repos: run from main)
        ForgeCmd::Default { .. } => unreachable!(),
        ForgeCmd::Login { host } => {
            let env = |v: &str| std::env::var(v).ok();
            if let Some(why) = argus_core::forge::login_refused(&host, env) {
                bail!("{why}");
            }
            let status = std::process::Command::new("gh")
                .args(["auth", "login", "--hostname", &host])
                .status()
                .map_err(|e| {
                    anyhow::anyhow!("gh: {e} (gh is GitHub's CLI: https://cli.github.com)")
                })?;
            if !status.success() {
                bail!("gh auth login --hostname {host} failed");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 16 colours' names and bold or dim map to ANSI; anything else
    /// (hex, 256 colours) doesn't.
    #[test]
    fn tag_colours_map_to_ansi_where_they_can() {
        assert_eq!(ansi("cyan").as_deref(), Some("36"));
        assert_eq!(ansi("bold red").as_deref(), Some("1;31"));
        assert_eq!(ansi("dim black").as_deref(), Some("2;30"));
        assert_eq!(ansi("white").as_deref(), Some("37"));
        assert_eq!(ansi("#ff0000"), None);
        assert_eq!(ansi("bold 208"), None);
        assert_eq!(ansi(""), None);
        let c = Config::parse(
            "[tags.work]\ncolor = 'cyan'\n[tags.odd]\ncolor = '#123456'\n\
             [ui.colors]\n'tag.favourite' = 'bold blue'\n",
        )
        .unwrap();
        let p = Paint {
            color: true,
            tags: vec![],
            links: true,
        }
        .tags(&c);
        // a link wraps the text, colours and all; none where output can't
        assert_eq!(
            p.link("#12", "https://x/pull/12"),
            "\x1b]8;;https://x/pull/12\x1b\\#12\x1b]8;;\x1b\\"
        );
        let plain = Paint {
            links: false,
            ..Paint::detect()
        };
        assert_eq!(plain.link("#12", "https://x/pull/12"), "#12");
        // an address that isn't a plain web one is no link; text that came
        // with escapes is shown without them
        assert_eq!(p.link("#12", "https://x/\x1b\\\x1b]0;t\x07"), "#12");
        assert_eq!(p.link("#12", "file:///etc/passwd"), "#12");
        assert_eq!(
            p.role(Role::Ahead, "a\x1b[2Jb"),
            "\x1b[32ma\u{fffd}[2Jb\x1b[0m"
        );
        assert_eq!(plain.role(Role::Ahead, "a\x07b"), "a\u{fffd}b");
        assert_eq!(
            progress_line(2, 5, "clone acme/x\x1b]0;t\x07"),
            "\r\x1b[K[2/5] clone acme/x\u{fffd}]0;t\u{fffd}"
        );
        // in a line, the part that's linked and no other
        let mut l = argus_tui::details::blank();
        l.parts = vec![
            (None, "a ".into()),
            (Some(Role::Ahead), "b".into()),
            (None, " c".into()),
        ];
        l.links = vec![(1, "https://x".into())];
        assert_eq!(
            p.line(&l),
            "a \x1b]8;;https://x\x1b\\\x1b[32mb\x1b[0m\x1b]8;;\x1b\\ c"
        );
        assert_eq!(plain.line(&l), "a b c");
        assert_eq!(p.tags, ["1;34", "34", "33", "36", "33"]);
        assert_eq!(p.role(Role::Tag(3), "W"), "\x1b[36mW\x1b[0m");
        // pull keeps its own colour unless its tag is given one
        assert_eq!(p.role(Role::Tag(1), "p"), "\x1b[34mp\x1b[0m");
        for cfg in [
            "[tags.pull]\ncolor = 'bold red'\n",
            "[ui.colors]\n'tag.pull' = 'bold red'\n",
        ] {
            let c = Config::parse(cfg).unwrap();
            let p = Paint {
                color: true,
                tags: vec![],
                links: false,
            }
            .tags(&c);
            assert_eq!(p.role(Role::Tag(1), "p"), "\x1b[1;31mp\x1b[0m", "{cfg}");
        }
        assert_eq!(
            p.role(Role::Tag(9), "?"),
            "\x1b[33m?\x1b[0m",
            "unknown: yellow"
        );
    }

    #[test]
    fn the_demo_shows_its_own_repos_in_the_users_look() {
        let root = std::path::Path::new("/demo");
        let mut yours =
            Config::parse("roots = ['/mine']\n[ui]\ntheme = 'light'\nicons = 'ascii'\n").unwrap();
        yours.ui.attention_only = true;
        let c = demo_config(root, Some(yours.clone()), None, None);
        assert_eq!(c.roots, [root]);
        assert_eq!(
            (c.ui.theme.as_str(), c.ui.icons.as_str()),
            ("light", "ascii")
        );
        assert!(!c.ui.attention_only, "every demo repo shown");
        let c = demo_config(root, Some(yours), Some("mono".into()), Some("nerd".into()));
        assert_eq!((c.ui.theme.as_str(), c.ui.icons.as_str()), ("mono", "nerd"));
        let c = demo_config(root, None, None, None);
        assert_eq!(c.ui.theme, Config::default().ui.theme);
    }

    #[test]
    fn causes_are_reported_unless_the_message_already_says_them() {
        let inner = anyhow::anyhow!("disk full");
        assert_eq!(report(&inner.context("saving")), "saving: disk full");
        let inner = anyhow::anyhow!("disk full");
        assert_eq!(
            report(&inner.context("saving: disk full")),
            "saving: disk full",
            "not twice"
        );
    }

    #[test]
    fn confirmation_takes_yes_and_nothing_else() {
        let ask = |yes: bool, interactive: bool, typed: &str| {
            let mut out = vec![];
            let r = confirm_with("drop it", yes, interactive, &mut typed.as_bytes(), &mut out);
            (
                r.map_err(|e| e.to_string()),
                String::from_utf8(out).unwrap(),
            )
        };
        for typed in ["y\n", "Y\n", "yes\n", " y \n"] {
            let (r, out) = ask(false, true, typed);
            assert!(r.is_ok(), "{typed:?}");
            assert_eq!(out, "argus: drop it? [y/N] ");
        }
        // inverse: anything else, or nothing, cancels
        for typed in ["n\n", "\n", "", "yeah\n", "no\n"] {
            assert_eq!(
                ask(false, true, typed).0,
                Err("cancelled".into()),
                "{typed:?}"
            );
        }
        // --yes doesn't ask
        assert_eq!(ask(true, true, ""), (Ok(()), String::new()));
        assert_eq!(ask(true, false, ""), (Ok(()), String::new()));
        // no terminal: refuse without asking
        let (r, out) = ask(false, false, "y\n");
        assert!(r.unwrap_err().contains("pass --yes"));
        assert!(out.is_empty());
    }
}
