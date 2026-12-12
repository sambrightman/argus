//! A preloaded bash leaves its history exactly as a bash started when it's
//! shown would: the history file, and the list in memory (as `history -w`
//! writes it), byte for byte (timestamps aside: they're the clock's).
//!
//! Each case runs the same session twice on each bash: once with argus's
//! startup file (`shell-rc.bash`) and argus's verdict ([`history_letter`]),
//! once with the same file without its history section, so bash reads its
//! history itself when it's woken, as a shell started then does. Between
//! the shell loading and being shown, other shells may write the history
//! file (appending, trimming, rewriting, replacing it); the session ends
//! with `exit`, a hangup (argus quitting), or argus dropping the shell
//! before showing it. Each runs with bash's default sizes and with large
//! ones (the defaults trim the file to 500 lines, which could hide lines
//! written twice).
//!
//! The bashes: `/bin/bash` and the first `bash` on PATH, or those listed in
//! `ARGUS_TEST_BASHES` (colon-separated: `scripts/test-bash-versions.sh`
//! builds bash 4.0 to 5.2 and runs these on them).

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty;

use super::{RCFILE, history_letter};

/// How long anything is waited for before the case fails, rather than
/// hanging.
const PATIENCE: Duration = Duration::from_secs(20);

/// Lines the history file starts with.
const LINES: usize = 2000;

fn bashes() -> Vec<PathBuf> {
    if let Ok(list) = std::env::var("ARGUS_TEST_BASHES") {
        return list
            .split(':')
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    let mut v: Vec<PathBuf> = vec![];
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join("bash"))
        .find(|b| b.is_file());
    for b in [Some(PathBuf::from("/bin/bash")), on_path]
        .into_iter()
        .flatten()
    {
        let real = b.canonicalize().unwrap_or(b);
        if real.is_file() && !v.contains(&real) {
            v.push(real);
        }
    }
    v
}

/// The startup file without its history section: bash reads its history
/// itself, after it, when the shell's woken.
fn plain_rc() -> String {
    let from = RCFILE
        .find("# The history read now")
        .expect("the history section");
    let to = RCFILE.find("# what argus sends").expect("the wait");
    format!("{}{}", &RCFILE[..from], &RCFILE[to..])
}

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    /// `old command N`, numbered.
    Numbered,
    /// The same line every time.
    Same,
    /// Numbered, the last line not ended.
    Unended,
}

#[derive(Clone, Copy, PartialEq)]
enum Meanwhile {
    Nothing,
    /// Another shell appends these lines.
    Append(&'static str),
    /// Another shell exits: appends a line, and trims one off the top.
    Trim,
    /// One line off the top, one (the same) on the end.
    Shift,
    /// A line changed in place, the size the same.
    Rewrite,
    /// The file replaced (written beside it and renamed, as bash 5.2 saves
    /// it), a line added.
    Rename,
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Exit,
    /// SIGHUP while it's used: argus quitting, the pty gone.
    Hangup,
    /// argus drops the shell while it waits to be shown.
    Dropped,
    /// SIGHUP while the login files still run.
    HangupLoading,
}

#[derive(Clone, Copy)]
struct Case {
    profile: &'static str,
    stamps: bool,
    seed: Seed,
    typed: &'static [&'static str],
    meanwhile: Meanwhile,
    end: End,
}

const BASE: Case = Case {
    profile: "",
    stamps: false,
    seed: Seed::Numbered,
    typed: &["echo one"],
    meanwhile: Meanwhile::Nothing,
    end: End::Exit,
};

/// What a session leaves: the history file, and the list in memory as the
/// first command typed wrote it (none when nothing's typed).
struct Left {
    file: String,
    memory: String,
}

fn seed(path: &Path, case: &Case) {
    let mut s = String::new();
    for i in 0..LINES {
        if case.stamps {
            s.push_str(&format!("#{}\n", 1_700_000_000 + i));
        }
        match case.seed {
            Seed::Same => s.push_str("ls\n"),
            Seed::Unended if i == LINES - 1 => s.push_str("old unended"),
            _ => s.push_str(&format!("old command {i}\n")),
        }
    }
    std::fs::write(path, s).unwrap();
}

fn meanwhile(hist: &Path, m: Meanwhile) {
    let read = || std::fs::read_to_string(hist).unwrap();
    let after_first = |s: String| {
        s.split_once('\n')
            .map(|(_, rest)| rest.to_string())
            .unwrap()
    };
    match m {
        Meanwhile::Nothing => {}
        Meanwhile::Append(lines) => {
            let mut f = std::fs::OpenOptions::new().append(true).open(hist).unwrap();
            f.write_all(lines.as_bytes()).unwrap();
        }
        Meanwhile::Trim => {
            std::fs::write(hist, after_first(read()) + "trimmed and appended\n").unwrap()
        }
        Meanwhile::Shift => std::fs::write(hist, after_first(read()) + "ls\n").unwrap(),
        Meanwhile::Rewrite => std::fs::write(
            hist,
            read().replacen("old command 1\n", "new command 1\n", 1),
        )
        .unwrap(),
        Meanwhile::Rename => {
            let tmp = hist.with_extension("tmp");
            std::fs::write(&tmp, read() + "renamed in\n").unwrap();
            std::fs::rename(tmp, hist).unwrap();
        }
    }
}

/// A shell on a pty, read as it writes (on macOS a tty's last close waits
/// for what was written to it to be read).
struct Pty {
    pty: tty::Pty,
    out: Vec<u8>,
}

impl Pty {
    /// What's come since, read for up to `wait`; whether the shell's gone
    /// (the pty's other end closed).
    fn read(&mut self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        let mut buf = [0u8; 65536];
        loop {
            match self.pty.file().read(&mut buf) {
                Ok(0) => return true,
                Ok(n) => self.out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= until {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                // (Linux: EIO once the other end's closed)
                Err(_) => return true,
            }
        }
    }

    /// Read until the prompt shows (the output kept since `from`).
    fn prompt(&mut self, from: usize) {
        let until = Instant::now() + PATIENCE;
        while !self.out[from..].windows(3).any(|w| w == b"P$ ") {
            assert!(
                Instant::now() < until,
                "no prompt: {:?}",
                String::from_utf8_lossy(&self.out)
            );
            assert!(
                !self.read(Duration::from_millis(50)),
                "the shell ended: {:?}",
                String::from_utf8_lossy(&self.out)
            );
        }
    }

    fn type_line(&mut self, line: &str) {
        let from = self.out.len();
        self.pty
            .file()
            .write_all(format!("{line}\r").as_bytes())
            .unwrap();
        self.prompt(from);
    }

    /// Read until the shell's gone, then reap it.
    fn end(mut self) {
        let until = Instant::now() + PATIENCE;
        while !self.read(Duration::from_millis(50)) {
            assert!(Instant::now() < until, "the shell didn't end");
        }
        // (dropping it waits for the child)
    }

    fn hang_up(&self) {
        let pid = rustix::process::Pid::from_raw(self.pty.child().id() as i32).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::HUP).unwrap();
    }
}

fn wait_for(path: &Path) {
    let until = Instant::now() + PATIENCE;
    while !path.exists() {
        assert!(Instant::now() < until, "{} never appeared", path.display());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// One session of `case` on `bash`, with argus's startup file (`split`) or
/// the plain one.
fn session(bash: &Path, case: &Case, big: bool, split: bool) -> Left {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let hist = home.join(".bash_history");
    seed(&hist, case);
    let sizes = if big {
        "HISTSIZE=100000; HISTFILESIZE=100000\n"
    } else {
        ""
    };
    let slow = if case.end == End::HangupLoading {
        "sleep 1\n"
    } else {
        ""
    };
    // (the profile says when it's done: other shells write after that)
    let done = home.join("profile.done");
    std::fs::write(
        home.join(".bash_profile"),
        format!(
            "{slow}PS1='P$ '\n{sizes}{}\n: > \"$HOME/profile.done\"\n",
            case.profile
        ),
    )
    .unwrap();
    let dir = home.join("argus");
    std::fs::create_dir(&dir).unwrap();
    let rc = dir.join("rc.bash");
    std::fs::write(
        &rc,
        if split {
            RCFILE.to_string()
        } else {
            plain_rc()
        },
    )
    .unwrap();
    let fifo = dir.join("wake");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let mut held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    let env = [
        ("HOME", home.to_string_lossy().into_owned()),
        ("TERM", "xterm".into()),
        ("ARGUS_WAKE", fifo.to_string_lossy().into_owned()),
        (
            "ARGUS_HISTSNAP",
            dir.join("hist.snap").to_string_lossy().into_owned(),
        ),
        // (not whatever the tests run with)
        ("HISTFILE", hist.to_string_lossy().into_owned()),
        ("PROMPT_COMMAND", String::new()),
    ];
    let opts = tty::Options {
        shell: Some(tty::Shell::new(
            bash.to_string_lossy().into_owned(),
            vec![
                "--rcfile".into(),
                rc.to_string_lossy().into_owned(),
                "-i".into(),
            ],
        )),
        working_directory: Some(home.to_path_buf()),
        drain_on_exit: false,
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    };
    let size = WindowSize {
        num_lines: 24,
        num_cols: 200,
        cell_width: 1,
        cell_height: 1,
    };
    let mut sh = Pty {
        pty: tty::new(&opts, size, 0).unwrap(),
        out: vec![],
    };
    let left = |memory: String| Left {
        file: std::fs::read_to_string(&hist).unwrap_or_default(),
        memory,
    };
    // argus done with a shell it never showed, as Shell's drop does it:
    // the FIFO's path first, then its handle
    let drop_it = |held: std::fs::File| {
        std::fs::remove_file(&fifo).unwrap();
        drop(held);
    };
    if case.end == End::HangupLoading {
        sh.read(Duration::from_millis(300));
        sh.hang_up();
        drop_it(held);
        sh.end();
        return left(String::new());
    }
    while !done.exists() {
        sh.read(Duration::from_millis(5));
        assert!(
            !sh.read(Duration::ZERO),
            "the shell ended: {:?}",
            String::from_utf8_lossy(&sh.out)
        );
    }
    meanwhile(&hist, case.meanwhile);
    if case.end == End::Dropped {
        drop_it(held);
        sh.end();
        return left(String::new());
    }
    // argus showing it: the letter for its history, then the directory
    let letter = if split { history_letter(&dir) } else { '-' };
    held.write_all(format!("{letter}/tmp\0").as_bytes())
        .unwrap();
    sh.prompt(0);
    let dump = home.join("mem.dump");
    if !case.typed.is_empty() {
        sh.type_line("history -w \"$HOME/mem.dump\"");
        wait_for(&dump);
    }
    for t in case.typed {
        sh.type_line(t);
    }
    match case.end {
        End::Hangup => sh.hang_up(),
        _ => sh.pty.file().write_all(b"exit\r").unwrap(),
    }
    sh.end();
    drop(held);
    left(std::fs::read_to_string(&dump).unwrap_or_default())
}

/// Timestamps as `#T`: they're the clock's.
fn norm(s: &str) -> String {
    s.lines()
        .map(|l| match l.strip_prefix('#') {
            Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => "#T",
            _ => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The first line that differs, and a few around it.
fn first_difference(a: &str, b: &str) -> String {
    let (a, b): (Vec<_>, Vec<_>) = (a.lines().collect(), b.lines().collect());
    let at = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let near = |v: &[&str]| v[at.saturating_sub(2)..(at + 3).min(v.len())].join(" | ");
    format!(
        "line {at}: plain [{}] / preloaded [{}] ({} / {} lines)",
        near(&a),
        near(&b),
        a.len(),
        b.len()
    )
}

fn check(case: Case) {
    let bashes = bashes();
    assert!(!bashes.is_empty(), "no bash to try");
    for bash in &bashes {
        for big in [false, true] {
            let plain = session(bash, &case, big, false);
            let split = session(bash, &case, big, true);
            let what = format!(
                "{} (sizes {})",
                bash.display(),
                if big { "large" } else { "bash's" }
            );
            let (pf, sf) = (norm(&plain.file), norm(&split.file));
            assert!(
                pf == sf,
                "the history file, on {what}: {}",
                first_difference(&pf, &sf)
            );
            let (pm, sm) = (norm(&plain.memory), norm(&split.memory));
            assert!(
                pm == sm,
                "the history in memory, on {what}: {}",
                first_difference(&pm, &sm)
            );
        }
    }
}

macro_rules! cases {
    ($($name:ident: $case:expr;)*) => {
        $(
            #[test]
            fn $name() {
                check($case);
            }
        )*
    };
}

const APPEND: &str = "shopt -s histappend";

cases! {
    exit_append_off: Case { typed: &["echo one", "echo two"], ..BASE };
    exit_append_on: Case { profile: APPEND, ..BASE };
    hangup_append_off: Case { end: End::Hangup, ..BASE };
    hangup_append_on: Case { profile: APPEND, end: End::Hangup, ..BASE };
    nothing_typed: Case { typed: &[], ..BASE };
    dropped_while_waiting: Case { end: End::Dropped, ..BASE };
    hangup_while_loading: Case { end: End::HangupLoading, ..BASE };
    other_shell_appends_append_on: Case { profile: APPEND, meanwhile: Meanwhile::Append("from elsewhere\n"), ..BASE };
    other_shell_appends_append_off: Case { meanwhile: Meanwhile::Append("from elsewhere\n"), ..BASE };
    rewritten_same_size_append_off: Case { meanwhile: Meanwhile::Rewrite, ..BASE };
    rewritten_same_size_append_on: Case { profile: APPEND, meanwhile: Meanwhile::Rewrite, ..BASE };
    replaced_by_rename: Case { meanwhile: Meanwhile::Rename, ..BASE };
    trimmed_and_appended_append_off: Case { meanwhile: Meanwhile::Trim, ..BASE };
    trimmed_and_appended_append_on: Case { profile: APPEND, meanwhile: Meanwhile::Trim, ..BASE };
    identical_lines_shifted: Case { seed: Seed::Same, meanwhile: Meanwhile::Shift, ..BASE };
    no_final_newline: Case { seed: Seed::Unended, meanwhile: Meanwhile::Append("from elsewhere\n"), ..BASE };
    timestamps: Case { profile: "HISTTIMEFORMAT='%F '; shopt -s histappend", stamps: true, ..BASE };
    timestamps_append_off: Case { profile: "HISTTIMEFORMAT='%F '", stamps: true, ..BASE };
    timestamps_other_shell_appends: Case {
        profile: "HISTTIMEFORMAT='%F '",
        stamps: true,
        meanwhile: Meanwhile::Append("#1800000000\nfrom elsewhere\n#1800000001\nand more\n"),
        typed: &["echo one", "echo two"],
        ..BASE
    };
    histsize_below_the_file_other_shell_appends: Case {
        profile: "HISTSIZE=300; HISTFILESIZE=100000",
        meanwhile: Meanwhile::Append("from elsewhere\n"),
        ..BASE
    };
    histsize_below_timestamps_other_shell_appends: Case {
        profile: "HISTSIZE=300; HISTFILESIZE=100000; HISTTIMEFORMAT='%F '",
        stamps: true,
        meanwhile: Meanwhile::Append("#1800000000\nfrom elsewhere\n"),
        ..BASE
    };
    histfilesize_below_the_file: Case { profile: "HISTFILESIZE=500", ..BASE };
    histfilesize_below_nothing_typed: Case { profile: "HISTFILESIZE=500", typed: &[], ..BASE };
    prompt_command_string: Case { profile: "PROMPT_COMMAND='history -a'; shopt -s histappend", ..BASE };
    prompt_command_array: Case { profile: "PROMPT_COMMAND=('history -a' 'true'); shopt -s histappend", ..BASE };
    shared_history: Case {
        profile: "shopt -s histappend; PROMPT_COMMAND='history -a; history -c; history -r'",
        meanwhile: Meanwhile::Append("from elsewhere\n"),
        ..BASE
    };
    history_off: Case { profile: "set +o history", ..BASE };
    histfile_unset: Case { profile: "unset HISTFILE", ..BASE };
    histfile_missing: Case { profile: "HISTFILE=$HOME/nope/hist", ..BASE };
}
