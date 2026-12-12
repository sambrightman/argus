# argus

[![CI](https://github.com/sambrightman/argus/actions/workflows/ci.yml/badge.svg)](https://github.com/sambrightman/argus/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/sambrightman/argus/graph/badge.svg)](https://codecov.io/gh/sambrightman/argus)

See which of your many git clones need attention, clean them up, and keep
them (and whole GitHub orgs) up to date. TUI first, CLI for scripts and cron.

```
 argus  15 repos · 8 need attention
    acme/widget                           main                 ↑7
    sambrightman/dotfiles                 master               ↑2 ±1 ?1
    ~/dev/argus                           main                 ±9 ?2
    emacs-mirror/emacs                    @a360712c9d2
    sambrightman/imapclient               allow-sequence-sets  ↑1
    acme/site                             main
      vendor/widget                       @8a624e3
```

Status for 300 repos takes ~0.1s warm: in-process gix reads, parallelised
with rayon. See [DESIGN.md](DESIGN.md) for the survey of existing tools,
language choice and architecture.

## Install

```sh
cargo install argus-git          # the `argus` command (or --path crates/argus-cli)
cd ~/dev && argus     # TUI over the current directory
argus root add ~/dev ~/work   # save roots; then `argus` works from anywhere
```

On Linux, where glibc's allocator can spend much of a scan of many repos
freeing memory, a build with another may be quicker: `cargo install
argus-git --features mimalloc` (or `jemalloc`).

With no roots configured, argus scans the current directory and says so.
From inside a repo it scans the repo too, from its top (through any
superprojects, as `git rev-parse --show-superproject-working-tree` finds
them, and within `GIT_CEILING_DIRECTORIES`), so the repo you're in is
listed even from a subfolder. The TUI starts with the cursor on it.
On first run it writes `~/.config/argus/config.toml`: every setting with
its default and documentation, commented out, generated from the code (so
it can't drift). `argus root add|remove|list` edit it in place, keeping
your comments. With extended files, `root add` appends to the
highest-precedence file that has `roots` or `extend_roots` (where an
addition always takes effect; `extend_roots` if it has both), else starts
`roots` at the top of the main file; `root
remove` takes the directory out of every file that lists it. Each names
the file it edited when it isn't the main one. If `max_depth` stops a scan before the bottom of a tree,
argus warns and names a directory it skipped. It also names a folder
it walked a thousand folders or more into without finding a repo (the
topmost of such a chain), for `exclude_paths` to skip: "walked 1011
folders in ~/dev/data and found no repo: exclude_paths skips it". Only
walks outside repos count: a repo's insides aren't walked unless
`scan_inside_repos`.

## Configuration

A taste (see the generated file for everything):

```toml
extend = ["~/.config/argus/work.toml"]  # read first; this file overrides them
roots = ["~/dev", "~/work"]
extend_exclude_paths = ["build-cache"]  # any list: extend_<name> adds instead of replacing
max_depth = 6                    # levels below each root; 0: no limit

# tags: `repos` are repos or globs on github.com/org/repo, org/repo or
# path; later entries win, ! turns off; tagging in the TUI or `argus tag`
# edits these lists
[tags.favourite]                # built in: sort points 1, `f` in the Tag menu
repos = ["my-org/core-*"]
[tags.pull]                     # built in: what `argus pull` pulls
repos = ["someone/dotfiles", "my-org/*", "!my-org/huge-monorepo"]
[tags.work]                     # your own: a label in the flag column, and a filter
key = "w"                        # in the Tag menu
icon = "W"                       # or by set: { unicode = "◆", nerd = "…", ascii = "*" }
color = "cyan"
sort = 0                         # sort points: repos sort by the sum of their tags'
repos = ["my-org/*"]

[tags.ignore]                   # built in: hidden, and left out of pulls, clones and bulk actions
repos = ["~/dev/scratch/**"]
[tags.ignore.issues]            # what not to flag in repos that stay listed
non_default_branch = ["my-org/legacy@release-*"]  # normally on that branch: another is flagged
detached = ["my-org/pinned@v1.2.0"]        # a tag, its describe, or the commit
behind = ["my-org/big"]          # also no_remote, no_upstream, unpushed_branches, stashes

[concurrency]                    # 0: automatic
disk = 0                         # threads for discovery and status
network = 0                      # fetches, pulls, pushes, clones at once
threading_per_repo = "adaptive"  # threads each status checks files on, read with
                                 # others: by repo size (big ones first), "single"
                                 # (one each), or "default" (gix's, every core each)

[[track]]                        # keep a whole org cloned and pulled
owner = "my-org"
into = "~/work/my-org"
clone = "auto"                   # or "notify": only report new repos
# team = "platform"              # only this team's repos
# include_archived = false
# include_forks = true

[[track]]                        # or a directory of repos: <host>/<owner>/<name>
forge = "dir"                    # mirrors, a file server
host = "/srv/git"
owner = "team"

[fix]
auto = ["push", "push-branches", "switch-default", "reattach", "fast-forward"]  # kinds `x x` / `argus fix` apply without asking

[tools]
git_ui = "lazygit"               # or "emacsclient -t -e '(magit-status)'"

[ui]
theme = "terminal"               # terminal | dark | light | mono
icons = "unicode"                # unicode | nerd (Nerd Font) | ascii
sort = "severity"                # repo order (v o): severity | folder | path | full_name | name
[ui.icon_overrides]              # any icon, by its legend name
pull = "⇣"
[ui.colors]                      # any role: name, #rrggbb, 0-255, "bold red on black"
"tag.favourite" = "yellow"      # a tag: before its own `color`
```

`argus demo` opens the TUI on throwaway sample repos in every state
(dirty, ahead, behind, diverged, mid-merge, detached on a tag, worktrees,
submodules, errors…), deleted when you quit. In the TUI, `v t` and `v i`
cycle themes and icon sets, saving the choice as `[ui] theme` / `icons`
in your config's main file (the demo's choices go with its throwaway
config), and `?` ends with a legend of every icon. Icons cover every symbol argus prints, badges and interface
alike (spinner, marked rows, job results), so `icons = "ascii"` is ASCII
throughout. The `unicode` icons use characters common monospace fonts
have, with a few known gaps; with a Nerd Font, `icons = "nerd"` uses its
glyphs. Override single icons in `[ui.icon_overrides]` if your font has
something you prefer. `argus demo --glyphs` prints every icon, the
punctuation argus uses as text, and alternatives, between bars and
letters (`|◆|M◆M`): a glyph your font lacks is drawn from a fallback
font and may run into its neighbours. `*` marks glyphs that take two
cells in CJK (ambiguous-width) mode.

A detached HEAD shows its tag if the commit has one (`@v1.2 (& 1 more)`
when there are more: annotated tags first, then the highest version);
otherwise where it is relative to the nearest tag in its history, as `git
describe --tags` says (`@v1.2-3-g1a2b3c4`: 3 commits after v1.2), if one is
within `describe_limit` commits (1,000); otherwise the commit id. Opening
the repo's details looks all the way back, in the background, and the
answer then replaces the commit id. Details list the commit, its tags and
the describe line.

Tags (argus's own, on repos; nothing to do with git's) were "marks" in
0.2.0: `[marks.<name>]` is now `[tags.<name>]` (a config still saying
`[marks]` is told so), `argus mark` and `unmark` are `argus tag` and
`untag`, `--mark` is `--tag`, the `mark.<name>` colours are
`tag.<name>`, `--json` says `tags`, and the Tag menu moved from `m` to
`t`.

Tags live in config, a table each (`[tags.<name>]`): favourite, your
own, and the two argus acts on, pull and ignore, which take the same
`key`, `icon`, `color` and `sort` and filter the same way (`#pull`,
`!#ignore`). Tagging a repo in the TUI or with `argus tag`
adds its name to the list (or `!name` to turn off what a pattern says) and
saves the change, keeping the rest of the file as written; `argus untag
--all` removes the repo's own entries, and says which tags patterns (or
a tracked owner, for pull) still give it. A tag shows its icon in the
flag column, in its colour (`[ui] colors` `tag.<name>`, else the theme's
own for it, else its `color`), and repos sort by the sum of their tags'
sort points (favourite's is 1). Ignore excludes pull and the tags with
sort points: ignoring a repo turns them off, tagging it with one of them
stops ignoring it, and where patterns say both, ignore wins; a tag
without points is a label, and stays. A repo's owner can be tagged as a
whole (`t o` in the TUI, `argus tag --owner`): that writes its pattern,
`github.com/acme/*`, so every repo of its follows, clones to come
included. With
extended files, an entry is removed from every file that
lists it, and new entries go where roots do: the highest-precedence file
with the list or its `extend_` form (to keep them in your main file, give
it e.g. `extend_repos = []` under `[tags.favourite]`). Nothing is dropped for
repos that have gone. Snoozes and "new"
flags are kept in `~/.local/state/argus/state.toml`. Tags an older argus
kept there are shown as config lines to copy, and left in place.

Credentials and git behaviour are yours: argus runs `git pull`/`push`/`clone`
itself, so `pull.rebase`, `rebase.autoStash`, hooks, signing, credential
helpers and ssh config all apply. Pulls, clones and branch switches also
check out submodules, whatever `submodule.recurse` says; never over
changes in a submodule (that submodule is left as it was, and reported). GitHub listing uses `GH_TOKEN`,
`GITHUB_TOKEN` or `gh auth token` (for a GitHub Enterprise host:
`GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN` or `gh auth token
--hostname`, as gh does; github.com's token isn't sent to another host). gh keeps a login per host, so github.com and Enterprise hosts each have their own; the environment variables are one for github.com and one for every Enterprise host. To log in from argus: `o l` in the TUI, or `argus forge login [--host HOST]`, which run `gh auth login` (not while a variable gives the token: it would still come first). Clone protocol follows `gh config get git_protocol`.

## TUI keys

Arrows, emacs and vi motions all work at the same time. Prefix keys open
transient-style menus. Press the item key, or move with ↑↓ (or `C-n C-p`; in
lists of things, such as the commits to reset to, `n p j k` too) and press
Enter. A menu
too long for the window scrolls, saying how many items are hidden. A key
for an item out of sight never runs it: it scrolls to it, and pressing it
again runs it.

| keys | |
|---|---|
| `↑↓` `C-p C-n` `j k` | move |
| `n p` | next / previous section, as in magit: every line except diff and commit message lines |
| `M-n M-p` | next / previous repo |
| `PgUp PgDn` `C-v M-v` `C-u C-d` | page |
| `Home End` `M-< M->` `< >` `gg G` | top / bottom (`gg`: the second `g` within 0.3s) |
| `Tab` `Enter` | unfold details: issues, available fixes, branches, then the changes by section as magit has them: `untracked`, `unstaged`, `staged`, each headed by its own line, a file under every section it has changes in (an open diff is followed by a blank line); then stashes, and as magit's status ends, `unpushed (n)`, the current branch's commits on no remote, and `recent commits`, the newest 10 from HEAD (these two only in the TUI, read as they're shown). Tab folds what the line belongs to: on a heading (`branches`, `stashes`, a section of changes, `unpushed`, `recent commits`, a commit's `files`), that group to its heading; on a file, that side's diff; on a hunk, the hunk; on a line something was unfolded to show (a commit's message, a diff under a commit's file) or the blank line after a diff, that again; elsewhere, the repo's details. Further down: an unpushed, behind or detached-commits issue (or a branch with commits on no remote) unfolds into its commits, the uncommitted-paths issue into the sections of changes (the same as below it, to act on from there), a commit or stash into its message and files and each file into its diff, other branches with unpushed work into each branch, an untracked directory into its files (to stage, discard or gitignore one by one), a repo nested in the work tree into its own details (whose keys act on it). Changed words are highlighted (`[ui] refine = "all"`, `"selected"` for the hunk under the cursor, or `"off"`). For a repo on GitHub, opening its details also asks GitHub in the background (one request, with the token `gh` or `GH_TOKEN` gives; `g` asks again; `[ui] forge_info = false` turns it off): a `forge` line with its open issues and pull requests, (for a fork, the counts of the repo it came from, named, with its own after them when it has any), and on each branch its pull request (`#12 open, approved, checks failing` and its title; the one into the repo a fork came from too, and one from a fork that's another remote of the clone). The repo's name, the two counts and each pull request are links (in terminals with hyperlinks: cmd- or ctrl-click), in `argus status --forge` too. For showing only: nothing argus flags or fixes goes by it |
| `Space` | mark or unmark (actions apply to what's marked, else to what the cursor is on): a repo; in the details a changed file, where it's listed (a file under staged and unstaged is marked in one or the other), a hunk of its diff, or an added or removed line. A file is taken only where it's marked (`s` and `K` refuse one marked under staged, `u` one that isn't). A file's mark is its hunks' and lines': they show it, and a hunk or line taken out leaves the rest marked and the file (and hunk) partly marked, shown by a thinner bar (`partly_marked` in `[ui] icon_overrides`). Space on something partly marked unmarks it, then marks it all. What holds marks shows it too: a section's heading, an untracked folder's line, and at the start of the repo's own row (also when its details are folded) the bar for all its changes or the thinner one for some, with a count in the title ("marked in details: 2 files, 1 line in 2 repos"). Marks in details can be in several repos at once. With some in a repo the cursor isn't in, `s`, `u`, `K`, stashing what's marked (`z m`) and `i` name the repos with marks and ask which is meant: the key again for this repo (what's marked in it, or with nothing marked here what the cursor is on), `A` for all repos. (`i` counts only marked untracked files; `z m` offers this repo only when something's marked in it.) And what's taken outside the cursor's repo is said: `K` asks "In acme/app: discard …?", and `s`, `u` and stashing end their message with "in acme/app" (or "in 2 repos"). Space on a section's heading marks or unmarks its files. A marked repo is another thing, shown another way: a `•` before its name, and the name in the `marked_repo` colour An untracked file is marked whole |
| `M` / `U` | mark / unmark all the repos listed (within a filter, those it leaves), wherever the cursor is. They leave alone what's marked in details: there, a file's, a hunk's or a section's own line already takes all of it with `s` `u` `K` |
| `C-g` / Esc | end a region and unmark the files and lines marked in details, in every repo (Esc clears a filter first). Marked repos stay: `U` unmarks those |
| `C-space` | start a region: what it takes is set by where it starts. On a line of a file's diff, the added and removed lines from there to the cursor (unchanged ones ignored, across the file's hunks); on a hunk's own line, whole hunks of the file, from there to the cursor's hunk; on a file's own line (or anywhere in an untracked file's diff, which is taken whole), whole files of its section, from there to the cursor's file. With the cursor past the diff (or section), the region runs to its last (or first) line, hunk or file, and goes on. Its rows are shown by a background (`region` in `[ui.colors]`), as in magit, kept off what has one of its own. `s` `u` `K` `e`, stashing what's marked and `i` take it with anything marked; `C-space` again keeps it as marks, `C-g`/Esc drops it |
| `s` `u` `K` | stage / unstage / discard files: the marked ones, else the one under the cursor in the details, or on a section's own line every file in it, or on the repo's own row (or a row of its details that's none of its changes) the whole repo: all that isn't staged for `s` and `K`, all that is for `u`, asked about first when the repo's details are folded away (`s` under untracked or unstaged, `u` under staged, `K` under untracked or unstaged; the wrong side says what to press instead). In a file's diff, the hunk under the cursor, whichever of its lines that's on (as magit); or just the lines marked with space there, across hunks. Discard drops unstaged changes (the work tree put back as the index has it) and deletes untracked files, or reverses the hunk or line in the work tree; it never touches what's staged, and always asks first, saying which of those it will do. A file with a `textconv` diff program (`diff.<driver>.textconv`) is diffed as that program's output, as `git diff` shows it: for reading, so there the keys act on the whole file `s` and `u` never take a conflicted file (staging one would mark it resolved with its conflict markers in; unstaging would leave the markers as an ordinary change): they leave it out and say so; resolve it first, or `K` puts it back as committed (its question counts them: "unstaged changes to 2 files (1 conflicted)") |
| `+` `-` `0` | more / fewer lines of context around each change in the diffs shown (in the details and under a commit's files), down to none, or back to the repo's `diff.context` (git's 3 if unset); for the repo the cursor is in, for the session, as magit's are for a buffer. With none, hunks and lines aren't staged, discarded, edited or stashed (a patch of them needs context, as in magit); whole files still are. Marked lines and a region stay on their lines, however the hunks change around them |
| `e` | in a diff, edit before staging, as `git add -p`'s `e`: the marked lines (else the hunk under the cursor) open as a patch in git's editor (`GIT_EDITOR`, `core.editor`, `VISUAL`, `EDITOR`); what's saved is staged, or unstaged when they're staged. Only the index changes, so whatever the edit leaves out stays in the work tree's diff. A patch that doesn't apply (or touches more than those files' hunks) asks whether to edit it again; an emptied one changes nothing |
| `i` | **Gitignore** the untracked files marked, else the one whose row the cursor is on (any row of it), else (on a repo's row, a row outside its changes, or the untracked heading) all of the repo's: `t` top-level `.gitignore`, `d` their directory's, `p` `.git/info/exclude` (this clone), `g` global excludes. `a` switches between anchored (`/build/`: this path only, the default) and unanchored (`build/`: the name anywhere); each item shows the rules it adds |
| `/` `C-s` | filter, fuzzily: the letters in order, not necessarily together (`acln` finds `acme/clean`; fzf's `^`, `$`, `'` and `!` work; readline editing). By tags: `#work` has the tag, `!#work` hasn't, `#work \| #home` either (space is AND), mixed with text: `#work api` |
| `a` / `H` | show all / attention only (the default, `[ui] attention_only`); show hidden |
| `g` `C-l` / `R` | refresh statuses / rescan roots (`g` refreshes once 0.3s passes without a second `g`, or at the next key; `C-l` at once). Refreshing every repo shows in the header; a repo refreshed by itself (after a job in it, say) spins on its row too |
| `!` | shell in repo, in a popup over the list: a login shell, as in a new terminal tab, in a terminal inside argus. Every key goes to it but `C-]`, after which `C-]` again or `Esc` hides the popup (the shell carries on: `!` in that repo shows it again; `exit` ends it), arrows resize it, Shift-arrows move it, `z` maximises it or restores it (where it is is kept, as `[ui] shell_popup_place`), and any other key is the shell's. Shift-PgUp and PgDn scroll back through what's scrolled off (Shift-Home and End to the top and bottom), but where a program shows a screen of its own (vim, less). bash is started ahead, when argus is (its login files run then, so its prompt shows at once; `o R` starts it again after a change to them or to the environment; `[ui] preload_shell = false` starts it when it's opened); its history is as if it had started when shown (lines other shells saved meanwhile are there; from bash 4.4). Quitting with shells open asks first: it hangs up on them. `[ui] shell_popup = false`, or `o S`, hands the terminal over instead, as before (TUI suspends; `exit` returns): for what the popup can't do, as show images, pass a clipboard write from vim or tmux on, or take every key a terminal can send. If the popup's shell can't be started, the terminal's handed over, saying why |
| `?` `h` | help |
| `q` `C-c` | quit |
| `F` | **Pull**: `p` selected, `a` all tagged for pull, `c` clone new repos of tracked owners, then pull all tagged |
| `f` | **Fetch**: `f` selected, `a` all shown except hidden. A fetch (or pull) by argus keeps the clone's idea of each remote's default branch the remote's (`refs/remotes/origin/HEAD`, which a plain fetch leaves where the clone found it), unless you've set `fetch.followRemoteHEAD` or `remote.<name>.followRemoteHEAD` yourself; local branches never move. Beside it, `git remote prune --dry-run` asks the remote which of its branches it no longer has (unless your config prunes them anyway): they show as an issue, pruned when you ask (`x o`) |
| `P` | **Push**: `p` push, `u` publish, `b` push other branches, `r` add a remote… |
| `z` | **Stash**, in parts divided by a line, each with the switches that apply to it (from `[stash]`, for the session; a switch shown in two parts is the one switch). First: switches `u` include untracked, `k` keep index, `M` message (ask for one first), then `z` all, `m` marked files, each only where it's marked: a file marked everywhere it's listed goes by its path, which takes all its changes; marked under unstaged alone while it's staged too, its unstaged lines go by themselves; under staged alone, it's refused (`g` is for what's staged). With lines marked, those lines go by themselves, with the lines of any file marked whole beside them: unstaged text changes only, what's staged staying staged. As after `git stash -p`, git pops such a stash only once the file has no other changes of its own, and says so when asked too soon. Then `M` message again and `g` staged (what's staged only, which the other two switches don't apply to). Then `p` pop: what the stash had staged is staged again beside what's staged now (not as `git stash pop --index` does it, which with anything staged fails and unstages it all); when the two conflict, argus asks before popping the files alone, since anything staged and then changed again before stashing would be lost. A pop that would conflict, or leave an untracked file half restored, is refused with nothing changed (git 2.40 or later), `d` drop: the stash under the cursor, else the repo's only one, else one picked from a list (newest first); drop always asks. Each is offered only when there's something for it |
| `c` | **Commit** (prompts for the message): `c` what's staged (offered only when something is), `A` all changes, untracked files included, `a` amend the last commit with what's staged, starting from its summary line (unchanged keeps the message; the body is always kept; says so when the commit is on a remote, as pushing will then need force), `f` fixup: what's staged as a `fixup!` commit of one picked from HEAD's history (starting at HEAD, or the commit under the cursor), for `git rebase --autosquash`; `F` instant fixup: the same, folded in at once (a non-interactive autosquash rebase, uncommitted changes kept; refused for a commit already on a remote, as it rewrites history; a conflict leaves the rebase to finish or abort); `s` squash: a `squash!` commit, asking for the message to add, and `S` instant squash (the messages combined); all offered when something is staged |
| `X` | **Reset** the current branch (one repo at a time): `s` soft (changes stay staged), `m` mixed (unstaged), `k` keep (drops the commits' changes, refusing if uncommitted ones are in the way), `h` hard (drops uncommitted changes too; asks first). Then pick the commit from HEAD's recent history, those on a remote marked; the cursor starts on the commit before HEAD, or, pressed on a commit in the details, on the one before it |
| `b` | **Branch**: `b` checkout a branch: type to narrow the list fuzzily, as `/` does (local branches, then remote ones without a local copy, which creates a local branch tracking it), `C-n`/`C-p` to move, Enter to check it out, `-` checkout the previous branch, `s` spin off (as magit's: the commits the branch's upstream doesn't have go to a new branch, checked out, and the branch goes back to what it shares with its upstream; nothing unpushed, the new branch is made anyway), `S` spin out (the same, staying on the branch; if uncommitted changes would be lost, it spins off instead), `d` switch to default, `r` reattach detached HEAD, `c` create a branch and check it out…: where it starts is picked first, as magit has it (the current branch, or HEAD when detached, which names a detached HEAD's commits; then its upstream, saying if you're ahead or behind; then the other branches, local and remote: one of those becomes its upstream); with several repos selected, at each one's HEAD, `x` delete merged branches…, `k` delete the branch under the cursor in the details… (as magit's `b k`), `f` fast-forward stale branches, `D` change the default branch on the forge (GitHub): `e` to an existing branch (the remote's, picked by typing; where yours of a name is ahead of it, and not behind, a line for yours too, how far ahead, pushed first), `n` to a new branch (named next; where it starts picked first: your current branch, the remote's of it and the default, then your other branches and the remote's; GitHub creates it there, after one of yours is pushed to its own name when the remote hasn't its commit, or published when it isn't there at all, as its line says; one that would need force isn't offered), or `r` rename the default (GitHub moves its open pull requests and branch protection along); each asked about first; done, the repo is fetched to follow it, and (but for a rename) the open pull requests still going into the old default, which GitHub leaves there, are listed (number, title, branch, author, draft) with moving them into the new one asked (local branches stay: then `switch-default` or `rename-to-default`). It needs admin rights on the repo: refused, that's said (`o l` logs in again) |
| `x` | **Fix**: `x` fix once (one fix for each selected repo), `a` the same for all shown except hidden; `X` fix auto (fix after fix until nothing more applies) and `A` the same for all shown; each saying what it would do (and left out when it would do nothing); a dimmed line under them says how many repos they leave out because none of their fixes is in `[fix] auto`, and which fixes those are; then every fix that applies to the selection, with its reason (or how many repos it applies to): `s` stash, `c` commit…, `i` gitignore…, `b` branch…, `p` push, `u` publish, `R` add-remote…, `P` push-branches, `d` switch-default, `n` rename-to-default, `r` reattach, `F` pull, `f` fast-forward, `o` prune-remote-refs…, `D` delete-branches…, `S` submodule-update, `w` prune-worktrees, `W` remove-worktree…, `z` stash-pop, `k` abort…; on a repo whose folder is gone, `g` drops it from the list and `G` rescans. Those marked … ask first. Opened on a fix line in the details, it starts on that fix |
| `t` | **Tag**: each tag by its `key` (`f` favourite, then yours: "tag work" / "untag work"), `p` pull, `i` ignore issues (a menu of the repo's issues and their state), `I` ignore or unignore the repo, `z` snooze (on an issue line in the details, just that issue), `u` unsnooze (on an issue line, just that issue; else the repo and its issues), `a` ack new, `c` clear, `o` the owner (all its repos): its own menu, where each tag, `p` pull and `I` ignore apply to the owner's pattern |
| `o` | **Open**: `s` shell (as `!`), `S` shell with the terminal handed over, `R` restart the shell started ahead, `g` git UI, `e` editor, `w` forge page (on a branch with a pull request, the pull request), `l` log in to the repo's GitHub host with gh (`gh auth login --hostname …`, the terminal handed over; back, its forge is asked again with the new token) |
| `v` | **View**: toggles, expand/collapse all, refresh and rescan, next theme and icon set, `o` the next order repos list in (by severity, the repo folder's own name, full path, `owner/name`, or the repo's own name), all saved in the config; `$` the process log (each job's outcome, under the list); `m` the messages: everything the status line said (after a scan, the count is in the messages and the header, and the status line keeps its keys unless there's more to say), each job's outcome with its output folded under it, and with `-v` each step taken and its time, holding the steps it took (`j` `k` `n` `p` (with or without `C-`) `↑` `↓` move, `C-v` `M-v` `PgDn` `PgUp` by the page, `Home` `End` `M-<` `M->` to the oldest and newest; `Tab` `Enter` fold and unfold, `→` `l` unfold, `←` `h` fold or go to what holds it; `s` the tree with each level slowest first, then every step slowest first, then time by kind, then back (`S` the other way), and `o` in those sorts by own time instead (the cursor stays on its line where the view shows it, else goes to the slowest, or the newest as they happened) (when none of a step's steps ran) or back; a step that took steps says how its time divides, as `30ms scan (own 3ms, sub-steps 27ms overlapping, 45ms summed)`: its own, when none of them ran, theirs, when any did, and theirs added up, more where they ran side by side (sorted by own time, its own leads and its total takes its place); `/` searches, `Esc` clears it; `q` `Esc` `C-g` close) |

## CLI

```sh
argus status [-a|--all] [--hidden] [--filter QUERY] [--tag TAG]…   # repos needing attention; -a: the rest too; QUERY as `/` takes it
argus status --details   # under each repo, what the TUI's details show: issues, fixes (with the command for each), branches, changes, stashes
argus status --forge     # the details, with what GitHub says: open issues and pull requests, and each branch's pull request (asks now, once per repo listed)
argus status --write     # afterwards, refresh the index of repos whose status found files stale (times changed, content not), as `git status` does; without it, a warning names them
argus pull [-n] [--no-clone] [PATTERNS…]
argus fix [-n] [-F] [--auto] [-k KINDS]… [PATTERNS…]   # -k push,stash -k pull: lists combine; -F fetches first; --auto: keep fixing each repo until nothing more applies
argus tag TAG PATTERNS… [--owner]   # TAG: favourite, one of yours, pull or ignore
argus untag TAG PATTERNS… [--owner] | untag --all PATTERNS…   # --all: every tag, and snoozes
argus snooze PATTERNS… --for 3d [--issue ISSUE]…
argus unsnooze PATTERNS… [--issue ISSUE]…
argus ignore-issue ISSUE PATTERNS… [--pin|--no-pin]
argus unignore-issue ISSUE PATTERNS…
argus ack [PATTERNS…]
argus forge list ORG [--team T] [--forge dir --host DIR]
argus forge login [--host HOST]        # gh auth login, for argus to use its token
argus forge default NAME PATTERNS… [--push|--rename|--create [--from BRANCH]] [--move-pulls] [--yes]   # on GitHub; asks first; --push: your NAME first, when it's ahead; --from: yours (pushed to its own name first if need be) or origin/x [current branch]
argus root add [DIRS…] | remove DIRS… | list
argus paths                            # config, state and cache file locations
argus completions bash|zsh|fish|elvish|powershell
```

Every command except the TUI and completions takes `--json`: one JSON
document on stdout (messages and progress stay on stderr). For example
`argus --json fix -n` lists each repo with its `planned` fix, `then`, and
`alternatives`; `argus --json pull` lists each job's `outcome` (`ok`,
`failed`, `skipped`) and a `summary`.

Completions cover commands, options, tags, issues and your repos' names
(`argus tag favourite acme/<Tab>`). The shell asks `argus` for them as you type, so load the
script fresh at shell startup, where it always matches the installed argus:
`source <(argus completions zsh)` in `~/.zshrc` (likewise bash), or
`argus completions fish | source` in `~/.config/fish/config.fish`. Repo
names and tags come from your config (`ARGUS_CONFIG`, or `--config`
earlier on the line), and `--root` earlier on the line replaces its roots,
as when the command runs.

Every command takes `--config FILE` / `--state FILE`, or the environment
variables `ARGUS_CONFIG` / `ARGUS_STATE`, and `--root DIR` (repeatable)
to scan other directories just this once; `--max-depth N` overrides
`max_depth` for one run (0: no limit), `-L` / `--follow-symlinks` follows symlinked
directories (or set `follow_symlinks = true`), and `-x` /
`--one-file-system` keeps each root's scan off other mounts, such as
network shares and external disks (or set `one_file_system = true`).

`-v` / `--verbose` says each step taken and how long it took: config and
state read, the scan, each repo's status and its parts (`open`, `files`,
`branches`, `describe`…), each branch's checks, every git command and
job, forge requests. On stderr, each step by itself as it ends, a part
named with what it's in:

```text
argus:     6ms  status ~/dev/top/m20: files
argus:     8ms  status ~/dev/top/m20
argus:    68ms  statuses of 1 repo
argus:    48ms  statuses of 24 more (submodules and worktrees of those before)
```

In the TUI's messages (`v m`) each step holds those taken in it, folded:
a scan its statuses, a status its parts. `s` there sorts each level of
that tree slowest first, then lists every step slowest first, then
totals their time by kind, for finding out what makes a scan slow.

Anything that permanently loses data asks first: in the TUI a `y/n` in the
status line, in the CLI a prompt on the terminal. `-y` / `--yes` proceeds
without asking (scripts, cron); without a terminal and without `--yes`,
the command refuses and changes nothing. Today that's discarding file
changes (always) and clearing the tags of more than one repo.

Directories whose name starts with `.` are skipped (`skip_hidden`); add
one as a root to scan it, e.g. `argus root add ~/.emacs.d`. `exclude_paths` lists
directories never scanned, like gitignore: without a `/` a pattern is a
directory name at any depth (`node_modules`, `*.egg-info`); starting with
`/` or `~` it's a full path (`~/dev/archive`, `~/src/*/third_party`); any
other with a `/` is below each root (`go/pkg`, in the defaults: the Go
module cache under a root). Roots are always scanned.
The scan stops at each repo; `scan_inside_repos = true` keeps walking its
work tree for repos nested inside (slower; submodules are found from
their parent either way).
To keep scanning repos but hide them, list them in `[tags.ignore] repos`.
Hidden repos (ignored or snoozed; `H` shows them) are never part of a
bulk action such as fetch all or fix all, even while shown; choosing one
explicitly still works. Pulls are the exception for snoozed repos: they're
still kept up to date (an ignored repo is never pulled). For a repo that's normally in a state argus
would flag (always on a release branch, pinned at a tag), ignore just
that issue: the repo stays visible, everything else is still flagged,
the details show the issue dimmed as ignored, and auto-fix leaves that
state alone. Conflicts, operations in progress and commits only a
detached HEAD holds can't be ignored.

Or snooze just one issue for a while: `t z` on its line in the details,
or `argus snooze acme/app --for 3d --issue dirty` (any issue, by kind, so
more stashes or commits stay snoozed). It doesn't count until the snooze
ends, shows dimmed with the time left, and auto-fix leaves its state
alone, as for an ignored one; the repo and its other issues are still
shown. `t u` on the line, or `argus unsnooze acme/app --issue dirty`, ends
it early; plain `argus unsnooze` (or `t u` on the repo) ends the repo's
issue snoozes too.

A daily crontab entry:

```cron
0 8 * * 1-5  ~/.cargo/bin/argus pull >> ~/.local/state/argus/pull.log 2>&1
```

`pull` exits 2 if any job failed.

A clone of a tracked owner's repo that the owner's listing no longer has
is an orphan, and `pull` says what became of it (GitHub is asked about
each): `now other/new-name` when it was renamed or moved to another
owner, `gone from the forge, or out of reach` when it was deleted or the
token can't see it. For a renamed one, `argus pull --yes` (or yes when
asked, at a terminal or in the TUI) points the clone's remote at the new
name, the URL otherwise as it was. A gone one is never touched: the clone
may be the only copy left. `argus tag ignore` hides it.

## What counts as needing attention

Repos needing attention come before clean ones; within each group, by
their tags' sort points (favourites first), then by severity, then by
amount of change:

conflicts / in-progress merge or rebase › commits on a detached HEAD held by no
ref › **unpushed** work (on *no* remote, so a fork branch pushed to `origin`
while tracking `upstream/main` is fine, and work merged into a `main` that
isn't on the remote isn't) › uncommitted changes › upstream
deleted with unmerged work › unpublished branch › other local branches with
unpushed work › detached HEAD › not on default branch (or a finished
worktree) › worktree records whose
folder is gone › remote branches the remote no longer has › stashes › no remote ›
behind upstream (on its own, not counted as needing attention: a pull fixes it).

Fixes are planned from status. Automatic ones are never destructive; the
few that are ask first (below) and are never automatic. `switch-default`
needs a clean tracked tree and nothing unpushed (or the branch merged into the
default branch). `push` (a default auto-fix) is fast-forward only,
and only to a same-named branch, never to a differently named upstream.
Nothing is offered during a conflict.

* **A branch that pulls from another** (`git switch -c feat --track
  origin/main`) is pushed to its own name when `git push` would push it
  there (`push.default = current`, say): `publish` creates `origin/feat`
  while the upstream stays `origin/main`, then `push` keeps it up to date.
  With `push.default` `simple` (git's default) or `upstream`, `git push`
  would refuse or push to `main`, so argus offers neither.
* **A gone upstream** (deleted on the remote, with work that's on no remote)
  gets `publish`: push it again and set the upstream.
* **`push-branches`** pushes other local branches to their existing remote
  branches, as `push` would; it never creates one.
* **`reattach`** switches a detached HEAD to the branch at the same commit
  (the default branch if it's one of them; several others are left to you).
  Not in submodules, where a detached HEAD is normal.
* **Submodules** show in their parent as git shows them: `M` when one is at
  another commit than the parent records, which `commit` records, or
  `submodule-update` puts back (`git submodule update`): offered only when
  nothing is lost, its commit held by a branch or other ref and no changes
  of its own in the way, else shown blocked with why. It also blocks
  `switch-default`. ` m` / ` ?` for changes inside one, which
  are its own to stash, commit or ignore on its own row, not the parent's.
  ` D` when its folder was deleted, which `submodule-update` puts back
  (nothing can be lost); an empty folder is a submodule not checked out,
  which is normal. No stash takes a submodule (git's doesn't).
* **A worktree folder deleted by hand** leaves git's record of it in the
  main repo, and its branch still counts as checked out there (`git
  switch` refuses it). Its row stays, as an error, and the main repo has
  the issue: `x w` on the main repo prunes every such record (`git
  worktree prune`; locked worktrees are left alone), on the worktree's row
  just its own (`git worktree remove <path>`, run in the main repo). The
  row goes once pruned.
* **A repo deleted outside argus** shows as an error at the next refresh,
  so you see it went; the refresh after that (or `x g`, or a rescan, `x
  G` or `R`) drops it from the list. One removed from argus (`x W`)
  simply goes.
* **Squash- and rebase-merged branches count as merged.** A branch whose
  commits aren't in the default branch's history is still merged if
  merging it would change nothing: its changes are already there. argus
  tries that merge in memory (nothing is written to the repo). Such a
  branch isn't "unpushed work" or "upstream gone with unmerged commits",
  can be left with `switch-default`, shows as `merged (squashed or
  rebased)`, and is offered to `b x`. Trying those merges is slow for
  many old branches, so each answer is kept for later runs, as are
  counts of unpushed commits and of how far each branch is ahead of and
  behind its upstream: a file per repo in `~/.cache/argus/repos/`
  (`$XDG_CACHE_HOME`), safe to delete. Not when the default branch has
  since changed the same lines again or reverted them, nor for a branch
  with no net change of its own: those stay as they were. So `b x` may
  offer too little, never a branch whose changes argus hasn't found in
  the default branch.
* **Any other branch** is deleted with `b k`, the cursor on it in the
  details. It asks first, saying what argus knows: the branch is merged;
  its commits are on a remote, so nothing is lost; or they're on no
  remote and argus couldn't find them merged (they may be, in a way it
  can't see), so they'd be lost. It's `git branch -D`, only while the
  branch is at the commit argus looked at; not for the branch you're on.
* **A finished worktree** (a linked one whose branch is merged into the
  default branch and whose upstream is gone, as after a pull request, with
  nothing uncommitted) is flagged instead of "not on default branch", and
  `x W` removes it (`git worktree remove`), asked first: its folder goes,
  ignored files in it too; the branch stays, for `b x`. A branch never
  pushed isn't flagged: it can't be told from one not started yet. Blocked
  when it's locked or has submodules.
* **Repos nested in the work tree** (untracked, not submodules) get
  `gitignore` only: git's stash skips them, and `commit` leaves them out
  rather than add them as embedded repos.
* **Commits on no branch** (a detached HEAD that moved on) get `b c`: a
  branch there, by the name you give. **No remote** gets `P r`: the URL
  you give, added as `origin`. **Untracked files** get `gitignore`: `i`
  on the repo opens the gitignore menu for all of them, to choose the file
  and the kind of rule. Like `commit`, they need input, so they're never
  automatic. The details list them all the same, with the keys that run
  them (`fix  gitignore…  2 untracked path(s)  (i)`).
* **When the remote's default branch moves** (`master` renamed to `main`
  on GitHub), argus's next fetch takes `main` as the default: being on
  `master` is then off the default, and `switch-default` offers `git switch
  main` (creating it from `origin/main` if need be). `rename-to-default`
  (`x n`, only when chosen) instead renames your `master` to `main`,
  tracking `origin/main`, when there's no local `main` and the remote no
  longer has `master` (it was renamed): for work on `master` you'd rather
  keep under the new name. Another branch made the default, with
  `master` still there, isn't a rename: only switching is offered. Once `origin/master` is
  pruned, `delete-branches` offers to delete a `master` left behind.
* **`stash-pop`** pops the newest stash into a work tree with no tracked
  changes, after a trial merge (`git merge-tree`) says it applies without
  conflicts (`z p`; automatic only if listed, and not while any stash is
  ignored). `z d` drops the stash under the cursor in the details, after
  asking, and only if it's still the stash you looked at.
* **Asked first, never automatic:** `x k` aborts the merge, rebase,
  cherry-pick, revert or am in progress (or ends a bisect), losing what it
  did so far; `b x` deletes branches merged into the default branch whose
  upstream is gone or that have none (`git branch -d`, so git double-checks;
  for one merged by squashing or rebasing, which git can't see, `-D`, only
  while it's still at the commit argus checked);
  `x W` removes a finished worktree (below); `x o` prunes the remote
  branches the remote no longer has, as argus's last fetch found
  (`git update-ref -d` on just those: commits only they hold go too).
  In the CLI, `argus fix -k abort`, `-k delete-branches`,
  `-k remove-worktree` or `-k prune-remote-refs` lists every one
  it finds, then asks (`--yes` to skip asking; refused without a terminal).

Pushes that would need force (the branch was rewritten after pushing) are
shown, with why, and never applied.

A fix chosen from a menu runs in the selected repos it applies to; the
status line says what it left out (`running 3 job(s)… · 2 not applicable
· 1 blocked (…)`, `busy` for repos already running something). Kinds that
are never automatic are left out of `[fix] auto`, with a warning.
Fixing once (`x x`, `argus fix`) applies **one** fix: the first kind in
`[fix] auto` (or `-k`, in the order given) that the repo needs. An
unpushed feature branch is pushed by one and switched back to the default
branch by the next. Or snooze it in between (`t z`).
Fix auto (`x X`, `argus fix --auto`) runs the whole sequence in one go:
after each fix the repo's status is read again and the next one chosen
from it, until nothing more applies or a fix fails (never the kinds that
ask first).
Kinds you don't list rank after the ones you do, in the default order:
abort, stash, commit, submodule-update, gitignore, branch, push, publish,
add-remote, push-branches, switch-default, rename-to-default, reattach,
pull, fast-forward, prune-remote-refs, delete-branches, prune-worktrees,
remove-worktree, stash-pop.

`argus fix -n` shows, per repo, the fix this run would apply, then the
chain later runs would continue with, then other fixes available now
(with the `-k` that would allow them):

```
acme/feature: would stash (1 uncommitted path(s))
  then: push (1 commit(s) ahead of origin/feat)
  then: switch main (feat has nothing unpushed)
  alternative: fast-forward dev (dev is 2 behind origin/dev), with -k fast-forward
```

The chain is predicted from status, assuming each step succeeds. The TUI
details show the same (`auto-fix`, `then`, `fix`). Status never fetches,
so "behind" is as of the last fetch (`argus pull`, `f` in the TUI, cron);
`fix --fetch` (`-F`) fetches the selected repos first, with `-n` too.

The `pull` fix on a branch that has diverged from its upstream (commits on both
sides) is only automatic when a trial merge (`git merge-tree`) predicts
no conflicts and your config says whether to merge or rebase
(`pull.rebase`, or `pull.ff`); otherwise `fix -n` says why
(`not automatic: would conflict in README`). `argus pull` fetches such
repos instead of pulling them. Any pull argus runs that still stops with
conflicts is aborted, leaving the repo as it was, autostash included. So is
one git calls a success but whose autostash (`rebase.autoStash`,
`merge.autoStash`) conflicted when re-applied: argus goes back to the commit
from before the pull, puts back any submodules the pull checked out,
and re-applies your changes there.
`pull` isn't in the default `[fix] auto`.

`stash` saves staged, unstaged and untracked changes (not ignored files);
`git stash pop --index` puts them back as they were. `[stash] untracked =
false` leaves untracked files alone, and `keep_index = true` leaves staged
changes in the index after stashing them. `message = true` has the TUI's
stash menu ask for a message first (they're the menu's three switches as
it opens).

Stashes are judged one by one. By default `[tags.ignore.issues] stashes = ["**",
"!**@argus *"]`: your own stashes don't need attention, while those the
stash fix made (`argus <date>`) do until you pop or drop them. An entry
`repo@message` covers the stashes whose message (after git's
`On <branch>: `) matches, glob allowed. Set `stashes = []` to flag every
stash, and use `extend_stashes` to add to the default rather than replace
it (the TUI and `argus tag` do).

In the TUI, `t i` lists the repo's issues that can be ignored, each with
its state: `·` not ignored, `○` ignored for its current value only (pinned:
while on this branch, at this HEAD, for these stash messages), `●` ignored
whatever the value. A digit moves its issue to the next state: not ignored,
then the list's default way of ignoring, then the other, then not ignored
again. Branch and HEAD issues pin by default; stashes don't, so ignoring
them covers later stashes too. `a` ignores each remaining issue its
default way, and `n` stops ignoring them all; each is offered only when it
would change something. The menu stays open to show the result; `q`, Esc
or `C-g` closes it.
`argus ignore-issue` does the same, with `--pin`/`--no-pin`.

Ignoring an issue never hides a fact: the row still shows how far behind
a repo is, how many stashes it has and where HEAD is. Badges that only
warn (no upstream, unpushed branches) go when their issue is ignored.

## Development

```sh
cargo nextest run --workspace     # the tests (~600; real git repos in temp dirs)
cargo clippy --workspace --all-targets
scripts/prune-objects.sh          # macOS: delete the stale debug object files cargo leaves
cargo run -p argus-git-tui --example snapshot -- ~/dev 'jj\t'   # render a frame as text

# after a sizeable batch of work: mutation-test what changed
cargo mutants --in-diff <(git diff <base>) --baseline=skip

# now and then (weekly, before a release)
cargo mutants                                               # everything (hours)
cargo llvm-cov nextest --workspace --html                   # coverage: target/llvm-cov/html
ARGUS_RANDOM_TREES=5000 cargo nextest run --workspace       # more random trees for -L
cargo deny check                  # advisories, licences, duplicate versions, sources
cargo machete                     # unused dependencies
cargo outdated --workspace --root-deps-only
cargo bench -p argus-git-core -- --save-baseline before    # criterion; after a change:
cargo bench -p argus-git-core -- --baseline before          # compare (likewise -p argus-git-tui)
scripts/bench-cli.sh              # hyperfine: whole commands on 200 generated repos (--help)
```

CI (GitHub Actions) runs the tests on Linux and macOS, plus clippy, rustdoc,
cargo-deny, cargo-machete, coverage and the `--in-diff` mutants, on every
push and PR, and the full mutation run weekly: see DESIGN.md §8a.

Tools: `cargo install --locked cargo-nextest cargo-llvm-cov cargo-mutants
cargo-deny cargo-machete cargo-outdated` and `brew install hyperfine`, and `rustup component add
llvm-tools-preview` for coverage. Settings: `.config/nextest.toml`,
`.cargo/mutants.toml`, `deny.toml`. Plain `cargo test` works too (nextest
is faster and stops at the first failure). On macOS, list your terminal
under System Settings → Privacy & Security → Developer Tools: otherwise
macOS scans every freshly built test binary before it runs, adding about
30 s after each rebuild.

Tests build real repositories with the `git` CLI under an isolated git config
(`argus_core::testkit`), with local bare repos standing in for GitHub. Each
detector is tested together with its inverse.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in argus
by you, as defined in the Apache-2.0 license, shall be dual licensed as
above, without any additional terms or conditions.
