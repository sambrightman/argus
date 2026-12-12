# argus — design notes

argus is a multi-repository overview and cleanup tool. It is "a multi-directory
magit" only in the narrow sense: see many clones at once, spot the ones needing
attention, fix them, and keep everything (including whole forge orgs) up to date.

## 1. Existing options (surveyed 2026-11)

| Tool | Lang | Status overview | Bulk pull | Forge org sync | TUI | Fix actions | Verdict |
|---|---|---|---|---|---|---|---|
| gfold | Rust | ✔ fast, read-only | ✘ | ✘ | ✘ | ✘ | Great scanner, nothing else |
| git-workspace | Rust | ✘ | ✔ fetch | ✔ GitHub/GitLab/Gitea orgs | ✘ | ✘ | Closest on forge sync, no status/fix |
| git-repo-manager (grm) | Rust | partial | ✔ | ✔ | ✘ | ✘ | Config-driven, worktree-centric |
| ghorg | Go | ✘ | ✔ | ✔ clone whole org | ✘ | ✘ | Cloner only |
| ghq | Go | ✘ | ✘ | ✘ | ✘ | ✘ | Directory layout convention only |
| gita | Python | ✔ | ✔ | ✘ | ✘ | ✘ (runs commands) | CLI only, groups |
| mani / myrepos / mrepo | Go/Perl | ✔ | ✔ | ✘ (hand-written config) | mani/mrepo basic | ✘ | Task runners |
| git-dash / RepoNest / git-scope / hrd | Rust/Go | ✔ | some | ✘ / roadmap | ✔ | pull/push only | Dashboards, no org model |
| lazygit / gitui / magit | Go/Rust/elisp | single repo | — | — | ✔ | ✔ | Excellent *per repo*; argus should hand off to them |

None combines: forge-aware org/team membership (auto-detect new repos), sync
flags, tags/exclusions/snoozes, attention-sorted status, safe auto-fixes,
and a TUI with both arrow-key and transient-style menus. So we build, and
**delegate to existing tools** where they already excel (git for network
mutations and user config, `gh` for auth, lazygit/magit/`$SHELL` for deep work).

## 2. Language: Rust

| Concern | Rust | Python |
|---|---|---|
| TUI | ratatui (immediate mode, fast, huge ecosystem: tui-term for embedded pty) | Textual (excellent; built-in themes + CSS) |
| Git library | gix (pure Rust, parallel status, fast) + git2 | pygit2 (libgit2), GitPython (porcelain wrapper), dulwich (slow) |
| Parallelism | real threads, rayon, no GIL | free-threading is new; libgit2 releases GIL in places |
| Library reuse (CLI/TUI/server) | cargo workspace of crates; server via axum later | packages; fine |
| Distribution | single static binary | venv/uv |
| Testing | cargo test, insta snapshots, ratatui TestBackend | pytest, Textual pilot/snapshots |

Rust wins on performance, parallelism and distribution, which the brief puts
first. Python's real advantage is Textual's theming. ratatui has no theming
system, so argus adds a **small theme layer**. The default `terminal` theme
uses only ANSI palette colours, so **your terminal's own theme applies for
free**. Named built-in themes and per-key overrides come from config.

## 3. Programmatic access vs porcelain ⚠️

The rule: **read with gix, mutate with `git`.**

| Operation | Implementation | Why |
|---|---|---|
| discovery, HEAD, branches, upstream, ahead/behind, default branch, stash count, worktree list, submodule list, in-progress op (rebase/merge…), dirty/untracked counts | **gix** (in-process, parallel) | Pure reads. This is the hot path across hundreds of repos, and spawning processes would dominate. |
| fetch, pull, push, clone | **`git` CLI** | Must honour *your* credentials (credential helpers, ssh-agent, `~/.ssh/config`, `insteadOf`) and *your* pull settings (`pull.rebase`, `rebase.autoStash`, `pull.ff`, hooks). gix has no pull/rebase orchestration and push is incomplete. libgit2 has no `pull` and ignores much of that config. |
| one file's diff (unstaged: index → work tree; staged: HEAD → index) | **gix** blob diff | Content compared as git stores it (`Mode::ToGit`), so `core.autocrlf` and other filters apply; binary detection as git's. Lines keep their endings when diffed, as in git, so a lost final newline shows. A test checks hunks against `git diff` for several shapes of change. A file whose diff driver has a `textconv` program is compared as that program's output (gix's pipeline runs it: `Mode::ToGitUnlessBinaryToTextIsPresent`), as `git diff` shows it; such a diff is marked converted (`FileDiff::Converted`) and is for reading only: there's no patch of the real content to apply, so its lines act as the file (staged, unstaged or discarded whole), and `e` has nothing to edit. |
| stage, unstage, discard files | **`git` CLI**: `add`, `restore`, `rm`, `clean` | Mutations. Unstaging a newly added file uses `rm --cached`, which also works before the first commit. Discard asks first (permanent). |
| refreshing the index (files whose times it has wrong, their content unchanged) | **`git update-index -q --unmerged --refresh`**, only for repos whose status found such files (gix counts them exactly: `entries_to_update`); the TUI in the background after the status, the CLI with `--write` (else a warning, naming the repos and `git -C <repo> status`) | Until it's refreshed, every status reads those files again. gix's own `Outcome::write_changes()` would spare git's second read of them, but writes the index from the copy read when the status began, locking it only then, so what's staged meanwhile is lost; it drops the tree and untracked caches, the conflict-undo records and fsmonitor's state; and it can't write into a lock the caller holds. Git takes the lock before reading. A lock held by another git is waited for, briefly (retries up to about 1.5s, checking `index.lock`, since `-q` hides git's message), then left for a later status. |
| commit, stash push, switch branch | **`git` CLI** | Runs hooks (pre-commit, post-checkout), honours `commit.gpgsign`, LFS/filters, sparse checkout and submodule recursion settings. gix lists these as "needs plumbing". |
| conflict prediction for a diverged branch | **`git merge-tree --write-tree`** (git 2.38+), the one porcelain read | A read-only trial merge that matches what `git pull` will do, including merge settings. It only runs for branches that are ahead *and* behind, which are rare, so the process cost is negligible. gix's tree merge exists but needn't agree with git's. |
| forge listing (org/team repos) | HTTPS to GitHub REST API, token from `GH_TOKEN`/`GITHUB_TOKEN`, falling back to `gh auth token` | Reuses existing `gh` login, no new credential store; logging in is gh's too (`o l`, `argus forge login` run `gh auth login`, after which the TUI makes its forge clients again, as each read its token once). Clone protocol defaults to `gh config get git_protocol`. |

Mutations run non-interactively with `GIT_TERMINAL_PROMPT=0` and stdin
closed, so a missing credential fails fast instead of hanging a background job.
If a job does need interaction, drop into a shell for that repo.

## 4. Architecture

```
crates/
  argus-core   library: config, state, discovery, status (gix), ops (git CLI),
               fix planning, pull orchestration, sorting/attention. No UI, no network to forges.
  argus-forge  library: Forge implementations: GitHub, and `dir` (a directory of owners' repos: mirrors, file servers; tests use it offline). Pluggable: GitLab/Gitea later.
  argus-tui    library: ratatui app (state machine separate from rendering, so it's testable).
  argus-cli    binary `argus`: clap subcommands (status, pull, fix, forge, tui). Default = TUI.
```
On crates.io they're `argus-git` (the binary) and `argus-git-core`, `-tui`,
`-forge` (`argus`, `argus-core` and `argus-tui` were taken); the libraries
keep their names in code (`argus_core`…) through `[lib] name`.
A future `argus-server` (axum + JSON) would depend on core + forge only.

**VCS abstraction.** Status is a plain data model (`RepoStatus`) produced by
the `git` backend module. Another backend (jj, hg) would produce the same
model. Ops are an enum (`Op`) executed by a backend runner.

**Concurrency.** Status uses rayon over discovered repos, all CPU/disk work in
process, on a pool of `concurrency.disk` threads (default the performance
cores, else half the CPUs); discovery uses the same pool.
Network ops (fetch/pull/clone/push) run on a bounded worker pool
(default 8, configurable) and stream `Event`s over a channel. CLI and TUI
consume the same events.

**Where status time goes** (profiled 2026-11 with Instruments on 200 packed
repos, `scripts/bench-cli.sh`): over 80% in the kernel, mostly `open()`.
Two findings:
- Ref lookups by name each try a loose file (usually missing, as clones
  pack refs) and then packed-refs. Status now reads branches, remote
  branches and tags once per repo and answers from that (status 26–31%
  faster in criterion).
- File system calls from many threads slow each other down in the kernel.
  With rayon's default of one thread per logical CPU (10 on an M-series
  with 4 performance cores), kernel time rose 4.5× from 1 to 10 threads,
  and wall time stopped improving between 4 and 6. Half the CPUs halves the
  kernel time at the same wall time. Discovery is sharper still: on 2,000
  repos and 18,000 directories it was fastest with 4 threads (61 ms), 30%
  slower with 5 and 40% slower with 10, with kernel time tripling. Threads
  beyond the performance cores land on efficiency cores and hold everyone
  up, so the default is the performance-core count (`sysctl` crate, which
  calls the API, not the command), else half the CPUs.
- gix sizes its threads for one repo at a time: a status checks a big
  repo's files on every core (three on macOS, where more only add kernel
  time to `lstat`), and gix-status starts two threads of its own per
  status, the folder walk and the file check. Read hundreds at once,
  those multiply: on a 32-core Linux machine, a scan of about 500 repos
  took 4.5s, never more than about 10 cores busy; with each status
  checking its files on one thread, 1.5s. So statuses read side by side
  don't take gix's choice (`concurrency.threading_per_repo`), and a repo
  read alone keeps it. The default, `adaptive`, is for a batch whose
  slowest repo is a big one: the biggest (by index size, one stat) start
  first, handed out in that order as threads come free, each with
  threads in proportion to its share of all the indexes, so the big one
  doesn't finish last alone on one thread; most get one. On that
  machine, 1.2s with `single` (one each) to 0.9s. `-v` says each
  status's threads in its `files` step, as gix works them out from the
  limit and the entries. Measured on llvm-project, its files
  take 536ms on one thread in a scan and 361ms alone with every core:
  the folder walk and the HEAD comparison run on one thread whatever the
  limit, so the gain is that part of a repo, not all of it. With
  `default`, the biggest repo's files got quicker but every other step
  slower (feedstocks: files 87ms to 51ms, submodules over 500ms), all
  repos taking every core. argus also calls gix's two comparisons
  itself rather than through its status iterator, which ran each on a
  thread of its own and, for a parent of 25,000 submodules, built and
  copied every submodule's path per thread (TODO.md).
  Whether to contradict gix at all is open: its defaults are tuned by
  people who measure, for the common case of one repo; argus's is many,
  where a shared budget would be the better fix (gix taking the caller's
  pool, or a thread limit argus can set per call, which it now does). If
  gix's defaults change, or `adaptive` (threads by repo size) is built,
  measure `single` against `default` again on many repos and on one big
  one.
- A scan's statuses name submodules and worktrees not listed (outside
  the roots, or not walked into), whose statuses are read too. Each
  one's is started as soon as its parent's is in, on the same pool,
  rather than as a batch once every status is: then they waited for the
  slowest repo and took their own time after it (on the 32-core box,
  statuses 635ms, llvm-project's 628ms, then children 300ms with most
  cores idle). Each child is read once, whichever status names it
  first; which parent it's listed under is still worked out afterwards
  in path order (`add_children`), so the result doesn't depend on which
  status finished first. A nested repo's children aren't read, as
  they're not listed. Read among others, a child's files take one
  thread (gix's choice under `default`).
- Opening a repo was 29% of CPU: mostly reading config files (each
  repo's own `.git/config`, plus the global ones again for every repo),
  then checking the path is a repo and looking up the current directory.
  The global config made no measurable difference to wall time. The TUI
  keeps repos open between refreshes (`KeptRepos`): 58 → 36 ms per refresh
  of 200 repos, 295 → 184 ms for 1,000, with no files left open. gix reads
  config once per open by design, and re-checks refs, the index and packs
  itself. Before reuse, a kept repo's files are compared with what they
  were at open (inode, size and time: a stat each, not OS watches, so no
  limits): the files its config came from, the places global and system
  config could appear, HEAD when a section depends on the branch, the index
  (gix re-reads it only when its time is newer, which a same-second
  rewrite on a coarse-time file system would beat) and the pack directory
  (gix rescans packs only when an object is missing, which is correct as
  objects never change, but keeps packs a gc deleted mapped). The checks
  cost about 1 ms per refresh of 200 repos. Missed: an included file that
  didn't exist at open. The CLI opens each repo once anyway and doesn't
  keep them.
- gix assumes the system config is `/etc/gitconfig` unless allowed to ask
  git (`git_binary`), so it never read e.g. Homebrew's
  `/opt/homebrew/etc/gitconfig`. argus now asks: one `git config -l` per
  process, plus reading that file for each repo, costs 5.5 ms on 200 repos
  (+9%) and 17 ms on 1,000 (+5%). Starting the query during discovery
  didn't hide it.

## 5. Concepts

* **Roots.** Directories scanned recursively for repos. Nested containers are
  supported; the walk stops at a repo, unless `scan_inside_repos` asks it to
  look for repos nested in work trees (submodules come from their parent's
  status either way). Skips
  `node_modules`, `target`, `.git` internals and configurable globs.
* **Identity.** `host/owner/name` parsed from the `origin` remote URL (or the
  first remote).
* **Tags: `[tags.<name>] repos`** (favourite, yours, pull and ignore)
  are lists in config, one per tag (see §9, custom tags). An entry is a repo or a glob, matched against identity, `owner/name`
  or path; the last matching entry wins and `!` turns the tag off, as in
  gitignore. Names: `[tags.ignore] repos` hides a repo and leaves it out of
  pulls, clones and bulk actions; *hidden* is the wider set, ignored or
  snoozed. The `[tags.ignore.issues]` lists turn off one issue (non-default-branch,
  detached, no remote, no upstream, stashes, unpushed branches, behind):
  ignoring a whole repo is the special case of ignoring everything about
  it, so one section holds both. `repo@value` pins the branch, tag,
  describe or commit (glob allowed), and the TUI and CLI write the pinned
  form, so a repo that moves is flagged again: an expectation, not
  silence. Ignored issues don't count towards attention, show dimmed in
  the details, and turn off the auto-fix that would undo them
  (`fix::turned_off_by`).
* **Snoozing one issue** is ignoring it for a while: state keeps, per
  repo key, the issue's name (`Issue::name`, without its count, so a snooze
  holds as stashes or commits are added) and when it ends. Until then it
  moves from `issues` to `snoozed_issues`: no attention, shown dimmed with
  the time left, and its fix turned off as an ignored one's. An ignored
  issue stays ignored. A repo's snooze hides the repo; an issue's doesn't.
  Unsnoozing a repo (`t u` on it, `argus unsnooze`, `argus untag --all`) ends its issue
  snoozes too; on an issue line, or with `--issue`, just that one.
* **Stashes are ignored one by one, and argus's own aren't by default.**
  A detached HEAD's tags, describe and commit are names for one thing, so
  an entry matching any of them covers it; stashes are separate things, so
  each is checked against the list by itself (last match wins, per stash)
  and the issue counts those left. The default, `["**", "!**@argus *"]`,
  is plain config rather than a special case: your own stashes are
  deliberate, the stash fix's are work argus tucked away for you. A pin
  matches the message after git's `On <branch>: ` (the part you wrote);
  pins are written as literals (`globset::escape`) and only for stashes
  not already covered. Ignoring from the TUI or CLI doesn't pin stashes by
  default (new stashes stay ignored) but does pin where HEAD is; `P` /
  `--pin` / `--no-pin` choose the other way. An entry splits at its first
  `@`, as a message may hold another.
* **A list with a default is added to with `extend_`.** When no file has
  the list yet, the TUI and `argus tag` write `extend_<list>`, since a
  plain list replaces the default.
* **Ignoring hides warnings, never facts.** A badge stating a fact (the
  behind count, the stash count, where HEAD is) shows whether or not its
  issue is ignored; one that only warns (no upstream, unpushed branches)
  comes from the issues still counted, so ignoring removes it. Conflicts, operations in progress and commits
  only a detached HEAD holds can't be ignored: they risk losing work.
  `exclude_paths` is the other kind of exclusion: directories discovery
  never enters, matched by name or path, as rsync's and ripgrep's
  `--exclude` mean it. Tracked owners' repos are pulled unless `pull` says `!`. Tagging
  from the TUI or CLI drops the repo's own (glob-free) entries, then adds
  its name, or `!name`, only if the patterns left don't already give the
  wanted value; clearing drops its own entries. Changes are written as
  removals and appends with toml_edit, so the rest of the file stays as
  written. They used to live in state, so config stayed hand-edited, but
  argus already edits config for roots, and in config they can be
  versioned and shared; nothing about them is temporary.
* **Snooze.** Temporary exclusion until a date. Kept in the *state* file, not
  config, so config stays hand-edited.
* **`extend` and `extend_*`.** Config files are merged as TOML before
  becoming a `Config`: the defaults, then each file after the files it
  extends, so a file overrides its bases wherever its `extend` line is
  (as ruff's `extend`, tsconfig's and ESLint's `extends`; not git's
  positional `include`). Named `extend` rather than `include` for that
  reason: "include" suggests pasting the file in at that point. (Paths
  relative to the extending file, globs in the file name only,
  cycles and missing files are errors). Tables merge key by key, values
  and lists replace, lists of tables (`[[track]]`) add up, and
  `extend_<list>` appends at any level, for every list setting without
  listing them; on a non-list or unknown key it's an error. The merge
  records the order files were merged in. Roots and the tag
  lists are edited by one rule, chosen so an addition always takes
  effect: append to the highest-precedence file with the list or its
  `extend_` form, into `extend_` if it has both (it applies last, so a
  `!` entry added there wins over the file's own patterns); with
  neither anywhere, start the list in the main file (`roots` at the
  top). Nothing above that file sets the list, so the addition counts;
  and when a shared base sets a list that the main file extends,
  additions stay in the main file (an empty `tags.pull.extend_repos = []`
  there steers them). Precedence: the main file, then a later extended
  file before an earlier one, a file before the files it extends
  (`Layers.files` reversed). Removal takes an entry out of every file
  listing it; `root remove` also reports removals that changed nothing
  because a higher `roots` replaces that file's. Every file is checked
  as writable before any changes, so a failure leaves them all as they
  were. Old setting names aren't kept
  (argus is 0.x): they fail as unknown keys, those that moved saying
  where to.
* **Describing a detached HEAD.** With no tag on HEAD, the branch slot
  shows `git describe --tags` (gix's, same algorithm). gix's describe
  can't be bounded, and with no tag in history it walks all of it:
  measured on packed repos, 2.4 ms per 1,000 commits without a
  commit-graph file, 0.15 ms with one (50,000 commits: 121 ms, 7.9 ms).
  So a bounded walk (`describe_limit`, 1,000 commits: about 2.4 ms at
  worst) first checks that a tagged commit is in reach; no tags at all
  costs nothing. A walk that runs out of history first is a final "no
  tag"; one that stops at the limit is recorded (`describe_gave_up`), and
  opening the repo's details runs the unbounded describe in the
  background (`describe_fully`), as diffs are computed on demand.
  Answers are remembered per repo, HEAD and tags (names included), with
  the limit a walk gave up at, so a longer walk isn't answered by a
  shorter one; a full answer is final, so the list's badge picks it up
  and refreshes don't repeat it.
  Benchmark: `describe, no reachable tag` in `benches/core.rs`.
* **Diff view.** Tab on a file in the details shows its unstaged then
  staged hunks (from `diff::file_diff`, cached per file and side, dropped
  when the repo's status changes); Tab on a hunk folds it. The cursor
  keeps its row across rebuilds (a folded hunk's lines move it to the
  header). Changed words are found as magit does: each run of removed
  lines and the added run after it are split into words and diffed, here
  with `similar`; changed words are drawn reversed, which works in every
  theme. `[ui] refine` picks all hunks shown, the cursor's, or none.
* **File operations** (`s` `u` `K`) act on the marked files, else the file
  under the cursor, planned per file by `ops::stage_ops` / `unstage_ops` /
  `discard_ops` and run as jobs (one family per repo, so in order).
  Discard always asks, naming the file or the count. Hunk and line
  operations build on the same diff rows.
* **Marks in the details are one tree:** a file (where a section lists
  it), its hunks, their added and removed lines. Two sets hold them,
  files marked whole and lines marked one by one, and what a file's or
  hunk's row shows (marked, partly, not) is worked out from both and the
  diff. A hunk or line toggled under a file marked whole turns the
  file's mark into its lines' first. Lines are known by hunk and place
  in it, as the diff was read: they go when the repo's status is read
  again. Actions take both sets together: lines as patches, files whole,
  each only where it's marked (a file marked under staged is `u`'s to
  take; `s` and `K` refuse it, as they refuse staged lines).
  One place says what a row is (`App::target`: a section, a file where
  it's listed, a hunk, a line), one how much of that is marked
  (`App::marked`, which the screen draws), and one what the keys take
  (`App::taken`: the marks, or with none the cursor's target). `take`
  checks each against the key before planning anything. Before that the
  keys read the marks in five places and one dropped the section, so `K`
  on a file marked under staged discarded its unstaged changes; a
  property test now holds that the keys change only what shows as
  theirs. Marks in details reach across repos, so they show on each
  repo's row and in the title. A key pressed with marks in a repo the
  cursor isn't in asks which is meant (the key again: this repo, its
  marks or with none the cursor's row; `A`: all repos), stashing and
  gitignore too,
  since taking another repo's marks from here unasked was the surprise
  left; and what's taken outside the cursor's repo is said. A marked repo is a different
  thing (a target for repo actions), drawn differently.
* **Popping a stash** isn't `git stash pop --index`. To restore what
  the stash had staged, git applies that to the index, saves the result
  as a tree, resets the index to HEAD, merges the stash's files, and
  only then loads the saved tree. With anything staged, the reset makes
  every staged file look like a local change in the merge's way: the
  merge refuses, and the index is left reset ("Index was not
  unstashed"). What was staged is unstaged, and a version staged and
  then changed again is gone. It has been so since the first `git
  stash` (2007), which refused a work tree that didn't match the index
  and so rarely met it. The same steps work in another order
  (`ops::pop`): a trial merge of the stash's files onto what's staged
  (`git merge-tree`; a conflict is refused, nothing touched); a check
  that the untracked files it holds have nothing in their way, and that
  no file it changes (where the merge differs from what's staged) has
  changes of its own, nor any it adds is here untracked: what git's
  apply would refuse, found from plumbing's names, so no message of
  git's (translated or not) is read; the
  staging to end with, as a merge of what the stash had staged with
  what's staged now; the files, by `git stash apply --no-index`, which
  leaves the index alone and refuses cleanly when a file it would
  rewrite has changes of its own; then the index set to the merged
  staging (`read-tree --reset`), and the stash dropped. When the two
  stagings conflict there's none to restore both: the pop says so and
  popping the files alone (`StashPopPlain`) is asked for, since what
  the stash had staged and then changed again isn't brought back. Needs
  git 2.40 (`merge-tree --merge-base`). `--no-index` is always said:
  the user's `stash.index` would otherwise make it the pop that resets.
* **A patch of part of a diff** (`diff::patch_hunks`) has to say more
  than the diff does. Each hunk gives its place on the side the patch is
  applied to as the diff has it, and on the other side where this
  patch's own earlier hunks leave it: git places a hunk by that when its
  context is found in several places. A line left out beside one taken
  stays put, the taken one's replacement going where the taken one was.
  And only a side's last line may lack a newline: one that ends up
  followed by another is given its newline. Carriage returns are kept
  (the text shown has none).
* **No forgetting.** Nothing about a repo is dropped because scans no
  longer find it (an earlier version dropped marks after 30 days; that
  broke the rule that permanent loss needs confirmation). Expired snoozes
  (of repos and of issues) are removed, as they end by design. Tags an older version kept in state
  are left there and shown as config lines to copy.
* **Tracked owners.** `[[track]] forge="github" owner="acme" [team="platform"] into="~/dev/acme" clone="auto"|"notify"`.
  `argus pull` lists the forge, diffs it against local clones, and clones missing repos
  (`auto`) or flags them as *new on forge* (`notify`). Newly cloned repos are
  tagged + new until acknowledged. Tracked owners' repos are pulled by default.
* **Attention.** A repo needs attention if it has any of: conflicts or an
  in-progress operation, uncommitted changes, unpushed commits, a non-default
  branch, detached HEAD, stashes, a gone upstream, no upstream for the
  current branch, records of worktrees whose folder is gone, or a
  finished worktree. Sort order, by default (`[ui] sort = "severity"`):
  needing attention before clean, then tags' sort points (favourites
  first), then severity, then amount of change, then name. Attention is
  also the filter (`a`: those needing it, or all); the order is a
  separate choice (`v o`): by severity, or plainly by the repo folder's
  own name, the full path, `owner/name` (no remote after) or the repo's
  own name, ties by path (`workspace::order`). Worktrees and submodules
  stay under their repo in every order.
* **Auto-fixes** (planned and shown first, then executed; never destructive:
  the destructive kinds, `abort` and `delete-branches`, are confirmed
  first in the TUI and never chosen automatically):
  * `switch-default`: on a non-default branch, worktree clean, branch fully
    pushed (or merged into default, if only locally) → `git switch <default>`.
  * `push`: ahead of upstream, nothing behind → `git push`. When `git
    push` would go to a branch other than the upstream and that's the
    same-named one (status's `own`: `push.default` `current` on a branch
    that pulls from `main`) → `git push <remote>
    refs/heads/<b>:refs/heads/<b>`, explicit so `push.default` can't
    redirect it. Nothing when `git push` would go to a differently named
    branch (`upstream` to `main`) or refuse (`simple`). Ahead *and*
    behind its remote branch (rewritten after pushing) → shown, blocked:
    it needs force.
  * `publish`: no upstream → `git push --set-upstream`; upstream gone with
    unpushed work → the same; `own` branch not on the remote yet → the
    explicit push above, leaving the upstream alone.
  * `push-branches`: other branches, the same as `push`, to remote
    branches that exist (never created). One fix per branch.
  * `reattach`: detached HEAD at a branch tip (status's `at_head`) →
    `git switch <branch>`; the default branch if it's there, else the only
    one, else blocked. Not in submodules.
  * `stash`: something to stash → `git stash push -m "argus <timestamp>"`
    with the `[stash]` defaults (git has no config for these): untracked
    files (on by default, `-u`) and keep index (off). `git stash pop
    --index` restores each change as it was. Previews simulate the options,
    so the predicted chain stays right. `ops::stash_problem` refuses what
    git can't do cleanly: no commit yet, nothing to stash, or a
    staged-only stash (`--staged`) git would save but then fail to take
    out of the work tree. git does that by reverse-applying the HEAD →
    index patch (one line of context) to the work tree, which fails where
    a file's unstaged changes overlap its staged ones; the check runs the
    same patch through `git apply -R --check` (plumbing `diff-index`, as
    `git diff` follows settings like `diff.noprefix`), only for files with
    both, and a test checks it against git's own result. The TUI's `z` menu has magit-style switches
    (untracked, keep index) that start from `[stash]` and last the session;
    choosing a switch keeps the menu open. Its actions stash everything,
    staged changes only, with a message, or the files marked in the details
    view (Space on a file line; a file's mark goes when it leaves the
    section it was marked in, as rows are rebuilt). With lines marked it
    stashes those lines by themselves (`Op::StashLines`): `git stash
    --staged` can't when a changed line beside them stays (it takes them
    out of the work tree with a patch whose context no longer matches),
    and `--patch` asks at a terminal. So the stash is made as git makes
    one: a commit of a copy of the index with the lines staged into it,
    on a commit of the index as it is, stored with `git stash store`;
    then the lines are taken out of the work tree with the patch `K`
    would use, and if that fails the stash is dropped again. The index
    itself isn't touched. A refusal in any selected repo stashes
    none. No `argus stash` command: for one repo it
    would only pass git's own options through, and `argus fix -k stash`
    stashes in bulk.
  * `commit`: needs a message (TUI prompt) → `git add -A && git commit`.
  * `branch`: detached HEAD with commits on no branch → `git switch -c
    <name>`, the name asked for (TUI `b c`).
  * `add-remote`: no remote → `git remote add -- origin <url>`, the URL
    asked for (TUI `P r`, one repo at a time).
  * `abort`: an operation in progress → `git <op> --abort` (`git bisect
    reset`). The only fix offered then. Confirmed first: in the TUI, and in
    the CLI (`argus fix -k abort`) after listing, or with `--yes`. Unlike
    the one-per-run auto-fixes, the CLI applies every one listed.
  * `delete-branches`: other branches merged into the default branch,
    upstream gone or none → `git branch -d`, which refuses what it doesn't
    see as merged. Confirmed first. An absorbed branch (below) needs
    `-D`, as git can't see it's merged; the op carries the commit status
    saw (`force_at`) and refuses if the branch has moved.
  * `prune-remote-refs`: remote-tracking refs whose branch the remote no
    longer had at argus's last fetch (`remotes::RECORD`, below) and that
    are still here → `git update-ref --stdin` deleting just those.
    Confirmed first: commits only they hold go with them. The main
    checkout reports them (they're shared, as branches are).
  * `rename-to-default`: after an argus fetch saw the remote's HEAD move
    (`master` → `main`), the old default's branch, still tracking
    `origin/master`, which the remote no longer has (gone, or found gone
    beside the fetch: a rename, not another branch made the default),
    with no local `main` → `git branch --move` and
    `--set-upstream-to=origin/main`. Not destructive, but only when
    chosen (not in the default `[fix] auto`): switching is the usual way.
  * `prune-worktrees`: records of linked worktrees whose folder was
    deleted by hand (gix's `is_prunable`: folder gone, not locked) →
    `git worktree prune`. Their branches count as checked out there until
    then (`git switch` refuses). Only the main checkout reports them, as it
    lists the worktrees. Nothing on disk is lost; the branches stay. The
    records' paths still give rows (errors: the folder is gone) through
    refreshes and rescans, so the issue shows twice; on such a row the fix
    is planned from the main repo's status and runs there, removing just
    that record (`git worktree remove <path>` works on a missing folder).
    The row goes once its record is pruned, from either place.
  * `remove-worktree`: a finished linked worktree (`is_finished_worktree`:
    nothing uncommitted, its branch merged into the default branch and its
    upstream gone) → `git worktree remove .`, run in it. Said instead of
    "not on default branch" (and no `switch-default`, whose branch the main
    checkout usually has). Confirmed first: ignored files go with the
    folder (git refuses untracked or changed ones itself). The branch
    stays, for `delete-branches`. Blocked when locked or with submodules
    (git refuses both). A branch never pushed doesn't count, as a new
    worktree's branch is merged too. Once removed, its row goes at once,
    and the main repo's older status (listing it as there) doesn't bring
    it back.
  * **A repo whose folder is gone** otherwise (deleted outside argus)
    shows gix's error at the next refresh, to be seen; a refresh that
    finds it gone again drops it, as do `x g` (drop) and rescanning (`x
    G`, `R`). Those two aren't fix kinds (no git operation, nothing for
    `[fix] auto` or `argus fix -k`): TUI-only Fix-menu items. Not offered
    on a stale worktree's row, which its record would bring back. The CLI
    scans afresh each run, so a deleted clone isn't found at all.
  * `stash-pop`: stashes, no tracked changes → `git stash pop --index`,
    after `git merge-tree` of the stash into HEAD finds no conflicts
    (checked when it runs). Turned off for auto-fix while any stash is
    ignored. Dropping a stash isn't a fix (nothing in status says which):
    the TUI drops the one under the cursor, confirmed, and only if
    `stash@{n}` still has the id status read (`stash_ids`).
  * `pull` / `fetch`: plain `git pull` / `git fetch`, so your config decides.

## 6. TUI

* Table, one line per repo: `◆ + name  branch  ↑2 ↓1  ●3 ±1 ?4  $2  ! rebase`.
  Grouping by owner, with folding.
* Enter / Tab unfolds detail: commit and tags, files, branches, stashes,
  worktrees, submodules.
* **Icons:** one struct (`icons::Icons`) holds every symbol the
  interface prints: repo badges, plus the spinner, marked rows, job
  results and the all-clear. A badge is an icon with a count and a colour
  role for one repo; the other icons are used directly. Plain
  punctuation (`icons::PUNCTUATION`: … · — ↑↓) stays as text. A test
  scans string literals in all crates (outside tests) and fails on any
  other symbol, so new ones become icons. The `unicode` set uses
  characters present in common monospace fonts (Menlo, SF Mono,
  Inconsolata, DejaVu, Fira Code, Hack, Source Code Pro), with known gaps
  listed in a test (◆ not in SF Mono, ✓ not in Hack, ✗ not in Fira Code,
  Hack or Source Code Pro) and fallbacks known to fit the cell (braille
  spinner, emoji). A glyph missing from the
  font is drawn from a fallback font and can overlap its neighbour. The
  `nerd` set uses Nerd Font glyphs for every icon, each followed by a
  space, since non-Mono Nerd Fonts draw them up to two cells wide.
  `[ui.icon_overrides]` replaces single icons on top of either set, for
  fonts with better glyphs (e.g. ★); unknown names warn.
* **Changes are listed by section, as magit has them:** `untracked`,
  `unstaged`, `staged`, in that order, each headed by its own line at the
  label column, its files below with that side's one
  letter (an untracked file is just its path). A file with changes on both
  sides is under both, and Tab on either line shows that side's diff only.
  The section says which side a key means: `s` under untracked or
  unstaged, `u` under staged, `K` under untracked or unstaged; elsewhere
  the status line says what to press instead. On a section's own line the
  keys take every file in it, and Tab folds it to that line
  (`App::folded_sections`). Titles stay short and lowercase, like the
  other labels. `argus status --details` prints the same. A blank line
  follows an open diff when anything comes after it (another file, a
  section; under a commit's file too): it sets the rest apart from the
  diff's noise, so there are none until a diff is open.
* **Tab folds what the line belongs to**, and the whole repo only where
  nothing smaller applies. A heading folds its group to itself
  (`DetailLine::fold`: branches, stashes, each section of changes, each
  commit's files; all open to begin with, `App::folded`). A line that
  something was unfolded to show knows what (`DetailLine::parent`: a
  commit's message, a diff under a commit's file) and folds it again,
  the cursor going to its line. What's unfolded is remembered by place
  as well as content (`DetailLine::site`: `issue unpushed`, `branch
  feat`, `stash 0`, inherited by what a line unfolds into), because the
  same commits show under an issue and under their branch: each copy
  folds by itself, and the cursor's anchor includes the place, so it
  isn't taken to the other copy. The blank line after a diff is the
  diff's: Tab there folds it. Diff lines are drawn by one function
  (`details::diff_line`) wherever they appear. When the
  line under the cursor goes (its file staged, its section emptied), the
  cursor moves on as magit's point does: to the next file of that
  section, else the one before; with the section gone, to the next
  section's line, else the one before; the repo only when no changes are
  left. It doesn't follow the file to its new section, so `s s s` works
  down a list.
* **Results show within a frame.** Nothing wakes the loop when a result
  arrives, so while background work is out it looks every 10 ms
  (`wait_for_key`); idle, every 250 ms as before, writing nothing.
  Statuses that arrive together are applied together
  (`Workspace::update_statuses`, `App::on_statuses`): a refresh of every
  repo is one pass over the workspace and one rebuild, not one each.
  Answers their commits alone decide are worked out once and remembered
  (`remember`): whether a branch is absorbed (squash-merged), a tip's
  commits on no remote (or no ref), and one commit's that another lacks
  (a branch ahead of and behind its upstream, merged or not), so a repo
  with many stale branches no longer pays for each at every status (an
  Emacs clone with 100 old branches: 11s the first run, 74ms the next). A repo's answers
  are those its last status asked for, so they never outgrow its
  branches and need no cap: a branch moved or gone, or a remote branch
  or the default branch moved, leaves its old answers behind. The CLI
  and TUI keep them in a file for each repo too (`$XDG_CACHE_HOME/argus/
  repos/`, named for the repo's path, which its first line says; then a
  line an answer, `absorbed <tip> <default tip> <1|0>`, `unpushed
  <tip> <others> <n>` or `between <commit> <other> <n>`, where `<others>` is the set of tips counted
  against as one id, the same in every run), read when the repo is
  first statused and written, whole and atomically, only when a status
  asks for other answers than it holds. Nothing is loaded at start, so
  hundreds of repos cost nothing until each is statused, and a run over
  some repos leaves the others' files alone. A merge that couldn't be
  tried isn't kept. The absorbed answer could differ under other merge
  settings (`merge.renames`); it's kept as the first run found it.
  The TUI's statuses check only HEAD's branch, the default branch and
  the newest `BRANCHES_FIRST` (10) others, by tip commit date
  (`Workspace::check_branches_later`, `StatusOptions::branches_first`);
  the rest are listed `unchecked`, counted by no issue and offered by no
  fix, until `Effect::CheckBranches` checks them all after the rows show
  (`status::branches_of`) and `Workspace::update_branches` puts them in
  place, unless the branches moved (or HEAD did) since: the newer
  status asks for its own. A status leaving some unchecked keeps the
  answers it didn't ask for, for that check.
  A repo being refreshed keeps what it showed until its refresh is in:
  its row shows the spinner from when its status or its branch check is
  asked for until both are in (`App::awaiting`, counted, so a second
  refresh asked for meanwhile is waited for too). What comes first, the
  status, is shown at once; its branches left for the check keep what
  their last check said, `carried`, moved since or not, until the check
  replaces it (`BranchInfo::carry_from`, in `Entry::set_status`): what's
  unchecked is due a check, what's unanswered is unknown, and only
  unknown counts for nothing. A branch never checked shows only its
  name meanwhile. Before, an issue a branch raised (unpushed) went at
  every refresh until the check came back, and with it the repo's row in
  the list of those needing attention. The CLI checks every branch at
  once. Forge requests from the TUI go through a gate as wide as
  `concurrency.network`.
* **A question from the background waits its turn.** A forge's answer or
  a job's end may have something to ask (a renamed repo's remote, an
  edited patch that didn't apply). It's asked at once only when nothing
  else is being asked, typed or chosen; otherwise it waits
  (`App::ask_when_free`) and never replaces what the user is in. An
  answer for a repo that's busy isn't dropped either: pointing a remote
  at its new name waits for the pull that found the rename
  (`App::queued`).
* **Text from outside is shown as text.** File names, commit subjects,
  stash messages, a forge's titles and git's own output can carry escape
  sequences. The TUI's cells drop control characters (ratatui). The CLI
  prints through `text::terminal_safe`, which keeps the colours and links
  argus writes and replaces everything else (its `println!` is shadowed,
  so a new print can't forget). A link, in the CLI or written over the
  TUI's frame, is only ever a plain web address around text without
  control characters; a forge's address that isn't one is dropped, and
  only a web address is handed to the opener. Clones land in one plainly
  named folder inside the track's, whatever a forge calls the repo; the
  patch being edited is a new file of the user's own (`create_new`,
  0600).
* **Discard is the unstaged side only.** `K` puts the work tree back as
  the index has it and deletes untracked files; what's staged is never
  touched (unstage it first), whether the file is discarded by its line,
  by its section's or as a marked file. It used to return a file to HEAD,
  which under the `unstaged` section silently took a file's staged
  changes too. The question says what will go (unstaged changes, how
  many untracked files deleted). A conflicted file still goes back to
  HEAD. Paths are given to git as `:(literal)` pathspecs, so a file
  named `*.bak` or `notes[1].txt` is that file and no other.
* **The gitignore fix never replaces a file it couldn't read** (only a
  missing one starts empty), doesn't write through a `.gitignore` in the
  work tree that is a symbolic link, and refuses a name with a line
  break, which no rule can express.
* **Every issue has an icon in the row.** A repo is never listed as
  needing attention without its row saying why. `badges::issue_icon`
  names the icon of each kind of issue with no wildcard, so adding an
  issue means choosing its icon, and a test checks every kind has one in
  every set and no two share one. Where the status already shows the fact
  (counts of changes, ahead and behind, stashes, where HEAD is) that
  badge is the icon; the rest come from the issues still counted, so an
  ignored or snoozed one drops out: `off_default` (not on the default
  branch, beside the branch name's colour), `finished_worktree` and
  `stale_worktrees` among them.
* **Detached on a tag** shows the tag (annotated first, then highest
  version by numeric comparison, `+N` for the rest). Tags on HEAD are
  found from packed refs' peeled ids, so this costs no object reads
  except for loose annotated tags.
* **`argus demo`** builds sample repos in every state (a test checks the
  list against every issue, kind and flag) in a temp dir, with git
  isolated from the user's config, and opens the TUI with the user's
  theme and icons. `v t` / `v i` cycle theme and icons, saved in the main config file
  (`configfile::set_ui`: it applies last, so it wins over files it
  extends); the demo's config is its own, thrown away with it.
  `--glyphs` prints a test strip instead (no terminal needed): whether a
  fallback glyph overlaps depends on the terminal and OS, so it has to be
  seen, not computed from font tables.
* Two input styles at once:
  * arrows/Enter plus menus you can navigate with the cursor;
  * transient-style prefix keys: `f` fix, `F` pull, `t` tag, `o` open, `?` help.
    One more key executes. `C-g`/Esc cancels.
  * emacs (`C-n C-p C-v M-v M-< M->`, `C-s` search) and vi (`j k g G /`) motions.
  * Menus of choices have only item keys. Menus that list things (the
    commits to reset to) also move with `n p j k`, so their items are
    keyed from `menu::LIST_KEYS`, which leaves those out (and `q`): every
    future list must use it, or a key meant to move would pick an item.
    A key for an item scrolled out of sight only scrolls to it.
* `!` drops to `$SHELL` (or `tools.shell`) in the repo (TUI suspended), as a
  login shell, as terminals start one: `argv[0]` is `-bash` (for
  `/opt/homebrew/bin/bash`), so it reads `~/.bash_profile`, `~/.zprofile`…
  Without that it was an interactive non-login shell, reading only
  `~/.bashrc`, and set-ups living in the profile looked broken. `o g` opens the
  configured git UI (lazygit/`emacsclient -e (magit-status)`). An embedded pty
  pane (tui-term) is planned.

## 7. Testing

Real repositories in temp dirs, built with `git` (fixture builder), with local
bare "remotes" for network operations. That gives no mocks for git
semantics and makes tests deterministic. Each detector has a positive and
inverse test (e.g. "clean repo reports no attention"). Corner cases include
unborn HEAD, detached HEAD, no remote, upstream gone, worktrees, submodules,
nested repos, bare repos and symlink loops. The forge uses a fake `Forge` impl
plus JSON fixture parsing tests. The TUI state machine is unit-tested, and
rendering is snapshot-tested via `TestBackend`.

* **Properties** (proptest): refining never changes a line's text; random
  key sequences keep the TUI's cursor on a row and always lead back to
  normal mode; `extend_` appends; version order is a total order; URL and
  duration parsing never panic. The discovery optimizations are checked
  against the plain walk on random trees.
* **Mutation testing**: while developing, targeted mutations of each new
  condition (the ways it could plausibly be wrong) must each fail a test;
  survivors become tests, or show code to delete. cargo-mutants adds
  breadth with generic mutations (`--in-diff` for changes).
* **Coverage** (cargo-llvm-cov, region and line): about 93% overall.
  Effects are carried out by `Runtime`, separate from the terminal loop,
  so tests drive it (`settle` waits for background work): saving tags
  and state and reporting failures, scans, refreshes, jobs, fixes, a pull
  and clone against a fake forge cloning for real, the URL opener (configurable, a
  recording script in tests), and running suspended programs. What's left
  uncovered in `argus-tui/src/lib.rs` is the terminal loop itself. Branch
  coverage needs a nightly toolchain.
* **Benchmarks** (criterion, `benches/`): discovery variants including
  `-L` and its optimizations, status and scanning, a large file's diff,
  config extending other files, rule matching, word refinement, rebuilding and
  drawing the TUI. For before/after comparisons with baselines; timing
  isn't gated, as laptop noise makes that unreliable.

## 8. Decisions made during the build

* **Permanently destructive operations ask first** (project rule). TUI:
  `Mode::Confirm`, a `y/n` in the status line; any key but `y` cancels.
  CLI: a `[y/N]` prompt when stdin and stderr are terminals; `-y`/`--yes`
  proceeds; otherwise the command refuses before changing anything. Each
  such operation is tested declined, refused and confirmed. Recoverable
  operations (stash, commit, switch, fast-forward, pull, push) don't ask.
  Clearing tags asks when more than one repo has entries of its own in
  the tags' `repos` lists (pull and ignore among them); snoozes and "new" flags don't count. `root remove` doesn't ask.

* **Absorbed: merged by content.** A forge's squash- or rebase-merge
  leaves the branch's commits out of the default branch's history, so
  ancestry (`merged`) says no. `absorbed` asks instead whether merging the
  branch into the default branch's tip would change nothing: gix's
  `merge_commits` on a clone of the repo handle with object memory, so
  status writes nothing; the result tree must equal the default tip's.
  Unlike comparing patches (`git cherry`, or the squash-commit trick), it
  holds when the default branch changed nearby lines before the squash.
  It says no on a conflict (the default branch changed the same lines
  again: can't tell), when the change was reverted (merging would bring it
  back), and for a branch with no net change since its merge base (empty
  commits, a change and its revert: nothing absorbed those commits).
  `landed()` is merged or absorbed, used where merged was: switch-default,
  delete-branches, finished worktrees. When the default tip is a remote's,
  an absorbed branch's `unpushed` is 0, so it raises no unpushed, gone-
  upstream or no-upstream issue and no publish fix. Only unmerged
  branches get the trial merge (in process, no git spawned), remembered
  for its two commits (see "Results show within a frame"). Pull requests weren't needed for this: a PR's head rarely
  equals a local tip once the branch was updated on the forge, which is
  the same case a content check handles.
* **Absorbed stops at the check against the tip, by decision.** It
  misses a merged branch once the default branch changes the same (or
  touching) lines again, so a branch can come back as unmerged. Measured
  on a synthetic repo (20,000 commits, 100 stale squash-merged branches,
  densely overlapping): status 0.26 s before the check, 0.47 s with it
  (1.8 ms a branch, every run), 67 of 100 recognised. A search through
  history (the trial merge at each commit that changed the branch's
  files, from where it split off) recognised 99, for 0.75 s more; a walk
  comparing file ids only, 73. But the search has to be remembered to be
  affordable (a cache keyed by commit ids), reruns whenever a long-lived
  branch moves, needs the branches to search named for a dev/main setup
  (every remote branch is too many where they aren't deleted), and still
  misses a branch that isn't what was merged. Too much machinery for a
  tidying hint: instead `b x` offers only what's certain, and `b k`
  deletes any branch by hand, saying what's known and what isn't.
* **`b k` deletes the branch under the cursor** (details lines carry
  their branch): `DeleteBranch` with `force_at`, as for an absorbed
  branch, whatever its state, since it was chosen by name. The question
  is built from status alone: merged, absorbed, `unpushed == 0` (naming
  the upstream when that's what holds the commits), a count on no
  remote, or no remote at all. Never the branch that's checked out.
* **"Unpushed" means "on no remote-tracking ref"**, not "ahead of upstream".
  On real data, a fork branch that tracked `upstream/master` but was pushed
  to `origin/<branch>` was flagged as unpushed. Worse, a `push` fix was
  offered that would have pushed to the upstream owner's repo. `push` now
  requires a same-named upstream. `↑n` still shows git's ahead count.
  Being merged into the default branch doesn't make work pushed: when the
  remote has no default branch yet (just added, say), that's the local one,
  and everything merged into it was counted as safe, the default branch
  itself included. `switch-default` still accepts locally merged work, since
  switching to the branch that holds it hides nothing. Without a remote,
  other branches aren't flagged as unpushed: `no remote` says it once.
* **Untracked collapsing is done by argus.** gix's collapsed directory walk
  reported a directory holding only ignored files and empty directories as
  untracked (seen in an Xcode project). We ask gix for individual files and
  collapse to the outermost directory with no tracked content, matching
  `git status`.
* **Linked worktrees don't repeat branch issues** (branches are shared; the
  main checkout reports them). **Submodules don't report detached HEAD**:
  being detached at the pinned commit is normal, and drift shows as a
  modification in the parent.
* **A submodule's entry in its parent says which change it is**, as `git
  status --short` does: `M` (at another commit than recorded: the parent
  commits it) or ` m` / ` ?` (changes inside: the submodule's own row fixes
  them). In the workspace, ` m` and ` ?` come from the submodule's own
  status, which it reads anyway for the submodule's row: the parent's
  asks gix only whether each submodule is at another commit (`Given {
  ignore: Dirty }`, leaving out those configured to ignore all), keeps
  its changes as read, and after every update has the submodules'
  added (`show_submodule_content`, deepest first), as far as each one's
  `submodule.<name>.ignore` lets them show. So a submodule's work tree
  is read once, not again for each repo it's in (a parent of five
  5,000-file submodules: 17ms to 1ms); a test compares the result with
  a status that looks inside, in each state. Alone (`status()`), a
  status still looks inside: gix's walk stops at a submodule's first
  change, which may be an untracked file while tracked ones changed
  too, so ` ?` is confirmed by asking again for tracked changes alone
  (no second look for untracked files). Fixes are planned from that, so the preview and the auto-fix agree;
  git's stash takes neither. A submodule whose folder is gone shows as
  ` D` and is still a submodule (the index entry's mode says so), listed
  in `missing_submodules`: `submodule-update` puts it back, never blocked.
  An empty folder is one not checked out, which isn't missing.
* **A status lists the submodules from `.gitmodules` itself.** Where git
  and gix read it (the work tree's, not through a symbolic link, else the
  index's, else HEAD's), argus reads gix's parse of it event by event
  for each submodule's name, `path` and `ignore`, with the parent's
  trusted config over `ignore`, rather than through gix's
  `submodules()`, which builds a config file of it first: ten times as
  long, most of a 25,000-submodule parent's `submodules` step (TODO.md).
  A test compares the two on awkward input (quoting, continued lines,
  any case, keys without values, repeated sections). Rarer paths
  (moved submodules, operations) still use `submodules()`.
* **Nested repos are entries only once unfolded.** A repo nested untracked
  in a work tree unfolds, under its line there, into its own details, whose
  actions run in it: it's a workspace entry marked `nested`, left out of
  the list and of everything done to all repos. Stash and commit leave
  nested repos out (git's stash skips them; `add --all` would embed them).
* **Detached HEAD commits held by no ref** (garbage-collection risk) are
  their own high-severity issue.
* **Shell/git-UI hand-off suspends the TUI**, as lazygit does. An embedded pty
  pane (portable-pty + tui-term) is the next step for "contained within the TUI".

* **One fix per auto-fix action.** No chaining (push *then* switch is two
  actions); the user can snooze or tolerate in between. A future
  "auto-fix all" may chain. Defaults: `push` (fast-forward, to the
  branch's own name only), `push-branches` (the same for other branches,
  existing remote branches only), `switch-default`, `reattach` and
  `fast-forward` (branches not checked out, by `git fetch . up:branch`:
  never the work tree, never anything but a fast-forward, no network).
* **The order of `[fix] auto` (or `-k`) is the priority.** Each action
  applies the first listed kind the repo needs; unlisted kinds rank after,
  in `FixKind::ALL` order: clean up uncommitted work (stash, commit), share
  commits (push, publish), leave the branch (switch-default), then catch
  up (pull, fast-forward) on the branch you end up on. "Behind" comes from
  the remote-tracking refs as of the last fetch: status never fetches
  (`f`/`F` in the TUI, `argus pull` or cron do).
* **Shell completion** uses clap_complete's dynamic engine (the
  `unstable-dynamic` feature): the shell code asks `argus` for candidates
  (`COMPLETE=<shell> argus -- <words>`), so repo patterns complete with
  names from discovery plus each repo's remote, no status (~10 ms on
  `~/dev`). The interface between shell code and binary may change
  between versions, hence sourcing it fresh at shell startup.
* **Pulls are made safe rather than avoided.**
  * A diverged branch gets a conflict prediction (`merge-tree`, above) and
    a check of `pull.rebase`/`branch.<b>.rebase`/`pull.ff`: without them
    git refuses to reconcile, and `pull.ff = only` always refuses. The
    pull fix is shown but *blocked* (never chosen) when it would conflict
    or be refused, or when tracked files are dirty (autostash's re-apply can
    itself conflict).
  * `argus pull` fetches instead of pulling such repos, and repos mid-operation.
  * `Op::Pull` refuses to start during an operation in progress, and
    aborts (`git merge|rebase --abort`) a pull that stops with conflicts,
    which also restores any autostash: an automatic pull completes or
    leaves the repo as it found it.
  * A merge commit never waits for an editor: git only edits when on a
    terminal, which argus never gives it, and `GIT_MERGE_AUTOEDIT=no` is
    set as well.
  * A clean trial merge doesn't guarantee a clean rebase; the abort covers
    that case.
  * The prediction also says whether git would merge or rebase
    (`branch.<b>.rebase` over `pull.rebase`; `merges` and `interactive`
    count as rebase; `pull.ff` alone merges), so previews count the merge
    commit a merging pull adds: the push that follows has one more commit.
    A rebase is assumed to keep every commit (one already upstream would
    be dropped; not predicted).
* **Previews separate the chain from the alternatives.** `fix::simulate`
  predicts the status after a fix (pure, no git), and `fix::chain`
  repeats choose+simulate to give what successive auto-fix actions would
  do. Tests compare each predicted chain with repeatedly applying fixes to
  a real repo. `fix --dry-run` and the TUI details show the next fix, the
  rest of the chain (`then`), and other fixes available now
  (`alternative`, with a `-k` hint). If chaining in one action ever
  arrives, the same chain is what it would apply.

* **No `init`.** Without configured roots the current directory is
  scanned (with a hint), and so is the outermost repo it's in: found
  upwards as git finds it (ceilings, filesystem boundary), then through
  each repo recording it as a gitlink. Walking only down from a subfolder
  would leave out the repo you're in. The current directory stays a root
  so nothing found below it today is lost (a home folder that's a repo
  would otherwise replace every clone under `~/dev`). The config file is created on first run as a
  fully commented example generated from the code: the JSON schema
  (schemars) supplies doc comments, `Default` values and `example`
  annotations, so the documentation can't drift from the code. Roots
  are managed with `argus root add|remove|list` (toml_edit, so comments are kept).
* **`max_depth` is reported**, not silent: a scan names a directory it
  didn't enter. `max_depth = 0` means no limit (0 as "the root only" had no
  use: the walk stops at a repo anyway).
* **So are folders walked for nothing**: each folder listed is noted,
  and after the walk every ancestor of a repo found (by the path walked,
  so through a link too) counts as holding one. The topmost of a chain
  that holds none is named when 1000 folders or more were walked in it
  (`BARREN_AT`): a count, not a time, so the same each run. Sorted by
  component, a folder's own follow it, so each count is one slice.
* **`one_file_system` (`-x`) is off by default and not reported.** Each
  root's own filesystem is the boundary (as `find -xdev`), for
  directories and link targets alike. It costs an `lstat` per
  subdirectory, only when on. Unlike `max_depth`'s cut-off, skipping a
  mount is the point of turning it on, so nothing is warned about. Unix
  only (std has no stable volume id on Windows). Tested on macOS with a
  disk image attached as an ordinary user; Linux would need a user
  namespace to mount, so it has no test yet.
* **Automatic network concurrency** (`concurrency.network = 0`, the default): git's
  `fetch.parallel` when set above 0 (git's own 0 also means "pick a
  default"), else the CPU count capped at 8. The work is network-bound,
  and OpenSSH allows 10 sessions per multiplexed connection by default,
  so more CPUs don't mean more useful parallelism.
* **Discovery syscalls:** per directory, one `lstat` of `.git` (settles
  the common case, a work tree) and otherwise one listing, which also
  serves bare-repo detection (`HEAD`, `objects/`, `refs/`) and yields the
  subdirectories with their types (no per-entry stat).
* **Hidden directories are skipped** (`skip_hidden = true`): in a home
  directory they're mostly caches, so this avoids a long exclude list.
  Roots are always scanned, so a dot directory can be added as a root.
* **`exclude_paths`** (directories never scanned; was `skip`): one list, gitignore-style: no `/` means a directory name at
  any depth, a leading `/` or `~` a full path, any other `/` a path below
  each root. Checked on each subdirectory from the listing (no extra
  syscalls); roots are always scanned, like hidden directories.
* **`exclude_paths` and symlinks.** Rule: a directory is skipped if any spelling of
  it matches, wherever it's reached. A path pattern's literal part (all
  of it, or up to the directory before the first glob) is resolved once,
  following every link. Walks start from real roots, so without `-L`
  every walked path is real and that's the whole story. With `-L`, a
  directory below k followed links has k + 1 spellings (as walked, then
  with each link resolved in turn; the last is real), built from the
  chain of links the walk already keeps for cycle detection, so no extra
  syscalls; a link also matches by its target's path and name. A
  wildcard spanning a link can match only one route's spelling, so the
  real paths of skipped directories are recorded and repos inside them
  dropped after the walk, unless a root is at or inside that directory.
  Not covered: symlinks the walk doesn't follow (without `-L` those
  directories aren't scanned anyway).
* **`-L` performance.** Two optimizations, each switchable (`Tuning`) and
  checked against the plain walk on random trees:
  * Found repos' real paths come from the link chain, not a
    `canonicalize` each. Exact: roots and link targets are canonical, and
    the walk enters nothing else that could be a link.
  * A link isn't followed when the walk without links reaches its target
    anyway and decides everything below it the same way: the target is
    under a root, at the same depth or shallower; every directory on the
    way is listed by its parent and isn't hidden, `.git`, skipped or a
    repo (which stops the walk); no path pattern could match below any
    spelling of the link (its literal part is checked against them); and
    the link is above `max_depth` (at the limit it still counts towards
    truncation). Same repos; a repo reachable only through further links
    below such a target may be spelled by another of its paths, and
    truncation reports through the link are dropped.
  On a synthetic tree (15,789 directories, 2,000 repos, 91 links: aliases,
  chains, loops) with name skips, `-L` went from 161 ms to 40 ms, against
  35 ms without `-L` (`cargo run --release -p argus-git-core --example
  discover`).
* **Symlinks** are not followed unless asked (`-L`, `follow_symlinks`).
  When followed, cycles are cut by remembering the real directory at each
  link taken on the way down; a link whose target contains one of them
  would walk in a circle. A repo reached by several paths is listed once,
  by its real path if that was walked, else the first path in sort order.
* **`argus status` lists only repos needing attention**; `--all` adds clean
  ones, `--hidden` ignored/snoozed ones, and the footer counts what was
  left out. `--json` uses the same filter. The TUI starts the same way
  (`[ui] attention_only = true`); the header says how many repos there are
  in all and that `a` shows them.
* **`sync` is now `pull`** (command, `pull` list and `[[track]] pull`,
  `mark --pull` as it was then, `argus tag pull` now; the `pull` icon): it pulls, and clones new repos of
  tracked owners, but never pushes, which "sync" suggested. Cloning stays
  part of it (`--no-clone` to skip), so one command serves cron. Old names
  are errors, except the state file's `last_sync`, read as `last_pull`.
* **`fix --fetch`** fetches only the selected repos (once per family, as
  worktrees share refs), then refreshes their status before planning.
  Fetch failures are reported and planning continues with what is known.
* **Orphans** (clones of a tracked owner's repos that its listing no
  longer has) say what became of them: `Forge::whereabouts` asks the
  forge about each (GitHub: the repo's own API page, which redirects a
  renamed or transferred repo to what it is now; 404 is gone, or out of
  the token's reach). Renamed: `pull::follow_renames` plans `git remote
  set-url` with the old URL's form, run only when asked (`argus pull
  --yes`, or yes at the terminal or in the TUI): it isn't destructive,
  but it's the forge's word changing a clone's config. Gone: nothing is
  ever done to the clone, which may be the only copy left; the report
  says how to hide it. No archive folder, no deleting. The knowledge
  lasts as long as the pull that asked: status never fetches, and
  nothing about it is kept in state, so an orphan isn't an issue on its
  row.
* **`fix --auto`** applies fixes to a repo one after another instead of
  one per run. It doesn't follow the predicted chain: after each fix the
  repo's status is read again and the next fix chosen from that, so a
  surprise ends the run instead of compounding. It stops when nothing
  applies, when a fix fails, or when a fix would repeat (`fix::repeats`,
  the guard the prediction uses too). In the TUI a status that still
  wants the fix just applied is most likely one read before the fix
  finished and delivered after: it's read once more before being taken as
  no progress. Kinds that ask first are never part
  of it. One fix per run stays the default: seeing the first result
  before the second step was the point of it.
  In the TUI the Fix menu has both: `x`/`a` "fix once" (selected / all
  shown) and `X`/`A` "fix auto"; abort moved from `A` to `k` (as `b k`
  kills a branch). There the next fix starts when the repo's refreshed
  status arrives after a fix that worked (`App::chains`), never while one
  is still running.
* **Forge information** (pull requests, open issues) is for showing,
  never for deciding: what's merged is worked out locally (ancestry, then
  the trial merge), because a pull request's head needn't be the local
  branch's tip. It's asked for lazily: when a repo's details open in the
  TUI (`Effect::Forge`, answered by `Msg::Forge`; the screen never
  waits), and on the command line only by `status --forge`, then and
  there, so nothing stale is ever shown and plain `status` stays offline.
  `Forge::info` is one GraphQL query per repo: the two counts, and for
  each local branch but the default (20 at most, the current one first)
  the newest pull requests with that head name, here and in the repo a
  fork came from. Others' forks can have a branch of the same name, so
  only pull requests from this repo's owner count; an open one wins over
  a newer closed one. "This repo's owner" includes the owners of the
  clone's other remotes on the host (`forge::head_owners`, from
  `RepoStatus::other_remotes`): cloned from upstream with a fork added as
  a second remote, the pull requests are the fork owner's. A fork's
  counts are mostly zero, so the `forge` line gives its parent's, named
  (`mjs/imapclient: 54 open issues, …`), and the fork's own after them
  only when it has any. GraphQL needs a token: without one the line says
  so. The TUI asks again when the branches change or on `g`, keeping the
  old answer on screen meanwhile, and drops an answer to a question it
  has since replaced. `ARGUS_GITHUB_API` points the client elsewhere, for
  the end-to-end tests (a stand-in server on a local port), in debug
  builds only: a release build ignores it, as it says where the token
  goes. The token is sent only to the forge's own API: a next page or a
  moved repo's address that an answer names is followed only on that
  host. github.com's variables aren't used for another host. The forge's
  names, counts and pull requests are terminal hyperlinks (OSC 8): a
  detail line says which of its parts link where (`DetailLine::links`).
  The CLI wraps them when writing to a terminal. ratatui has no notion of
  links (an escape sequence in a cell breaks its width arithmetic), so
  the TUI draws the frame as ever and then writes each link over its own
  text, same place and style (`ui::write_links`): the frame's cells are
  unchanged, so the next draw still diffs against what's really there.
  Nothing is linked under a menu, nor a link cut short by the width.
* **`status --details`** prints the TUI's details lines under each row:
  the same builder (`details::details`), told who reads them (`Hints`).
  For the CLI a fix names its command (`argus fix -k stash`), or the TUI
  keys when it needs input the CLI can't take (commit, gitignore, branch,
  add-remote); the auto-fix names none, being what plain `argus fix`
  runs. Nothing searches further back for a tag after the CLI prints, so
  where the TUI says it's searching, the CLI says where the bounded walk
  stopped (`no tag in the last 1000 commits`). Text only: `--json`
  already has the fields.

* **Steps for `-v` are `tracing` spans** (`argus_core::trace`), so a
  step holds the steps taken in it, across rayon's threads too (carried
  with `trace::within`): a scan holds each repo's status, a status its
  parts (`open`, `branches`, `files`, …), `branches` a step per branch,
  that its checks (`upstream`, `merged`, `absorbed`, `unpushed`, saying
  how it was counted), `files` what it read: files whose details on
  disk differ from the index's are read again, and those unchanged after
  all are counted, as argus never writes the index and they're read at
  every status until git does; so are entries as new as the index, which
  it can't vouch for, and the folders and entries walked for untracked
  files. A layer of ours turns them into `Step`s for one
  global, replaceable sink; nothing else in argus touches `tracing`, and
  other crates' spans are never made. Off by default, and then no span
  is made and a step's text never built. The CLI asks for each step by
  itself as it ends, flat, a part named with what it's in (`status
  ~/dev/r: open`; a part is a step said by its kind, alone or followed
  by `: ` and more, as `unpushed: 0, remembered`); the TUI for each outermost one whole, as a message
  of its history. Rows rebuilt and frames drawn are said only when they
  took a frame (16ms) or more, as they happen on most keys. `tracing`
  over our own module: it carries a span into another thread, and a
  file for Perfetto or `tokio-console` is a layer away if ever wanted.
* **Commits on no remote, or on no ref, are counted without walking
  every remote branch when that can be helped** (`reach`): a walk hiding
  hundreds of tips costs all their histories down to the tip's, slow
  even when the answer is 0 (60ms in a repo with 259 remote branches).
  Exact in each step: a branch level with an upstream that's a remote
  branch, or merged into the remote's default branch, has 0; an answer
  is remembered per tip and set of others, between runs too (see
  "Results show within a frame"); the likely tips are hidden
  first, and if that leaves nothing, nothing; otherwise generation
  numbers from git's commit-graph rule out tips that can't contain
  what's left (a tip reaching a commit has a generation at least its,
  and one the graph has reaches nothing it lacks, the graph being
  closed under parents). No commit-graph, or a shallow clone: every tip
  is hidden, as before. The details' lists of commits on no remote and
  on no branch hide only the tips that could hold them
  (`reach::hiding`), giving up past 2000 commits, where a walk that
  stops at the list's end is cheaper. A property test checks the count against
  `git rev-list --count` on random histories.
* **Git's installation config is remembered between runs** (`installation`):
  only git knows where it is (Homebrew's `/opt/homebrew/etc/gitconfig`,
  Apple's under the developer tools), and asking runs `git`, which every
  repo opened meanwhile waited for: 83ms of a 181ms cold scan. Now repos
  open with the answer kept beside the state file while git is asked
  again alongside; the scan waits for git at its end, and if it names
  another file (another git first on `PATH`, `xcode-select`, an
  upgrade), the answer is kept and the statuses read again with it
  (kept repos opened afresh) before anything's shown. No key such as the
  binary's path and size can tell: `/usr/bin/git` on macOS is a shim
  choosing a git, and wrappers choose too. The first run asks as before.
* **The message history** (`v m`) keeps what the status line said (the
  same message running twice is kept once), each job's outcome, and
  steps: a status line message is easily overwritten by the next. It's
  a tree of messages, as magit's sections: a job holds its output, a
  step what it took, folded. `s` sorts every timed step by time (`o`: by own time), which,
  as in htop, isn't a tree (a step's place among the slowest says more
  than its place in the scan), then totals them by kind; no threshold,
  as sorted the quick ones are at the bottom. A step that took steps says
  how its time divides: `30ms  scan (own 3ms, sub-steps 27ms
  overlapping, 45ms summed)`. Its own is when none of them ran; theirs,
  when any did (the union of their spans, clipped to its, overlapping
  ones counted once), so the two add up to its time; and theirs summed,
  more than that where they ran side by side. Sorted by own time, that
  leads instead, its total in its place: `3ms  scan (total 30ms, …)`.
  An outermost step that took steps (a scan, `startup`, a refresh)
  also says the process's CPU time over it, all threads', and how many
  cores that kept busy: `scan: 520 repos (…; CPU 31.2s, 6.3 cores
  busy)`, for whether a run waited or worked. Only there: within one,
  others run beside it, so the process's time isn't its own, and a
  thread's own time would miss what it handed to others (gix checks a
  repo's files on threads of its own). In the TUI, top-level steps can
  overlap (indexes refreshed during a scan): each one's counts the
  other's. Read with `clock_gettime` through rustix (already in the
  tree), without `unsafe`. A
  step's total alone mixes its own time with how its steps overlapped:
  10s of its own and steps fully side by side looks like little overlap.
  Totals by kind add each kind's own and sub-step time too, so a
  status's parts aren't counted twice when looking for where time goes.
  Nothing says contention: a step's time includes waiting on threads
  and the disk, so a slow step in a scan beside others against the same
  one in a refresh by itself is the comparison for that. `/` searches, showing
  what leads to a match and all under one. The cursor's a line number,
  past the last meaning "the newest, following"; as the oldest 500
  messages are dropped at the cap, it and what's unfolded move with
  them.
- **The default branch can be changed on the forge** (`b D`, `argus
  forge default`): the first thing argus writes to GitHub rather than
  reads. Three ways (`forge::DefaultChange`): another branch the remote
  has (`PATCH /repos/{o}/{r}` `default_branch`), renamed (`POST
  …/branches/{b}/rename`, which moves open pull requests and protection;
  first a `GET` checks the default is still the one asked about, as a
  clone's idea of it may be old), or created at the default's commit
  (`POST …/git/refs`, then the `PATCH`). Always asked first, never a fix:
  it's shared by everyone's clones. GitHub wants admin rights on the repo:
  a 403 says so, a 404 says the token may lack them. Done, the repo is
  fetched, which follows the new default (below), so `switch-default` /
  `rename-to-default` take over locally; local branches never move.
- **A fetch keeps the default branch the remote's; what it no longer has
  is asked beside it** (`remotes`). A clone's idea of the default branch
  (`refs/remotes/<remote>/HEAD`) is set at clone and a plain fetch leaves
  it, so a default renamed on the forge would go on being judged by the
  old name. argus's fetches and pulls pass `-c
  remote.<name>.followRemoteHEAD=always` (git 2.48+; older ignore it) for
  each remote you haven't set it for, unless `fetch.followRemoteHEAD` is
  set: the idea of the default changes on its own, local branches never.
  Which branches the remote no longer has, a fetch doesn't say (unless it
  prunes, which is your config's to decide): `git remote prune --dry-run
  <remote>` (only refs, no objects) runs on a thread beside the fetch, for
  the remote `git fetch` fetches, skipped when `fetch.prune` or
  `remote.<name>.prune` is on. Both go in `<common git dir>/argus/remotes`
  (`stale <ref>`, `moved <remote> <from> <to>` lines; removed when empty):
  status reads it as part of the scan, so the CLI and TUI see the same,
  across restarts, and only shows what still holds (refs still there; a
  move while the default is still where it moved to). The next fetch that
  asks replaces a remote's `stale` lines; a `moved` line stays until
  another move. Written only by argus's own fetches: one by hand neither
  asks nor records (a fetch with your `followRemoteHEAD` moving the HEAD
  isn't seen as a move, so no `rename-to-default` then).
* **The shell popup** (`shell.rs`). `!` opens the repo's shell in a
  terminal inside argus, over the list, rather than handing the terminal
  over: to look slick, and so a shell can be started ahead (below).
  * **The terminal is alacritty_terminal's** (pinned, `=0.26.0`; its
    source checked against its tag): its pty (`tty::new`: the shell
    started as a session of its own on it), its event loop (a thread a
    shell, reading the pty, answering the shell's queries), and its grid,
    which argus draws into the popup. vt100 was the alternative, with a
    simpler API, but Alacritty's is the emulator people use daily with
    vim, tmux and the rest. The pty's size is set by argus on a copy of
    its descriptor (`tcsetwinsize`), not by the event loop, whose
    resizing exits the process when it fails. `mkfifo` is run as a
    command: rustix has none on macOS, and argus has no unsafe code.
  * **App owns the popup** (`Mode::Shell`, `App::shells`, the shells
    open): keys in it go to the shell (`Effect::ShellKey`) but `C-]`, a
    prefix (tmux's way: it takes no other key from the shell): then `C-]`
    or `Esc` hides it, arrows resize it, Shift-arrows move it, `z`
    maximises it (`Place`, saved as `[ui] shell_popup_place`), anything
    else is the shell's. The run loop only carries out what App asks
    (`ShowShell`, `ShellKey`, `RestartShell`) and says when a shell ends
    (`Msg::ShellEnded`) or can't be started (`Msg::ShellFailed`: the
    terminal's handed over instead). Quitting with shells open asks
    first: it hangs up on them.
  * **The old way stays** (`o S`, `[ui] shell_popup = false`): the popup
    can't show images, pass a clipboard write (OSC 52) on, or take every
    key a terminal can send (the kitty keyboard protocol).
  * **bash is started ahead** (a spare, when argus starts; another when
    one's shown): `--rcfile` an argus file (`shell-rc.bash`) that runs
    the login files and waits on a FIFO for the directory to start in,
    so the prompt shows at once (a 300ms profile: 50ms to the prompt).
    argus holds the FIFO open, read and write, so the shell's open of it
    never blocks; dropping a spare removes the FIFO's path, then closes
    it: a shell that opened it reads nothing and exits, one that hadn't
    finds none and exits (bash 3.2 ignores SIGHUP blocked on a FIFO's
    open; closed first, a shell opening it after would wait for ever).
    Spares' folders (`argus-shell-<pid>-<n>` in the temp directory,
    0700, made new) are removed when their argus is gone, at startup:
    one killed leaves them, with copies of the history in them.
  * **Its history is as if it had started when shown.** bash reads its
    history after its startup files, so it would be read when shown,
    taking most of the wait with a large one (93ms for 500,000 entries).
    The startup file reads it while waiting, from a copy, leaving
    HISTFILE blank for bash's own read (nothing read, nothing written
    while blank). Shown, argus copies the file again and compares (in
    Rust: a fork of a shell holding a large history takes ~100ms) and
    sends a letter before the directory: `u` the same (nothing more to
    read: ~1ms), `n` only added to (just that read, `history -n` from
    argus's copy: ~20ms), `r` anything else (rewritten, trimmed: read
    whole, as bash would). `history -n` runs with histappend on, or bash
    counts the lines it reads as typed this session and writes them
    again on exit (`builtins/history.def` says so). Only from bash 4.4:
    before it, bash keeps its place in the file as the entries in
    memory rather than the lines read, so `-n` starts at the wrong line
    with timestamps, multi-line entries or a small HISTSIZE.
    `shell_history_tests.rs` runs 29 cases (other shells appending,
    trimming, rewriting or replacing the file meanwhile; ending with
    exit, a hangup, or the spare dropped while loading or waiting; both
    histappends, timestamps, PROMPT_COMMAND as a string or array) on
    each bash, with this file and with the same file without its history
    handling, and compares the history file and the list in memory byte
    for byte. `scripts/test-bash-versions.sh` builds bash 4.0 to 5.2 to
    run them on. A file trimmed by another shell (HISTFILESIZE reached)
    is read whole: reading only what's new would need argus to count
    entries as readline does (timestamps, multi-line entries), for ~20ms
    at 150,000 entries; not yet.

## 8a. Build and test setup

Measured locally (macOS, 10 cores, stable 1.99), compiling the workspace's
tests without running them:

* Full build 19 s, incremental after editing a core file 2.8 s. The
  parallel front end (nightly `-Zthreads=8`) gave nothing (19.4 s, 3.2 s):
  it speeds up big crates, and ours are small. Optimizing dependencies in
  dev builds (`opt-level = 2` for `"*"`) didn't speed the tests up.
* **macOS scans each newly linked binary the first time it runs**
  (XProtect, about 1 s per binary, queued). With ~25 test binaries that's
  30–36 s after every rebuild, by far the largest cost in the edit-test
  loop, and in every cargo-mutants mutant. Listing the terminal under
  System Settings → Privacy & Security → Developer Tools exempts what it
  starts (`spctl developer-mode enable-terminal` shows that pane).
  Integration tests are one binary per crate (`tests/it/`, a module per
  former file): 7 test binaries instead of 19, which took a rebuild after
  an edit from 44 s to 18 s with the scan still in place.
* Debug info is already split, unpacked (Cargo's default on macOS: no
  `dsymutil`). `debug = "line-tables-only"`: full build 17 s instead of
  21 s and 15% less disk, incremental unchanged (3.0 s); not worth losing
  variables in the debugger locally, worth it in CI.
* The linker is Apple's ld-prime; mold and wild only link Linux binaries.
* With binaries already scanned: `cargo test` 24.5 s, cargo-nextest
  20.5 s. The tests are CPU-bound (they spawn git), and the slowest ones
  (random discovery trees, building the demo repos, 7–9 s each) set the
  floor.
* Coverage (`cargo llvm-cov nextest`): 36 s, about 15 s more than a plain
  run.
* `cargo mutants --in-diff --test-tool nextest --jobs 4`: a typical change
  (14 mutants) took 4.6 min with the scan still applying, 3.5 min
  without it: about half fixed costs (the baseline, and each job's first
  build from scratch, competing), then 2–10 s build and 12–33 s test per
  mutant. `--baseline=skip` saves the baseline (~30 s) when the tests
  just passed; a full run (~1,700 mutants) is about 3 h.

**CI** (GitHub Actions, `.github/workflows/`). Different trade-offs from
local work: incremental off (`CARGO_INCREMENTAL=0`: its caches are large
and rarely reused), line tables only for debug info, dependencies cached
with `Swatinem/rust-cache`, and mold as the Linux linker.

* `ci.yml`, on every push to main and every PR: rustfmt, clippy and
  rustdoc with warnings as errors, and cargo-machete; the tests with
  nextest's `ci` profile (no fail-fast, two retries, JUnit uploaded) plus
  doctests, on Linux and macOS; a check on the MSRV (`rust-version`,
  1.100); cargo-deny; coverage with cargo-llvm-cov (summary on the run's
  page, lcov uploaded as an artifact and to Codecov for history); and `cargo mutants --in-diff` on what the push or
  PR changed, failing on a missed mutant. A push to main never cancels an
  earlier push's run (each has its own concurrency group): that job tests
  only its own push's diff, so a cancelled one leaves those changes
  untested for good. A PR's newer push still replaces its older run.
* `mutants.yml`, weekly and on demand: the full cargo-mutants run in 16
  shards on each of Linux and macOS, `--in-place` on the cached build and
  skipping the baseline (CI has just run the tests). cargo-mutants doesn't
  evaluate `#[cfg]` (its issues #50 and #623; a `cfg_attr` skip applies on
  every platform), so code built only on the other platform always looks
  untested. The summary job therefore counts a mutant only if both
  platforms missed it, lists those and any timeouts, and fails if there
  are any, or if a shard failed (which would leave the intersection
  incomplete). The first full run (Linux only, 2026-11-11): 1,842 caught,
  380 missed, 254 unviable. Run by hand with `-f shard=Linux-9`, it runs
  that one shard, logging the runner's memory, kernel caches, `/tmp` and
  biggest processes every 30 s: for a shard whose runner keeps being lost
  (Linux-9's, in November 2026, at varying times; on a Mac the same shard
  left fseventsd holding 61 GB).
* `bench.yml`, on every push to main: the criterion benchmarks, prebuilt
  into an image (`.github/bench`, with git for the fixtures), run on
  Bencher's bare-metal `intel-v1` runners, which are dedicated, so runs
  are comparable, and tracked per commit with a t-test threshold on
  main's last 10-20 runs. An alert shows on Bencher and doesn't fail the
  job: the test can't know a slowdown was accepted (custom tags' cost
  kept main red for ten pushes), and at 99% over some 30 benchmarks one
  run in four raises an alert by chance. The free plan stops a job at 5 minutes,
  so the run uses 1 s of warm-up and 3 s of measurement per benchmark
  (the whole suite takes about 4 minutes locally at criterion's defaults).
  Skipped until the `BENCHER_API_KEY` secret exists.
* Dependabot groups cargo and action updates weekly, major versions
  included, which covers what cargo-outdated would report. It waits two
  weeks after a release before proposing it (`cooldown`); security
  updates don't wait. Actions are
  pinned to commit hashes, with the version in a comment.
* Windows isn't covered: parts of argus are Unix-only.

**Release builds.** The release workflow builds with a `dist` profile:
`release` plus thin LTO and `codegen-units = 1`, slower to build for a
faster binary. Symbols are kept (only debug info is stripped, as in any
release build), so a panic's backtrace names functions; stripping them
too saved 2.2 MB of 12.5 MB, not worth unreadable bug reports. argus is
mostly bound by file-system calls and git processes, so the profile
matters more for size than speed. Split debug info kept aside (to turn a crash report's addresses into
lines) was measured and left: with line tables the binary grows 1.1 MB
and the build 12 s, for a 70 MB bundle per release, and it can't be made
afterwards, as a build with debug info lays its code out differently
from one without. A panic already says its file and line, and a
backtrace names every function. Fat LTO and `panic = "abort"` were
considered and left too.

**Releasing.** Notes go under `## Unreleased` in CHANGELOG.md (in Keep a
Changelog's form) as changes are made, written for users: what to change
on upgrading, what's new, what's fixed. Then:

1. The full mutants run (`mutants.yml`) on main, and what it misses dealt
   with.
2. `scripts/release-checks.sh`: Unreleased has notes, and CI's lint, docs
   and tests pass, and every crate packages (`cargo publish --workspace
   --dry-run`, built in `target/release-checks.noindex`). It first clears
   cargo's unpacked copies and builds of argus's crates from earlier dry
   runs, which cargo would otherwise reuse at the same version, building
   the TUI against an older core.
3. `cargo release minor --execute` (or `patch`, `major`; release.toml):
   bumps the version all four crates share, their pins on each other and
   Cargo.lock; renames Unreleased to the version and date and starts a
   new Unreleased; runs the checks again, as its pre-release hook (from
   the CLI crate's `[package.metadata.release]`, which also holds the
   changelog's replacements, so they run once, not per crate); and
   commits the version. It refuses off main or with uncommitted changes.
   It doesn't tag, push or publish. If the checks fail, it leaves the
   bump uncommitted: `git restore .` takes it back.
4. Push main, and wait for CI on that commit.
5. `git tag -a v1.2.3 -m "argus 1.2.3" && git push origin v1.2.3`. The
   release workflow takes the version's section of CHANGELOG.md (with
   `parse-changelog`) as the release's notes, and stops before anything
   is built if it has none; builds; publishes the crates; and, once
   they're out, makes the GitHub release (none for a version `cargo
   install` can't install).

**A pre-release** (`1.2.0-pre.1`, then `-pre.2`; any label, `beta`,
`rc`: what makes one is the `-`): steps 2 to 5, quicker, the full
mutants run left for the release (CI's mutants of each push's changes
have run), with `cargo release 1.2.0-pre.1 --execute` (a version named:
cargo-release's `alpha`, `beta` and `rc` levels bump the patch from a
release) and the tag `v1.2.0-pre.1`. cargo-release leaves the changelog alone for a
pre-release (its replacements run for one only if marked `prerelease =
true`), the checks want notes under Unreleased instead, and the
workflow takes Unreleased's as the release's notes, its "Full Changelog"
link compared up to the tag. So each pre-release's notes are everything since
the last release, a second one's the first's and what's come since:
what someone trying it needs, without a section for each to fold back
in. The GitHub release is marked a pre-release (not the latest), and
crates.io installs it only when asked for by version (`cargo install
argus-git --version 1.2.0-pre.1`). The release after names
Unreleased as usual, its version named too (`cargo release 1.2.0
--execute`).

cargo-release over doing it by hand: the version is in five places plus
Cargo.lock, and the changelog's heading, date and links follow from it.
Its generated changelogs (and release-plz's, git-cliff's) come from
Conventional Commits, which argus's commit messages aren't, and from
commits rather than what a user needs to know; so the notes are written,
and only named and dated by the tool.

## 9. Not done yet / next steps

In [TODO.md](TODO.md). Planned in detail:

### Custom tags (built)

The aim: built-in tags aren't special. All of a tag's style and
behaviour could come from config, though the defaults stay in code like
every other default. favourite was the first to be unified; pull and
ignore are tags too now, their behaviour found by name.

* **A table per tag**, favourite included (its defaults in code, any
  field overridable):
  ```toml
  [tags.work]
  key = "w"                     # in the Tag menu
  icon = "W"                    # or by icon set: { unicode = "◆", nerd = "…", ascii = "*" }
  color = "cyan"
  sort = 1                      # sort points; none: a pure label
  repos = ["acme/*", "!acme/old"]
  ```
  Entries as today's lists: identity, `owner/name`, path or glob; the
  last match wins, `!` turns it off. A top-level `favourite = [...]` is an
  error saying to move it to `[tags.favourite] repos` (no compatibility).
* **Behaviour: labels plus filtering, and sort points.** Repos sort by
  attention, then the *sum* of their tags' `sort`, then severity and the
  rest.
* **pull and ignore are `[tags.pull]` and `[tags.ignore]`**, with the
  same fields, and what they do is hard-coded to those names: `argus
  pull` pulls the repos with `pull` (a tracked owner's have it unless an
  entry turns it off); `ignore` hides a repo, keeps it out of pulls and
  bulk actions, and turns off pull and tags with sort points. Behaviour
  fields any tag could set (`pulls = true`) can come later without
  changing this. The lists of issues not to flag are `[tags.ignore.issues]`,
  one place for everything ignored; only that tag takes `issues` (another
  is an error). Their entries keep the repo part (`acme/legacy@release-*`):
  it's what says which repos the issue is ignored in, and those aren't
  the hidden ones in `repos`. They show as states, as before: after the
  labels in the flag column, with the icon set's `pull` and `ignored`
  glyphs (`[ui] icon_overrides`) unless the tag has an `icon`; pull in
  the `pull` colour role unless the tag has a `color`; an ignored repo
  in `hidden`, which `[tags.ignore] color` can't change (a warning says
  so). Their `key` moves their items in the Tag and Owner menus. `#pull`
  and `#ignore` filter. Top-level `pull`, `extend_pull` and `[ignore]`
  are errors saying where they moved.
* **Theming.** A tag's colour: `[ui] colors` naming it (`"tag.work" =
  "bold cyan"`), else the theme's own entry for it (built-in themes keep
  favourite's as `tag.favourite`), else the tag's `color`, else the
  theme's flag colour. Its icon: the tag's, one string or one per set.
* **Flag column:** each tag's icon in its colour, in config order, then
  the states (new, hidden, pull). new, snoozed and ignored stay states,
  not tags: they come from state or behaviour, not lists you write.
* **Filtering**, fzf's extended syntax, which `/` already follows:
  `#work` has the tag, `!#work` hasn't, space is AND (`#work api`: tagged
  work and fuzzily "api"), `|` is OR (`#work | #home`). The CLI takes the
  same: `argus status --filter '#work !#old'`, and `--tag work`
  (repeatable, AND) as shorthand. `TagFilter::parse` (core) splits a
  query: groups joined by `|` made only of tag terms filter by tags;
  everything else goes to nucleo as text, which has no OR, so `|` works
  between tags only. An unknown name in `/` matches nothing; in
  `--tag`, it's an error naming the tags there are.
* **Setting them:** the Tag menu has an item per tag by its `key` (a
  clash with the menu's own keys warns at load); `t o`, the owner's menu,
  lists them too. CLI: `argus tag <tag> PATTERNS…` / `argus untag
  <tag> PATTERNS…`, `<tag>` being one of `[tags]` or pull or ignore
  (so no tag may be named either), `--owner` for the owner's pattern;
  `argus untag --all` clears every tag of the repos and their snoozes.
  Written back into `[tags.X] repos` in place, as `configfile` edits the
  lists. Snoozes and ignored issues aren't tags: `argus snooze PATTERNS
  --for 3d [--issue …]`, `argus unsnooze`, `argus ignore-issue` /
  `unignore-issue`.
* **Done this way:** `Tag` is `Label(index) | Pull | Ignore` (the two
  keep their variants: code asks for them by what they do, and
  `Tag::all` leaves their indices out of the labels), the index
  into `[tags]` (config doesn't change during a session), so it stays
  `Copy` for menu actions. Badges carry `Role::Tag(index)`; the theme
  resolves each tag's style once (`Theme::with_tags`). The CLI maps a
  tag's colour to ANSI where it's one of the 16 names with bold or dim,
  else yellow. A tag without `key` isn't in the Tag menu (the CLI still
  sets it); one whose key the menu has warns at startup. `argus demo
  --glyphs` lists each tag's icon by set.
