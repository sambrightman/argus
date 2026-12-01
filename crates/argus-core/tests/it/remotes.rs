//! argus's fetches and pulls: the clone's idea of the default branch
//! follows the remote's, local branches stay as they are, and what the
//! remote no longer has is recorded, to show and to prune when asked.

use argus_core::attention::{Issue, issues};
use argus_core::fix::{FixKind, plan};
use argus_core::ops::{Op, run};
use argus_core::remotes::Moved;
use argus_core::status::{Head, RepoStatus, StatusOptions, status};
use argus_core::testkit::{Sandbox, commit, git};
use pretty_assertions::assert_eq;
use std::path::{Path, PathBuf};

fn st(p: &Path) -> RepoStatus {
    status(p, StatusOptions::default()).unwrap()
}

/// A clone of a remote whose default branch is then renamed from `main`
/// to `trunk` there, as GitHub's rename does.
fn renamed_upstream() -> (Sandbox, PathBuf) {
    let sb = Sandbox::new();
    let bare = sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    git(&bare, &["branch", "-m", "main", "trunk"]);
    (sb, r)
}

fn fetch(r: &Path) {
    let o = run(r, &Op::Fetch);
    assert!(o.success, "{}", o.output);
}

fn kinds(s: &RepoStatus) -> Vec<FixKind> {
    plan(s, &Default::default())
        .iter()
        .map(|f| f.kind)
        .collect()
}

fn branches(r: &Path) -> String {
    git(
        r,
        &["branch", "--format=%(refname:short) %(upstream:short)"],
    )
    .trim()
    .to_string()
}

/// The default follows the remote's on a fetch, and nothing local moves:
/// the branch stays, and none is created for the new default.
#[test]
fn a_fetch_follows_the_remotes_default_and_leaves_local_branches_alone() {
    let (_sb, r) = renamed_upstream();
    assert_eq!(st(&r).default_branch.as_deref(), Some("main"));
    fetch(&r);
    let s = st(&r);
    assert_eq!(s.default_branch.as_deref(), Some("trunk"));
    assert_eq!(s.head, Head::Branch("main".into()));
    assert_eq!(branches(&r), "main origin/main");
    assert_eq!(
        s.default_moved,
        Some(Moved {
            remote: "origin".into(),
            from: "main".into(),
            to: "trunk".into(),
        })
    );
    // off the default now, with nothing unpushed: switching is offered
    assert!(issues(&s).contains(&Issue::NonDefaultBranch));
    assert!(kinds(&s).contains(&FixKind::SwitchDefault));
}

/// Your own setting for following the remote's HEAD wins, for a remote or
/// for all of them.
#[test]
fn your_own_follow_setting_is_left_to_decide() {
    for key in ["remote.origin.followRemoteHEAD", "fetch.followRemoteHEAD"] {
        let (_sb, r) = renamed_upstream();
        git(&r, &["config", key, "never"]);
        fetch(&r);
        let s = st(&r);
        assert_eq!(s.default_branch.as_deref(), Some("main"), "{key}");
        assert_eq!(s.default_moved, None, "{key}");
    }
}

/// A pull fetches as a fetch does: the default follows there too.
#[test]
fn a_pull_follows_the_remotes_default_too() {
    let (sb, r) = renamed_upstream();
    // on a branch the remote still has, so the pull itself works
    let bare = sb.path("forge/acme/w.git");
    git(&bare, &["branch", "dev", "trunk"]);
    git(
        &r,
        &["fetch", "-q", "origin", "dev:refs/remotes/origin/dev"],
    );
    git(&r, &["switch", "-q", "--track", "origin/dev"]);
    let o = run(&r, &Op::Pull);
    assert!(o.success, "{}", o.output);
    assert_eq!(st(&r).default_branch.as_deref(), Some("trunk"));
}

/// What the remote no longer has is said after a fetch, and pruned when
/// asked: those refs alone, local branches untouched.
#[test]
fn remote_branches_gone_are_found_by_a_fetch_and_pruned_when_asked() {
    let (_sb, r) = renamed_upstream();
    fetch(&r);
    let s = st(&r);
    assert_eq!(s.stale_remote_refs, ["refs/remotes/origin/main"]);
    assert!(issues(&s).contains(&Issue::StaleRemoteRefs(1)));
    let f = plan(&s, &Default::default())
        .into_iter()
        .find(|f| f.kind == FixKind::PruneRemoteRefs)
        .unwrap();
    assert_eq!(
        f.op,
        Op::DeleteRemoteRefs {
            refs: vec!["refs/remotes/origin/main".into()]
        }
    );
    assert!(FixKind::PruneRemoteRefs.needs_confirmation());
    let o = run(&r, &f.op);
    assert!(o.success, "{}", o.output);
    let refs = git(&r, &["for-each-ref", "--format=%(refname)", "refs/remotes"]);
    assert_eq!(
        refs.trim(),
        "refs/remotes/origin/HEAD\nrefs/remotes/origin/trunk"
    );
    assert_eq!(branches(&r), "main origin/main");
    let s = st(&r);
    assert!(s.stale_remote_refs.is_empty());
    assert!(!issues(&s).contains(&Issue::StaleRemoteRefs(1)));
    // the branch's upstream is gone now, as git says
    assert!(s.upstream.as_ref().is_some_and(|t| t.gone));
}

/// Pruned anyway by your config: nothing is asked or recorded; and a
/// fetch that finds nothing gone says nothing.
#[test]
fn nothing_is_recorded_when_your_config_prunes_or_nothing_is_gone() {
    let (_sb, r) = renamed_upstream();
    git(&r, &["config", "fetch.prune", "true"]);
    fetch(&r);
    let s = st(&r);
    assert!(s.stale_remote_refs.is_empty());
    assert!(!kinds(&s).contains(&FixKind::PruneRemoteRefs));
    let sb = Sandbox::new();
    sb.remote("acme", "w");
    let r = sb.clone_as_github("acme", "w", "dev/w");
    fetch(&r);
    let s = st(&r);
    assert!(s.stale_remote_refs.is_empty());
    assert_eq!(s.default_moved, None);
    assert!(!r.join(".git/argus").exists(), "no record of nothing");
}

/// A record of what was gone is replaced by the next fetch that asks:
/// the remote has the branch again, and it's no longer said.
#[test]
fn the_next_fetch_replaces_whats_recorded_gone() {
    let (sb, r) = renamed_upstream();
    fetch(&r);
    assert_eq!(st(&r).stale_remote_refs.len(), 1);
    git(&sb.path("forge/acme/w.git"), &["branch", "main", "trunk"]);
    fetch(&r);
    assert!(st(&r).stale_remote_refs.is_empty());
}

/// After the default moved, the old one's branch can take the new name
/// and upstream, when chosen; not when there's a branch of that name
/// already, or the branch tracks something else.
#[test]
fn the_old_defaults_branch_can_be_renamed_to_the_new_one() {
    let (_sb, r) = renamed_upstream();
    fetch(&r);
    commit(&r, "mine");
    // (kept by a second fetch, which sees no move)
    fetch(&r);
    let s = st(&r);
    let f = plan(&s, &Default::default())
        .into_iter()
        .find(|f| f.kind == FixKind::RenameToDefault)
        .unwrap();
    assert_eq!(
        f.op,
        Op::RenameBranch {
            from: "main".into(),
            to: "trunk".into(),
            upstream: "origin/trunk".into(),
        }
    );
    assert!(!FixKind::RenameToDefault.manual());
    assert!(
        !argus_core::config::FixConfig::default()
            .auto
            .contains(&FixKind::RenameToDefault)
    );
    let o = run(&r, &f.op);
    assert!(o.success, "{}", o.output);
    assert_eq!(branches(&r), "trunk origin/trunk");
    let s = st(&r);
    assert_eq!(s.head, Head::Branch("trunk".into()));
    assert!(s.on_default());
    assert_eq!(
        s.upstream.as_ref().map(|t| t.ahead),
        Some(1),
        "the work kept"
    );
    assert!(!kinds(&s).contains(&FixKind::RenameToDefault));

    // inverse: a local branch of the new name already
    let (_sb, r) = renamed_upstream();
    fetch(&r);
    git(&r, &["branch", "trunk", "origin/trunk"]);
    assert!(!kinds(&st(&r)).contains(&FixKind::RenameToDefault));
    // inverse: the old name tracking another branch
    let (_sb, r) = renamed_upstream();
    fetch(&r);
    git(&r, &["branch", "-u", "origin/trunk", "main"]);
    assert!(!kinds(&st(&r)).contains(&FixKind::RenameToDefault));
}
