//! The runtime carrying out the app's effects: files written, background
//! work done and its results applied, URLs opened, programs run. Real
//! repos and files; only the forge is faked.

use std::path::{Path, PathBuf};
use std::time::Duration;

use argus_core::config::Config;
use argus_core::forge::{Forge, ForgeError, RemoteRepo};
use argus_core::identity::RepoId;
use argus_core::status::Head;
use argus_core::testkit::{Sandbox, commit, git, touch_back, write};
use argus_core::{State, Workspace};
use argus_tui::app::{Action, App, Effect, Scope};
use argus_tui::{Options, Runtime, run_suspended};

const WAIT: Duration = Duration::from_secs(60);

fn no_forge(_: &str, _: &str) -> Result<Box<dyn Forge>, ForgeError> {
    Err(ForgeError::Auth("no forge in this test".into()))
}

/// A scanned app over three clones (`clean`, `dirty`, `feature` on a
/// pushed branch), and a runtime writing to the sandbox's config and state.
fn setup(extra: &str) -> (Sandbox, App, Runtime) {
    let sb = Sandbox::new();
    for n in ["clean", "dirty", "feature"] {
        sb.remote("acme", n);
        sb.clone_as_github("acme", n, &format!("dev/{n}"));
    }
    write(&sb.path("dev/dirty"), "README", "changed\n");
    let f = sb.path("dev/feature");
    git(&f, &["switch", "-q", "-c", "feat"]);
    argus_core::testkit::commit(&f, "feat");
    git(&f, &["push", "-q", "-u", "origin", "feat"]);
    let rt = runtime(&sb, &sb.path("config.toml"), "true", &no_forge);
    let cfg = format!(
        "roots = ['{}']\n{extra}\n[ui]\nattention_only = false\nforge_info = false",
        sb.path("dev").display()
    );
    let mut ws = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    ws.scan();
    (sb, App::new(ws), rt)
}

fn runtime(
    sb: &Sandbox,
    config: &Path,
    opener: &str,
    forge: argus_core::pull::ForgeFactory<'static>,
) -> Runtime {
    Runtime::new(Options {
        config_path: config.to_path_buf(),
        forge_factory: forge,
        opener: opener.into(),
        ..options(sb)
    })
}

fn options(sb: &Sandbox) -> Options {
    Options {
        state_path: sb.path("state.toml"),
        config_path: sb.path("config.toml"),
        forge_factory: &no_forge,
        notices: vec![],
        opener: "true".into(),
        start_in: None,
        verbose: false,
        early_steps: vec![],
        startup: None,
    }
}

/// Put the cursor on the repo named `name`.
fn select(app: &mut App, name: &str) {
    app.act(Action::Top);
    while app.current().unwrap().display_name() != name {
        let at = app.cursor;
        app.act(Action::NextRepo);
        assert_ne!(app.cursor, at, "{name} not listed");
    }
}

/// Carry out `effects` and everything that follows, until no background
/// work is left.
fn run(app: &mut App, rt: &mut Runtime, effects: Vec<Effect>) {
    for e in effects {
        assert!(rt.exec(app, e).is_empty(), "nothing needs the terminal");
    }
    assert!(rt.settle(app, WAIT), "background work didn't finish");
}

fn path(app: &App, name: &str) -> PathBuf {
    let i = app
        .ws
        .entries
        .iter()
        .position(|e| e.display_name() == name)
        .unwrap();
    app.ws.entries[i].path.clone()
}

/// The startup step, begun before the TUI, holds everything until the
/// first scan's rows are in: the scan in it. What's started once they're
/// in (the stale indexes refreshed), and a scan after, are steps of their
/// own.
#[test]
fn startup_holds_everything_until_the_first_scan_is_in() {
    use argus_core::trace::{self, Step};
    use std::sync::{Arc, Mutex};
    let (sb, mut app, _) = setup("");
    let got: Arc<Mutex<Vec<Step>>> = Arc::default();
    let into = got.clone();
    trace::set_sink(Some((
        trace::Form::Whole,
        Arc::new(move |s: Step| into.lock().unwrap().push(s)),
    )));
    let startup = trace::begin("startup", || "startup".into());
    let mut rt = Runtime::new(Options {
        startup: Some(startup),
        ..options(&sb)
    });
    run(&mut app, &mut rt, vec![Effect::Scan]);
    // (the fixture's indexes are refreshed after the scan: not counted)
    let kinds = |got: &[Step]| {
        got.iter()
            .map(|s| s.kind.clone())
            .filter(|k| k != "refresh indexes")
            .collect::<Vec<_>>()
    };
    let tops = got.lock().unwrap().clone();
    assert_eq!(kinds(&tops), ["startup"], "{tops:#?}");
    let startup = &tops[0];
    let scan = startup
        .steps
        .iter()
        .find(|s| s.kind == "scan")
        .unwrap_or_else(|| panic!("the scan in {startup:#?}"));
    assert!(startup.took.unwrap() >= scan.took.unwrap());
    // inverse: the next scan by itself
    run(&mut app, &mut rt, vec![Effect::Scan]);
    trace::set_sink(None);
    assert_eq!(kinds(&got.lock().unwrap()), ["startup", "scan"]);
}

/// With `-v`, each step goes to the history: those taken before the TUI
/// started first, then what the runtime does (here, a refresh).
/// A theme or icon set picked in the TUI is saved in the config.
#[test]
fn ui_choices_are_saved_in_the_config() {
    let (sb, mut app, mut rt) = setup("");
    let effects = vec![Effect::SaveUi {
        key: "theme",
        value: "mono".into(),
    }];
    run(&mut app, &mut rt, effects);
    let saved = Config::load(&sb.path("config.toml")).unwrap();
    assert_eq!(saved.ui.theme, "mono");
    assert_eq!(app.message, None, "no error");
}

#[test]
fn verbose_steps_go_to_the_history() {
    use argus_core::trace::Step;
    use argus_tui::app::Happened;
    let (sb, mut app, _) = setup("");
    let mut rt = Runtime::new(Options {
        verbose: true,
        early_steps: vec![Step::new("config", "config ~/x", None)],
        ..options(&sb)
    });
    rt.log_steps(&mut app);
    let dirty = sb.path("dev/dirty");
    run(&mut app, &mut rt, vec![Effect::Refresh(vec![dirty])]);
    argus_core::trace::set_sink(None);
    let tops: Vec<&Step> = app
        .history
        .iter()
        .filter_map(|e| match &e.what {
            Happened::Step(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(tops[0].what, "config ~/x");
    // the refresh, whole: the repo's status in it, its parts in that
    let refresh = tops
        .iter()
        .find(|s| s.kind == "refresh")
        .expect("a refresh");
    let status = refresh
        .steps
        .iter()
        .find(|s| s.kind == "status")
        .expect("its status");
    assert!(status.what.contains("dev/dirty"), "{status:?}");
    assert!(status.steps.iter().any(|s| s.kind == "files"), "{status:?}");
    // inverse: not without it
    let (sb, mut app, _) = setup("");
    let mut rt = Runtime::new(options(&sb));
    rt.log_steps(&mut app);
    run(
        &mut app,
        &mut rt,
        vec![Effect::Refresh(vec![sb.path("dev/dirty")])],
    );
    assert!(
        !app.history
            .iter()
            .any(|e| matches!(e.what, Happened::Step(_)))
    );
}

#[test]
fn tags_are_written_to_the_config_file() {
    let (sb, mut app, mut rt) = setup("");
    select(&mut app, "acme/clean");
    let fx = app.act(Action::ToggleLabel(0));
    run(&mut app, &mut rt, fx);
    let saved = Config::load(&sb.path("config.toml")).unwrap();
    assert_eq!(saved.tags["favourite"].repos, ["github.com/acme/clean"]);
    // inverse: toggling back removes it
    let fx = app.act(Action::ToggleLabel(0));
    run(&mut app, &mut rt, fx);
    assert!(
        Config::load(&sb.path("config.toml")).unwrap().tags["favourite"]
            .repos
            .is_empty()
    );
}

#[test]
fn a_failed_save_is_reported() {
    let (sb, mut app, _) = setup("");
    // a directory where the config file should be
    std::fs::create_dir_all(sb.path("blocked/config.toml")).unwrap();
    let mut rt = runtime(&sb, &sb.path("blocked/config.toml"), "true", &no_forge);
    select(&mut app, "acme/clean");
    let fx = app.act(Action::ToggleLabel(0));
    run(&mut app, &mut rt, fx);
    let (msg, is_error) = app.message.clone().unwrap();
    assert!(is_error && msg.contains("config.toml"), "{msg}");
}

#[test]
fn state_is_written() {
    let (sb, mut app, mut rt) = setup("");
    select(&mut app, "acme/clean");
    app.act(Action::Snooze); // prompts, with 3d filled in
    let fx = app.on_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Enter,
        crossterm::event::KeyModifiers::NONE,
    ));
    run(&mut app, &mut rt, fx);
    let state = State::load(&sb.path("state.toml")).unwrap();
    assert!(
        state.snoozed.contains_key("github.com/acme/clean"),
        "{state:?}"
    );
}

/// `argus snooze` run while the TUI is open isn't undone by the TUI's
/// next save.
#[test]
fn saving_state_keeps_what_was_written_to_the_file_meanwhile() {
    let (sb, mut app, mut rt) = setup("");
    let mut other = State::load(&sb.path("state.toml")).unwrap();
    other.new.insert("elsewhere".into());
    other.save(&sb.path("state.toml")).unwrap();
    app.ws.state.new.insert("here".into());
    rt.exec(&mut app, Effect::SaveState);
    let want: std::collections::BTreeSet<String> = ["elsewhere", "here"].map(String::from).into();
    assert_eq!(State::load(&sb.path("state.toml")).unwrap().new, want);
    assert_eq!(app.ws.state.new, want, "and shown here");
    // inverse: taken out here, it stays out
    app.ws.state.new.remove("elsewhere");
    rt.exec(&mut app, Effect::SaveState);
    assert_eq!(
        State::load(&sb.path("state.toml")).unwrap().new,
        ["here".to_string()].into()
    );
}

#[test]
fn a_scan_finds_the_repos() {
    let (sb, _, mut rt) = setup("");
    let cfg = format!("roots = ['{}']", sb.path("dev").display());
    let ws = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    let mut app = App::new(ws);
    app.scanning = true;
    run(&mut app, &mut rt, vec![Effect::Scan]);
    assert!(!app.scanning);
    assert_eq!(app.ws.entries.len(), 3);
    // (the header counts them; the status line keeps its keys)
    assert_eq!(app.message, None);
    let said = |e: &argus_tui::app::Event| matches!(&e.what, argus_tui::app::Happened::Said(s) if s == "scanned: 3 repos");
    assert!(app.history.iter().any(said), "{:?}", app.history);
}

#[test]
fn a_refresh_reads_new_status() {
    let (sb, mut app, mut rt) = setup("");
    let clean = path(&app, "acme/clean");
    write(&sb.path("dev/clean"), "new-file", "x\n");
    run(
        &mut app,
        &mut rt,
        vec![Effect::Refresh(vec![clean.clone()])],
    );
    let s = app.ws.get(&clean).unwrap().status().unwrap();
    assert_eq!(s.changes.untracked, 1);
}

#[test]
fn jobs_run_and_their_results_are_applied() {
    let (_sb, mut app, mut rt) = setup("");
    select(&mut app, "acme/dirty");
    let dirty = path(&app, "acme/dirty");
    app.on_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('z'),
        crossterm::event::KeyModifiers::NONE,
    ));
    let fx = app.on_key(crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('z'),
        crossterm::event::KeyModifiers::NONE,
    ));
    run(&mut app, &mut rt, fx);
    assert!(app.running.is_empty());
    let entry = app.log.last().unwrap();
    assert!(
        entry.ok && entry.label.starts_with("stash"),
        "{:?}",
        entry.label
    );
    // the status was refreshed after the job
    let s = app.ws.get(&dirty).unwrap().status().unwrap();
    assert!(
        s.changes.is_clean() && s.stashes.len() == 1,
        "{:?}",
        s.changes
    );
}

#[test]
fn a_failing_job_is_logged_and_reported() {
    let (_sb, mut app, mut rt) = setup("");
    select(&mut app, "acme/clean");
    let clean = path(&app, "acme/clean");
    // a job that fails: switching to a branch that doesn't exist
    let fx = vec![Effect::Jobs(vec![argus_core::pull::Job {
        path: clean.clone(),
        family: clean.clone(),
        label: "switch nowhere".into(),
        op: argus_core::ops::Op::Switch {
            branch: "nowhere".into(),
        },
    }])];
    run(&mut app, &mut rt, fx);
    let entry = app.log.last().unwrap();
    assert!(!entry.ok && !entry.output.is_empty(), "{:?}", entry.output);
    let (msg, is_error) = app.message.clone().unwrap();
    assert!(is_error && msg.contains("failed"), "{msg}");
}

#[test]
fn auto_fix_applies_and_refreshes() {
    let (_sb, mut app, mut rt) = setup("[fix]\nauto = ['switch-default']");
    select(&mut app, "acme/feature");
    let feature = path(&app, "acme/feature");
    let fx = app.act(Action::AutoFix(Scope::Selected));
    run(&mut app, &mut rt, fx);
    let s = app.ws.get(&feature).unwrap().status().unwrap();
    assert_eq!(s.head, Head::Branch("main".into()));
    assert!(app.log.last().unwrap().ok);
}

#[test]
fn a_fix_asked_for_an_ignored_state_still_leaves_it_alone() {
    let (_sb, mut app, mut rt) = setup(
        "[fix]\nauto = ['switch-default']\n[tags.ignore.issues]\nnon_default_branch = ['acme/feature@feat']",
    );
    let feature = path(&app, "acme/feature");
    // as a stale selection might: the runtime checks for itself
    let fx = vec![Effect::Fix {
        paths: vec![feature.clone()],
        kinds: app.ws.config.fix.auto.clone(),
    }];
    run(&mut app, &mut rt, fx);
    let s = app.ws.get(&feature).unwrap().status().unwrap();
    assert_eq!(s.head, Head::Branch("feat".into()));
}

#[test]
fn opening_details_describes_a_head_past_the_limit_and_the_badge_follows() {
    let (_sb, mut app, mut rt) = setup("describe_limit = 1");
    let clean = path(&app, "acme/clean");
    git(&clean, &["tag", "v1"]);
    for i in 0..3 {
        commit(&clean, &format!("c{i}"));
    }
    git(&clean, &["switch", "-q", "--detach"]);
    let fx = app.act(Action::Refresh);
    run(&mut app, &mut rt, fx);
    let s = app.ws.get(&clean).unwrap().status().unwrap();
    assert!(s.describe_gave_up && s.describe.is_none(), "{s:?}");
    select(&mut app, "acme/clean");
    let fx = app.act(Action::ToggleExpand);
    assert_eq!(fx, [Effect::Describe(clean.clone())]);
    run(&mut app, &mut rt, fx);
    let want = git(&clean, &["describe", "--tags"]);
    let e = app.ws.get(&clean).unwrap();
    assert_eq!(e.status().unwrap().describe.as_deref(), Some(want.trim()));
    let badge = argus_core::badges::branch(e, &argus_core::icons::UNICODE)
        .unwrap()
        .text;
    assert!(badge.ends_with(want.trim()), "{badge}");
    // later refreshes keep it
    let fx = app.act(Action::Refresh);
    run(&mut app, &mut rt, fx);
    assert_eq!(
        app.ws
            .get(&clean)
            .unwrap()
            .status()
            .unwrap()
            .describe
            .as_deref(),
        Some(want.trim())
    );
}

#[test]
fn pull_and_clone_lists_the_forge_and_clones_new_repos() {
    let sb = Sandbox::new();
    sb.remote("acme", "fresh");
    let into = sb.path("dev/acme");
    let url = sb.path("forge/acme/fresh.git").display().to_string();
    let listed = vec![RemoteRepo {
        id: RepoId::new("github.com", "acme", "fresh"),
        ssh_url: url.clone(),
        https_url: url,
        archived: false,
        fork: false,
        default_branch: Some("main".into()),
        description: None,
    }];
    struct Fake(Vec<RemoteRepo>);
    impl Forge for Fake {
        fn kind(&self) -> &str {
            "fake"
        }
        fn host(&self) -> &str {
            "github.com"
        }
        fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
            Ok(self.0.clone())
        }
    }
    let factory: argus_core::pull::ForgeFactory<'static> = Box::leak(Box::new(
        move |_: &str, _: &str| -> Result<Box<dyn Forge>, ForgeError> {
            Ok(Box::new(Fake(listed.clone())))
        },
    ));
    std::fs::create_dir_all(&into).unwrap();
    let cfg = format!(
        "roots = ['{}']\n[[track]]\nowner = 'acme'\ninto = '{}'\nclone = 'auto'",
        sb.path("dev").display(),
        into.display()
    );
    let mut ws = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    ws.scan();
    let mut app = App::new(ws);
    let mut rt = runtime(&sb, &sb.path("config.toml"), "true", factory);
    let fx = app.act(Action::PullAndClone);
    run(&mut app, &mut rt, fx);
    assert!(into.join("fresh/.git").is_dir(), "cloned");
    // listed (by path: its remote is a local path, not a forge URL)
    let fresh = std::fs::canonicalize(into.join("fresh")).unwrap();
    assert!(
        app.ws.entries.iter().any(|e| e.path == fresh),
        "{:?}",
        app.ws.entries.iter().map(|e| &e.path).collect::<Vec<_>>()
    );
    // recorded as new, and saved
    let state = State::load(&sb.path("state.toml")).unwrap();
    assert_eq!(state.new.len(), 1, "{state:?}");
    assert!(state.last_pull.is_some());
}

#[test]
fn a_failed_forge_listing_is_reported() {
    let sb = Sandbox::new();
    let cfg = format!(
        "roots = ['{}']\n[[track]]\nowner = 'acme'",
        sb.path("dev").display()
    );
    std::fs::create_dir_all(sb.path("dev")).unwrap();
    let ws = Workspace::new(Config::parse(&cfg).unwrap(), State::default()).unwrap();
    let mut app = App::new(ws);
    let mut rt = runtime(&sb, &sb.path("config.toml"), "true", &no_forge);
    let fx = app.act(Action::PullAndClone);
    run(&mut app, &mut rt, fx);
    let (msg, is_error) = app.message.clone().unwrap();
    assert!(is_error && msg.contains("forge listing"), "{msg}");
}

#[test]
fn urls_are_handed_to_the_opener() {
    let (sb, mut app, _) = setup("");
    // an opener that records what it was given; renamed into place, as
    // `>` creates the file before echo writes to it
    let script = sb.path("opener.sh");
    let got = sb.path("opened.txt");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$1\" > '{0}.tmp' && mv '{0}.tmp' '{0}'\n",
            got.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut rt = runtime(
        &sb,
        &sb.path("config.toml"),
        script.to_str().unwrap(),
        &no_forge,
    );
    select(&mut app, "acme/clean");
    let fx = app.act(Action::Browse);
    run(&mut app, &mut rt, fx);
    // the opener runs on its own; wait (briefly) for it to write
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !got.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let opened = std::fs::read_to_string(&got).expect("the configured opener was run");
    assert!(opened.contains("acme/clean"), "{opened}");
    // inverse: an opener that doesn't exist is reported
    let mut rt = runtime(&sb, &sb.path("config.toml"), "/no/such/opener", &no_forge);
    let fx = app.act(Action::Browse);
    run(&mut app, &mut rt, fx);
    let (msg, is_error) = app.message.clone().unwrap();
    assert!(is_error && msg.contains("/no/such/opener"), "{msg}");
    // only a web address is ever handed over: not a file, nor an option
    std::fs::remove_file(&got).unwrap();
    let mut rt = runtime(
        &sb,
        &sb.path("config.toml"),
        script.to_str().unwrap(),
        &no_forge,
    );
    for bad in [
        "file:///Applications/Calculator.app",
        "--help",
        "https://x/\x1b]0;t\x07",
    ] {
        app.message = None;
        run(&mut app, &mut rt, vec![Effect::Open(bad.into())]);
        let (msg, is_error) = app.message.clone().unwrap();
        assert!(
            is_error && msg.contains("isn't a web address"),
            "{bad}: {msg}"
        );
        assert!(!msg.contains('\x1b'), "shown as text: {msg:?}");
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(!got.exists(), "the opener wasn't run");
}

#[test]
fn suspending_comes_back_to_the_caller() {
    let (_sb, mut app, mut rt) = setup("");
    select(&mut app, "acme/clean");
    // (the terminal handed over; and the popup's effects, which need the
    // terminal too)
    let fx = app.act(Action::ShellTerminal);
    assert!(matches!(fx.as_slice(), [Effect::Suspend { .. }]), "{fx:?}");
    let left = rt.exec(&mut app, fx.into_iter().next().unwrap());
    assert!(matches!(left.as_slice(), [Effect::Suspend { .. }]));
    let fx = app.act(Action::Shell);
    assert!(
        matches!(fx.as_slice(), [Effect::ShowShell { .. }]),
        "{fx:?}"
    );
    let left = rt.exec(&mut app, fx.into_iter().next().unwrap());
    assert!(matches!(left.as_slice(), [Effect::ShowShell { .. }]));
    let k = crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('l'));
    let fx = app.on_key(k);
    let left = rt.exec(&mut app, fx.into_iter().next().unwrap());
    assert!(matches!(left.as_slice(), [Effect::ShellKey { .. }]));
}

#[test]
fn suspended_programs_report_failure_but_shells_dont() {
    let dir = std::env::temp_dir();
    assert_eq!(run_suspended("true", &["x".into()], &dir, false), Ok(()));
    let e = run_suspended("false", &["x".into()], &dir, false).unwrap_err();
    assert!(e.contains("false exited"), "{e}");
    // a shell exits with its last command's code: not an error
    assert_eq!(run_suspended("false", &[], &dir, true), Ok(()));
    let e = run_suspended("/no/such/program", &[], &dir, true).unwrap_err();
    assert!(e.contains("/no/such/program"), "{e}");
}

#[test]
fn the_shell_is_a_login_shell_as_in_a_terminal() {
    // Not interactive (`-i`): an interactive bash takes over the terminal
    // for job control, which stops this test process once it exits. With
    // `-c`, bash still says whether it's a login shell.
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let script = r#"shopt -q login_shell && echo "$0 $SHELL login" > out || echo "$0 not" > out"#;
    for login in [true, false] {
        let args = ["-c".to_string(), script.to_string()];
        let mut c = argus_tui::suspended_command("/bin/bash", &args, dir.path(), login);
        c.env("SHELL", "/my/shell")
            .stdin(std::process::Stdio::null());
        assert!(c.status().unwrap().success());
        let got = std::fs::read_to_string(&out).unwrap();
        if login {
            // named -bash, so a login shell; $SHELL as it was
            assert_eq!(got, "-bash /my/shell login\n");
        } else {
            assert_eq!(got, "/bin/bash not\n");
        }
    }
}

#[test]
fn the_banner_on_leaving_shows_a_folders_name_as_text() {
    let said = argus_tui::suspend_banner("zsh", Path::new("/r/evil\x1b]0;t\x07"));
    assert_eq!(
        said,
        "argus: zsh in /r/evil\u{fffd}]0;t\u{fffd} — exit to return"
    );
    assert_eq!(
        argus_tui::suspend_banner("zsh", Path::new("/r/fine")),
        "argus: zsh in /r/fine — exit to return"
    );
}

#[test]
fn quitting() {
    let (_sb, mut app, mut rt) = setup("");
    run(&mut app, &mut rt, vec![Effect::Quit]);
    assert!(app.quit);
}

#[test]
fn a_forge_is_asked_in_the_background_with_one_client_for_all_its_repos() {
    use argus_core::forge::RepoInfo;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static MADE: AtomicUsize = AtomicUsize::new(0);
    struct Fake;
    impl Forge for Fake {
        fn kind(&self) -> &str {
            "fake"
        }
        fn host(&self) -> &str {
            "github.com"
        }
        fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
            Ok(vec![])
        }
        fn info(
            &self,
            id: &argus_core::identity::RepoId,
            branches: &[String],
            owners: &[String],
        ) -> Result<Option<RepoInfo>, ForgeError> {
            assert!(owners.is_empty());
            match id.name.as_str() {
                "dirty" => Err(ForgeError::NotFound("acme/dirty".into())),
                _ => Ok(Some(RepoInfo {
                    open_issues: branches.len(),
                    open_pulls: 4,
                    pulls: vec![],
                    ..Default::default()
                })),
            }
        }
    }
    fn fake(_: &str, _: &str) -> Result<Box<dyn Forge>, ForgeError> {
        MADE.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Fake))
    }
    let (sb, mut app, _) = setup("");
    app.ws.config.ui.forge_info = true;
    let mut rt = runtime(&sb, &sb.path("config.toml"), "true", &fake);
    let fx = app.act(Action::ExpandAll);
    assert_eq!(fx.len(), 3, "{fx:?}");
    run(&mut app, &mut rt, fx);
    let lines: Vec<String> = app
        .rows
        .iter()
        .filter_map(|r| match r {
            argus_tui::app::Row::Detail { line, .. } => {
                Some(line.parts.iter().map(|p| p.1.as_str()).collect::<String>())
            }
            _ => None,
        })
        .filter(|l| l.starts_with("forge"))
        .collect();
    // feature has one branch besides main; an error is the forge's own words
    assert_eq!(
        lines,
        [
            "forge     not found: acme/dirty",
            "forge     1 open issue, 4 open pull requests",
            "forge     0 open issues, 4 open pull requests",
        ]
    );
    assert_eq!(MADE.load(Ordering::SeqCst), 1);
}

#[test]
fn a_forge_that_cannot_be_made_says_why() {
    let (sb, mut app, mut rt) = setup("");
    app.ws.config.ui.forge_info = true;
    select(&mut app, "acme/clean");
    let fx = app.act(Action::ToggleExpand);
    run(&mut app, &mut rt, fx);
    let _ = sb;
    let found = app.rows.iter().any(|r| {
        matches!(r, argus_tui::app::Row::Detail { line, .. }
        if line.parts.iter().map(|p| p.1.as_str()).collect::<String>()
            == "forge     authentication: no forge in this test")
    });
    assert!(found);
}

#[test]
fn forge_requests_go_out_a_few_at_a_time() {
    use argus_core::forge::RepoInfo;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static INSIDE: AtomicUsize = AtomicUsize::new(0);
    static MOST: AtomicUsize = AtomicUsize::new(0);
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    struct Slow;
    impl Forge for Slow {
        fn kind(&self) -> &str {
            "slow"
        }
        fn host(&self) -> &str {
            "github.com"
        }
        fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
            Ok(vec![])
        }
        fn info(
            &self,
            _: &argus_core::identity::RepoId,
            _: &[String],
            _: &[String],
        ) -> Result<Option<RepoInfo>, ForgeError> {
            let now = INSIDE.fetch_add(1, Ordering::SeqCst) + 1;
            MOST.fetch_max(now, Ordering::SeqCst);
            ASKED.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(30));
            INSIDE.fetch_sub(1, Ordering::SeqCst);
            Ok(None)
        }
    }
    fn slow(_: &str, _: &str) -> Result<Box<dyn Forge>, ForgeError> {
        Ok(Box::new(Slow))
    }
    // every repo opened at once, one network job allowed
    let (sb, mut app, _) = setup("[concurrency]\nnetwork = 1");
    app.ws.config.ui.forge_info = true;
    let mut rt = runtime(&sb, &sb.path("config.toml"), "true", &slow);
    let fx = app.act(Action::ExpandAll);
    assert_eq!(fx.len(), 3, "{fx:?}");
    run(&mut app, &mut rt, fx);
    assert_eq!(ASKED.load(Ordering::SeqCst), 3, "all asked");
    assert_eq!(MOST.load(Ordering::SeqCst), 1, "one at a time");
}

/// Asking a forge that panics is answered as a failure: the repo isn't
/// left "looking up", nor the work counted as still out.
#[test]
fn a_forge_question_that_panics_is_answered_as_failed() {
    struct Broken;
    impl Forge for Broken {
        fn kind(&self) -> &str {
            "broken"
        }
        fn host(&self) -> &str {
            "github.com"
        }
        fn list(&self, _: &str, _: Option<&str>) -> Result<Vec<RemoteRepo>, ForgeError> {
            Ok(vec![])
        }
        fn info(
            &self,
            _: &argus_core::identity::RepoId,
            _: &[String],
            _: &[String],
        ) -> Result<Option<argus_core::forge::RepoInfo>, ForgeError> {
            panic!("in the forge")
        }
    }
    fn broken(_: &str, _: &str) -> Result<Box<dyn Forge>, ForgeError> {
        Ok(Box::new(Broken))
    }
    let (sb, mut app, _) = setup("");
    app.ws.config.ui.forge_info = true;
    let mut rt = runtime(&sb, &sb.path("config.toml"), "true", &broken);
    let fx = app.act(Action::ExpandAll);
    run(&mut app, &mut rt, fx);
    assert!(!rt.working());
    let texts: Vec<String> = app
        .rows
        .iter()
        .filter_map(|r| match r {
            argus_tui::app::Row::Detail { line, .. } => {
                Some(line.parts.iter().map(|p| p.1.as_str()).collect())
            }
            _ => None,
        })
        .collect();
    let failed = |t: &&String| t.starts_with("forge") && t.contains("failed unexpectedly");
    assert_eq!(texts.iter().filter(failed).count(), 3, "{texts:?}");
    assert!(!texts.iter().any(|t| t.contains("looking up")), "{texts:?}");
}

#[test]
fn a_panic_in_the_background_is_handed_over_once() {
    let (_sb, _app, mut rt) = setup("");
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    rt.keep_panics();
    assert!(rt.take_panics().is_empty());
    assert!(
        std::thread::spawn(|| panic!("out of sight"))
            .join()
            .is_err()
    );
    let kept = rt.take_panics();
    assert!(
        matches!(&kept[..], [one] if one.contains("out of sight")),
        "{kept:?}"
    );
    assert!(rt.take_panics().is_empty(), "once");
    std::panic::set_hook(before);
}

#[test]
fn the_runtime_is_working_while_results_are_still_to_come() {
    let (_sb, mut app, mut rt) = setup("");
    assert!(!rt.working(), "nothing asked");
    let all: Vec<PathBuf> = app.ws.entries.iter().map(|e| e.path.clone()).collect();
    rt.exec(&mut app, Effect::Refresh(all));
    assert!(rt.working(), "asked, not yet handled");
    // the work done, its results still to be handled
    let deadline = std::time::Instant::now() + WAIT;
    while rt.working() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!rt.working() && rt.has_results());
    assert!(rt.settle(&mut app, WAIT));
    assert!(!rt.working() && !rt.has_results(), "all in");
}

/// A frame drawn slowly goes to the history, but doesn't itself ask for
/// the screen to be drawn again: with the history open, that would draw
/// another (slow) frame, and so on. Any other step does.
#[test]
fn a_slow_frame_alone_asks_for_no_frame() {
    use argus_tui::app::Happened;
    let (sb, mut app, _) = setup("");
    let mut rt = Runtime::new(Options {
        verbose: true,
        ..options(&sb)
    });
    rt.log_steps(&mut app);
    let ms = Duration::from_millis;
    let steps = |app: &App| {
        app.history
            .iter()
            .filter(|e| matches!(&e.what, Happened::Step(_)))
            .count()
    };
    argus_core::trace::took("frame", || "frame drawn, slowly".into(), ms(40));
    let (_, received) = rt.drain(&mut app);
    assert!(!received, "nothing to draw for it");
    assert_eq!(steps(&app), 1, "kept, for the next frame");
    // inverse: another step, drawn
    argus_core::trace::took("git", || "git status".into(), ms(5));
    let (_, received) = rt.drain(&mut app);
    argus_core::trace::set_sink(None);
    assert!(received);
    assert_eq!(steps(&app), 2);
}

#[test]
fn statuses_arriving_together_are_one_rebuild() {
    let (sb, mut app, mut rt) = setup("");
    for n in ["clean", "dirty", "feature"] {
        write(&sb.path(&format!("dev/{n}")), "new-file", "x\n");
    }
    let all: Vec<PathBuf> = app.ws.entries.iter().map(|e| e.path.clone()).collect();
    rt.exec(&mut app, Effect::Refresh(all.clone()));
    // (let them all arrive before looking)
    let deadline = std::time::Instant::now() + WAIT;
    while rt.working() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = app.rebuilds;
    let (_, received) = rt.drain(&mut app);
    assert!(received);
    assert_eq!(app.rebuilds, before + 1, "three statuses, one rebuild");
    for p in &all {
        let s = app.ws.get(p).unwrap().status().unwrap();
        assert_eq!(s.changes.untracked, 1, "{}", p.display());
    }
    // inverse: nothing waiting, nothing rebuilt
    let (_, received) = rt.drain(&mut app);
    assert!(!received);
    assert_eq!(app.rebuilds, before + 1);
    assert!(app.on_statuses(vec![]).is_empty());
    assert_eq!(app.rebuilds, before + 1, "no statuses, nothing to do");
}

/// The TUI's scan checks each repo's newest branches; the rest are
/// checked after, in the background, and counted once they are: after a
/// refresh too, those arriving together shown at once.
#[test]
fn older_branches_are_checked_after_the_rows_show() {
    let (sb, mut app, mut rt) = setup("");
    let c = sb.path("dev/clean");
    for n in 0..12 {
        git(&c, &["switch", "-q", "-c", &format!("b{n:02}"), "main"]);
        write(&c, "f", &format!("{n}\n"));
        commit(&c, &format!("b{n}"));
    }
    git(&c, &["switch", "-q", "main"]);
    app.ws.check_branches_later();
    run(&mut app, &mut rt, vec![Effect::Scan]);
    let c = c.canonicalize().unwrap();
    let unpushed = |app: &App| {
        app.ws.get(&c).unwrap().issues.iter().find_map(|i| match i {
            argus_core::attention::Issue::UnpushedBranches(n) => Some(*n),
            _ => None,
        })
    };
    assert_eq!(app.ws.unchecked(), Vec::<PathBuf>::new());
    assert_eq!(unpushed(&app), Some(12));
    // refreshed, through the loop's batches
    git(&c, &["branch", "b12", "b00"]);
    rt.exec(&mut app, Effect::Refresh(vec![c.clone()]));
    let deadline = std::time::Instant::now() + WAIT;
    while app.ws.unchecked().is_empty() && std::time::Instant::now() < deadline {
        rt.drain(&mut app);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        app.ws.unchecked(),
        std::slice::from_ref(&c),
        "the status in, unchecked"
    );
    while rt.working() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = app.rebuilds;
    let (_, received) = rt.drain(&mut app);
    assert!(received);
    assert_eq!(app.rebuilds, before + 1);
    assert_eq!(app.ws.unchecked(), Vec::<PathBuf>::new());
    assert_eq!(unpushed(&app), Some(13));
}

/// The indexes of repos whose statuses found files stale are refreshed in
/// the background, after the scan and after a status: their next statuses
/// read nothing again. Those of the others are left as they were.
#[test]
fn stale_indexes_are_refreshed_in_the_background() {
    let (sb, mut app, mut rt) = setup("");
    let (c, d) = (sb.path("dev/clean"), sb.path("dev/dirty"));
    let stale = |p: &Path| {
        argus_core::status::status(p, Default::default())
            .unwrap()
            .changes
            .stale
    };
    touch_back(&c.join("README"), 1);
    assert_eq!(stale(&c), 1);
    let dirty_index = std::fs::read(d.join(".git/index")).unwrap();
    run(&mut app, &mut rt, vec![Effect::Scan]);
    assert_eq!(stale(&c), 0, "refreshed after the scan");
    assert_eq!(std::fs::read(d.join(".git/index")).unwrap(), dirty_index);
    touch_back(&c.join("README"), 2);
    let c = c.canonicalize().unwrap();
    run(&mut app, &mut rt, vec![Effect::Refresh(vec![c.clone()])]);
    assert_eq!(stale(&c), 0, "and after a status");
}

/// With `-v`, the background refreshes of stale indexes go to the
/// history as one step, timed, each repo's refresh in it with the git
/// it ran; one that fails says why.
#[test]
fn index_refreshes_go_to_the_history() {
    use argus_core::trace::Step;
    use argus_tui::app::Happened;
    let (sb, mut app, _) = setup("");
    let mut rt = Runtime::new(Options {
        verbose: true,
        ..options(&sb)
    });
    rt.log_steps(&mut app);
    let (c, d) = (sb.path("dev/clean"), sb.path("dev/dirty"));
    touch_back(&c.join("README"), 1);
    std::fs::write(d.join(".git/index.lock"), "").unwrap();
    run(
        &mut app,
        &mut rt,
        vec![Effect::RefreshIndexes(vec![c.clone(), d.clone()])],
    );
    argus_core::trace::set_sink(None);
    let tops: Vec<&Step> = app
        .history
        .iter()
        .filter_map(|e| match &e.what {
            Happened::Step(s) => Some(s),
            _ => None,
        })
        .collect();
    let all = tops
        .iter()
        .find(|s| s.kind == "refresh indexes")
        .expect("the refreshes");
    assert_eq!(all.what, "refresh indexes of 2 repos");
    assert!(all.took.is_some());
    let of = |name: &str| {
        all.steps
            .iter()
            .find(|s| s.kind == "refresh index" && s.what.contains(name))
            .unwrap_or_else(|| panic!("{name}'s: {all:?}"))
    };
    let clean = of("dev/clean");
    assert!(
        clean.took.is_some() && !clean.what.contains("failed"),
        "{clean:?}"
    );
    assert!(
        clean.steps.iter().any(|s| s.what.contains("update-index")),
        "{clean:?}"
    );
    let dirty = of("dev/dirty");
    assert!(
        dirty.what.contains("failed: the index is locked"),
        "{dirty:?}"
    );
}
