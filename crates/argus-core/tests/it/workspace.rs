//! Workspace: discovery + status + flags + ordering, and pull end-to-end
//! against local bare "forge" repositories.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use argus_core::attention::Issue;
use argus_core::config::Config;
use argus_core::discover::RepoKind;
use argus_core::forge::{Protocol, RemoteRepo};
use argus_core::identity::RepoId;
use argus_core::ops::Op;
use argus_core::paths::contract_tilde;
use argus_core::pull::{plan_tracks, plan_updates};
use argus_core::runner::{Event, run_jobs};
use argus_core::state::State;
use argus_core::testkit::{Sandbox, commit, commit_at, git, touch_back, write};
use argus_core::{ViewFilter, Workspace};

fn ws(sb: &Sandbox, extra: &str) -> Workspace {
    let cfg = format!("roots = ['{}']\n{extra}", sb.path("dev").display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.scan();
    w
}

fn names(w: &Workspace, f: ViewFilter) -> Vec<String> {
    w.ordered(f)
        .into_iter()
        .map(|i| w.entries[i].display_name())
        .collect()
}

const ALL: ViewFilter = ViewFilter {
    attention_only: false,
    show_hidden: true,
};
const DEFAULT: ViewFilter = ViewFilter {
    attention_only: false,
    show_hidden: false,
};
const ATTN: ViewFilter = ViewFilter {
    attention_only: true,
    show_hidden: false,
};

#[test]
fn identities_and_keys() {
    let sb = Sandbox::new();
    sb.remote("acme", "a");
    sb.clone_as_github("acme", "a", "dev/acme/a");
    sb.init("dev/local");
    let w = ws(&sb, "");
    assert_eq!(w.entries.len(), 2);
    let a = w
        .entries
        .iter()
        .find(|e| e.path.ends_with("acme/a"))
        .unwrap();
    assert_eq!(a.id, Some(RepoId::new("github.com", "acme", "a")));
    assert_eq!(a.key, "github.com/acme/a");
    assert_eq!(a.display_name(), "acme/a");
    let l = w
        .entries
        .iter()
        .find(|e| e.path.ends_with("local"))
        .unwrap();
    assert_eq!(l.id, None);
    assert_eq!(l.key, l.path.display().to_string());
}

#[test]
/// Unclean before clean; within each, favourites first, then severity,
/// amount of change and name.
fn ordering_attention_then_favourites_then_severity_then_changes_then_name() {
    let sb = Sandbox::new();
    for n in [
        "clean-b",
        "clean-a",
        "dirty1",
        "dirty3",
        "fav",
        "fav-dirty",
        "conflict",
    ] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    write(&sb.path("dev/dirty1"), "x", "1");
    write(&sb.path("dev/fav-dirty"), "x", "1");
    for f in ["x", "y", "z"] {
        write(&sb.path("dev/dirty3"), f, "1");
    }
    let c = sb.path("dev/conflict");
    git(&c, &["switch", "-q", "-c", "o"]);
    write(&c, "README", "o");
    commit(&c, "o");
    git(&c, &["switch", "-q", "main"]);
    write(&c, "README", "m");
    commit(&c, "m");
    assert!(!argus_core::testkit::git_may_fail(&c, &["merge", "o"]));

    let w = ws(&sb, "tags.favourite.repos = ['acme/fav*']");
    assert_eq!(
        names(&w, DEFAULT),
        vec![
            "acme/fav-dirty",
            "acme/conflict",
            "acme/dirty3",
            "acme/dirty1",
            "acme/fav",
            "acme/clean-a",
            "acme/clean-b"
        ]
    );
    assert_eq!(
        names(&w, ATTN),
        vec![
            "acme/fav-dirty",
            "acme/conflict",
            "acme/dirty3",
            "acme/dirty1"
        ],
        "clean favourite is not attention"
    );
}

#[test]
fn ignored_and_snoozed_hidden_by_default() {
    let sb = Sandbox::new();
    for n in ["keep", "gone", "nap"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    let mut w = ws(&sb, "tags.ignore.repos = ['acme/gone']");
    w.state.snoozed.insert(
        "github.com/acme/nap".into(),
        "2999-01-01T00:00:00Z".parse().unwrap(),
    );
    w.resolve_flags();
    assert_eq!(names(&w, DEFAULT), vec!["acme/keep"]);
    assert_eq!(names(&w, ALL).len(), 3);
}

#[test]
fn worktrees_and_submodules_become_children() {
    let sb = Sandbox::new();
    let lib = sb.init("libsrc");
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    git(
        &app,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "lib",
        ],
    );
    commit(&app, "sub");
    // worktree outside any root: must still be found via its main repo
    let wt = sb.path("elsewhere/app-wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    let w = ws(&sb, "");
    let order = w.ordered(ALL);
    let kinds: Vec<_> = order
        .iter()
        .map(|&i| (w.entries[i].kind, w.depth(i)))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (RepoKind::Main, 0),
            (RepoKind::Worktree, 1),
            (RepoKind::Submodule, 1)
        ]
    );
    for &i in &order[1..] {
        assert_eq!(w.entries[i].parent.as_deref(), Some(app.as_path()));
    }
    // children are named compactly: relative to the parent, else by directory name
    let names: Vec<_> = order[1..]
        .iter()
        .map(|&i| w.entries[i].display_name())
        .collect();
    assert_eq!(names, vec!["app-wt", "lib"]);
    // what a change in a child may change the status of
    let lib = app.join("lib");
    assert_eq!(w.with_parents(&lib), [lib.clone(), app.clone()]);
    assert_eq!(w.with_parents(&app), std::slice::from_ref(&app));
    // a loop of parents, should one ever be recorded, is cut
    let mut w = w;
    let i = w.index_of(&app).unwrap();
    w.entries[i].parent = Some(lib.clone());
    assert_eq!(w.with_parents(&lib), [lib, app]);
}

#[test]
fn hidden_parent_shown_when_child_needs_attention() {
    // inverse of hiding: a visible child keeps its parent row for context
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    let wt = sb.path("dev/app-wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    write(&wt, "dirty", "x");
    let w = ws(&sb, "");
    let n = names(&w, ATTN);
    assert_eq!(n.len(), 2, "{n:?}");
    assert_eq!(n[0], "acme/app");
}

#[test]
fn errors_are_entries_not_failures() {
    let sb = Sandbox::new();
    let broken = sb.path("dev/broken");
    std::fs::create_dir_all(broken.join(".git")).unwrap(); // not a valid git dir
    sb.init("dev/ok");
    let w = ws(&sb, "");
    let b = w.entries.iter().find(|e| e.path == broken).unwrap();
    assert!(b.error().is_some());
    assert!(b.needs_attention());
    assert_eq!(names(&w, ATTN)[0], b.display_name());
    // the entry shows its path; the error doesn't repeat it
    let e = b.error().unwrap();
    assert!(!e.contains(&*broken.to_string_lossy()), "{e}");
    assert!(e.contains("does not appear to be a git repository"), "{e}");
    // and why: gix's cause, not left out, on a line of its own (the row
    // says the first)
    assert_eq!(
        e.lines().nth(1).map(|l| l.contains("Missing HEAD")),
        Some(true),
        "{e}"
    );
    assert!(!e.starts_with([' ', '"', ':']), "{e:?}");
}

#[test]
fn pull_pulls_repos_tagged_for_pull_snoozed_too_but_not_ignored() {
    let sb = Sandbox::new();
    for n in ["s1", "s2", "nopull", "excl"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
        sb.advance_remote("acme", n, "new");
    }
    sb.init("dev/local");
    let mut w = ws(
        &sb,
        "tags.pull.repos = ['acme/*', '!acme/nopull', '**/local']\ntags.ignore.repos = ['acme/excl']",
    );
    // snoozed: hidden for a while, still kept up to date
    let s2 = w
        .entries
        .iter()
        .position(|e| e.path.ends_with("s2"))
        .unwrap();
    let k = w.entries[s2].key.clone();
    w.state.snoozed.insert(
        k,
        jiff::Timestamp::now() + jiff::SignedDuration::from_hours(1),
    );
    w.resolve_flags();
    assert!(w.entries[s2].flags.snoozed && w.entries[s2].flags.pull);
    let jobs = plan_updates(&w);
    let mut labels: Vec<_> = jobs.iter().map(|j| j.label.clone()).collect();
    labels.sort();
    assert_eq!(
        labels,
        vec!["pull acme/s1", "pull acme/s2"],
        "no remote => nothing to pull"
    );

    let events = Mutex::new(vec![]);
    let res = run_jobs(&jobs, 4, &AtomicBool::new(false), &|e| {
        events.lock().unwrap().push(e)
    });
    assert!(
        res.iter().all(|r| r.as_ref().is_some_and(|o| o.success)),
        "{res:?}"
    );
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, Event::Finished { .. }))
            .count(),
        2
    );
    assert!(sb.path("dev/s1/new").exists());
    assert!(!sb.path("dev/nopull/new").exists());
    assert!(!sb.path("dev/excl/new").exists());
}

#[test]
fn pull_uses_fetch_when_pull_is_impossible() {
    let sb = Sandbox::new();
    sb.remote("acme", "d");
    let r = sb.clone_as_github("acme", "d", "dev/d");
    git(&r, &["checkout", "-q", "--detach"]);
    let w = ws(&sb, "tags.pull.repos = ['acme/*']");
    assert_eq!(plan_updates(&w)[0].op, Op::Fetch);
}

#[test]
fn pull_honours_user_config_autostash() {
    // We don't implement integration; git + the user's settings do.
    let sb = Sandbox::new();
    sb.remote("acme", "r");
    let r = sb.clone_as_github("acme", "r", "dev/r");
    sb.advance_remote("acme", "r", "remote-file");
    write(&r, "README", "local edit\n");
    git(&r, &["config", "pull.rebase", "true"]);
    git(&r, &["config", "rebase.autoStash", "true"]);
    let o = argus_core::ops::run(&r, &Op::Pull);
    assert!(o.success, "{}", o.output);
    assert!(r.join("remote-file").exists());
    assert_eq!(
        std::fs::read_to_string(r.join("README")).unwrap(),
        "local edit\n"
    );

    // inverse: without autostash a dirty rebase-pull is refused by git, and we report it
    sb.advance_remote("acme", "r", "remote-2");
    git(&r, &["config", "rebase.autoStash", "false"]);
    git(&r, &["add", "README"]);
    let o = argus_core::ops::run(&r, &Op::Pull);
    assert!(!o.success);
    assert!(!r.join("remote-2").exists());
}

fn listing(sb: &Sandbox, owner: &str, names: &[(&str, bool, bool)]) -> Vec<RemoteRepo> {
    names
        .iter()
        .map(|(n, archived, fork)| {
            let url = sb
                .path(&format!("forge/{owner}/{n}.git"))
                .display()
                .to_string();
            RemoteRepo {
                id: RepoId::new("github.com", owner, *n),
                ssh_url: url.clone(),
                https_url: url,
                archived: *archived,
                fork: *fork,
                default_branch: Some("main".into()),
                description: None,
            }
        })
        .collect()
}

#[test]
fn track_clones_missing_and_reports_orphans() {
    let sb = Sandbox::new();
    for n in ["have", "missing", "old", "forked", "secret"] {
        sb.remote("acme", n);
    }
    sb.clone_as_github("acme", "have", "dev/acme/have");
    sb.remote("acme", "deleted");
    sb.clone_as_github("acme", "deleted", "dev/acme/deleted");
    sb.remote("acme", "vendored");
    sb.clone_as_github("acme", "vendored", "dev/acme/have/vendored");
    let mut w = ws(
        &sb,
        &format!(
            "tags.ignore.repos = ['acme/secret']\n[[track]]\nowner='acme'\ninclude_forks=false\ninto='{}'",
            sb.path("dev/acme").display()
        ),
    );
    let mut l = BTreeMap::new();
    l.insert(
        "github.com/acme".to_string(),
        listing(
            &sb,
            "acme",
            &[
                ("have", false, false),
                ("missing", false, false),
                ("old", true, false),
                ("forked", false, true),
                ("secret", false, false),
            ],
        ),
    );
    // a repo nested in another, unlisted, is no orphan: it's not a clone
    // of the owner's that argus made or keeps
    let nested = w.nested(&sb.path("dev/acme/have"), "vendored").unwrap();
    assert!(w.entries[nested].id.is_some());
    let plan = plan_tracks(&w, &l, Protocol::Https);
    let clones: Vec<_> = plan.clones().map(|j| j.label.clone()).collect();
    assert_eq!(
        clones,
        vec!["clone acme/missing"],
        "archived, forks, ignored and existing skipped"
    );
    let orphans: Vec<_> = plan.orphans.iter().map(|o| o.path.clone()).collect();
    assert_eq!(orphans, vec![sb.path("dev/acme/deleted")]);
    let o = &plan.orphans[0];
    assert_eq!(
        (o.id.slug(), o.forge.as_str()),
        ("acme/deleted".into(), "github")
    );
    // not asked yet: only that the listing hasn't got it
    assert_eq!(o.describe(), "no longer listed by the forge");
    assert!(plan.missing.is_empty());

    let res = run_jobs(&plan.jobs, 2, &AtomicBool::new(false), &|_| {});
    assert!(res[0].as_ref().unwrap().success, "{:?}", res[0]);
    assert!(sb.path("dev/acme/missing/README").exists());
}

#[test]
fn track_notify_mode_and_occupied_destination() {
    let sb = Sandbox::new();
    sb.remote("acme", "a");
    sb.remote("acme", "b");
    std::fs::create_dir_all(sb.path("dev/acme/b")).unwrap(); // something already there
    let into = sb.path("dev/acme").display().to_string();
    let l = BTreeMap::from([(
        "github.com/acme".to_string(),
        listing(&sb, "acme", &[("a", false, false), ("b", false, false)]),
    )]);

    let w = ws(
        &sb,
        &format!("[[track]]\nowner='acme'\nclone='notify'\ninto='{into}'"),
    );
    let plan = plan_tracks(&w, &l, Protocol::Https);
    assert_eq!(plan.jobs.len(), 0);
    assert_eq!(plan.missing.len(), 2);

    let w = ws(&sb, &format!("[[track]]\nowner='acme'\ninto='{into}'"));
    let plan = plan_tracks(&w, &l, Protocol::Https);
    assert_eq!(plan.jobs.len(), 1, "a only");
    assert_eq!(
        plan.missing
            .iter()
            .map(|r| r.id.name.as_str())
            .collect::<Vec<_>>(),
        vec!["b"]
    );
}

#[test]
fn track_without_listing_does_nothing() {
    // e.g. the forge API failed: must not report every local repo as orphaned
    let sb = Sandbox::new();
    sb.remote("acme", "a");
    sb.clone_as_github("acme", "a", "dev/a");
    let w = ws(&sb, "[[track]]\nowner='acme'");
    let plan = plan_tracks(&w, &BTreeMap::new(), Protocol::Https);
    assert!(plan.jobs.is_empty() && plan.orphans.is_empty() && plan.missing.is_empty());
}

#[test]
fn runner_serialises_a_family_and_stops_it_on_failure() {
    let sb = Sandbox::new();
    sb.remote("acme", "a");
    let a = sb.clone_as_github("acme", "a", "dev/a");
    let jobs = vec![
        argus_core::pull::Job {
            path: sb.path("nowhere"),
            op: Op::Fetch,
            family: a.clone(),
            label: "bad".into(),
        },
        argus_core::pull::Job {
            path: a.clone(),
            op: Op::Fetch,
            family: a.clone(),
            label: "never".into(),
        },
    ];
    let res = run_jobs(&jobs, 8, &AtomicBool::new(false), &|_| {});
    assert!(!res[0].as_ref().unwrap().success);
    assert!(res[1].is_none(), "second job in a failed family is skipped");
}

#[test]
fn runner_cancel_prevents_new_jobs() {
    let sb = Sandbox::new();
    let a = sb.init("dev/a");
    let jobs = vec![argus_core::pull::Job {
        path: a.clone(),
        op: Op::Fetch,
        family: a,
        label: "x".into(),
    }];
    let res = run_jobs(&jobs, 1, &AtomicBool::new(true), &|_| {});
    assert!(res[0].is_none());
}

struct FakeForge(Vec<RemoteRepo>, bool);

impl argus_core::forge::Forge for FakeForge {
    fn kind(&self) -> &str {
        "fake"
    }
    fn host(&self) -> &str {
        "github.com"
    }
    fn list(
        &self,
        _owner: &str,
        _team: Option<&str>,
    ) -> Result<Vec<RemoteRepo>, argus_core::forge::ForgeError> {
        if self.1 {
            Err(argus_core::forge::ForgeError::Auth("nope".into()))
        } else {
            Ok(self.0.clone())
        }
    }
}

#[test]
fn full_track_pull_flags_new_clones_and_team_membership() {
    let sb = Sandbox::new();
    sb.remote("acme", "fresh");
    sb.remote("acme", "have");
    sb.clone_as_github("acme", "have", "dev/acme/have");
    let into = sb.path("dev/acme").display().to_string();
    let mut w = ws(
        &sb,
        &format!("[[track]]\nowner='acme'\nteam='core'\ninto='{into}'"),
    );
    let have = w.entries[0].path.clone();
    assert!(
        !w.get(&have).unwrap().flags.pull,
        "team membership unknown before listing"
    );

    let list = listing(
        &sb,
        "acme",
        &[("fresh", false, false), ("have", false, false)],
    );
    let factory = move |_: &str,
                        _: &str|
          -> Result<
        Box<dyn argus_core::forge::Forge>,
        argus_core::forge::ForgeError,
    > { Ok(Box::new(FakeForge(list.clone(), false))) };
    let listings = argus_core::pull::list_tracks(&mut w, &factory);
    assert!(listings.errors.is_empty());
    assert!(w.get(&have).unwrap().flags.pull, "membership now known");
    assert!(w.state.tracks["github.com/acme#core"].listed_at.is_some());

    let plan = plan_tracks(&w, &listings.repos, listings.protocol);
    let res = run_jobs(&plan.jobs, 2, &AtomicBool::new(false), &|_| {});
    let added = argus_core::pull::record_clones(&mut w, &plan.jobs, &res);
    assert_eq!(added, vec![sb.path("dev/acme/fresh")]);
    let fresh = w.get(&added[0]).unwrap();
    assert!(fresh.flags.new, "fresh clones are highlighted");
    assert!(fresh.needs_attention());
    // the clone came from a local path, so its key is its path; either way it's in state.new
    assert!(w.state.new.contains(&fresh.key));
    assert!(
        !w.get(&have).unwrap().flags.new,
        "existing clones are not new"
    );
}

#[test]
fn failed_listing_is_reported_and_keeps_old_membership() {
    let sb = Sandbox::new();
    let mut w = ws(&sb, "[[track]]\nowner='acme'\nteam='core'");
    w.state
        .tracks
        .entry("github.com/acme#core".into())
        .or_default()
        .repos
        .insert("github.com/acme/x".into());
    let factory = |_: &str,
                   _: &str|
     -> Result<Box<dyn argus_core::forge::Forge>, argus_core::forge::ForgeError> {
        Ok(Box::new(FakeForge(vec![], true)))
    };
    let l = argus_core::pull::list_tracks(&mut w, &factory);
    assert_eq!(l.errors.len(), 1);
    assert!(l.errors[0].1.contains("nope"));
    assert_eq!(
        w.state.tracks["github.com/acme#core"].repos.len(),
        1,
        "not wiped by a failure"
    );
}

#[test]
fn pull_fetches_instead_when_a_pull_would_not_be_clean() {
    let sb = Sandbox::new();
    for (n, conflict) in [("clean", false), ("conflict", true), ("busy", true)] {
        let r = sb.diverged("acme", n, &format!("dev/{n}"), conflict);
        git(&r, &["config", "pull.rebase", "false"]);
    }
    let _ = std::process::Command::new("git")
        .current_dir(sb.path("dev/busy"))
        .args(["merge", "-q", "@{u}"])
        .envs(argus_core::testkit::subprocess_env(&sb.root()))
        .output()
        .unwrap();
    let w = ws(&sb, "tags.pull.repos = ['acme/*']");
    let mut labels: Vec<_> = plan_updates(&w).into_iter().map(|j| j.label).collect();
    labels.sort();
    assert_eq!(
        labels,
        ["fetch acme/busy", "fetch acme/conflict", "pull acme/clean"]
    );
}

#[test]
fn tagging_edits_the_config_lists() {
    use argus_core::rules::Tag;
    let sb = Sandbox::new();
    for n in ["app", "lib", "big"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    sb.init("dev/local");
    let mut w = ws(&sb, "tags.pull.repos = ['acme/*']");
    let at = |w: &Workspace, name: &str| {
        w.entries
            .iter()
            .position(|e| e.display_name().ends_with(name))
            .unwrap()
    };
    let (app, lib, big, local) = (at(&w, "app"), at(&w, "lib"), at(&w, "big"), at(&w, "local"));
    // on: the repo's identity is added, and flags follow
    w.set_tag(&[app, lib], Tag::Label(0), true).unwrap();
    assert_eq!(
        w.config.tags["favourite"].repos,
        ["github.com/acme/app", "github.com/acme/lib"]
    );
    assert!(w.entries[app].flags.has("favourite") && !w.entries[big].flags.has("favourite"));
    // a repo without an identity is named by its path
    w.set_tag(&[local], Tag::Ignore, true).unwrap();
    assert_eq!(
        w.config.tags["ignore"].repos,
        [contract_tilde(&w.entries[local].path)]
    );
    assert!(w.entries[local].flags.ignored);
    // off against a pattern: a `!` entry
    w.set_tag(&[big], Tag::Pull, false).unwrap();
    assert_eq!(
        w.config.tags["pull"].repos,
        ["acme/*", "!github.com/acme/big"]
    );
    assert!(!w.entries[big].flags.pull && w.entries[app].flags.pull);
    // tagged: repos with entries of their own (patterns don't count)
    assert_eq!(w.tagged_count(&[app, lib, big, local]), 4);
    assert_eq!(w.tagged_count(&[app]), 1);
    // clearing: own entries go, patterns decide again
    w.clear_tags(&[app, big]).unwrap();
    assert_eq!(w.config.tags["favourite"].repos, ["github.com/acme/lib"]);
    assert_eq!(w.config.tags["pull"].repos, ["acme/*"]);
    assert!(w.entries[big].flags.pull && !w.entries[app].flags.has("favourite"));
    assert_eq!(w.tagged_count(&[app, big]), 0);
}

#[test]
fn untagging_a_tracked_repo_for_pull_writes_a_bang() {
    use argus_core::rules::Tag;
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    sb.clone_as_github("acme", "app", "dev/app");
    let mut w = ws(&sb, "[[track]]\nowner='acme'");
    assert!(w.entries[0].flags.pull, "tracked: pulled by default");
    // tracking's default is pull's only: favourite gets an entry as usual
    w.set_tag(&[0], Tag::Label(0), true).unwrap();
    assert_eq!(w.config.tags["favourite"].repos, ["github.com/acme/app"]);
    w.set_tag(&[0], Tag::Pull, false).unwrap();
    assert_eq!(w.config.tags["pull"].repos, ["!github.com/acme/app"]);
    assert!(!w.entries[0].flags.pull);
    w.set_tag(&[0], Tag::Pull, true).unwrap();
    assert!(w.config.tags["pull"].repos.is_empty() && w.entries[0].flags.pull);
}

#[test]
fn tags_of_missing_repos_stay_in_config() {
    let sb = Sandbox::new();
    sb.init("dev/app");
    let mut w = ws(&sb, "tags.favourite.repos = ['/elsewhere/gone', 'acme/*']");
    w.scan();
    std::fs::remove_dir_all(sb.path("dev/app")).unwrap();
    w.scan();
    assert!(w.entries.is_empty());
    assert_eq!(
        w.config.tags["favourite"].repos,
        ["/elsewhere/gone", "acme/*"]
    );
}

#[test]
fn skip_matches_names_anywhere_and_paths_with_a_slash() {
    let sb = Sandbox::new();
    for r in [
        "keep",
        "archive/old",
        "archive2/x",
        "a/vendored/v",
        "deep/er/vendored/w",
        "py/lib.egg-info/r",
        "sub/rel/r",
        "sub/relx/r",
    ] {
        sb.init(&format!("dev/{r}"));
    }
    let dev = sb.path("dev").display().to_string();
    let found = |extra: &str| -> Vec<String> {
        let w = ws(&sb, extra);
        let real = std::fs::canonicalize(sb.path("dev")).unwrap();
        let mut v: Vec<String> = w
            .entries
            .iter()
            .map(|e| e.path.strip_prefix(&real).unwrap().display().to_string())
            .collect();
        v.sort();
        v
    };
    let all = found("exclude_paths = []");
    assert_eq!(all.len(), 8, "{all:?}");
    // no slash: a directory name (globs allowed) at any depth
    let v = found("exclude_paths = ['vendored', '*.egg-info']");
    assert!(
        !v.iter()
            .any(|p| p.contains("vendored") || p.contains("egg-info")),
        "{v:?}"
    );
    assert_eq!(v.len(), 5, "{v:?}");
    // a trailing slash still means a name
    assert_eq!(found("exclude_paths = ['vendored/']").len(), 6);
    // absolute (or ~) paths, globs allowed; siblings sharing a prefix stay
    let v = found(&format!(
        "exclude_paths = ['{dev}/archive', '{dev}/*/vendored']"
    ));
    assert!(
        v.contains(&"archive2/x".into()) && !v.contains(&"archive/old".into()),
        "{v:?}"
    );
    assert!(!v.contains(&"a/vendored/v".into()), "{v:?}");
    assert!(
        v.contains(&"deep/er/vendored/w".into()),
        "* is one level: {v:?}"
    );
    // relative with a slash: below each root
    let v = found("exclude_paths = ['sub/rel']");
    assert!(
        !v.contains(&"sub/rel/r".into()) && v.contains(&"sub/relx/r".into()),
        "{v:?}"
    );
    // patterns through a symlink match the real paths scans walk
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(sb.path("dev"), sb.path("link")).unwrap();
        let link = sb.path("link").display().to_string();
        let v = found(&format!("exclude_paths = ['{link}/archive']"));
        assert!(!v.contains(&"archive/old".into()), "{v:?}");
    }
    // roots are always scanned, as with hidden directories
    for skip in [format!("'{dev}/archive'"), "'archive'".into()] {
        let cfg = format!("roots = ['{dev}/archive']\nexclude_paths = [{skip}]");
        let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
        w.scan();
        assert_eq!(w.entries.len(), 1, "{skip}");
    }
    // bad patterns are config errors
    let cfg = "exclude_paths = ['~/dev/[oops']";
    let Err(err) = Workspace::new(Config::parse(cfg).unwrap(), State::default()) else {
        panic!("bad pattern accepted");
    };
    assert!(err.to_string().contains("[oops"), "{err}");
}

#[test]
fn default_skip_includes_the_go_module_cache_below_each_root() {
    let sb = Sandbox::new();
    sb.init("dev/go/pkg/mod/github.com/x/y");
    sb.init("dev/go/src/mine");
    sb.init("dev/other/go/pkg/r");
    let config = Config {
        roots: vec![sb.path("dev")],
        ..Config::default()
    };
    let mut w = Workspace::new(config, State::default()).unwrap();
    w.scan();
    let mut v: Vec<String> = w.entries.iter().map(|e| e.display_name()).collect();
    v.sort();
    assert!(!v.iter().any(|n| n.contains("go/pkg/mod")), "{v:?}");
    assert!(v.iter().any(|n| n.ends_with("go/src/mine")), "{v:?}");
    // only directly below a root, as relative patterns are
    assert!(v.iter().any(|n| n.ends_with("other/go/pkg/r")), "{v:?}");
}

#[test]
fn status_runs_on_a_pool_of_the_given_size() {
    use argus_core::workspace::in_pool;
    assert_eq!(in_pool(2, rayon::current_num_threads), 2);
    assert_eq!(in_pool(3, rayon::current_num_threads), 3);
}

#[test]
fn an_ignored_issue_stops_counting_and_a_pin_to_another_value_doesnt() {
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    git(&r, &["switch", "-q", "-c", "feat"]);
    commit(&r, "feat");
    git(&r, &["push", "-q", "-u", "origin", "feat"]);
    let entry = |extra: &str| ws(&sb, extra).entries[0].clone();
    let e = entry("");
    assert!(e.issues.contains(&Issue::NonDefaultBranch) && e.needs_attention());
    let e = entry("[tags.ignore.issues]\nnon_default_branch = ['acme/w@feat']");
    assert!(
        !e.issues.contains(&Issue::NonDefaultBranch),
        "{:?}",
        e.issues
    );
    assert_eq!(e.ignored_issues, [Issue::NonDefaultBranch]);
    assert!(!e.needs_attention());
    assert!(!e.flags.hidden(), "still shown: only the issue is ignored");
    // pinned to another branch: this one is flagged
    let e = entry("[tags.ignore.issues]\nnon_default_branch = ['acme/w@release']");
    assert!(e.issues.contains(&Issue::NonDefaultBranch) && e.ignored_issues.is_empty());
}

#[test]
fn fix_kinds_leave_out_those_undoing_an_ignored_state() {
    use argus_core::fix::FixKind;
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    git(&r, &["switch", "-q", "-c", "feat"]);
    let kinds = [FixKind::SwitchDefault, FixKind::Push];
    let e = ws(&sb, "[tags.ignore.issues]\nnon_default_branch = ['acme/w']").entries[0].clone();
    assert_eq!(e.fix_kinds(&kinds), [FixKind::Push]);
    let e = ws(&sb, "").entries[0].clone();
    assert_eq!(e.fix_kinds(&kinds), kinds);
}

#[test]
fn ignoring_an_issue_through_the_workspace_pins_it_and_resolves_it() {
    use argus_core::rules::IssueList;
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    git(&r, &["switch", "-q", "-c", "feat"]);
    let mut w = ws(&sb, "");
    w.set_issue_ignored(&[0], IssueList::NonDefaultBranch, true, None)
        .unwrap();
    assert_eq!(
        w.config.ignore_issues().non_default_branch,
        ["github.com/acme/w@feat"]
    );
    assert_eq!(w.entries[0].ignored_issues, [Issue::NonDefaultBranch]);
    w.set_issue_ignored(&[0], IssueList::NonDefaultBranch, false, None)
        .unwrap();
    assert!(w.config.ignore_issues().non_default_branch.is_empty());
    assert!(w.entries[0].issues.contains(&Issue::NonDefaultBranch));
}

#[test]
fn detached_values_are_its_tags_describe_and_commit() {
    use argus_core::rules::IssueList;
    let sb = Sandbox::new();
    let r = sb.init("dev/r");
    git(&r, &["tag", "v1"]);
    git(&r, &["switch", "-q", "--detach"]);
    let id = git(&r, &["rev-parse", "HEAD"]);
    let id = id.trim();
    let w = ws(&sb, "");
    let v = IssueList::Detached.values(w.entries[0].status().unwrap());
    assert_eq!(v, ["v1".to_string(), id[..7].to_string(), id.to_string()]);
    // past the tag: the describe instead
    commit(&r, "after");
    git(&r, &["switch", "-q", "--detach"]);
    let w = ws(&sb, "");
    let s = w.entries[0].status().unwrap();
    let v = IssueList::Detached.values(s);
    assert_eq!(v[0], s.describe.clone().unwrap());
    // inverse: on a branch there's nothing to pin
    git(&r, &["switch", "-q", "main"]);
    let w = ws(&sb, "");
    assert!(
        IssueList::Detached
            .values(w.entries[0].status().unwrap())
            .is_empty()
    );
}

#[test]
fn the_configured_describe_limit_reaches_status() {
    let sb = Sandbox::new();
    let r = sb.init("dev/r");
    git(&r, &["tag", "v1"]);
    commit(&r, "a");
    commit(&r, "b");
    git(&r, &["switch", "-q", "--detach"]);
    let s = |cfg: &str| ws(&sb, cfg).entries[0].status().unwrap().clone();
    assert!(s("describe_limit = 1").describe_gave_up);
    assert!(s("describe_limit = 2").describe.is_some());
}

#[test]
fn refreshing_one_repo_rereads_its_status() {
    let sb = Sandbox::new();
    let r = sb.init("dev/r");
    let mut w = ws(&sb, "");
    let dirty = |w: &Workspace| {
        w.entries[0]
            .issues
            .iter()
            .any(|i| matches!(i, Issue::Dirty(1)))
    };
    assert!(!dirty(&w));
    write(&r, "README", "changed\n");
    w.refresh(&r);
    assert!(dirty(&w), "{:?}", w.entries[0].issues);
}

fn kept_ws(sb: &Sandbox) -> Workspace {
    let cfg = format!("roots = ['{}']\n", sb.path("dev").display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.keep_repos_open();
    w.scan();
    w
}

fn url_of(w: &Workspace, p: &std::path::Path) -> Option<String> {
    w.get(p)
        .and_then(|e| e.status())
        .and_then(|s| s.remote_url.clone())
}

#[test]
fn a_workspace_reads_afresh_unless_told_to_keep_repos_open() {
    let sb = Sandbox::new();
    sb.init("dev/a");
    let mut w = ws(&sb, "");
    w.refresh_all();
    assert_eq!(w.kept_opens(), None);
    let mut w = kept_ws(&sb);
    w.refresh_all();
    assert_eq!(w.kept_opens(), Some(1), "scan and refresh_all share it");
    git(
        &sb.path("dev/a"),
        &["remote", "add", "origin", "https://a/x"],
    );
    w.refresh(&sb.path("dev/a"));
    assert_eq!(w.kept_opens(), Some(2), "refresh goes through it too");
}

#[test]
fn a_workspace_keeping_repos_open_still_sees_config_and_work_change() {
    let sb = Sandbox::new();
    let a = sb.init("dev/a");
    let mut w = kept_ws(&sb);
    assert_eq!(url_of(&w, &a), None);
    git(&a, &["remote", "add", "origin", "https://a/x"]);
    write(&a, "new", "1");
    w.refresh_all();
    assert_eq!(url_of(&w, &a).as_deref(), Some("https://a/x"));
    assert_eq!(w.get(&a).unwrap().status().unwrap().changes.total(), 1);
}

#[test]
fn clones_of_a_workspace_share_its_kept_repos() {
    let sb = Sandbox::new();
    let a = sb.init("dev/a");
    let w = kept_ws(&sb);
    w.clone().status_reader().read(&a).unwrap();
    assert_eq!(w.kept_opens(), Some(1));
}

#[test]
fn a_rescan_forgets_kept_repos_that_are_gone() {
    let sb = Sandbox::new();
    let (a, b) = (sb.init("dev/a"), sb.init("dev/b"));
    let mut w = kept_ws(&sb);
    std::fs::rename(&b, sb.path("elsewhere")).unwrap();
    w.scan();
    assert_eq!(w.kept_opens(), Some(2));
    std::fs::rename(sb.path("elsewhere"), &b).unwrap();
    w.status_reader().read(&b).unwrap();
    assert_eq!(w.kept_opens(), Some(3), "b was forgotten, so reopened");
    w.status_reader().read(&a).unwrap();
    assert_eq!(w.kept_opens(), Some(3), "a still kept");
}

/// Stash a change to README with `message` (git's own without one).
fn stash(r: &std::path::Path, message: Option<&str>) {
    write(r, "README", &format!("{message:?}\n"));
    match message {
        Some(m) => git(r, &["stash", "push", "-q", "-m", m]),
        None => git(r, &["stash", "push", "-q"]),
    };
}

fn stash_issues(e: &argus_core::workspace::Entry) -> (Vec<Issue>, Vec<Issue>) {
    let only = |v: &[Issue]| -> Vec<Issue> {
        v.iter()
            .filter(|i| matches!(i, Issue::Stashes(_)))
            .copied()
            .collect()
    };
    (only(&e.issues), only(&e.ignored_issues))
}

#[test]
fn own_stashes_are_ignored_by_default_and_argus_stashes_are_not() {
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    stash(&r, Some("experiment"));
    stash(&r, None);
    let e = ws(&sb, "").entries[0].clone();
    assert_eq!(stash_issues(&e), (vec![], vec![Issue::Stashes(2)]));
    assert!(!e.needs_attention(), "{:?}", e.issues);
    stash(&r, Some("argus 2026-11-08 12:00"));
    let e = ws(&sb, "").entries[0].clone();
    assert_eq!(
        stash_issues(&e),
        (vec![Issue::Stashes(1)], vec![Issue::Stashes(2)])
    );
    assert!(e.needs_attention());
    // inverse: an empty list ignores none
    let e = ws(&sb, "[tags.ignore.issues]\nstashes = []").entries[0].clone();
    assert_eq!(stash_issues(&e), (vec![Issue::Stashes(3)], vec![]));
}

#[test]
fn a_pinned_stash_ignore_covers_only_matching_messages() {
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    stash(&r, Some("experiment"));
    stash(&r, Some("mail me@host"));
    let issues = |list: &str| {
        stash_issues(&ws(&sb, &format!("[tags.ignore.issues]\nstashes = {list}")).entries[0])
    };
    assert_eq!(
        issues("['acme/w@experiment']"),
        (vec![Issue::Stashes(1)], vec![Issue::Stashes(1)])
    );
    assert_eq!(
        issues("['acme/w@exp*', 'acme/w@mail me@host']"),
        (vec![], vec![Issue::Stashes(2)]),
        "a glob, and an @ in the message"
    );
    assert_eq!(
        issues("['acme/w', '!acme/w@mail*']"),
        (vec![Issue::Stashes(1)], vec![Issue::Stashes(1)]),
        "the last matching entry decides, stash by stash"
    );
    assert_eq!(
        issues("['acme/w@other']"),
        (vec![Issue::Stashes(2)], vec![]),
        "pinned to another message"
    );
}

#[test]
fn ignoring_stashes_is_unpinned_unless_asked_and_pins_each_message_literally() {
    use argus_core::rules::IssueList;
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    stash(&r, Some("fix [x] *"));
    stash(&r, Some("experiment"));
    // all already ignored (the default covers both): nothing to add
    let mut w = ws(&sb, "");
    let before = w.config.ignore_issues().stashes.clone();
    w.set_issue_ignored(&[0], IssueList::Stashes, true, Some(true))
        .unwrap();
    assert_eq!(w.config.ignore_issues().stashes, before);
    // one stash already covered by a pattern's pin: ignoring adds the rest
    let mut w = ws(&sb, "[tags.ignore.issues]\nstashes = ['acme/*@experiment']");
    w.set_issue_ignored(&[0], IssueList::Stashes, true, None)
        .unwrap();
    assert_eq!(
        w.config.ignore_issues().stashes,
        ["acme/*@experiment", "github.com/acme/w"]
    );
    let mut w = ws(&sb, "[tags.ignore.issues]\nstashes = []");
    w.set_issue_ignored(&[0], IssueList::Stashes, true, None)
        .unwrap();
    assert_eq!(w.config.ignore_issues().stashes, ["github.com/acme/w"]);
    assert_eq!(
        stash_issues(&w.entries[0]),
        (vec![], vec![Issue::Stashes(2)])
    );
    w.set_issue_ignored(&[0], IssueList::Stashes, false, None)
        .unwrap();
    assert!(w.config.ignore_issues().stashes.is_empty());
    w.set_issue_ignored(&[0], IssueList::Stashes, true, Some(true))
        .unwrap();
    assert_eq!(
        w.config.ignore_issues().stashes.len(),
        2,
        "{:?}",
        w.config.ignore_issues().stashes
    );
    assert_eq!(
        stash_issues(&w.entries[0]),
        (vec![], vec![Issue::Stashes(2)])
    );
    // a new stash isn't covered, not even one the pinned glob characters
    // would have matched
    stash(&r, Some("fix x anything"));
    let cfg = toml::to_string(w.config.ignore_issues()).unwrap();
    let e = ws(&sb, &format!("[tags.ignore.issues]\n{cfg}")).entries[0].clone();
    assert_eq!(
        stash_issues(&e),
        (vec![Issue::Stashes(1)], vec![Issue::Stashes(2)])
    );
}

#[test]
fn ignoring_a_branch_is_pinned_unless_asked_not_to() {
    use argus_core::rules::IssueList;
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    git(&r, &["switch", "-q", "-c", "feat"]);
    let mut w = ws(&sb, "");
    w.set_issue_ignored(&[0], IssueList::NonDefaultBranch, true, Some(false))
        .unwrap();
    assert_eq!(
        w.config.ignore_issues().non_default_branch,
        ["github.com/acme/w"]
    );
    w.set_issue_ignored(&[0], IssueList::NonDefaultBranch, false, None)
        .unwrap();
    w.set_issue_ignored(&[0], IssueList::NonDefaultBranch, true, None)
        .unwrap();
    assert_eq!(
        w.config.ignore_issues().non_default_branch,
        ["github.com/acme/w@feat"]
    );
}

#[test]
fn pinning_a_detached_head_writes_one_of_its_names() {
    use argus_core::rules::IssueList;
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    git(&r, &["tag", "v1"]);
    git(&r, &["switch", "-q", "--detach"]);
    let mut w = ws(&sb, "");
    w.set_issue_ignored(&[0], IssueList::Detached, true, None)
        .unwrap();
    assert_eq!(w.config.ignore_issues().detached, ["github.com/acme/w@v1"]);
}

#[test]
fn a_bare_clone_is_known_by_its_identity_and_a_worktree_by_its_path() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    let forge = format!("{}/", sb.path("forge").display());
    let rewrite = format!("url.{forge}.insteadOf=https://github.com/");
    let bare = sb.path("dev/lib.git");
    sb.remote("acme", "lib");
    git(
        &sb.root(),
        &[
            "-c",
            &rewrite,
            "clone",
            "-q",
            "--bare",
            "https://github.com/acme/lib.git",
            bare.to_str().unwrap(),
        ],
    );
    let wt = sb.path("dev/app-wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    let w = ws(&sb, "");
    let key = |p: &std::path::Path| w.get(&p.canonicalize().unwrap()).unwrap().key.clone();
    assert_eq!(key(&bare), "github.com/acme/lib");
    assert_eq!(key(&app), "github.com/acme/app");
    assert_ne!(key(&wt), key(&app), "a worktree has a key of its own");
}

#[test]
fn several_worktrees_outside_the_roots_are_all_children() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    for name in ["wt1", "wt2"] {
        let wt = sb.path(&format!("elsewhere/{name}"));
        git(
            &app,
            &["worktree", "add", "-q", "-b", name, wt.to_str().unwrap()],
        );
    }
    let w = ws(&sb, "");
    let n = names(&w, ALL);
    assert_eq!(n, ["acme/app", "wt1", "wt2"]);
}

/// A worktree added after the scan is listed, with its own status, when
/// its main repo is re-read: not read ahead with it, it's read then.
#[test]
fn a_worktree_added_since_the_scan_comes_with_its_mains_refresh() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    let mut w = ws(&sb, "");
    assert_eq!(names(&w, ALL), ["acme/app"]);
    let wt = sb.path("elsewhere/wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    w.refresh(&app);
    assert_eq!(names(&w, ALL), ["acme/app", "wt"]);
    let wt = wt.canonicalize().unwrap();
    let s = w
        .get(&wt)
        .and_then(|e| e.status())
        .expect("its status read");
    assert_eq!(s.head.branch(), Some("wt"));
}

#[test]
fn depth_stops_at_a_cycle() {
    let sb = Sandbox::new();
    sb.init("dev/a");
    sb.init("dev/b");
    let mut w = ws(&sb, "");
    let (a, b) = (w.entries[0].path.clone(), w.entries[1].path.clone());
    w.entries[0].parent = Some(b);
    w.entries[1].parent = Some(a);
    assert_eq!(w.depth(0), 16);
}

#[test]
fn a_repo_can_be_picked_by_its_name_or_identity() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    sb.clone_as_github("acme", "app", "dev/app");
    sb.init("dev/other");
    let w = ws(&sb, "");
    for p in ["acme/app", "github.com/acme/app", "ACME/*"] {
        let picked: Vec<_> = w
            .select(&[p.into()], ALL)
            .into_iter()
            .map(|i| w.entries[i].display_name())
            .collect();
        assert_eq!(picked, ["acme/app"], "{p}");
    }
    // by path, and with no patterns every listed repo, in order
    let other = w.select(&[sb.path("dev/other").display().to_string()], ALL);
    assert_eq!(other.len(), 1);
    assert!(w.entries[other[0]].path.ends_with("dev/other"));
    assert_eq!(w.select(&[], ALL), w.ordered(ALL));
    assert_eq!(w.select(&[], ALL).len(), 2);
}

#[test]
fn a_bare_repo_is_fetched_even_with_an_upstream() {
    let sb = Sandbox::new();
    sb.remote("acme", "lib");
    let forge = format!("{}/", sb.path("forge").display());
    let rewrite = format!("url.{forge}.insteadOf=https://github.com/");
    let bare = sb.path("dev/lib.git");
    git(
        &sb.root(),
        &[
            "-c",
            &rewrite,
            "clone",
            "-q",
            "--bare",
            "--config",
            &rewrite,
            "https://github.com/acme/lib.git",
            bare.to_str().unwrap(),
        ],
    );
    git(
        &bare,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ],
    );
    git(&bare, &["fetch", "-q"]);
    git(&bare, &["config", "branch.main.remote", "origin"]);
    git(&bare, &["config", "branch.main.merge", "refs/heads/main"]);
    let w = ws(&sb, "tags.pull.repos = ['acme/*']");
    let s = w.entries[0].status().unwrap();
    assert!(s.bare && s.upstream.is_some(), "{s:?}");
    assert_eq!(plan_updates(&w)[0].op, Op::Fetch);
}

#[test]
fn only_successful_clones_are_recorded() {
    use argus_core::ops::OpOutcome;
    use argus_core::pull::Job;
    let sb = Sandbox::new();
    let r = sb.init("dev/r");
    let mut w = ws(&sb, "");
    let job = |op| Job {
        label: String::new(),
        path: r.clone(),
        op,
        family: r.clone(),
    };
    let outcome = |success| {
        Some(OpOutcome {
            success,
            code: Some(0),
            output: String::new(),
            duration: std::time::Duration::ZERO,
        })
    };
    let clone = Op::Clone {
        url: String::new(),
        dest: r.clone(),
    };
    let added = argus_core::pull::record_clones(
        &mut w,
        &[job(clone), job(Op::Pull)],
        &[outcome(false), outcome(true)],
    );
    assert!(added.is_empty(), "{added:?}");
    assert!(w.state.new.is_empty());
}

#[test]
fn clones_of_a_directory_forge_are_known_by_its_identity() {
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let from = sb.path("forge/acme/w.git");
    let to = sb.path("dev/w");
    git(
        &sb.root(),
        &["clone", "-q", from.to_str().unwrap(), to.to_str().unwrap()],
    );
    sb.init("dev/local");
    let host = sb.path("forge").display().to_string();
    let id = format!("{}/acme/w", host.to_lowercase());
    let tracked = |forge: &str| {
        let w = ws(
            &sb,
            &format!("[[track]]\nforge = '{forge}'\nhost = '{host}'\nowner = 'acme'"),
        );
        let key = w.get(&to.canonicalize().unwrap()).unwrap().key.clone();
        (key, w.repo_names())
    };
    let path = |p: &str| sb.path(p).canonicalize().unwrap().display().to_string();
    let (key, names) = tracked("dir");
    assert_eq!(key, id);
    assert_eq!(names, [path("dev/local"), "acme/w".into()]);
    // inverse: the same directory as another kind of forge is just a path
    let (key, names) = tracked("github");
    assert_ne!(key, id);
    assert_eq!(names, [path("dev/local"), path("dev/w")]);
}

#[test]
fn repos_inside_work_trees_are_found_only_when_asked() {
    let sb = Sandbox::new();
    let lib = sb.init("libsrc");
    commit(&lib, "l");
    let app = sb.init("dev/app");
    commit(&app, "a");
    git(
        &app,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "lib",
        ],
    );
    commit(&app, "sub");
    let nested = sb.init("dev/app/tools/nested");
    commit(&nested, "n");
    let rows = |extra: &str| {
        let w = ws(&sb, extra);
        w.ordered(ALL)
            .into_iter()
            .map(|i| (w.entries[i].display_name(), w.entries[i].kind, w.depth(i)))
            .collect::<Vec<_>>()
    };
    let app_name = contract_tilde(&app.canonicalize().unwrap());
    let nested_name = contract_tilde(&nested.canonicalize().unwrap());
    // inverse: by default the submodule is learnt from its parent, the
    // nested repo is never seen
    assert_eq!(
        rows(""),
        [
            (app_name.clone(), RepoKind::Main, 0),
            ("lib".into(), RepoKind::Submodule, 1),
        ]
    );
    // the submodule found by the walk is still its parent's child, once
    assert_eq!(
        rows("scan_inside_repos = true"),
        [
            (app_name, RepoKind::Main, 0),
            ("lib".into(), RepoKind::Submodule, 1),
            (nested_name, RepoKind::Main, 0),
        ]
    );
}

#[test]
fn a_nested_repo_is_an_entry_only_when_asked_for() {
    let sb = Sandbox::new();
    let app = sb.init("dev/app");
    commit(&app, "a");
    let inner = sb.init("dev/app/tools/inner");
    write(&app, "plain/file", "x");
    let mut w = ws(&sb, "");
    let app = app.canonicalize().unwrap();
    let before = w.entries.len();
    assert_eq!(w.nested(&app, "plain"), None, "not a repo");
    assert_eq!(w.nested(&app, "nowhere"), None);
    assert_eq!(w.entries.len(), before);
    let i = w.nested(&app, "tools/inner").unwrap();
    let e = &w.entries[i];
    assert_eq!(e.path, inner.canonicalize().unwrap());
    assert!(e.nested && e.status().is_some());
    assert_eq!(e.parent.as_deref(), Some(app.as_path()));
    // asked again: the same entry
    assert_eq!(w.nested(&app, "tools/inner"), Some(i));
    assert_eq!(w.entries.len(), before + 1);
    // not listed, under its parent or otherwise
    assert_eq!(names(&w, ALL), [contract_tilde(&app)]);
}

/// What clearing a repo's tags leaves on, and why: a pattern, or for pull
/// a tracked owner's default.
#[test]
fn tags_left_after_clearing_say_what_gives_them() {
    use argus_core::rules::Tag;
    let sb = Sandbox::new();
    for n in ["app", "lib"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    let mut w = ws(
        &sb,
        "tags.favourite.repos = ['acme/*', '!acme/l*']\n[[track]]\nowner='acme'\npull=true",
    );
    let at = |w: &Workspace, n: &str| w.entries.iter().position(|e| e.path.ends_with(n)).unwrap();
    let (app, lib) = (at(&w, "app"), at(&w, "lib"));
    w.set_tag(&[app], Tag::Ignore, true).unwrap();
    w.clear_tags(&[app, lib]).unwrap();
    assert_eq!(
        w.remaining_tags(app),
        ["favourite (acme/*)", "pull (tracking github.com/acme)"]
    );
    // a `!` pattern turns a tag off: nothing to say for it
    assert_eq!(w.remaining_tags(lib), ["pull (tracking github.com/acme)"]);
    // inverse: no patterns, no tracking, nothing left
    let mut w = ws(&sb, "");
    let app = at(&w, "app");
    w.set_tag(&[app], Tag::Label(0), true).unwrap();
    w.clear_tags(&[app]).unwrap();
    assert_eq!(w.remaining_tags(app), Vec::<String>::new());
}

#[test]
fn change_count_is_changed_files_and_unpushed_commits() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let r = sb.clone_as_github("acme", "app", "dev/app");
    commit(&r, "one");
    commit(&r, "two");
    write(&r, "new", "x");
    let w = ws(&sb, "");
    assert_eq!(w.entries[0].change_count(), 3);
}

/// Folders walked for nothing are named, with how many, and how to skip
/// them.
#[test]
fn folders_walked_for_nothing_are_named_in_a_warning() {
    let sb = Sandbox::new();
    sb.init("dev/app");
    let mut w = ws(&sb, "");
    assert_eq!(w.barren_warning(), None);
    let data = sb.path("dev/data");
    w.barren = vec![(data.clone(), 1234)];
    assert_eq!(
        w.barren_warning().unwrap(),
        format!(
            "walked 1234 folders in {} and found no repo: exclude_paths skips it",
            contract_tilde(&data)
        )
    );
    w.barren = vec![(sb.path("a"), 1500), (sb.path("b"), 1000)];
    assert_eq!(
        w.barren_warning().unwrap(),
        format!(
            "walked 1000 folders or more in each of {} and {}, and found no repo: \
             exclude_paths skips them",
            contract_tilde(&sb.path("a")),
            contract_tilde(&sb.path("b"))
        )
    );
    let more: Vec<(std::path::PathBuf, usize)> = ["a", "b", "c", "d"]
        .iter()
        .map(|d| (sb.path(d), 1000))
        .collect();
    w.barren = more;
    assert_eq!(
        w.barren_warning().unwrap(),
        format!(
            "walked 1000 folders or more in each of {}, {}, {} and 1 more, \
             and found no repo: exclude_paths skips them",
            contract_tilde(&sb.path("a")),
            contract_tilde(&sb.path("b")),
            contract_tilde(&sb.path("c"))
        )
    );
}

#[test]
fn directories_below_max_depth_are_named_in_a_warning() {
    let sb = Sandbox::new();
    sb.init("dev/a/b/deep");
    let w = ws(&sb, "max_depth = 1");
    assert_eq!(
        w.truncation_warning().unwrap(),
        format!(
            "1 directory below max_depth (1) not scanned, e.g. {}; raise max_depth to include it",
            contract_tilde(&sb.path("dev/a").canonicalize().unwrap())
        )
    );
    sb.init("dev/c/d/deep");
    let w = ws(&sb, "max_depth = 1");
    assert!(
        w.truncation_warning()
            .unwrap()
            .starts_with("2 directories below max_depth (1)"),
        "{:?}",
        w.truncation_warning()
    );
    assert!(w.truncation_warning().unwrap().ends_with("to include them"));
    // inverse: deep enough, nothing to say
    assert_eq!(ws(&sb, "max_depth = 0").truncation_warning(), None);
}

#[test]
fn fetches_are_one_per_family_and_only_with_a_remote() {
    use argus_core::pull::plan_fetches;
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    let wt = sb.path("dev/app-wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    sb.init("dev/local");
    let w = ws(&sb, "");
    let all: Vec<usize> = (0..w.entries.len()).collect();
    assert_eq!(all.len(), 3);
    let jobs = plan_fetches(&w, &all);
    let labels: Vec<&str> = jobs.iter().map(|j| j.label.as_str()).collect();
    assert_eq!(
        labels,
        ["fetch acme/app"],
        "the worktree shares its refs; local has no remote"
    );
    assert_eq!(jobs[0].op, Op::Fetch);
    assert_eq!(jobs[0].family, app.canonicalize().unwrap());
}

#[test]
fn an_issue_state_is_written_to_the_config_and_followed() {
    use argus_core::attention::Issue;
    use argus_core::rules::{IgnoreState, IssueList};
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let r = sb.clone_as_github("acme", "app", "dev/app");
    git(&r, &["switch", "-q", "-c", "feat"]);
    let mut w = ws(&sb, "");
    assert!(w.entries[0].issues.contains(&Issue::NonDefaultBranch));
    w.set_issue_state(&[0], IssueList::NonDefaultBranch, IgnoreState::Pinned)
        .unwrap();
    assert_eq!(
        w.config.ignore_issues().non_default_branch,
        ["github.com/acme/app@feat"]
    );
    assert!(!w.entries[0].issues.contains(&Issue::NonDefaultBranch));
    w.set_issue_state(&[0], IssueList::NonDefaultBranch, IgnoreState::Counted)
        .unwrap();
    assert!(w.config.ignore_issues().non_default_branch.is_empty());
    assert!(w.entries[0].issues.contains(&Issue::NonDefaultBranch));
}

/// Ignoring a repo turns off its favourite and pull tags, and tagging it
/// favourite or for pull stops ignoring it: they don't go together. Where
/// patterns say both, ignore wins.
#[test]
fn ignore_excludes_favourite_and_pull() {
    use argus_core::rules::Tag;
    let sb = Sandbox::new();
    for n in ["app", "old"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    let mut w = ws(&sb, "tags.pull.repos = ['acme/*']");
    let app = w
        .entries
        .iter()
        .position(|e| e.path.ends_with("app"))
        .unwrap();
    w.set_tag(&[app], Tag::Label(0), true).unwrap();
    assert!(w.entries[app].flags.has("favourite") && w.entries[app].flags.pull);
    // ignoring: favourite's entry goes, pull gets a `!` against the pattern
    w.set_tag(&[app], Tag::Ignore, true).unwrap();
    let f = &w.entries[app].flags;
    assert!(f.ignored && !f.has("favourite") && !f.pull, "{f:?}");
    assert!(w.config.tags["favourite"].repos.is_empty());
    assert_eq!(
        w.config.tags["pull"].repos,
        ["acme/*", "!github.com/acme/app"]
    );
    // tagging for pull stops ignoring it
    w.set_tag(&[app], Tag::Pull, true).unwrap();
    let f = &w.entries[app].flags;
    assert!(f.pull && !f.ignored, "{f:?}");
    assert!(w.config.tags["ignore"].repos.is_empty());
    // and so does tagging favourite
    w.set_tag(&[app], Tag::Ignore, true).unwrap();
    w.set_tag(&[app], Tag::Label(0), true).unwrap();
    let f = &w.entries[app].flags;
    assert!(f.has("favourite") && !f.ignored, "{f:?}");
    // inverse: untagging favourite or pull doesn't touch ignore
    w.set_tag(&[app], Tag::Label(0), false).unwrap();
    assert!(!w.entries[app].flags.ignored);
    // patterns saying both: ignore wins
    let w = ws(
        &sb,
        "tags.favourite.repos = ['acme/*']\ntags.pull.repos = ['acme/*']\ntags.ignore.repos = ['acme/old']",
    );
    let old = w
        .entries
        .iter()
        .position(|e| e.path.ends_with("old"))
        .unwrap();
    let f = &w.entries[old].flags;
    assert!(f.ignored && !f.has("favourite") && !f.pull, "{f:?}");
}

/// Tagging a repo's owner writes the owner's pattern, so every repo of its
/// (and future clones) follows; ignore excludes the others there too.
#[test]
fn an_owner_can_be_tagged_as_a_whole() {
    use argus_core::rules::Tag;
    let sb = Sandbox::new();
    for (o, n) in [("acme", "app"), ("acme", "lib"), ("other", "x")] {
        sb.remote(o, n);
        sb.clone_as_github(o, n, &format!("dev/{n}"));
    }
    let mut w = ws(&sb, "");
    let at = |w: &Workspace, n: &str| w.entries.iter().position(|e| e.path.ends_with(n)).unwrap();
    let (app, lib, x) = (at(&w, "app"), at(&w, "lib"), at(&w, "x"));
    assert_eq!(w.owner_tagged(app, Tag::Label(0)), Some(false));
    w.set_owner_tag(&[app], Tag::Label(0), true).unwrap();
    assert_eq!(w.config.tags["favourite"].repos, ["github.com/acme/*"]);
    assert!(w.entries[app].flags.has("favourite") && w.entries[lib].flags.has("favourite"));
    assert!(!w.entries[x].flags.has("favourite"), "another owner");
    assert_eq!(w.owner_tagged(lib, Tag::Label(0)), Some(true));
    // off again: the pattern goes
    w.set_owner_tag(&[lib], Tag::Label(0), false).unwrap();
    assert!(w.config.tags["favourite"].repos.is_empty());
    // against a wider pattern: a `!` for the owner
    let mut w = ws(&sb, "tags.pull.repos = ['**']");
    w.set_owner_tag(&[app], Tag::Pull, false).unwrap();
    assert_eq!(w.config.tags["pull"].repos, ["**", "!github.com/acme/*"]);
    assert!(!w.entries[app].flags.pull && w.entries[x].flags.pull);
    // a tracked owner is pulled by default: off is a `!` too
    let mut w = ws(&sb, "[[track]]\nowner = 'acme'");
    assert_eq!(w.owner_tagged(app, Tag::Pull), Some(true));
    w.set_owner_tag(&[app], Tag::Pull, false).unwrap();
    assert_eq!(w.config.tags["pull"].repos, ["!github.com/acme/*"]);
    // ignoring the owner turns its favourite and pull off
    let mut w = ws(&sb, "");
    w.set_owner_tag(&[app], Tag::Label(0), true).unwrap();
    w.set_owner_tag(&[app], Tag::Pull, true).unwrap();
    w.set_owner_tag(&[app], Tag::Ignore, true).unwrap();
    assert!(w.config.tags["favourite"].repos.is_empty() && w.config.tags["pull"].repos.is_empty());
    assert_eq!(w.config.tags["ignore"].repos, ["github.com/acme/*"]);
    // and favouriting it stops ignoring it
    w.set_owner_tag(&[app], Tag::Label(0), true).unwrap();
    assert!(w.config.tags["ignore"].repos.is_empty());
    // patterns saying both for the owner: ignore wins
    let w = ws(
        &sb,
        "tags.favourite.repos = ['github.com/acme/*']\ntags.ignore.repos = ['github.com/acme/*']",
    );
    assert_eq!(w.owner_tagged(app, Tag::Ignore), Some(true));
    assert_eq!(w.owner_tagged(app, Tag::Label(0)), Some(false));
    assert_eq!(
        w.owner_tagged(x, Tag::Label(0)),
        Some(false),
        "another owner"
    );
    // a repo without an identity has no owner
    sb.init("dev/local");
    let w = ws(&sb, "");
    assert_eq!(w.owner_tagged(at(&w, "local"), Tag::Label(0)), None);
}

/// Read adaptively (the biggest first, threads by share), a scan finds
/// what it does read one thread each: each repo's status, in its place.
#[test]
fn an_adaptive_scan_finds_what_a_single_one_does() {
    let sb = Sandbox::new();
    for (n, files) in [("a", 1), ("big", 40), ("c", 3)] {
        let r = sb.init(&format!("dev/{n}"));
        for i in 0..files {
            write(&r, &format!("f{i}"), "x\n");
        }
        commit(&r, "files");
        write(&r, "changed", "y\n");
    }
    let seen = |w: &Workspace| -> Vec<(String, usize)> {
        w.entries
            .iter()
            .map(|e| {
                (
                    e.display_name(),
                    e.status().map_or(0, |s| s.changes.untracked),
                )
            })
            .collect()
    };
    let single = ws(&sb, "");
    let adaptive = ws(
        &sb,
        "[concurrency]\nthreading_per_repo = 'adaptive'\ndisk = 2",
    );
    assert_eq!(seen(&adaptive), seen(&single));
    assert_eq!(seen(&adaptive).len(), 3);
}

/// Several gone at once, read together (a refresh of everything), leave
/// together: each of them, none of the others, though one is named twice.
#[test]
fn repos_gone_together_leave_together() {
    let sb = Sandbox::new();
    for n in ["a", "b", "c", "d", "e"] {
        sb.init(&format!("dev/{n}"));
    }
    let mut w = ws(&sb, "");
    let path = |w: &Workspace, n: &str| {
        let i = w.entries.iter().position(|e| e.path.ends_with(n)).unwrap();
        w.entries[i].path.clone()
    };
    let (b, d) = (path(&w, "b"), path(&w, "d"));
    std::fs::remove_dir_all(&b).unwrap();
    std::fs::remove_dir_all(&d).unwrap();
    let read = |w: &Workspace, paths: &[&std::path::PathBuf]| {
        let reader = w.status_reader();
        paths
            .iter()
            .map(|p| ((*p).clone(), reader.read(p)))
            .collect::<Vec<_>>()
    };
    let first = read(&w, &[&b, &d]);
    w.update_statuses(first);
    assert_eq!(w.entries.len(), 5, "shown first, as errors");
    let second = read(&w, &[&b, &d, &b]);
    w.update_statuses(second);
    let mut left: Vec<String> = w
        .entries
        .iter()
        .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["a", "c", "e"]);
}

/// A parent's status read while its worktree was there, applied after
/// the worktree was removed and its row let go: the row isn't brought
/// back from what the status listed.
#[test]
fn a_worktree_removed_since_its_parents_status_stays_gone() {
    let sb = Sandbox::new();
    let app = sb.init("dev/app");
    let wt = sb.path("dev/app-wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    let mut w = ws(&sb, "");
    let (app, wt) = (app.canonicalize().unwrap(), wt.canonicalize().unwrap());
    assert!(w.get(&wt).is_some(), "listed while it's there");
    let before = w.status_reader().read(&app);
    assert!(
        before.as_ref().is_ok_and(|s| s.worktrees.contains(&wt)),
        "{before:?}"
    );
    git(&app, &["worktree", "remove", wt.to_str().unwrap()]);
    w.forget(&wt);
    w.update_statuses([(app.clone(), before)]);
    assert!(w.get(&wt).is_none(), "not brought back");
}

/// A repo whose folder is gone (deleted outside argus) shows its error
/// at the next refresh, and leaves the list at the one after: seen once.
#[test]
fn a_repo_whose_folder_is_gone_shows_once_then_leaves() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    sb.remote("acme", "old");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    let old = sb.clone_as_github("acme", "old", "dev/old");
    let mut w = ws(&sb, "");
    std::fs::remove_dir_all(&old).unwrap();
    w.refresh(&old);
    assert!(
        w.get(&old).is_some_and(|e| e.error().is_some()),
        "shown, as an error"
    );
    w.refresh(&old);
    assert!(w.index_of(&old).is_none(), "gone at the second");
    // an error with the folder still there stays listed
    std::fs::remove_dir_all(app.join(".git")).unwrap();
    w.refresh(&app);
    w.refresh(&app);
    assert!(w.get(&app).is_some_and(|e| e.error().is_some()));
    // forgetting drops it whatever
    w.forget(&app);
    assert!(w.index_of(&app).is_none());
}

/// A worktree folder deleted by hand keeps its row, as an error, through
/// refreshes and rescans (its main repo's record names it), as well as
/// the issue on the main repo; until the record is pruned.
#[test]
fn a_stale_worktree_keeps_its_row_until_pruned() {
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    let wt = sb.path("dev/app-wt");
    git(
        &app,
        &["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()],
    );
    std::fs::remove_dir_all(&wt).unwrap();
    let mut w = ws(&sb, "");
    let row = |w: &Workspace| {
        w.get(&wt)
            .map(|e| (e.kind, e.error().is_some(), e.parent.clone()))
    };
    assert_eq!(row(&w), Some((RepoKind::Worktree, true, Some(app.clone()))));
    assert!(
        w.get(&app)
            .unwrap()
            .issues
            .contains(&Issue::StaleWorktrees(1))
    );
    for _ in 0..2 {
        w.refresh(&wt);
        w.refresh(&app);
    }
    assert!(row(&w).is_some(), "refreshing doesn't drop it");
    w.scan();
    assert!(row(&w).is_some(), "nor rescanning");
    git(&app, &["worktree", "prune"]);
    w.refresh(&app);
    w.forget(&wt);
    w.refresh(&app);
    assert!(row(&w).is_none(), "pruned: not brought back");
}

/// One issue snoozed: it doesn't count (nor turn on its fixes) until the
/// snooze ends; the repo's other issues still do. Ignoring wins.
#[test]
fn a_snoozed_issue_does_not_count_until_it_ends() {
    use argus_core::fix::FixKind;
    let sb = Sandbox::new();
    sb.remote("acme", "app");
    let app = sb.clone_as_github("acme", "app", "dev/app");
    write(&app, "f", "one\n");
    commit(&app, "f");
    // argus's own stashes count by default
    let argus_stash = format!("{} test", argus_core::ops::STASH_PREFIX);
    write(&app, "f", "stashed\n");
    git(&app, &["stash", "push", "-q", "-m", &argus_stash]);
    write(&app, "f", "dirty\n");
    let mut w = ws(&sb, "");
    let i = w.index_of(&app).unwrap();
    let key = w.entries[i].key.clone();
    assert!(w.entries[i].issues.contains(&Issue::Stashes(1)));
    assert!(w.entries[i].fix_kinds(&[FixKind::StashPop]) == [FixKind::StashPop]);

    let now = jiff::Timestamp::now();
    let later = now + jiff::SignedDuration::from_hours(48);
    w.state.snooze_issue(&key, Issue::Stashes(1), later);
    w.resolve_flags();
    let e = &w.entries[i];
    assert!(
        !e.issues.iter().any(|i| matches!(i, Issue::Stashes(_))),
        "{:?}",
        e.issues
    );
    assert_eq!(e.snoozed_issues, [Issue::Stashes(1)]);
    assert!(
        e.issues.contains(&Issue::Dirty(1)),
        "the others still count"
    );
    assert!(
        e.fix_kinds(&[FixKind::StashPop]).is_empty(),
        "its fix turned off"
    );
    assert!(!e.flags.snoozed, "the repo isn't snoozed");

    // by kind: another stash is still snoozed
    git(&app, &["stash", "push", "-q", "-m", &argus_stash]);
    write(&app, "f", "dirty\n");
    w.refresh(&app);
    assert_eq!(w.entries[i].snoozed_issues, [Issue::Stashes(2)]);

    // ignored wins: listed as ignored, not snoozed
    let mut ign = ws(&sb, "[tags.ignore.issues]\nstashes = ['acme/app']");
    ign.state.snooze_issue(&key, Issue::Stashes(1), later);
    ign.resolve_flags();
    let e = &ign.entries[ign.index_of(&app).unwrap()];
    assert!(e.snoozed_issues.is_empty() && e.ignored_issues == [Issue::Stashes(2)]);

    // ended: counts again, and expiring drops it from state
    w.state.snooze_issue(
        &key,
        Issue::Stashes(1),
        now - jiff::SignedDuration::from_secs(1),
    );
    w.resolve_flags();
    assert!(w.entries[i].issues.contains(&Issue::Stashes(2)));
    assert!(w.entries[i].snoozed_issues.is_empty());
    // ending now is ended; a later one stays
    w.state.snooze_issue(&key, Issue::Dirty(1), now);
    assert!(!w.state.is_issue_snoozed(&key, Issue::Dirty(1), now));
    w.state.snooze_issue("other", Issue::Behind(1), later);
    assert!(w.state.expire_snoozes(now));
    assert!(!w.state.snoozed_issues.contains_key(&key));
    assert!(w.state.is_issue_snoozed("other", Issue::Behind(3), now));
    w.state.unsnooze_all("other");

    // unsnoozing one, or all of a repo's
    w.state.snooze_issue(&key, Issue::Stashes(1), later);
    w.state.snooze_issue(&key, Issue::Dirty(1), later);
    w.state.unsnooze_issue(&key, Issue::Dirty(3));
    assert_eq!(
        w.state.snoozed_issues[&key].keys().collect::<Vec<_>>(),
        ["stashes"]
    );
    w.state.unsnooze_all(&key);
    assert!(w.state.snoozed_issues.is_empty());
}

/// Tags of your own: flags list them in config order; repos sort by the
/// sum of their tags' points; ignoring turns off those with points (and
/// pull), not pure labels; tagging one with points stops ignoring.
#[test]
fn custom_tags_label_sort_and_give_way_to_ignore() {
    use argus_core::rules::Tag;
    let sb = Sandbox::new();
    for n in ["a", "b", "c"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    let mut w = ws(
        &sb,
        "[tags.work]\nrepos = ['acme/*']\n[tags.top]\nsort = 5\nrepos = ['acme/c']\n\
         [tags.favourite]\nrepos = ['acme/b', 'acme/c']\n",
    );
    let at = |w: &Workspace, n: &str| w.index_of(&sb.path(&format!("dev/{n}"))).unwrap();
    let c = &w.entries[at(&w, "c")].flags;
    assert_eq!(c.tags, ["favourite", "work", "top"], "in config order");
    assert_eq!(c.sort, 6);
    assert_eq!(w.entries[at(&w, "b")].flags.sort, 1);
    assert_eq!(w.entries[at(&w, "a")].flags.sort, 0);
    assert_eq!(names(&w, ALL), ["acme/c", "acme/b", "acme/a"], "by points");

    let work = Tag::label(&w.config, "work").unwrap();
    let fav = Tag::label(&w.config, "favourite").unwrap();
    assert_eq!(Tag::label(&w.config, "nope"), None);
    let b = at(&w, "b");
    w.set_tag(&[b], Tag::Ignore, true).unwrap();
    let f = &w.entries[at(&w, "b")].flags;
    assert!(f.ignored && f.tags == ["work"] && f.sort == 0, "{f:?}");
    assert_eq!(
        w.config.tags["favourite"].repos,
        ["acme/c"],
        "its own entry went"
    );
    // a pure label doesn't stop ignoring; one with points does
    let b = at(&w, "b");
    w.set_tag(&[b], work, false).unwrap();
    w.set_tag(&[b], work, true).unwrap();
    assert!(w.entries[at(&w, "b")].flags.ignored);
    let b = at(&w, "b");
    w.set_tag(&[b], fav, true).unwrap();
    let f = &w.entries[at(&w, "b")].flags;
    assert!(!f.ignored && f.tags.contains(&"favourite".to_string()));
    assert_eq!(
        w.config.tags["work"].repos,
        ["acme/*"],
        "work's own entries went back to none"
    );

    // an owner as a whole
    let a = at(&w, "a");
    w.set_owner_tag(&[a], work, false).unwrap();
    assert_eq!(
        w.config.tags["work"].repos,
        ["acme/*", "!github.com/acme/*"]
    );
    assert_eq!(w.owner_tagged(at(&w, "a"), work), Some(false));
    // ignoring the owner leaves a label, not a tag with points
    let a = at(&w, "a");
    w.set_owner_tag(&[a], work, true).unwrap();
    w.set_owner_tag(&[a], Tag::Ignore, true).unwrap();
    assert_eq!(
        w.owner_tagged(at(&w, "a"), work),
        Some(true),
        "a label stays"
    );
    assert_eq!(
        w.owner_tagged(at(&w, "a"), fav),
        Some(false),
        "points give way"
    );
}

#[test]
fn pulls_sort_points_count_and_ignores_do_not() {
    let sb = Sandbox::new();
    for n in ["a", "b", "c"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    let w = ws(
        &sb,
        "[tags.pull]\nsort = 3\nrepos = ['acme/b']\n\
         [tags.ignore]\nsort = 9\nrepos = ['acme/c']\n\
         [tags.favourite]\nrepos = ['acme/a']\n",
    );
    let sort = |n: &str| {
        let e = w.entries.iter().find(|e| e.path.ends_with(n)).unwrap();
        e.flags.sort
    };
    assert_eq!((sort("a"), sort("b"), sort("c")), (1, 3, 0));
}

/// A forge that says what became of repos by name.
struct Mover;

impl argus_core::forge::Forge for Mover {
    fn kind(&self) -> &str {
        "github"
    }
    fn host(&self) -> &str {
        "github.com"
    }
    fn list(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Vec<argus_core::forge::RemoteRepo>, argus_core::forge::ForgeError> {
        Ok(vec![])
    }
    fn whereabouts(
        &self,
        id: &argus_core::identity::RepoId,
    ) -> Result<argus_core::forge::Whereabouts, argus_core::forge::ForgeError> {
        use argus_core::forge::{ForgeError, Whereabouts};
        match id.name.as_str() {
            "renamed" => Ok(Whereabouts::Moved(argus_core::identity::RepoId::new(
                "github.com",
                "other",
                "fresh",
            ))),
            "unlisted" => Ok(Whereabouts::Here),
            "deleted" => Ok(Whereabouts::Gone),
            _ => Err(ForgeError::Auth("no token".into())),
        }
    }
}

#[test]
fn orphans_say_what_became_of_them_and_a_rename_can_be_followed() {
    use argus_core::pull::{OrphanState, follow_renames, locate_orphans};
    let sb = Sandbox::new();
    for n in ["renamed", "unlisted", "deleted", "unknown"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/acme/{n}"));
    }
    let w = ws(&sb, "[[track]]\nowner='acme'");
    let mut l = BTreeMap::new();
    l.insert("github.com/acme".to_string(), vec![]);
    let mut plan = plan_tracks(&w, &l, Protocol::Https);
    assert_eq!(plan.orphans.len(), 4);
    let made = std::sync::atomic::AtomicUsize::new(0);
    locate_orphans(&mut plan, &|kind, host| {
        assert_eq!((kind, host), ("github", "github.com"));
        made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Box::new(Mover))
    });
    assert_eq!(made.into_inner(), 1, "one client for the forge");
    let said: BTreeMap<String, String> = plan
        .orphans
        .iter()
        .map(|o| (o.id.name.clone(), o.describe()))
        .collect();
    assert_eq!(said["renamed"], "now other/fresh");
    assert_eq!(
        said["unlisted"],
        "still on the forge, but not in acme's listing"
    );
    assert_eq!(said["deleted"], "gone from the forge, or out of reach");
    assert_eq!(
        said["unknown"],
        "no longer listed by the forge (authentication: no token)"
    );
    // only the renamed one has anything to do: its remote, pointed at the
    // new name, the URL otherwise as it was
    let jobs = follow_renames(&w, &plan.orphans);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    let r = sb.path("dev/acme/renamed");
    assert_eq!(jobs[0].path, r);
    assert_eq!(jobs[0].label, "follow acme/renamed to other/fresh");
    // (as configured: the sandbox rewrites it to a local path when used)
    let before = git(&r, &["config", "remote.origin.url"]);
    let want = before.trim().replace("acme/renamed", "other/fresh");
    assert_eq!(
        jobs[0].op,
        argus_core::ops::Op::SetRemoteUrl {
            remote: "origin".into(),
            url: want.clone()
        }
    );
    assert_eq!(jobs[0].op.label(), format!("point origin at {want}"));
    // run, it's no longer that repo; nothing else was touched
    assert!(argus_core::ops::run(&r, &jobs[0].op).success);
    assert_eq!(git(&r, &["config", "remote.origin.url"]).trim(), want);
    let gone = sb.path("dev/acme/deleted");
    assert!(gone.join(".git").exists());
    assert!(matches!(
        plan.orphans.iter().find(|o| o.path == gone).unwrap().state,
        OrphanState::Gone
    ));
    // a forge that can't be made says why, for each
    locate_orphans(&mut plan, &|_, _| {
        Err(argus_core::forge::ForgeError::Other("no such forge".into()))
    });
    assert!(
        plan.orphans
            .iter()
            .all(|o| o.describe().ends_with("(no such forge)"))
    );
}

#[test]
fn a_forge_cannot_place_a_clone_outside_its_folder() {
    let sb = Sandbox::new();
    std::fs::create_dir_all(sb.path("dev/acme")).unwrap();
    let w = ws(
        &sb,
        &format!(
            "[[track]]\nowner='acme'\ninto='{}'",
            sb.path("dev/acme").display()
        ),
    );
    let mut l = BTreeMap::new();
    l.insert(
        "github.com/acme".to_string(),
        listing(
            &sb,
            "acme",
            &[
                ("ok", false, false),
                ("..", false, false),
                (".", false, false),
                ("../../elsewhere", false, false),
                ("/tmp/abs", false, false),
                ("a/b", false, false),
                ("", false, false),
                // a repository's own folder, or a name to write to the
                // terminal with
                (".git", false, false),
                (".GIT", false, false),
                // as HFS+ and NTFS read these: `.git` too
                (".g\u{200c}it", false, false),
                ("git~1", false, false),
                (".git.", false, false),
                // inverse: names with `git` in them that aren't it
                (".github", false, false),
                ("my.git", false, false),
                ("x\u{1b}[2J", false, false),
            ],
        ),
    );
    let plan = plan_tracks(&w, &l, Protocol::Https);
    // only the plainly named ones: every clone lands in the folder
    let mut dests: Vec<_> = plan.clones().map(|j| j.path.clone()).collect();
    dests.sort();
    assert_eq!(
        dests,
        [".github", "my.git", "ok"].map(|n| sb.path("dev/acme").join(n))
    );
    assert!(plan.missing.is_empty(), "nor reported as clonable");
}

/// Every save of the workspace's state goes on top of what the file has
/// by then: the CLI's as the TUI's.
#[test]
fn saving_the_state_keeps_what_another_argus_wrote_since_it_was_read() {
    let sb = Sandbox::new();
    let path = sb.path("state.toml");
    let until: jiff::Timestamp = "2040-01-01T00:00:00Z".parse().unwrap();
    let mut first = State::default();
    first.snoozed.insert("here-before".into(), until);
    first.save(&path).unwrap();
    let mut ws = Workspace::new(Config::default(), State::load(&path).unwrap()).unwrap();
    // meanwhile, elsewhere
    let mut other = State::load(&path).unwrap();
    other.snoozed.insert("elsewhere".into(), until);
    other.save(&path).unwrap();
    ws.state.new.insert("here".into());
    ws.save_state(&path).unwrap();
    let saved = State::load(&path).unwrap();
    assert!(saved.snoozed.contains_key("elsewhere") && saved.new.contains("here"));
    assert_eq!(ws.state, saved);
    // and again, from there: taken out here, it's out
    ws.state.snoozed.remove("elsewhere");
    ws.save_state(&path).unwrap();
    assert!(
        !State::load(&path)
            .unwrap()
            .snoozed
            .contains_key("elsewhere")
    );
}

/// A nested repo's entry is found by where it is in its parent's work
/// tree: not an entry elsewhere, nor under another parent, nor one that
/// isn't nested.
#[test]
fn a_nested_entry_is_found_by_its_place_in_its_parent() {
    let sb = Sandbox::new();
    let (a, b) = (sb.init("dev/a"), sb.init("dev/b"));
    for r in [&a, &b] {
        let n = r.join("inner");
        std::fs::create_dir_all(&n).unwrap();
        git(&n, &["init", "-q"]);
    }
    let cfg = format!("roots = ['{}']\nmax_depth = 1", sb.path("dev").display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.scan();
    let a = w
        .entries
        .iter()
        .find(|e| e.path.ends_with("a"))
        .unwrap()
        .path
        .clone();
    let b = w
        .entries
        .iter()
        .find(|e| e.path.ends_with("b"))
        .unwrap()
        .path
        .clone();
    assert_eq!(w.nested_index(&a, "inner"), None, "not added yet");
    let in_b = w.nested(&b, "inner").unwrap();
    assert_eq!(w.nested_index(&a, "inner"), None, "b's, not a's");
    let in_a = w.nested(&a, "inner").unwrap();
    let in_b = w
        .nested_index(&b, "inner")
        .filter(|_| in_b < usize::MAX)
        .unwrap();
    assert_ne!(in_a, in_b);
    assert_eq!(w.nested_index(&a, "inner"), Some(in_a));
    assert!(w.entries[in_a].path.ends_with("a/inner"));
    assert!(w.entries[in_b].path.ends_with("b/inner"));
    // a listed repo, reached as if it were inside another: not nested
    assert_eq!(
        w.nested_index(&sb.path("dev").canonicalize().unwrap(), "a"),
        None
    );
    assert_eq!(w.nested_index(&a, "nothing-there"), None);
    // a submodule: listed, its parent the repo it's in, but not nested
    let sb = Sandbox::new();
    let top = sb.nested_submodules().canonicalize().unwrap();
    let cfg = format!("roots = ['{}']", top.display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.scan();
    let mid = w.get(&top.join("mid")).expect("the submodule, listed");
    assert_eq!(mid.parent.as_deref(), Some(top.as_path()));
    assert!(!mid.nested);
    assert_eq!(w.nested_index(&top, "mid"), None, "listed, so not nested");
}

/// A repo named by several (a submodule, and again by a linked worktree
/// of it, as its main one) is listed once, under the first to name it.
#[test]
fn a_repo_found_from_several_is_listed_once() {
    let sb = Sandbox::new();
    let top = std::fs::canonicalize(sb.nested_submodules()).unwrap();
    let mid = top.join("mid");
    let wt = sb.path("elsewhere/mid-wt");
    git(&mid, &["worktree", "add", "-q", wt.to_str().unwrap()]);
    let cfg = format!("roots = ['{}']", top.display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.scan();
    let wt = std::fs::canonicalize(&wt).unwrap();
    let paths: Vec<&std::path::Path> = w.entries.iter().map(|e| e.path.as_path()).collect();
    for p in [&top, &mid, &mid.join("leaf"), &wt] {
        let n = paths.iter().filter(|q| **q == p.as_path()).count();
        assert_eq!(n, 1, "{} in {paths:#?}", p.display());
    }
    assert_eq!(w.get(&mid).unwrap().parent.as_deref(), Some(top.as_path()));
    assert_eq!(w.get(&wt).unwrap().parent.as_deref(), Some(mid.as_path()));
}

/// A repo opened nested in another's work tree (not listed for itself)
/// doesn't bring its own submodules into the list.
#[test]
fn a_nested_repos_submodules_stay_out_of_the_list() {
    let sb = Sandbox::new();
    let top = std::fs::canonicalize(sb.nested_submodules()).unwrap();
    let clone = top.join("scratch/clone");
    let leaf = sb.path("src/leaf");
    git(
        &clone,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            leaf.to_str().unwrap(),
            "sub",
        ],
    );
    commit(&clone, "sub");
    let cfg = format!("roots = ['{}']", top.display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.scan();
    let i = w.nested(&top, "scratch/clone").expect("the nested repo");
    assert!(w.entries[i].nested);
    assert!(
        w.entries[i]
            .status()
            .is_some_and(|s| !s.submodules.is_empty()),
        "it has a submodule"
    );
    assert_eq!(w.index_of(&clone.join("sub")), None);
}

/// A parent's lines for what's changed inside its submodules come from
/// the submodules' own statuses, which the workspace reads anyway, so the
/// parent's status doesn't look inside them again. What it shows is what
/// looking inside shows: compared, in each state, with statuses that do.
#[test]
fn a_parents_submodule_lines_come_from_the_submodules_own_statuses() {
    use argus_core::status::{Changes, StatusOptions, status};
    let sb = Sandbox::new();
    let top = std::fs::canonicalize(sb.nested_submodules()).unwrap();
    let (mid, leaf) = (top.join("mid"), top.join("mid/leaf"));
    let looking_inside = |p: &std::path::Path| status(p, StatusOptions::default()).unwrap().changes;
    let shown = |w: &Workspace, p: &std::path::Path| -> Changes {
        let i = w.index_of(p).unwrap();
        w.entries[i].status().unwrap().changes.clone()
    };
    let scanned = || {
        let cfg = format!("roots = ['{}']\n", top.display());
        let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
        w.scan();
        w
    };
    let same = |state: &str| {
        let w = scanned();
        for p in [&top, &mid] {
            assert_eq!(shown(&w, p), looking_inside(p), "{state}: {}", p.display());
        }
    };
    same("clean");
    write(&leaf, "README", "changed\n");
    same("leaf's tracked file changed");
    let w = scanned();
    let line = |c: &Changes, path: &str| {
        c.files
            .iter()
            .find(|f| f.path == path)
            .map(|f| (f.index, f.worktree))
    };
    assert_eq!(line(&shown(&w, &mid), "leaf"), Some((' ', 'm')));
    assert_eq!(line(&shown(&w, &top), "mid"), Some((' ', 'm')));
    // the parent's own status doesn't look inside: nothing there for mid
    let own = StatusOptions {
        submodule_content_from_own: true,
        ..Default::default()
    };
    assert_eq!(line(&status(&top, own).unwrap().changes, "mid"), None);
    git(&leaf, &["checkout", "-q", "README"]);
    write(&leaf, "new", "x\n");
    same("leaf: only an untracked file");
    std::fs::remove_file(leaf.join("new")).unwrap();
    write(&mid, "new", "x\n");
    same("mid: only an untracked file");
    for ignore in ["untracked", "dirty", "all", "none"] {
        git(
            &top,
            &[
                "config",
                "-f",
                ".gitmodules",
                "submodule.mid.ignore",
                ignore,
            ],
        );
        same(&format!("mid: only an untracked file; ignore = {ignore}"));
    }
    git(
        &top,
        &[
            "config",
            "-f",
            ".gitmodules",
            "--unset",
            "submodule.mid.ignore",
        ],
    );
    write(&mid, "README", "changed\n");
    same("mid: both");
    for ignore in ["untracked", "dirty", "all", "none"] {
        git(
            &top,
            &[
                "config",
                "-f",
                ".gitmodules",
                "submodule.mid.ignore",
                ignore,
            ],
        );
        same(&format!("ignore = {ignore}"));
    }
    git(
        &top,
        &[
            "config",
            "-f",
            ".gitmodules",
            "--unset",
            "submodule.mid.ignore",
        ],
    );
    git(&mid, &["checkout", "-q", "README"]);
    std::fs::remove_file(mid.join("new")).unwrap();
    // at another commit: the parent's own to say
    write(&mid, "more", "x\n");
    commit(&mid, "more");
    same("mid at another commit");
    git(
        &top,
        &["config", "-f", ".gitmodules", "submodule.mid.ignore", "all"],
    );
    same("mid at another commit, ignoring all");
    git(
        &top,
        &[
            "config",
            "-f",
            ".gitmodules",
            "--unset",
            "submodule.mid.ignore",
        ],
    );
    write(&mid, "README", "changed\n");
    same("mid at another commit and changed");
    git(&mid, &["checkout", "-q", "README"]);
    git(&top, &["add", "mid"]);
    same("mid's new commit staged");
    write(&mid, "README", "changed\n");
    same("mid's new commit staged, and changed");
    git(&mid, &["checkout", "-q", "README"]);
    git(&top, &["commit", "-q", "-m", "mid moved"]);
    // a refresh of the submodule alone shows in its parents
    let mut w = scanned();
    assert_eq!(line(&shown(&w, &top), "mid"), None);
    write(&leaf, "README", "again\n");
    w.refresh(&leaf);
    assert_eq!(line(&shown(&w, &mid), "leaf"), Some((' ', 'm')));
    assert_eq!(line(&shown(&w, &top), "mid"), Some((' ', 'm')));
    git(&leaf, &["checkout", "-q", "README"]);
    w.refresh(&leaf);
    assert_eq!(line(&shown(&w, &top), "mid"), None, "and gone again");
}

/// A worktree whose folder was deleted (one in `/tmp`, after a reboot)
/// while its main repo keeps the record stays listed, refresh after
/// refresh, its row saying it's gone; once the record's pruned, it goes
/// (it used to go at every other refresh and come back with the main's).
#[test]
fn a_stale_worktree_record_stays_listed_until_pruned() {
    let sb = Sandbox::new();
    let r = sb.init("dev/r");
    commit(&r, "one");
    let base = sb.path("").canonicalize().unwrap();
    let wt = base.join("tmp/wt");
    git(
        &r,
        &["worktree", "add", "-q", "-b", "w", wt.to_str().unwrap()],
    );
    let r = r.canonicalize().unwrap();
    let mut w = ws(&sb, "");
    assert!(w.get(&wt).is_some(), "listed while there");
    std::fs::remove_dir_all(&wt).unwrap();
    for n in 0..4 {
        w.refresh(&r);
        w.refresh(&wt);
        let e = w
            .get(&wt)
            .unwrap_or_else(|| panic!("dropped at refresh {n}"));
        assert!(e.error().is_some());
    }
    git(&r, &["worktree", "prune"]);
    w.refresh(&r);
    w.refresh(&wt);
    w.refresh(&wt);
    assert!(w.get(&wt).is_none(), "its record pruned: dropped");
}

/// Repos list in the order `[ui] sort` says: by the repo folder's own
/// name, the full path, `owner/name` (one with no remote after), or the
/// repo's own name (its remote's, else its folder's); ties by path. Which
/// are listed is the filter's.
#[test]
fn repos_list_in_the_order_asked_for() {
    let sb = Sandbox::new();
    sb.remote("zz-org", "aaa");
    sb.remote("aa-org", "mmm");
    // folder mmm, named zz-org/aaa; folder zzz, named aa-org/mmm; folder
    // aaa, no remote: each order a different one
    let r1 = sb.clone_as_github("zz-org", "aaa", "dev/c/mmm");
    let r2 = sb.clone_as_github("aa-org", "mmm", "dev/a/zzz");
    let r3 = sb.init("dev/b/aaa");
    let order = |sort: &str| -> Vec<std::path::PathBuf> {
        let w = ws(&sb, &format!("[ui]\nsort = '{sort}'"));
        w.ordered(ALL)
            .into_iter()
            .map(|i| w.entries[i].path.clone())
            .collect()
    };
    let [r1, r2, r3] = [r1, r2, r3].map(|p| p.canonicalize().unwrap());
    assert_eq!(order("folder"), [r3.clone(), r1.clone(), r2.clone()]);
    assert_eq!(order("path"), [r2.clone(), r3.clone(), r1.clone()]);
    assert_eq!(order("full_name"), [r2.clone(), r1.clone(), r3.clone()]);
    // aaa (zz-org's, then the folder of no remote), mmm
    assert_eq!(order("name"), [r1.clone(), r3.clone(), r2.clone()]);
    assert!(Config::parse("[ui]\nsort = 'size'").is_err());
}

/// A refresh leaves the older branches unchecked again, but each keeps
/// what its last check said while it's due its next, moved since or not:
/// an issue it raised (unpushed, here) stays meanwhile, rather than going
/// until the check comes back (and the repo's row with it, in the TUI's
/// list of those needing attention).
#[test]
fn a_refresh_keeps_a_branchs_last_check_until_the_next() {
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    let r = r.canonicalize().unwrap();
    // a day apart, b00 the oldest: the two oldest left unchecked
    for n in 0..12 {
        git(&r, &["switch", "-q", "-c", &format!("b{n:02}"), "main"]);
        write(&r, "f", &format!("{n}\n"));
        commit_at(
            &r,
            &format!("b{n}"),
            &format!("2020-01-{:02}T12:00:00", n + 1),
        );
    }
    git(&r, &["switch", "-q", "main"]);
    let cfg = format!("roots = ['{}']", sb.path("dev").display());
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.keep_repos_open();
    w.check_branches_later();
    w.scan();
    let unpushed = |w: &Workspace| {
        w.get(&r).unwrap().issues.iter().find_map(|i| match i {
            Issue::UnpushedBranches(n) => Some(*n),
            _ => None,
        })
    };
    // (unchecked, and of those, carried)
    let left = |w: &Workspace| {
        let s = w.get(&r).unwrap().status().unwrap();
        let due: Vec<_> = s.branches.iter().filter(|b| b.unchecked).collect();
        (due.len(), due.iter().filter(|b| b.carried).count())
    };
    assert_eq!((left(&w), unpushed(&w)), ((2, 0), Some(10)));
    let now = w.status_reader().branches(&r);
    w.update_branches([(r.clone(), now)]);
    assert_eq!((left(&w), unpushed(&w)), ((0, 0), Some(12)));
    // refreshed: due again, their answers kept
    w.refresh(&r);
    assert_eq!((left(&w), unpushed(&w)), ((2, 2), Some(12)));
    assert_eq!(w.unchecked(), std::slice::from_ref(&r), "still to check");
    // one moved, to a commit older than any (so still left unchecked),
    // the repo refreshed: its last answer kept until checked all the same,
    // with its new tip
    git(&r, &["switch", "-q", "-c", "older", "main"]);
    write(&r, "g", "older\n");
    commit_at(&r, "older", "2019-01-01T12:00:00");
    let older = git(&r, &["rev-parse", "HEAD"]).trim().to_string();
    git(&r, &["switch", "-q", "main"]);
    git(&r, &["branch", "-q", "-D", "older"]);
    let before = w.get(&r).unwrap().status().unwrap().branches.clone();
    let before = before.iter().find(|b| b.name == "b00").unwrap().clone();
    git(&r, &["branch", "-f", "b00", &older]);
    w.refresh(&r);
    let s = w.get(&r).unwrap().status().unwrap();
    let b00 = s.branches.iter().find(|b| b.name == "b00").unwrap();
    assert_eq!((&b00.tip, b00.unchecked, b00.carried), (&older, true, true));
    assert_eq!(b00.unpushed, before.unpushed, "as its last check said");
    assert_eq!(unpushed(&w), Some(12));
    let now = w.status_reader().branches(&r);
    w.update_branches([(r.clone(), now)]);
    assert_eq!((left(&w), unpushed(&w)), ((0, 0), Some(12)));
}

/// A workspace that checks branches later (the TUI) has each status
/// check the newest ten others and HEAD's and the default branch: the rest
/// are left for [`Workspace::update_branches`], with what follows (issues).
/// What was checked before the branches moved isn't taken. Without it
/// (the CLI) every branch is checked at once.
#[test]
fn branches_left_unchecked_are_checked_later_unless_they_moved() {
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    let r = r.canonicalize().unwrap();
    for n in 0..12 {
        git(&r, &["switch", "-q", "-c", &format!("b{n:02}"), "main"]);
        write(&r, "f", &format!("{n}\n"));
        commit(&r, &format!("b{n}"));
    }
    git(&r, &["switch", "-q", "main"]);
    let cfg = format!("roots = ['{}']", sb.path("dev").display());
    let unpushed = |w: &Workspace| {
        w.get(&r).unwrap().issues.iter().find_map(|i| match i {
            Issue::UnpushedBranches(n) => Some(*n),
            _ => None,
        })
    };
    let left = |w: &Workspace| {
        w.get(&r)
            .and_then(|e| e.status())
            .map_or(0, |s| s.branches.iter().filter(|b| b.unchecked).count())
    };
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    // (as the TUI has it: checked through the kept repo)
    w.keep_repos_open();
    w.check_branches_later();
    w.scan();
    assert_eq!((left(&w), unpushed(&w)), (2, Some(10)));
    assert_eq!(w.unchecked(), std::slice::from_ref(&r));
    // checked on b00, then detached there (no branch moved, and in the
    // same order, b00 first) and the repo refreshed: that's stale too
    let head = |w: &Workspace| {
        let s = w.get(&r).unwrap().status().unwrap();
        s.branches
            .iter()
            .find(|b| b.is_head)
            .map(|b| b.name.clone())
    };
    git(&r, &["switch", "-q", "b00"]);
    w.refresh(&r);
    let early = w.status_reader().branches(&r);
    git(&r, &["switch", "-q", "--detach", "b00"]);
    w.refresh(&r);
    w.update_branches([(r.clone(), early)]);
    assert_eq!((head(&w), left(&w)), (None, 2));
    git(&r, &["switch", "-q", "main"]);
    w.refresh(&r);
    // checked, then a branch made and the repo refreshed: that's stale
    let early = w.status_reader().branches(&r);
    git(&r, &["branch", "b12", "b00"]);
    w.refresh(&r);
    assert_eq!(left(&w), 3);
    w.update_branches([(r.clone(), early)]);
    // (counted: the ten checked, and any of the three still saying what
    // their last check did, which ties in the commits' times decide)
    let carried = w.get(&r).and_then(|e| e.status()).map_or(0, |s| {
        s.branches
            .iter()
            .filter(|b| b.unchecked && b.carried)
            .count()
    });
    assert_eq!((left(&w), unpushed(&w)), (3, Some(10 + carried)));
    // checked now: all of them, and counted
    let now = w.status_reader().branches(&r);
    w.update_branches([(r.clone(), now)]);
    assert_eq!((left(&w), unpushed(&w)), (0, Some(13)));
    assert_eq!(w.unchecked(), Vec::<std::path::PathBuf>::new());
    // inverse: checked at once
    let w = ws(&sb, "");
    assert_eq!((left(&w), unpushed(&w)), (0, Some(13)));
    // and an issue ignored stays ignored once they're checked
    let cfg = format!("{cfg}\n[tags.ignore.issues]\nunpushed_branches = ['acme/w']");
    let mut w = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    w.check_branches_later();
    w.scan();
    let now = w.status_reader().branches(&r);
    w.update_branches([(r.clone(), now)]);
    let e = w.get(&r).unwrap();
    assert_eq!(
        (unpushed(&w), e.ignored_issues.clone()),
        (None, vec![Issue::UnpushedBranches(13)])
    );
}

/// The repos whose status found files stale are listed to refresh, and
/// those whose status found none aren't; refreshed, and statused again,
/// a repo leaves the list. One that can't be refreshed (another git
/// holding its index's lock) is said, with why.
#[test]
fn repos_with_stale_files_are_listed_to_refresh() {
    let sb = Sandbox::new();
    let touched = sb.init("dev/touched").canonicalize().unwrap();
    sb.init("dev/fresh");
    for r in [&touched, &sb.path("dev/fresh")] {
        touch_back(&r.join("README"), 2);
        git(r, &["add", "README"]);
    }
    touch_back(&touched.join("README"), 1);
    let mut w = ws(&sb, "");
    assert_eq!(w.stale(), std::slice::from_ref(&touched));
    let lock = touched.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let failed = w.refresh_stale();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(failed[0].0, touched);
    assert!(failed[0].1.contains("locked"), "{failed:?}");
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(w.refresh_stale(), []);
    w.refresh(&touched);
    assert_eq!(w.stale(), Vec::<std::path::PathBuf>::new());
}
