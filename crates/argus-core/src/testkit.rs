//! Test fixtures: real repositories built with the `git` CLI in temp dirs,
//! isolated from the developer's own git configuration.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use tempfile::TempDir;

static GLOBAL: OnceLock<(TempDir, PathBuf)> = OnceLock::new();

/// Private global gitconfig shared by all tests in the process. No
/// maintenance in the background: git starts it after a commit or fetch
/// and it holds `objects/maintenance.lock` for a moment, which a clone of
/// that repo then finds, starts to copy and loses (a clone failed so, once).
fn global_config() -> &'static Path {
    let (_, p) = GLOBAL.get_or_init(|| {
        let d = tempfile::tempdir().expect("tempdir");
        let p = d.path().join("gitconfig");
        std::fs::write(
            &p,
            "[user]\n\tname = Test\n\temail = test@example.com\n\
             [init]\n\tdefaultBranch = main\n\
             [commit]\n\tgpgsign = false\n\
             [protocol \"file\"]\n\tallow = always\n\
             [advice]\n\tdetachedHead = false\n\
             [gc]\n\tauto = 0\n\
             [maintenance]\n\tauto = false\n",
        )
        .unwrap();
        crate::isolation::isolate(vec![
            ("GIT_CONFIG_GLOBAL".into(), p.clone().into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ]);
        (d, p)
    });
    p
}

/// Run git in `dir`, panicking with its output on failure. Returns stdout.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let cfg = global_config();
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", cfg)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} in {} failed:\n{}{}",
        dir.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// [`git`], with `input` on its stdin.
pub fn git_with_input(dir: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", global_config())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn git");
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(input.as_bytes())
        .expect("write to git");
    let out = child.wait_with_output().expect("git ran");
    assert!(
        out.status.success(),
        "git {args:?} in {} failed:\n{}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Run git in `dir` where failure is expected (e.g. a conflicting merge);
/// returns whether it succeeded.
pub fn git_may_fail(dir: &Path, args: &[&str]) -> bool {
    let cfg = global_config();
    Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", cfg)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .output()
        .expect("spawn git")
        .status
        .success()
}

pub fn write(dir: &Path, rel: &str, content: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// Gives `file` a time `hours` back, its content as it was: what the
/// index has of it no longer matches, so a status reads it to see. (A
/// file as new as the index is read too, as it may have changed since,
/// in the same instant.)
pub fn touch_back(file: &Path, hours: u64) {
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600 * hours);
    std::fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(then)
        .unwrap();
}

pub fn commit(dir: &Path, msg: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
}

/// [`commit`], authored and committed at `date` (as git takes it, e.g.
/// `2020-01-02T12:00:00`): for an order by time that ties can't decide.
pub fn commit_at(dir: &Path, msg: &str, date: &str) {
    git(dir, &["add", "-A"]);
    let out = Command::new("git")
        .current_dir(dir)
        .args(["commit", "-q", "--allow-empty", "-m", msg])
        .env("GIT_CONFIG_GLOBAL", global_config())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git commit in {} failed:\n{}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

pub struct Sandbox {
    pub dir: TempDir,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Sandbox {
    pub fn new() -> Self {
        global_config();
        let dir = tempfile::tempdir().unwrap();
        Self { dir }
    }

    /// Canonical root (macOS tmp dirs are symlinked).
    pub fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap()
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel)
    }

    /// A local repo with one commit and no remote.
    pub fn init(&self, rel: &str) -> PathBuf {
        let p = self.path(rel);
        std::fs::create_dir_all(&p).unwrap();
        git(&p, &["init", "-q"]);
        write(&p, "README", "hello\n");
        commit(&p, "initial");
        p
    }

    /// `top` with the submodule `mid`, which has the submodule `leaf`, all
    /// checked out, and the plain folder `mid/leaf/deep/er`; and
    /// `top/scratch/clone`, a repo inside `top` that isn't a submodule.
    pub fn nested_submodules(&self) -> PathBuf {
        let add = |dir: &Path, src: &Path, at: &str| {
            let src = src.to_str().unwrap();
            let file = ["-c", "protocol.file.allow=always"];
            git(
                dir,
                &[&file[..], &["submodule", "add", "-q", src, at]].concat(),
            );
            commit(dir, "sub");
        };
        let leaf = self.init("src/leaf");
        let mid = self.init("src/mid");
        add(&mid, &leaf, "leaf");
        let top = self.init("top");
        add(&top, &mid, "mid");
        git(
            &top,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "update",
                "-q",
                "--init",
                "--recursive",
            ],
        );
        std::fs::create_dir_all(top.join("mid/leaf/deep/er")).unwrap();
        self.init("top/scratch/clone");
        top
    }

    /// A bare "forge" repo at `forge/<owner>/<name>.git` with one commit on main.
    pub fn remote(&self, owner: &str, name: &str) -> PathBuf {
        let bare = self.path(&format!("forge/{owner}/{name}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare"]);
        let seed = self.path(&format!("seed/{owner}/{name}"));
        std::fs::create_dir_all(&seed).unwrap();
        git(&seed, &["init", "-q"]);
        write(&seed, "README", &format!("{name}\n"));
        commit(&seed, "initial");
        git(&seed, &["push", "-q", bare.to_str().unwrap(), "main"]);
        bare
    }

    /// Clone a `remote()` as if it came from `https://github.com/<owner>/<name>`:
    /// the remote URL looks like GitHub's, and an `insteadOf` rewrite in the
    /// clone's config points git at the local bare repo.
    pub fn clone_as_github(&self, owner: &str, name: &str, rel: &str) -> PathBuf {
        let forge = format!("{}/", self.path("forge").display());
        let rewrite = format!("url.{forge}.insteadOf=https://github.com/");
        let url = format!("https://github.com/{owner}/{name}.git");
        let dest = self.path(rel);
        git(
            &self.root(),
            &[
                "-c",
                &rewrite,
                "clone",
                "-q",
                "--config",
                &rewrite,
                &url,
                dest.to_str().unwrap(),
            ],
        );
        dest
    }

    /// Push a new commit to the remote from a scratch clone, so that clones fall behind.
    pub fn advance_remote(&self, owner: &str, name: &str, file: &str) {
        let bare = self.path(&format!("forge/{owner}/{name}.git"));
        let tmp = self.path(&format!("scratch/{owner}/{name}-{file}"));
        git(
            &self.root(),
            &["clone", "-q", bare.to_str().unwrap(), tmp.to_str().unwrap()],
        );
        write(&tmp, file, "remote change\n");
        commit(&tmp, &format!("remote {file}"));
        git(&tmp, &["push", "-q", "origin", "HEAD"]);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// Clone `owner/name` at `rel` on a pushed branch `feat` that has then
    /// diverged: one local commit, one new commit on `origin/feat` (fetched).
    /// With `conflict`, both change `README`; otherwise separate files.
    /// A tracked `notes.txt` exists for dirtying.
    pub fn diverged(&self, owner: &str, name: &str, rel: &str, conflict: bool) -> PathBuf {
        self.remote(owner, name);
        let r = self.clone_as_github(owner, name, rel);
        git(&r, &["switch", "-q", "-c", "feat"]);
        write(&r, "notes.txt", "notes\n");
        commit(&r, "base");
        git(&r, &["push", "-q", "-u", "origin", "feat"]);
        let other = self.clone_as_github(owner, name, &format!("scratch/{owner}/{name}-other"));
        git(&other, &["switch", "-q", "feat"]);
        write(
            &other,
            if conflict { "README" } else { "theirs.txt" },
            "theirs\n",
        );
        commit(&other, "theirs");
        git(&other, &["push", "-q"]);
        write(&r, if conflict { "README" } else { "ours.txt" }, "ours\n");
        commit(&r, "ours");
        git(&r, &["fetch", "-q"]);
        r
    }
}

/// A small disk image mounted at `at` (below the sandbox), detached on
/// drop: another filesystem to test against. macOS lets an ordinary user
/// attach one, so this needs no root.
#[cfg(target_os = "macos")]
pub struct Mounted(pub PathBuf);

#[cfg(target_os = "macos")]
impl Mounted {
    pub fn new(sb: &Sandbox, at: &str) -> Self {
        let image = sb.path(&format!("{}.dmg", at.replace('/', "-")));
        let dir = sb.path(at);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let o = std::process::Command::new("hdiutil")
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "hdiutil {args:?}: {o:?}");
        };
        let image_s = image.to_str().unwrap();
        run(&[
            "create", "-quiet", "-size", "2m", "-fs", "HFS+", "-layout", "NONE", image_s,
        ]);
        run(&[
            "attach",
            "-quiet",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
            dir.to_str().unwrap(),
            image_s,
        ]);
        Mounted(dir)
    }
}

#[cfg(target_os = "macos")]
impl Drop for Mounted {
    fn drop(&mut self) {
        let _ = std::process::Command::new("hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&self.0)
            .status();
    }
}

/// Environment for running argus/git as a subprocess in isolation: private
/// git config, and `HOME`/XDG dirs inside `home`.
pub fn subprocess_env(home: &Path) -> Vec<(String, String)> {
    let cfg = global_config();
    vec![
        ("GIT_CONFIG_GLOBAL".into(), cfg.display().to_string()),
        ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ("HOME".into(), home.display().to_string()),
        (
            "XDG_CONFIG_HOME".into(),
            home.join(".config").display().to_string(),
        ),
        (
            "XDG_STATE_HOME".into(),
            home.join(".state").display().to_string(),
        ),
        (
            "XDG_CACHE_HOME".into(),
            home.join(".cache").display().to_string(),
        ),
        ("NO_COLOR".into(), "1".into()),
        ("GH_TOKEN".into(), String::new()),
    ]
}
