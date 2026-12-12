# To do

What's been asked for, offered or noticed and not done yet. Remove an item
when it's done (the commit says what changed); add one when something is
deferred.

## Asked for

- **Stable machine-readable output.** `--json` works for every command;
  pull, fix, tag, ack, root and paths build their documents explicitly in
  the CLI, but `status` and `forge list` still serialise internal structs
  (`Entry`, `RemoteRepo`), which isn't a stable contract. Consider a
  versioned schema and/or a line-oriented `--porcelain` format (like
  `git status --porcelain=v2`).
- **Embedded terminal pane** (alacritty_terminal / tui-term) instead of
  suspending the TUI for a shell or git UI.
- **A review of the glyphs,** font gaps included: `◆` is missing from SF
  Mono, `✓` from Hack, `✗` from Fira Code, Hack and Source Code Pro,
  the messages' fold marks `▸` `▾` from Monaco (they're checked in Menlo,
  SF Mono, Monaco and DejaVu Sans only); kitty's default font isn't
  checked. Whether the partly marked icon (`│`), which every font has,
  reads as "less than `▌`" in each. Rerun the counts once
  the other fonts are installed, and look over the whole set (the nerd
  icons for off the default branch and the two worktree issues were
  picked without a font to check them in; acceptable as they are).

- **Perf testing for contention.** On the 32-core Linux box (glibc,
  ~500 repos, a scan at 750–800ms), where threads wait rather than work
  is thought the biggest remaining gain: measure a scan with `strace -f
  -c` (syscalls, futex waits) and `perf sched` / `perf lock`, then cut
  what's shared. Related: contention for each step, under offered.
- **A picture of the TUI in the README:** an SVG of it (say rendered
  from `argus demo`), near the top.
- **Mark the repos with a tag in one step.** Today it's two: filter to
  them (`/ #tag`), then mark all listed (`M`). Tagging the marked repos
  is there already (the Tag menu acts on them).
- **More operations on the marked repos.** Beside `s`, `u` and `K`
  (below), these take one repo and say so: checking out (`b b`, `b -`:
  a branch of one name across them could), reset, fix up and squash
  (`X`, picking a commit: one repo's by nature), amend, add a remote,
  picking a stash to pop or drop, changing the default branch on the
  forge (`argus forge default` takes many already). Go through them for
  which make sense for several, and what's asked first.
- **Basic submodule commands,** beyond what the fixes do (`git submodule
  update` puts a moved or missing one back): add one (URL, path),
  remove one (`git submodule deinit`, `git rm`, and its folder under
  `.git/modules`, asked first), init, sync (after a URL changed in
  `.gitmodules`), set its URL or branch.

## Offered, not decided

- **A review of the wording** of messages, prompts and the help
  (paused partway).
- **Contention for each step, not just the outermost:** a scan says
  its CPU time and how many cores it kept busy; a step within one can't
  (the process's time isn't its own, and its thread's misses what gix
  does on threads of its own). Would need gix's threads attributed to
  the step that started them.

- **The startup scan's rows as their statuses arrive,** as a refresh
  of all already has them: its statuses come to the UI thread one by
  one, applied once a frame, whatever's in (`on_statuses`). The startup
  scan instead runs `Workspace::scan` on a worker and sends the lot
  when done, so the first rows wait for the slowest repo (`startup`).
  It could send them as a refresh does, the discovery first. To weigh:
  rebuilding the rows that often (`cargo bench -p argus-git-tui --bench
  tui -- "rebuild rows"`), rows moving as attention sorts them (the
  cursor kept on its repo), and the children, read with their parents
  in a scan (`statuses_and_children`), which a refresh reads on the UI
  thread (next).

- **A refresh reads new children's statuses on the UI thread.** The
  statuses come from a worker, but the submodules and worktrees they
  name that aren't listed yet (a worktree added since the scan) are
  read by `add_children`, from `update_statuses`, on the thread drawing
  the screen. Rare and few, so not slow in practice; the worker could
  read them with their parents, as a scan does, and send them along.

- **Terminals drawing ambiguous-width symbols two cells wide** (CJK
  setting): detect it and swap those icons. Today `demo --glyphs` marks
  them with `*`.

- **`s`, `u` and `K` for the marked repos.** Fixes, pull and the rest
  apply to every marked repo (else the cursor's); these three take one
  repo, having had no meaning for a whole repo until lately. Proposed:
  - *When:* the cursor on a repo's own row, or a row of its details
    with no binding of its own, and some repo marked. On a file, hunk or
    section nothing changes.
  - *What:* for each marked repo, as for one today: what's marked in
    its details if anything is, else everything on the key's side.
  - *Always asked,* being more than one repo: "Stage everything in 3
    marked repos (12 files)?", and for `K` what goes, as now.
  - *The which-repo menu* stays for files or lines marked in a repo
    outside the set being taken, so no mark is taken or passed over
    unseen.

  To settle first: whether marks inside a marked repo narrow it
  (suggested) or a marked repo is always the whole of it; whether the
  cursor's own repo is in when it isn't marked (every other action says
  no); and the menu's title, "marked repos", which means repos with
  marks in their details and would read as the marked repos too.

## Next steps

- **The shell popup, next:** drawn as the shell writes (the loop looks
  every 8ms while it's up: a wake from the shell's thread would idle
  and answer sooner); paste passed through (bracketed); the mouse (wheel
  to scroll back, selection to copy: alacritty_terminal has selection and
  regex search); the cursor's shape; repos with a shell open marked in
  the list; quitting asks only when a shell's running something, not at
  its prompt. bash started ahead runs the login files as a login shell
  does, but isn't one (`shopt login_shell` is off, `$0` is `bash`), and
  alacritty_terminal sets `ALACRITTY_WINDOW_ID` and `WINDOWID` in it:
  say so, or set them right.
- **A history trimmed meanwhile, read in part** (the shell popup): when
  another shell's trimmed the history file (HISTFILESIZE reached: with
  a limited history that's full, nearly always), the preloaded bash
  reads it whole (~25ms at 150,000 entries, ~75ms at 500,000) where an
  added-to one reads only what's new (~7ms, ~20ms). Reading only what's
  new would need argus to count the entries in the lines trimmed as
  readline does (timestamps, multi-line entries), drop that many from
  memory (HISTSIZE lowered for a moment), and keep bash's place in the
  file right for a later `history -n` (5.1 counts timestamp lines
  differently from 4.4 and 5.0).
- **zsh and fish in the shell popup, started ahead as bash is** (today
  only bash is preloaded; others start when `!` is pressed). Each needs its own wait for the directory after
  its login files (zsh: a `ZDOTDIR` whose `.zshrc` sources the user's and
  then reads the FIFO; fish: `--init-command`), and its own history
  handling: zsh reads `HISTFILE` itself at startup (`fc -R`; with
  `SHARE_HISTORY` or `INC_APPEND_HISTORY` it rereads as it goes), fish
  keeps its history in its own file and merges it (`history merge`).
  Either needs the same proof bash has: a test comparing the history it
  leaves, in memory and on disk, with a shell started then.
- **More from the forge:** the details show GitHub's open issue and pull
  request counts and each branch's pull request (`[ui] forge_info`,
  `status --forge`). Not yet: in `--json`; forges other than GitHub.
- **GitLab/Gitea forges** (implement `argus_core::forge::Forge`); a **jj
  backend**.
- **`argus-server`** (axum, JSON over the same `Workspace`).
- **Key layers, as magit's:** keys in layers (as evil-collection
  rebinds magit for vi), so a vi layer could have `k` up and `x`
  discard, and an Emacs one magit's own `k` discard; today one map mixes
  both (`j`/`k` and `C-n`/`C-p` move, `K` discards).
- **Function names in hunk headers**, as git writes them after `@@ … @@`
  (the line before the hunk that a diff driver's `xfuncname` matches,
  else the last starting with a letter, `_` or `$`). gix's unified diff
  doesn't say it (its `HunkHeader` has the ranges only).
- **Filesystem watching** for live refresh (not for now). Today: `g`, and
  after each operation.
- **Python bindings** to `argus-core` (pyo3/maturin), for scripting over
  the same workspace, status and fix planning.
- **Upstream to gix:** peeling packed refs without reading their objects
  where `packed-refs` says `fully-peeled` (written and tested locally:
  emacs's 259 remote branches cold went from 45ms to 1ms, its status
  from 120-170ms to 85-110ms; GitoxideLabs/gitoxide#3254, open); and an
  issue on peeling reading whole objects where a header lookup would do,
  which isn't free with the object cache on. Meanwhile argus peels from
  `packed-refs` itself (`fully_peeled` and `Refs::peel_at` in
  `status.rs`): a ref still where the file has it takes the file's
  answer, from gix's own copy of the file, its entries matched to the
  refs in one pass, both in name order (gix's `try_find` for each was
  3.5 times slower than the map it replaced), with only the header line
  read again (gix doesn't say whether it's fully peeled: another thing
  to ask). Once #3254 is released, remove that and let gix peel.
  - **Status with many submodules is quadratic.** For each submodule,
    `BuiltinSubmoduleStatus::status` (`gix/src/status/index_worktree.rs`)
    calls `repo.submodules()` and searches the whole list by path: a
    repo of 25,000 checked-out submodules took 140s in its `files` step
    (1,000: 273ms; 2,000: 806ms), `git status` 30ms. Building the
    path-to-submodule map once would fix it. Meanwhile argus works
    around it (`moved_submodules_of` in `status.rs`): it has gix skip
    submodules and reads each one's HEAD itself, as git does (4,000:
    3.1s to 0.37s). Once gix is fixed, remove that and go back to
    `Submodule::Given { ignore: Dirty, check_dirty: true }`.
  - **A status builds every submodule's path, and copies it per thread,
    even when it ignores them all.** `BuiltinSubmoduleStatus::new`
    (`gix/src/status/index_worktree.rs`) reads `.gitmodules` and
    collects and sorts every submodule's path for each status, though
    with `Ignore::All` its `status()` returns before looking; and as the
    tracked-file check's per-thread state is cloned for each thread, so
    is that list (`submodule.clone()` in gix-status's `new_state`). A
    parent of 25,000 submodules spent 90% of its status in glibc's
    `free` (`_int_free`, `cfree`), on the threads gix starts for the
    check: about a second, run alone on a 64-thread machine. Fix there:
    skip the list for `Ignore::All`, and share it (`Arc<[BString]>`)
    across threads. Meanwhile argus calls `tree_index_status` and
    `index_worktree_status` itself (`read_changes` in `status.rs`), with
    a submodule check of its own that does nothing (`NoSubmodules`),
    gix's only for `AsConfigured`; which also leaves out the iterator's
    two producer threads per status. Once fixed, back to
    `repo.status()`'s iterator. (gix-status still starts two threads per
    status, the folder walk and the check, even with `thread_limit:
    Some(1)`: another candidate, to run them on the calling thread then.)
    Overriding gix's threading at all may be unwise: its choices are
    tuned for one repo at a time, which is its typical use, and argus
    reading hundreds at once is the exception. Prefer fixes gix can take
    (a shared budget, a serial mode under `thread_limit: Some(1)`) over
    argus working around it, and re-measure `threading_per_repo` when
    gix changes (DESIGN.md, Concurrency).
  - **HEAD against the index ignores the index's tree cache.**
    `tree_index_status` builds an index from HEAD's tree, reading every
    tree object, and compares it all, where git uses the cache (`TREE`)
    to skip each folder whose cached id matches HEAD's (llvm-project's
    files step was 536ms in a scan, much of it this). argus skips the
    comparison when the whole cache is HEAD's tree (`read_changes` in
    `status.rs`): the usual case, nothing staged. With something staged
    it still compares everything; gix using the cache folder by folder
    would cover that too, and then argus's skip can go.
  - **`Submodule::state()` is quadratic too:** for its
    `superproject_configuration` it collects every `submodule` section
    of the config and searches them for its own name
    (`gix/src/submodule/mod.rs`, `state_inner`), so asking it of each
    submodule in a parent whose config has them all (after `git
    submodule init`) took 2.6s at 4,000. argus checks for the checkout's
    `.git` itself meanwhile (`has_checkout` in `status.rs`, used by
    `ops.rs` too); once fixed, `sm.state()?.worktree_checkout` again.
  - **Listing submodules builds a config file of `.gitmodules` first.**
    `repo.submodules()` parses `.gitmodules` into a `gix_config::File`
    (gix-submodule's `File::from_bytes`), then copies the parent's
    overrides into it: for 25,000 submodules (100k lines) 43ms on macOS,
    where gix's parse alone (`Events::from_bytes`) takes 4.5ms; on Linux,
    in a scan, about 90% of feedstocks' 456ms `submodules` step. To
    investigate where the time goes (building the sections and their
    lookup tables? the override copy? the per-name lookups after?)
    before proposing anything upstream. Meanwhile argus reads the parse
    events itself for a status (`listed_submodules` and `modules_bytes`
    in `status.rs`), compared with gix's reading in a test; moved
    submodules (`moved_submodules`, `moved_submodules_of`) and `ops.rs`
    still call `submodules()`, rarely. Once gix is quick, back to
    `repo.submodules()`.
  - **Writing the index after a status** (`Outcome::write_changes()`):
    it locks the index only to write, from the copy read when the
    status began, so what's staged meanwhile is lost, and the caller
    can't hold the lock across both; it invalidates the tree and
    untracked caches though only stats changed; it drops the
    resolve-undo records, fsmonitor's state and the split-index link;
    gix writes no index version 4; and it smudges only the racily clean
    entries the status itself read. A status over the whole work tree
    reads every racy entry, so that's as git does (checked: a modified
    entry with an unchanged stat is written with size 0, and shows as
    modified after); but limited to some paths, it writes the index with
    the rest unchecked under a newer timestamp, so a racy change outside
    them is hidden from then on (`git status -- g` smudges `f`; gix's
    `write_changes()` after a status of `g` leaves `f` looking clean).
    Git smudges on every index write instead (`do_write_index`). It also
    rewrites the index on every status while such an entry is there,
    with nothing new to write. argus refreshes with
    `git update-index --refresh` meanwhile.
  - **Collapsing untracked folders:** gix reported a folder holding only
    ignored files and empty folders as untracked, where git shows
    nothing, so argus asks gix for each untracked file
    (`EmissionMode::Matching`) and folds them into folders itself
    (`collapse_untracked` in `status.rs`). Fixed upstream in
    GitoxideLabs/gitoxide#3255 (merged 2026-11-30, 43687a6). Once a gix
    release has it, use gix's `CollapseDirectory` instead, and compare
    the output and timing over real repos. Its new look inside ignored
    folders (`skip_ignored_directory_checks`) runs only when ignored
    files are asked for collapsed, which argus doesn't.

## Known gaps

- **A stash of marked lines takes unstaged text changes only.** With
  lines marked (or a file marked under unstaged alone that's staged
  too), `z m` refuses a file marked whole that's untracked, listed
  under staged, deleted, not text or with its mode changed, and refuses
  staged lines; they'd need the stash's tree built file by file. To do
  after 0.3.0.
- **Dropping a stash can drop another process's.** git drops stashes
  only by position (`stash@{n}`, not a commit id: `drop <id>` is "not a
  stash reference"), and locks for one command, not across two. So
  argus checks the position still holds the stash it means, then drops
  it, and a stash pushed in between (by an editor's `--autostash`, say)
  is dropped instead: by the stash menu's drop, and by a line stash
  undoing itself when its lines can't be taken out. The commit stays
  in the repo until gc (`git fsck --unreachable` finds it). Nothing
  built from git commands closes this; a cheap mitigation is to read
  the list (with gix) after the drop and `git stash store` back every
  entry gone that wasn't meant to go, which errs toward keeping a stash.
