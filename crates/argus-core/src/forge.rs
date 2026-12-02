//! Forge abstraction (GitHub now; GitLab/Gitea/… later). Implementations live
//! in other crates so that core has no HTTP dependencies.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::identity::RepoId;

/// The forge kind that lists a directory: `host` is its path, holding a
/// directory per owner, holding the repos (`<host>/<owner>/<name>[.git]`).
pub const DIR: &str = "dir";

/// Identities for repos cloned from directory forges, whose remotes are
/// paths: `<host>/<owner>/<name>`, as the forge lists them. Other remotes
/// as [`RepoId::from_url`].
#[derive(Debug, Clone, Default)]
pub struct LocalForges(Vec<(String, PathBuf)>);

impl LocalForges {
    /// From each directory forge's `host`, as written in its `[[track]]`.
    pub fn new<'h>(hosts: impl IntoIterator<Item = &'h str>) -> Self {
        Self(
            hosts
                .into_iter()
                .map(|h| (h.to_string(), real(&dir_path(h))))
                .collect(),
        )
    }

    pub fn id(&self, url: &str) -> Option<RepoId> {
        RepoId::from_url(url).or_else(|| self.local(url))
    }

    fn local(&self, url: &str) -> Option<RepoId> {
        let path = real(Path::new(url.strip_prefix("file://").unwrap_or(url)));
        let owner_dir = path.parent()?;
        let (host, _) = self
            .0
            .iter()
            .find(|(_, base)| owner_dir.parent() == Some(base.as_path()))?;
        let name = path.file_name()?.to_str()?;
        let owner = owner_dir.file_name()?.to_str()?;
        Some(RepoId::new(
            host,
            owner,
            name.strip_suffix(".git").unwrap_or(name),
        ))
    }
}

/// A directory forge's directory, from its `host`.
pub fn dir_path(host: &str) -> PathBuf {
    crate::paths::expand_tilde(Path::new(host))
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The environment variables a GitHub token for `host` is taken from
/// before gh's login, the first set winning: as gh has it, github.com's
/// aren't another host's.
pub fn token_vars(host: &str) -> [&'static str; 2] {
    match host.eq_ignore_ascii_case("github.com") {
        true => ["GH_TOKEN", "GITHUB_TOKEN"],
        false => ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"],
    }
}

/// The variable of [`token_vars`] that gives `host`'s token, as `env` has
/// them: logging in with gh wouldn't change the token argus uses then.
pub fn token_from_env(host: &str, env: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    (token_vars(host).into_iter()).find(|v| env(v).is_some_and(|t| !t.is_empty()))
}

/// Why logging in to `host` with gh is left alone: a token from `env`
/// would still come first.
pub fn login_refused(host: &str, env: impl Fn(&str) -> Option<String>) -> Option<String> {
    let var = token_from_env(host, env)?;
    Some(format!(
        "{var} gives the token for {host}, before gh's login: unset it to use gh's"
    ))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRepo {
    pub id: RepoId,
    pub ssh_url: String,
    pub https_url: String,
    pub archived: bool,
    pub fork: bool,
    pub default_branch: Option<String>,
    pub description: Option<String>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Ssh,
    #[default]
    Https,
}

impl RemoteRepo {
    pub fn clone_url(&self, p: Protocol) -> &str {
        match p {
            Protocol::Ssh => &self.ssh_url,
            Protocol::Https => &self.https_url,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error("authentication: {0}")]
    Auth(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    Other(String),
}

/// What became of a repo its owner's listing no longer has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whereabouts {
    /// Still there under its name (the listing leaves it out).
    Here,
    /// Renamed, or moved to another owner: what it is now.
    Moved(RepoId),
    /// Deleted, or out of reach of the token.
    Gone,
}

/// What a forge says of a repo beyond what git has: for showing, never
/// what argus decides by.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RepoInfo {
    pub open_issues: usize,
    pub open_pulls: usize,
    /// The repo this one is a fork of, where its issues and pull
    /// requests mostly are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentInfo>,
    /// A pull request from each of the branches asked about that has one:
    /// its open one, else its newest.
    pub pulls: Vec<PullRequest>,
}

/// The repo a fork came from: `owner/name` and its counts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ParentInfo {
    pub name: String,
    pub open_issues: usize,
    pub open_pulls: usize,
}

impl RepoInfo {
    /// The counts in words: a fork's are its parent's, named, with its
    /// own after them when it has any.
    pub fn counts(&self) -> String {
        let said = |issues: usize, pulls: usize| {
            format!(
                "{issues} open {}, {pulls} open pull {}",
                crate::plural(issues, "issue", "issues"),
                crate::plural(pulls, "request", "requests"),
            )
        };
        let own = said(self.open_issues, self.open_pulls);
        match &self.parent {
            None => own,
            Some(p) => {
                let theirs = format!("{}: {}", p.name, said(p.open_issues, p.open_pulls));
                match self.open_issues + self.open_pulls {
                    0 => theirs,
                    _ => format!("{theirs}; this fork: {own}"),
                }
            }
        }
    }

    pub fn pull(&self, branch: &str) -> Option<&PullRequest> {
        self.pulls.iter().find(|p| p.branch == branch)
    }
}

/// The branches of a repo worth asking a forge about: the local ones
/// that aren't the default branch, the checked-out one first (a forge
/// may ask about only so many).
pub fn branches_to_ask(s: &crate::status::RepoStatus) -> Vec<String> {
    let mut v: Vec<&crate::status::BranchInfo> = s
        .branches
        .iter()
        .filter(|b| s.default_branch.as_deref() != Some(b.name.as_str()))
        .collect();
    v.sort_by_key(|b| !b.is_head);
    v.into_iter().map(|b| b.name.clone()).collect()
}

/// Whose pull requests from this clone's branches may be, besides the
/// repo's own owner: the owners of its other remotes on the same host
/// (a fork pushed to beside the upstream it was cloned from).
pub fn head_owners(id: &RepoId, s: &crate::status::RepoStatus) -> Vec<String> {
    let mut v: Vec<String> = s
        .other_remotes
        .iter()
        .filter_map(|u| RepoId::from_url(u))
        .filter(|o| o.host == id.host && !o.owner.eq_ignore_ascii_case(&id.owner))
        .map(|o| o.owner.to_lowercase())
        .collect();
    v.sort();
    v.dedup();
    v
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    /// The local branch it's from.
    pub branch: String,
    pub number: u64,
    pub title: String,
    pub state: PullState,
    pub draft: bool,
    pub url: String,
    pub review: Option<Review>,
    pub checks: Option<Checks>,
    /// The repo it asks to be merged into, when that's another one (the
    /// repo this one is a fork of): `owner/name`.
    pub into: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    Approved,
    ChangesRequested,
    Required,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checks {
    Passing,
    Failing,
    Pending,
}

impl PullRequest {
    /// `#12 open, approved, checks failing`: reviews and checks only
    /// while it's open, when they still matter.
    pub fn summary(&self) -> String {
        let mut v = vec![format!(
            "#{} {}",
            self.number,
            match (self.state, self.draft) {
                (PullState::Open, true) => "draft",
                (PullState::Open, false) => "open",
                (PullState::Merged, _) => "merged",
                (PullState::Closed, _) => "closed unmerged",
            }
        )];
        if self.state == PullState::Open {
            v.extend(self.review.map(|r| match r {
                Review::Approved => "approved".to_string(),
                Review::ChangesRequested => "changes requested".into(),
                Review::Required => "review required".into(),
            }));
            v.extend(self.checks.map(|c| match c {
                Checks::Passing => "checks passing".to_string(),
                Checks::Failing => "checks failing".into(),
                Checks::Pending => "checks running".into(),
            }));
        }
        let mut s = v.join(", ");
        if let Some(into) = &self.into {
            s += &format!(" into {into}");
        }
        s
    }
}

/// A change to a repo's default branch on its forge: never made without
/// being asked (it's the forge's, shared by everyone's clones).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum DefaultChange {
    /// Make an existing branch the default.
    Use { branch: String },
    /// Rename the default branch, `from` being what it's taken to be now
    /// (refused if the forge says otherwise). GitHub moves its open pull
    /// requests and branch protection to the new name.
    Rename { from: String, to: String },
    /// Create `branch` at the commit `at`, then make it the default.
    Create { branch: String, at: String },
}

impl DefaultChange {
    /// The branch that's the default after the change.
    pub fn branch(&self) -> &str {
        match self {
            DefaultChange::Use { branch } | DefaultChange::Create { branch, .. } => branch,
            DefaultChange::Rename { to, .. } => to,
        }
    }

    /// What it does, for a question or a message: `rename main to trunk`.
    pub fn label(&self) -> String {
        match self {
            DefaultChange::Use { branch } => format!("make {branch} the default branch"),
            DefaultChange::Rename { from, to } => {
                format!("rename the default branch {from} to {to}")
            }
            DefaultChange::Create { branch, at } => format!(
                "create {branch} at {} and make it the default branch",
                at.chars().take(7).collect::<String>()
            ),
        }
    }
}

/// An open pull request into a branch, as listed to move it elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPull {
    pub number: u64,
    pub title: String,
    /// Where its changes are: `branch`, or `owner:branch` from a fork.
    pub head: String,
    pub author: String,
    pub draft: bool,
    pub url: String,
}

impl OpenPull {
    /// `#12 Fix it (feat, by ann, draft)`.
    pub fn line(&self) -> String {
        let draft = if self.draft { ", draft" } else { "" };
        format!(
            "#{} {} ({}, by {}{draft})",
            self.number, self.title, self.head, self.author
        )
    }
}

pub trait Forge: Send + Sync {
    /// e.g. `github`
    fn kind(&self) -> &str;
    fn host(&self) -> &str;
    /// Repositories of an org or user, optionally restricted to a team.
    fn list(&self, owner: &str, team: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError>;
    /// Preferred clone protocol (e.g. from `gh config get git_protocol`).
    fn protocol(&self) -> Protocol {
        Protocol::Https
    }
    /// Where a repo the forge no longer lists has gone. A forge that
    /// can't say more than its listing did: gone.
    fn whereabouts(&self, _id: &RepoId) -> Result<Whereabouts, ForgeError> {
        Ok(Whereabouts::Gone)
    }
    /// What the forge says of the repo, and of pull requests from
    /// `branches` whose head is the repo's owner's or one of `owners`'
    /// ([`head_owners`]); `None` from a kind of forge with nothing to say.
    fn info(
        &self,
        _id: &RepoId,
        _branches: &[String],
        _owners: &[String],
    ) -> Result<Option<RepoInfo>, ForgeError> {
        Ok(None)
    }
    /// Change the repo's default branch, as asked. A kind of forge that
    /// can't: an error saying so.
    fn change_default(&self, _id: &RepoId, _change: &DefaultChange) -> Result<(), ForgeError> {
        Err(ForgeError::Other(format!(
            "{} can't change a default branch",
            self.kind()
        )))
    }
    /// The open pull requests into `base` (the first hundred).
    fn open_pulls_into(&self, _id: &RepoId, _base: &str) -> Result<Vec<OpenPull>, ForgeError> {
        Ok(vec![])
    }
    /// Make the pull request `number` go into `base` instead.
    fn retarget_pull(&self, _id: &RepoId, _number: u64, _base: &str) -> Result<(), ForgeError> {
        Err(ForgeError::Other(format!(
            "{} can't move a pull request",
            self.kind()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A token from the environment comes first, by gh's variables for the
    /// host (an empty one isn't one); then logging in with gh changes
    /// nothing, and that's said.
    #[test]
    fn a_token_from_the_environment_comes_before_ghs_login() {
        let env = |set: &'static [(&'static str, &'static str)]| {
            move |v: &str| {
                set.iter()
                    .find(|(k, _)| *k == v)
                    .map(|(_, t)| t.to_string())
            }
        };
        assert_eq!(token_from_env("github.com", env(&[])), None);
        assert_eq!(login_refused("github.com", env(&[])), None);
        let both = env(&[("GH_TOKEN", "a"), ("GITHUB_TOKEN", "b")]);
        assert_eq!(token_from_env("github.com", both), Some("GH_TOKEN"));
        let second = env(&[("GH_TOKEN", ""), ("GITHUB_TOKEN", "b")]);
        assert_eq!(token_from_env("GitHub.com", second), Some("GITHUB_TOKEN"));
        // another host has its own
        let ghe = env(&[("GH_TOKEN", "a"), ("GITHUB_ENTERPRISE_TOKEN", "e")]);
        assert_eq!(
            token_from_env("ghe.corp", ghe),
            Some("GITHUB_ENTERPRISE_TOKEN")
        );
        assert_eq!(token_from_env("ghe.corp", env(&[("GH_TOKEN", "a")])), None);
        let why = login_refused("ghe.corp", env(&[("GH_ENTERPRISE_TOKEN", "e")])).unwrap();
        assert!(
            why.contains("GH_ENTERPRISE_TOKEN") && why.contains("ghe.corp"),
            "{why}"
        );
    }

    #[test]
    fn a_path_in_a_directory_forge_has_an_identity() {
        let d = tempfile::tempdir().unwrap();
        let base = d.path().join("forge");
        for repo in ["acme/w.git", "acme/plain"] {
            std::fs::create_dir_all(base.join(repo)).unwrap();
        }
        let host = base.to_str().unwrap();
        let f = LocalForges::new([host]);
        let id = |url: &str| f.id(url).map(|i| i.to_string());
        let want = |name| Some(format!("{}/acme/{name}", host.to_lowercase()));
        assert_eq!(id(&format!("{host}/acme/w.git")), want("w"));
        assert_eq!(id(&format!("file://{host}/acme/w.git")), want("w"));
        assert_eq!(id(&format!("{host}/acme/plain")), want("plain"));
        // inverse: elsewhere, or not an owner's directory, it's a path
        assert_eq!(id(&format!("{host}/acme")), None);
        assert_eq!(id(&d.path().join("acme/w.git").display().to_string()), None);
        assert_eq!(
            LocalForges::default().id(&format!("{host}/acme/w.git")),
            None
        );
        // and forge URLs as ever
        assert_eq!(
            id("git@github.com:acme/w.git").as_deref(),
            Some("github.com/acme/w")
        );
    }

    #[test]
    fn a_forge_that_doesnt_say_clones_over_https() {
        struct Quiet;
        impl Forge for Quiet {
            fn kind(&self) -> &str {
                "quiet"
            }
            fn host(&self) -> &str {
                "example.com"
            }
            fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
                Ok(vec![])
            }
        }
        assert_eq!(Quiet.protocol(), Protocol::Https);
    }

    fn pr(state: PullState, draft: bool) -> PullRequest {
        PullRequest {
            branch: "feat".into(),
            number: 12,
            title: "Add it".into(),
            state,
            draft,
            url: "https://github.com/acme/w/pull/12".into(),
            review: Some(Review::Approved),
            checks: Some(Checks::Failing),
            into: None,
        }
    }

    #[test]
    fn a_pull_request_is_summed_up_by_state_then_review_and_checks_while_open() {
        assert_eq!(
            pr(PullState::Open, false).summary(),
            "#12 open, approved, checks failing"
        );
        let mut p = pr(PullState::Open, true);
        (p.review, p.checks) = (Some(Review::ChangesRequested), Some(Checks::Pending));
        assert_eq!(p.summary(), "#12 draft, changes requested, checks running");
        (p.review, p.checks) = (Some(Review::Required), Some(Checks::Passing));
        assert_eq!(p.summary(), "#12 draft, review required, checks passing");
        (p.review, p.checks) = (None, None);
        assert_eq!(p.summary(), "#12 draft");
        // once it's over, only how it ended
        assert_eq!(pr(PullState::Merged, false).summary(), "#12 merged");
        assert_eq!(pr(PullState::Closed, true).summary(), "#12 closed unmerged");
        // to another repo: said
        let mut p = pr(PullState::Merged, false);
        p.into = Some("up/w".into());
        assert_eq!(p.summary(), "#12 merged into up/w");
    }

    #[test]
    fn counts_are_the_parents_for_a_fork_with_its_own_when_it_has_any() {
        let mut i = RepoInfo {
            open_issues: 1,
            open_pulls: 2,
            ..Default::default()
        };
        assert_eq!(i.counts(), "1 open issue, 2 open pull requests");
        i.parent = Some(ParentInfo {
            name: "up/w".into(),
            open_issues: 26,
            open_pulls: 1,
        });
        assert_eq!(
            i.counts(),
            "up/w: 26 open issues, 1 open pull request; this fork: 1 open issue, 2 open pull requests"
        );
        (i.open_issues, i.open_pulls) = (0, 0);
        assert_eq!(i.counts(), "up/w: 26 open issues, 1 open pull request");
        // one of the two is enough to say the fork's own
        i.open_pulls = 1;
        assert!(
            i.counts()
                .ends_with("; this fork: 0 open issues, 1 open pull request")
        );
    }

    #[test]
    fn info_finds_a_branchs_pull_request_and_a_forge_may_have_none() {
        let info = RepoInfo {
            pulls: vec![pr(PullState::Open, false)],
            ..Default::default()
        };
        assert_eq!(info.pull("feat").map(|p| p.number), Some(12));
        assert!(info.pull("other").is_none());
        struct Plain;
        impl Forge for Plain {
            fn kind(&self) -> &str {
                "plain"
            }
            fn host(&self) -> &str {
                "h"
            }
            fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
                Ok(vec![])
            }
        }
        let id = RepoId::new("h", "o", "n");
        assert_eq!(Plain.info(&id, &[], &[]).unwrap(), None);
        assert_eq!(Plain.whereabouts(&id).unwrap(), Whereabouts::Gone);
    }

    #[test]
    fn the_branches_asked_about_leave_out_the_default_and_start_with_the_current() {
        use crate::testkit::{Sandbox, git};
        let sb = Sandbox::new();
        let r = sb.init("r");
        for b in ["a", "b", "c"] {
            git(&r, &["branch", "-q", b]);
        }
        let ask = || branches_to_ask(&crate::status::status(&r, Default::default()).unwrap());
        assert_eq!(ask(), ["a", "b", "c"]);
        git(&r, &["switch", "-q", "b"]);
        assert_eq!(ask(), ["b", "a", "c"]);
    }
}

#[cfg(test)]
mod default_tests {
    use super::*;

    #[test]
    fn a_default_change_says_what_it_does_and_which_branch_is_the_default_after() {
        let use_ = DefaultChange::Use {
            branch: "feat".into(),
        };
        let rename = DefaultChange::Rename {
            from: "main".into(),
            to: "trunk".into(),
        };
        let create = DefaultChange::Create {
            branch: "next".into(),
            at: "0123456789abcdef".into(),
        };
        assert_eq!(
            [use_.branch(), rename.branch(), create.branch()],
            ["feat", "trunk", "next"]
        );
        assert_eq!(use_.label(), "make feat the default branch");
        assert_eq!(rename.label(), "rename the default branch main to trunk");
        assert_eq!(
            create.label(),
            "create next at 0123456 and make it the default branch"
        );
    }

    #[test]
    fn an_open_pull_request_line_says_its_branch_author_and_draft() {
        let mut p = OpenPull {
            number: 7,
            title: "Fix it".into(),
            head: "ann:fix".into(),
            author: "ann".into(),
            draft: false,
            url: "u".into(),
        };
        assert_eq!(p.line(), "#7 Fix it (ann:fix, by ann)");
        p.draft = true;
        assert_eq!(p.line(), "#7 Fix it (ann:fix, by ann, draft)");
    }

    /// A kind of forge that can't change a default or move a pull request
    /// says so, rather than seeming to.
    #[test]
    fn a_forge_that_cant_change_a_default_or_move_a_pull_request_says_so() {
        struct Plain;
        impl Forge for Plain {
            fn kind(&self) -> &str {
                "plain"
            }
            fn host(&self) -> &str {
                "h"
            }
            fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
                Ok(vec![])
            }
        }
        let id = RepoId {
            host: "h".into(),
            owner: "o".into(),
            name: "n".into(),
        };
        let change = DefaultChange::Use { branch: "b".into() };
        let said = |r: Result<(), ForgeError>| match r {
            Err(ForgeError::Other(m)) => m,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            said(Plain.change_default(&id, &change)),
            "plain can't change a default branch"
        );
        assert_eq!(
            said(Plain.retarget_pull(&id, 7, "b")),
            "plain can't move a pull request"
        );
        assert!(Plain.open_pulls_into(&id, "b").unwrap().is_empty());
    }
}
