# Changelog

What changed in each release, newest first, in the form of [Keep a
Changelog](https://keepachangelog.com/en/1.1.0/). A release's section is
its GitHub release's notes. Changes go under Unreleased as they're made;
`cargo release` names that section at the next release (see DESIGN.md,
Releasing).

<!-- next-header -->
## Unreleased - ReleaseDate

### Upgrading from 0.6.1

- `!` (and `o s`) now opens the shell in a popup over the list, a terminal inside argus, rather than handing the terminal over. `o S` hands it over as before; `[ui] shell_popup = false` makes `!` do so too. `C-]` is the popup's own key (then `C-]` or `Esc` hides it), so it isn't passed to the shell.

### New

- The shell popup (`!`): the repo's shell in a terminal inside argus, kept while it's hidden (`!` there shows it again). After `C-]`: `C-]` or `Esc` hides it, arrows resize it, Shift-arrows move it, `z` maximises it, each kept as `[ui] shell_popup_place`. Shift-PgUp and PgDn scroll back (Shift-Home and End to the top and bottom). Quitting with shells open asks first.
- bash is started ahead for the popup, as argus starts, so its prompt shows at once (500,000 history entries: ~20ms rather than ~100ms when other shells have added to it since; ~1ms when they haven't). Its history is exactly as if it had started when it's shown, lines other shells saved meanwhile included (bash 4.4 and later; earlier ones read their history when shown). `o R` starts it again, after a change to the environment or the login files; `[ui] preload_shell = false` starts it when it's opened instead.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.6.1...HEAD

## 0.6.1 - 2026-12-10

### New

- In the TUI, a repo's details end as magit's status does: `unpushed (n)`, the current branch's commits on no remote, then `recent commits`, the newest 10 from HEAD. Both are open until folded (`Tab` on the heading), and each commit unfolds into its message and files.

### Fixed

- A failure's message in the TUI said `$` shows the log; it's `v $` since the process log moved into the View menu.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.6.0...v0.6.1

## 0.6.0 - 2026-12-07

### New

- In the TUI, creating a branch (`b c`) picks where it starts first, as magit does: the current branch (or HEAD when detached), its upstream (saying if you're ahead or behind), then the other branches, local and remote; a remote one becomes its upstream.
- Change a repo's default branch on GitHub: `b D` in the TUI (an existing branch, yours of its name when it's ahead, pushed first; a new one, starting at any branch of yours, pushed first if the remote hasn't its commit, or of the remote's; or the default renamed) or `argus forge default NAME PATTERNS… [--push|--rename|--create [--from BRANCH]]`. Always asked first; the repo is fetched after, to follow it, and the open pull requests into the old default (which GitHub leaves there unless it's renamed) are listed (or said when they couldn't be), with moving them into the new one offered (`--move-pulls`). It needs admin rights on the repo.
- Log in to GitHub with gh from argus: `o l` in the TUI (for the repo's host, the terminal handed over; its forge is asked again with the new token after) or `argus forge login [--host HOST]`.
- A fetch or pull by argus keeps the clone's idea of each remote's default branch the remote's (`followRemoteHEAD`, unless you've set it), so a default renamed on GitHub (`master` to `main`) is followed: off the old one, `switch-default` offers the new. Local branches never move on a fetch; `rename-to-default` (`x n`, only when chosen) renames the old default's branch to the new name and upstream, when the default was renamed (the old one gone from the remote), not when another branch was made the default.
- Beside each fetch, argus asks the remote which of its branches it no longer has (`git remote prune --dry-run`, unless your config prunes anyway): they show as an issue, and `prune-remote-refs` (`x o`, asked first) prunes just those.
- The TUI lists repos in the order you choose (`v o`, saved as `[ui] sort`): by severity, as before, or by the repo folder's own name, the full path, `owner/name`, or the repo's own name (which may differ from its folder's). The header says which, unless it's by severity; which repos are listed is still the attention filter's (`a`).
- In the TUI's messages (`v m`), `S` goes through the views the other way from `s`.
- In the TUI, `+` and `-` show more or fewer lines of context around each change in the diffs (in the details and under a commit's files), and `0` goes back to the repo's `diff.context` (git's 3 if unset), which its diffs start with; each repo has its own, changed only with the cursor in it, as magit's are by buffer, for the session; with none, as in magit, hunks and lines aren't staged, discarded, edited or stashed (whole files still are). Marked lines and a region stay on their lines, however the hunks change around them.
- In the TUI's messages (`v m`), `s` first sorts the tree: each level slowest first (`o` by own time), what took no time after it; then every step slowest first and time by kind, as before. What's folded stays folded.
- Another view of the messages (`s`, `o`) or another search keeps the cursor on its line where it's shown, else puts it on the slowest (or, as they happened, the newest); it used to go to the bottom every time. By kind, the line it was on before is kept for after, so a whole round of `s` comes back to it.
- In the messages sorted by own time, each step's own time leads its line, the figure it's sorted by (its total in the parentheses); and how a step's time divides reads `(own 3ms, sub-steps 27ms overlapping, 45ms summed)`, by kind under `summed`, rather than `… from 45ms total`, which said total for two different things.
- With `-v`, a scan, the TUI's `startup` and other outermost steps also say the process's CPU time over them and how many cores that kept busy (`scan: 520 repos (CPU 31.2s, 6.3 cores busy)`): whether a run is short of cores or waiting.
- With `-v`, the TUI's messages start with a `startup` step holding everything until the first scan's rows are in: reading the config and state, the scan, and whatever else ran meanwhile, so none of that time goes unsaid.

- `[concurrency] threading_per_repo`, by default `"adaptive"`: in a scan or a refresh of many, the biggest repos are read first, each with threads in proportion to its share of all the repos' files, the rest one each, so a big slowest repo isn't left to finish alone on one thread. `"single"` gives each one thread; `"default"` gives each gix's choice.
- With `-v`, a status's `files` step says how many threads its files were checked on (`files: 3,412 tracked on 4 threads, …`).
- Built with `--features mimalloc` or `--features jemalloc` (`cargo install argus-git --features mimalloc`), argus uses that allocator rather than the system's: on Linux, glibc's can spend much of a scan of many repos freeing memory.

### Fixed

- A worktree whose folder was deleted (one in `/tmp`, say, after a reboot) while its repo keeps its record stays listed, saying it's gone, until the record is pruned: it used to leave the list at every other refresh and come back with its repo's next status. Starting a shell, an editor or the git UI in it says it's gone, rather than the shell failing (`/bin/bash: No such file or directory`).
- In the TUI, `g` refreshes every time: a second `g` was taken as `gg` (to the top) however long after the first, so every other press went to the top instead of refreshing. `gg` now needs the second `g` within 0.3s, and a `g` waits that long to see whether it's `gg` before refreshing (or refreshes at the next other key), so `gg` no longer refreshes too. `C-l` refreshes at once.
- The TUI no longer crashes (`index out of bounds` in `app.rs`) when a repo listed before the cursor's leaves the list: dropped after its folder went (its status failing twice), dropped with `D`, or missing from a rescan. Where the cursor was was worked out from the rows as they were, against the repos as they are.
- A repo that couldn't be read says why: an error kept only its first line, as `does not appear to be a git repository`, leaving out its cause (`Missing HEAD at ".git/HEAD"`, or a file that couldn't be opened). Its row still says the error in short; its details say each cause under it, indented; with `-v`, its status says `failed:` and the error in short.
- In the TUI, a repo needing attention only for an older branch's unpushed commits no longer leaves the list and comes back at each refresh: a refresh left that branch to be checked again after the rows show, and until then counted it for nothing. It now keeps what its last check said until checked again, as the rest of the repo's status stays until its refresh is in.
- In the TUI, a repo being refreshed shows the spinner on its row until its status and its branches' check are both in, as a repo with a job running does, and the header says how many are (`· refreshing 12 repos ⠋`). A refresh of every repo (`g`) shows in the header alone, not on every row; a branch not yet checked shows just its name, rather than "checking…".
- A status no longer compares HEAD with the index when the index's tree cache says they're the same (as git takes it): nothing is staged, and HEAD's trees aren't read. Quicker for every repo, most for big ones; with `-v` the `files` step says so.
- Statuses read side by side (a scan, a refresh of many repos) no longer each take every core for a big repo, as gix would: with hundreds of repos at once, they mostly waited on each other. Most check their files on one thread, the biggest on their share (see `threading_per_repo`). A repo's status read alone still takes them all.
- Statuses read their remote branches' and tags' commits from `packed-refs` where it says them (as git writes it, `fully-peeled`), rather than reading each commit: repos with many remote branches are quicker, cold most of all (2,000 remote branches: 4ms to under 1ms with the files cached).
- The TUI's messages sorted by own time, with a big history (after a scan of thousands of repos or submodules), could take a quarter of a second a frame, and each slow frame, said in the messages, drew another: the list kept moving and frames stayed slow. A step's time is worked out once per sort (by own time, 252ms to 54ms for 325,000 steps), and a slow frame no longer asks for a frame of its own.
- A repo with thousands of submodules is quicker to list and to refresh: listing them took time growing with the square of their number after their statuses were read (seconds at 25,000), and so did applying a refresh of them in the TUI, on the thread drawing the screen (4,000: 890ms, now 48ms).
- A repo with thousands of submodules is much quicker to status on Linux, and quicker everywhere: gix built a list of every submodule's path for each status (though argus has it check none) and copied it for each thread checking files, and freeing those copies took most of a second for 25,000 (glibc's allocator). argus now has gix check its files without that (25,000 on macOS: `files` 62ms to 16ms).
- A repo with thousands of submodules reads `.gitmodules` about five times quicker: argus reads gix's parse of it directly, rather than through gix's list of submodules, which builds a config file of it first (25,000 on macOS: 43ms to 9ms; most of the `submodules` step).
- With `-v`, a repo with submodules says how long reading `.gitmodules` took (`submodules listed in …`) and looking for each one's checkout (`submodules looked at in …: N on K threads`), within its `submodules` step.
- A repo with thousands of submodules looks for each one's checkout on its share of threads (see `threading_per_repo`): one each with `single`, more for a big repo with `adaptive`, every core read alone.
- A repo with thousands of submodules few of which are checked out finds which are quicker: a look for each one's `.git` comes first, and only one that has it has the folders on its way checked for symbolic links (25,000, one checked out: 152ms to 88ms).
- A repo with thousands of submodules set up with `git submodule init` (as a clone with `--recurse-submodules` has them) no longer spends seconds in its own status finding which are checked out (4,000: 2.6s, now 28ms), nor before a pull; with `-v` that's its `submodules` step.
- A scan reads the statuses of the submodules and worktrees its repos name as soon as each parent's status is in, alongside the others, rather than after every status: they used to wait for the slowest repo and then take their own time (on a 32-core machine, about 300ms of a 970ms scan). With `-v`, they're in the `statuses` step (`statuses of 520 repos, and of 40 submodules and worktrees they name`).
- With `-v`, a scan's time is all said: after the statuses, finding the submodules and worktrees they name (the submodules' own statuses in it), linking each to its parent, a parent's lines for what's inside its submodules, and the flags, each as `scan: …`. That work was in the scan's total but in none of its steps.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.5.1...v0.6.0

## 0.5.1 - 2026-11-27

### Fixed

- A repo with thousands of submodules no longer takes minutes to status (25,000 took 140s): argus checks which commit each submodule is at by reading its HEAD, as git does, rather than through gix, whose check grows with the square of their number.
- Tables argus adds to the config (`argus tag`'s `[tags.…]`, a theme picked in the TUI) go where the example has them, below the top-level settings. They used to go straight after `roots`, so a top-level setting uncommented below them, `exclude_paths` say, was taken as theirs and refused. A top-level setting found under a section now says so, and where to move it.
- A path with more than one change at once (a tracked file deleted with a folder in its place, beside a staged change) showed one of them or another from run to run, as they were reported in no fixed order: what's tracked now shows over what's untracked, every time.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.5.0...v0.5.1

## 0.5.0 - 2026-11-27

### New

- Repos whose index has the wrong times for files that haven't changed (after a checkout, a build that touches files, or a copy of the repo) no longer have those files read by every status. The TUI refreshes such a repo's index in the background, as `git status` does, once a status finds them. The CLI warns of them, naming the repos; `argus status --write` refreshes them after the status, as does `git -C <repo> status`.
- With `-v`, a repo's `files` step also says how many pairs of files it compared looking for renames, and how many it left uncompared past `diff.renameLimit`, when there were any.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.4.0...v0.5.0

## 0.4.0 - 2026-11-26

### New

- Whether each branch is merged (squashed, rebased or not), how far it's ahead of and behind its upstream, and how many of its commits are on no remote, is kept between runs (a file per repo in `~/.cache/argus/repos/`), so with many old branches only the first load pays for working it out; `argus paths` shows the folder.
- With `-v`, each repo's `files` step says what it read to find changes: files read again because their details on disk no longer match the index (and how many of those hadn't changed), and the folders walked for untracked files.
- The TUI shows its rows sooner in repos with many branches: a status checks HEAD's branch, the default branch and the 10 with the newest commits at once, and the rest in the background, after the rows show (the repo's row shows the spinner until then). The CLI still checks every branch before it answers.
- A repo's status no longer reads its submodules' files again: what's changed inside each comes from the submodule's own status, which argus reads anyway.
- In the message history, `o` sorts the steps by their own time (when none of the steps they took ran) instead of all they took, slowest first or by kind.

### Fixed

- `url` 2.5.9, for RUSTSEC-2026-0592 (a stack overflow on deeply nested `blob:` URLs).
- With `-v`, a branch's `unpushed` and a repo's `remote tips` steps say which branch and repo they're of.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.3.0...v0.4.0

## 0.3.0 - 2026-11-22

### Upgrading from 0.2.0

Config, commands and a few keys changed. argus says what an old setting is called now when it meets one, rather than ignoring it.

- **Marks are tags.** Favourite, pull, ignore and your own labels were "marks", and so were the rows marked with space: two things by one name. The config's are now tags:
  - `[marks.<name>]` → `[tags.<name>]`, and colours `mark.<name>` → `tag.<name>`
  - `argus mark` / `unmark` → `argus tag` / `untag`; `status --mark` → `status --tag`
  - `"marks"` → `"tags"` in `--json`
  - The Tag menu is on `t` (was `m`).
- **`M` and `U` mark and unmark repos** wherever the cursor is (in a repo's details they used to mark its files). `C-g` and `Esc` cancel a region and what's marked in details, never the marked repos: that's `U`.
- **The process log is `v $`** in the View menu; `$` and `L` by themselves no longer toggle it. The new message history is `v m`.
- **Fix auto fast-forwards stale branches by default**, last in `[fix] auto`: only branches not checked out, only fast-forwards, no network. Leave `fast-forward` out of `[fix] auto` to keep 0.2.0's behaviour.
- **A theme or icon set picked with `v t` / `v i` is saved** as `[ui] theme` / `icons` in your config file.

### New

**Marking and regions**
- A file's mark is its hunks' and lines': space on a file marks it where it's listed, a hunk or line taken out leaves the rest marked, and a partly marked file or hunk has its own icon.
- `C-space` starts a region of lines, of whole hunks or of whole files, according to where it starts, shown by a background as in magit.
- Space on a section's heading marks its files.
- Marked lines survive a refresh that finds their file's diff unchanged; when it changed, argus says which marks went.

**Staging, stashing and discarding**
- `s`, `u` and `K` on a repo's own row take the whole repo, asking first.
- With marks in another repo, `s`, `u` and `K` ask whether you mean this repo or everything marked.
- Stash marked (`z m`) stashes marked lines by themselves, leaving the rest of the file and what's staged as they are.
- The stash menu is in parts, each with the switches that apply to it.
- Popping a stash restores its staging beside what's staged now. A pop that would overwrite a file's own changes, or a file it adds that's already here, is refused before anything is touched, saying which file.
- `s` and `u` never take a conflicted file: they leave it out and say so. `K`'s questions count conflicted files.
- Staging a whole repo counts without the repos nested in it, and says which it left out.

**Finding out what argus is doing**
- `-v` / `--verbose` says each step taken and how long it took: config and state read, the scan, each repo's status and its parts, each branch's checks, every git command and job, forge requests.
- The message history (`v m`) keeps everything the status line said, each job with its output, and with `-v` each step, holding the steps it took, folded: a scan holds its statuses, a status its parts. A step says how its time divides: `30ms scan (own 3ms, sub-steps 27ms from 45ms total)`. `s` lists every step slowest first, then totals by kind; `/` searches.
- A scan names a folder it walked a thousand folders into and found no repo in, for `exclude_paths` to skip.

**Scanning and status**
- With no roots configured, the repo the current directory is in is scanned too, and the TUI starts on it.
- Commits not on any remote are counted without walking every remote branch when that can be avoided, using git's commit-graph: in a repo with 259 remote branches, a branch's count went from 60ms to under 1ms.
- Git's installation config is remembered between runs, so opening repos doesn't wait for git (80ms or more cold); git is asked again alongside the scan in case it changed.
- The Fix menu says how many repos have fixes that `[fix] auto` leaves out, and which kinds.

### Fixed and hardened

- Patches of part of a diff say exactly where they go, so lines taken from a hunk can't land a few lines off; they keep a last line without a newline whole, and CRLF endings.
- What `s`, `u` and `K` take is decided in one place from what the rows show, checked by property tests from any state: nothing marked out of sight is taken, and the unmarked is left alone.
- Bytes that aren't text, carriage returns and odd file names are handled in patches and stashes.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.2.0...v0.3.0

## 0.2.0 - 2026-11-16

### Upgrading from 0.1.0

Config and commands changed. argus says where each old setting went when it meets one, rather than ignoring it.

- **Favourites, pull and ignore are marks.** Each is a table under `[marks]`:
  - `favourite = [...]` → `[marks.favourite]` with `repos = [...]`
  - `pull = [...]` → `[marks.pull]` with `repos = [...]`
  - `[ignore]` (repos and issues) → `[marks.ignore]` and `[marks.ignore.issues]`
- **Marks set in the TUI are saved in the config**, not the state file. A state file with marks from 0.1.0 gets a notice saying what to copy across.
- **CLI:** `argus mark MARK PATTERNS…` and `argus unmark MARK PATTERNS…`; `argus unmark --all` (was `--clear`); `argus snooze PATTERNS --for 3d [--issue …]`, `argus unsnooze`; `argus ignore-issue` / `unignore-issue`.
- **TUI keys:** the Fix menu's abort moved to `k`. Fix once is `x`/`a` (selection/all), fix auto is `X`/`A`.
- **Building from source** needs Rust 1.100 or later.

### New

**Staging and changes**
- Changes are shown by section, as in magit: untracked, unstaged, staged. The details are a tree that folds with Tab.
- Stage, unstage and discard (`s`, `u`, `K`) a file, a hunk or single lines. Space marks lines (or files) to act on several at once, and C-space selects a region of diff lines.
- `e` edits a patch before staging or unstaging it, as `git add -p`'s `e` does.
- Diffs go through `textconv`, as `git diff` shows them.

**Commits and branches**
- Fixup commits (`c f`), and instant fixup and squash (`c F`, `c s`, `c S`).
- `b b` picks a branch by typing (fuzzy), `b -` goes back to the previous one, `b c` creates one at HEAD.
- Spin-off and spin-out (`b s`, `b S`) move unpushed commits to a new branch. `b k` deletes the branch under the cursor, saying what's known of it.
- Squash- and rebase-merged branches count as merged.

**Stashes**
- The stash menu has switches for untracked files, keep index and a message, and pops or drops any stash, not only the newest.

**Marks, filtering and snoozing**
- Your own marks: `[marks.<name>]` with a key, icon, colour and sort weight. They show in the flag column and in the Mark menu.
- `/` filters fuzzily, and by marks: `#work`, `!#work`, `#a | #b`. `argus status --filter` takes the same.
- Snooze one issue of a repo (`m z` on its line), not just the whole repo. Mark a repo's owner as a whole (`m o`).

**Fixes**
- `argus fix --auto` keeps fixing each repo until nothing more applies; the Fix menu's fix auto does the same.
- Finished worktrees and stale worktree records are flagged, with fixes to remove or prune them. `submodule-update` puts a moved submodule back.

**Forges**
- The details show a GitHub repo's open pull requests and issues, and each branch's pull request, asked in the background. Forks show their parent's counts.
- Forge names, counts and pull requests are terminal links, in the TUI and `argus status`.

**Status**
- `argus status --details` prints the TUI's details under each repo. The table's columns line up.
- Every issue has an icon in the row, including off the default branch, no remote, and worktree problems.

### Fixed and hardened

- Text from repos and forges can't reach the terminal as escape sequences; only argus's own colours and links pass.
- The forge token goes only to the forge's API. Clones stay in their folder. Discard never takes staged changes.
- Saves keep what another argus wrote meanwhile, keep file permissions and leave no temporary files.
- The TUI draws only when something may have changed, and results show within a frame.

**Full Changelog**: https://github.com/sambrightman/argus/compare/v0.1.0...v0.2.0

## 0.1.0 - 2026-11-12

The first release.

**Full Changelog**: https://github.com/sambrightman/argus/commits/v0.1.0
