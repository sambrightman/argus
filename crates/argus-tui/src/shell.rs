//! A shell in a popup over the list, in the current repo, with its startup
//! done ahead: bash is started in the background as soon as argus is, runs
//! the login files (`/etc/profile`, `~/.bash_profile`…), then waits to be
//! told where to start, so the prompt shows at once when it's asked for.
//!
//! The shell runs on a pty Alacritty's terminal library starts and reads
//! (one thread each); its screen is drawn into the popup from that
//! library's grid, and keys typed while the popup is up go to it, but for
//! `C-]`, which hides it (the shell carries on; `!` there shows it again).
//! A shell that exits goes, and a spare takes the next one's place.
//!
//! Waiting: a startup file of argus's (`--rcfile`, `shell-rc.bash`) sources
//! the login files, reads the history from a copy of its file, and then
//! reads a directory from a FIFO; argus writes the repo's path to it, the
//! shell `cd`s there and shows its prompt. Before the path argus sends a
//! letter saying how the history file differs from the copy read
//! ([`history_verdict`]), so the shell reads only what other shells added
//! meanwhile, or all of it again, leaving its history (in memory and in
//! the file, later) exactly as a shell started then would. Other shells
//! aren't preloaded: each starts when asked, as a login shell, in the popup
//! all the same.

use std::collections::HashMap;
use std::io::Write as _;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as AColor, NamedColor};
use crossbeam_channel::{Receiver, Sender, unbounded};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, BorderType, Clear};

/// The startup file a preloaded bash runs (`--rcfile`): a login shell's
/// files, its history read ahead (only where that leaves the history file
/// exactly as a shell started then would: see the file), then a wait for
/// the directory to start in (NUL-ended: any path will do).
const RCFILE: &str = include_str!("shell-rc.bash");

/// How the history file (`now`) differs from the copy a preloaded shell
/// read (`then`), as the startup file takes it: `u` the same; `n` only
/// added to (it starts with the copy, byte for byte), so only what's new
/// is read; `r` anything else (rewritten, trimmed), so it's all read again.
///
/// A copy ending in a line half written (another shell caught saving) is
/// added to like any other: bash reads, and counts, only whole lines
/// (readline's `read_history_range`, 4.4 to 5.3), so the half line wasn't
/// read, and `history -n` starts at it, whole by then.
pub fn history_verdict(then: &[u8], now: &[u8]) -> char {
    if now == then {
        'u'
    } else if now.starts_with(then) {
        'n'
    } else {
        'r'
    }
}

/// The letter for a preloaded shell's history, its copies in `dir`: `-`
/// when it read none (too old a bash, history off…), `r` when the file
/// can't be copied or read. The file is copied first (`hist.snap.now`), and
/// a verdict of `n` has the shell read the added lines from that copy: what
/// was compared is what's read, whatever's written to the file meanwhile.
fn history_letter(dir: &Path) -> char {
    use std::os::unix::ffi::OsStrExt;
    let snap = dir.join("hist.snap");
    let Ok(name) = std::fs::read(dir.join("hist.snap.file")) else {
        return '-';
    };
    let histfile = Path::new(std::ffi::OsStr::from_bytes(&name));
    let now = dir.join("hist.snap.now");
    if std::fs::copy(histfile, &now).is_err() {
        return 'r';
    }
    match (std::fs::read(&snap), std::fs::read(&now)) {
        (Ok(then), Ok(now)) => history_verdict(&then, &now),
        _ => 'r',
    }
}

/// The folders of preloaded shells (`argus-shell-<pid>-<n>`) in `temp`
/// that an argus no longer running left, removed: an argus that was killed
/// leaves them, with the copies of the history in them. Only folders (not
/// links) of this user's whose name says which argus made them, when no
/// process of this user's has that id: a live argus's are never touched
/// (and if its id's been taken by another of this user's processes since,
/// its folder waits for a later run).
/// The folders removed.
pub fn remove_stale(temp: &Path) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let me = rustix::process::getuid().as_raw();
    let Ok(entries) = std::fs::read_dir(temp) else {
        return vec![];
    };
    let mut removed = vec![];
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix("argus-shell-"))
            .and_then(|rest| rest.split_once('-'))
            .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|(pid, _)| pid.parse::<i32>().ok())
            .and_then(rustix::process::Pid::from_raw)
        else {
            continue;
        };
        let path = e.path();
        let ours = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && m.uid() == me);
        // (no such process, or another user's: not the argus that made it)
        let gone = rustix::process::test_kill_process(pid).is_err();
        if ours && gone && std::fs::remove_dir_all(&path).is_ok() {
            removed.push(path);
        }
    }
    removed
}

/// How `k` scrolls the popup's view, if it does: Shift with PgUp and PgDn
/// by the page, with Home and End to the top and bottom, as in Alacritty;
/// not while the program shows the alternate screen (vim, less: it has no
/// scrollback, and they take those keys themselves).
pub fn scrolls(k: &KeyEvent, alt_screen: bool) -> Option<Scroll> {
    if alt_screen || k.modifiers != KeyModifiers::SHIFT {
        return None;
    }
    Some(match k.code {
        KeyCode::PageUp => Scroll::PageUp,
        KeyCode::PageDown => Scroll::PageDown,
        KeyCode::Home => Scroll::Top,
        KeyCode::End => Scroll::Bottom,
        _ => return None,
    })
}

/// What the popup's border says at the bottom: the keys, and how far back
/// the view is.
fn hint(up: usize) -> String {
    match up {
        0 => " Shift-PgUp scrolls · C-] hides ".into(),
        n => format!(" {n} lines up · Shift-End to the bottom · C-] hides "),
    }
}

/// What the key that hides the popup is (`C-]`, telnet's escape). A
/// terminal sends it as the byte 0x1d, which crossterm reads as `C-5` (as
/// xterm's `C-5` sends it too).
pub fn hides(k: &KeyEvent) -> bool {
    matches!(k.code, KeyCode::Char(']' | '5')) && k.modifiers.contains(KeyModifiers::CONTROL)
}

/// The popup's area in the screen's.
pub fn popup_area(screen: Rect) -> Rect {
    let w = screen.width.saturating_sub(8).max(20).min(screen.width);
    let h = screen.height.saturating_sub(4).max(6).min(screen.height);
    Rect {
        x: screen.x + (screen.width - w) / 2,
        y: screen.y + (screen.height - h) / 2,
        width: w,
        height: h,
    }
}

/// The terminal's size inside the popup's border.
fn inner(area: Rect) -> (u16, u16) {
    (
        area.width.saturating_sub(2).max(1),
        area.height.saturating_sub(2).max(1),
    )
}

struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Sends what a shell's terminal says to argus's loop, saying which shell.
#[derive(Clone)]
struct Listener {
    id: u64,
    tx: Sender<(u64, Event)>,
}

impl EventListener for Listener {
    fn send_event(&self, e: Event) {
        let _ = self.tx.send((self.id, e));
    }
}

/// One shell on its pty.
struct Shell {
    id: u64,
    term: Arc<FairMutex<Term<Listener>>>,
    to_pty: EventLoopSender,
    /// The pty's own end, again: its size is set here, not by the event
    /// loop (whose resizing exits the process when it fails).
    pty: OwnedFd,
    size: (u16, u16),
    /// A preloaded shell's FIFO, held open by argus (read and write), so
    /// the shell's open of it never blocks, and when argus closes it
    /// without having written a directory, the shell reads nothing and
    /// exits; and the folder holding it and the startup file. Kept as long
    /// as the shell: what's written to a FIFO is lost once it's closed, and
    /// a shell woken while still loading reads it later.
    fifo: Option<(std::fs::File, PathBuf)>,
    /// Whether it's been told its directory (or never waits for one).
    woken: bool,
    /// Whether the copies of its history are gone (see [`Shell::tidy`]).
    tidied: bool,
}

impl Shell {
    fn spawn(
        id: u64,
        program: &str,
        cwd: &Path,
        preload: bool,
        size: (u16, u16),
        tx: &Sender<(u64, Event)>,
    ) -> Result<Shell, String> {
        let mut env = HashMap::from([
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("COLORTERM".to_string(), "truecolor".to_string()),
        ]);
        let (args, fifo) = if preload {
            // (copies of the history go here: the owner's alone, and made
            // now, not one that was there already)
            let dir = std::env::temp_dir().join(format!("argus-shell-{}-{id}", std::process::id()));
            {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new()
                    .mode(0o700)
                    .create(&dir)
                    .map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let rc = dir.join("rc.bash");
            std::fs::write(&rc, RCFILE).map_err(|e| format!("{}: {e}", rc.display()))?;
            let fifo = dir.join("wake");
            // (`mkfifo` the command: rustix has no mkfifo on macOS, and
            // argus has no unsafe code to call libc's)
            let made = std::process::Command::new("mkfifo")
                .args(["-m", "600"])
                .arg(&fifo)
                .status()
                .map_err(|e| format!("mkfifo: {e}"))?;
            if !made.success() {
                return Err(format!("mkfifo {}: {made}", fifo.display()));
            }
            // (std opens it close-on-exec: the shell doesn't get this one)
            let held = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&fifo)
                .map_err(|e| format!("{}: {e}", fifo.display()))?;
            env.insert("ARGUS_WAKE".into(), fifo.to_string_lossy().into_owned());
            env.insert(
                "ARGUS_HISTSNAP".into(),
                dir.join("hist.snap").to_string_lossy().into_owned(),
            );
            let args = vec![
                "--rcfile".into(),
                rc.to_string_lossy().into_owned(),
                "-i".into(),
            ];
            (args, Some((held, dir)))
        } else {
            (vec!["-l".into()], None)
        };
        let opts = tty::Options {
            shell: Some(tty::Shell::new(program.to_string(), args)),
            working_directory: Some(cwd.to_path_buf()),
            drain_on_exit: false,
            env,
        };
        let ws = window_size(size);
        let pty = tty::new(&opts, ws, id).map_err(|e| format!("{program}: {e}"))?;
        let own = pty
            .file()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| format!("{program}: {e}"))?;
        let listener = Listener { id, tx: tx.clone() };
        let dims = Size {
            cols: size.0 as usize,
            lines: size.1 as usize,
        };
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &dims,
            listener.clone(),
        )));
        let ev = EventLoop::new(term.clone(), listener, pty, false, false)
            .map_err(|e| format!("{program}: {e}"))?;
        let to_pty = ev.channel();
        ev.spawn();
        Ok(Shell {
            id,
            term,
            to_pty,
            pty: own,
            size,
            woken: fifo.is_none(),
            tidied: fifo.is_none(),
            fifo,
        })
    }

    /// The terminal made `size`, and the pty told (the shell gets SIGWINCH).
    fn resize(&mut self, size: (u16, u16)) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.lock().resize(Size {
            cols: size.0 as usize,
            lines: size.1 as usize,
        });
        let _ = rustix::termios::tcsetwinsize(
            &self.pty,
            rustix::termios::Winsize {
                ws_row: size.1,
                ws_col: size.0,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        );
    }

    /// A preloaded shell told to start in `cwd`, after the letter for its
    /// history ([`history_letter`]): on a thread of its own, the history
    /// file copied and compared there. A shell still loading finds it all
    /// in the FIFO when it gets there (and, not having said where its
    /// history is yet, `-`: it reads the file whole).
    fn wake(&mut self, cwd: &Path) {
        if self.woken {
            return;
        }
        self.woken = true;
        let Some((fifo, dir)) = self.fifo.as_ref() else {
            return;
        };
        let Ok(mut fifo) = fifo.try_clone() else {
            return;
        };
        let (dir, cwd) = (dir.clone(), cwd.to_path_buf());
        std::thread::spawn(move || {
            let mut said = vec![history_letter(&dir) as u8];
            said.extend_from_slice(cwd.as_os_str().as_encoded_bytes());
            said.push(0);
            // (a path is far shorter than a FIFO's buffer: this doesn't
            // block, and stays there for a shell still loading, argus
            // holding the FIFO open)
            let _ = fifo.write_all(&said);
        });
    }

    /// The copies of the history removed once the shell's read what it
    /// needed of them (it says so: `hist.snap.done`).
    fn tidy(&mut self) {
        if self.tidied || !self.woken {
            return;
        }
        let Some((_, dir)) = self.fifo.as_ref() else {
            return;
        };
        if dir.join("hist.snap.done").exists() {
            for f in [
                "hist.snap",
                "hist.snap.now",
                "hist.snap.file",
                "hist.snap.done",
            ] {
                let _ = std::fs::remove_file(dir.join(f));
            }
            self.tidied = true;
        }
    }

    fn send(&self, bytes: Vec<u8>) {
        let _ = self.to_pty.send(Msg::Input(bytes.into()));
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // A shell still waiting exits, its history untouched, whether or
        // not it heeds SIGHUP (bash 3.2 doesn't, blocked opening a FIFO):
        // the FIFO's path goes first, then argus's handle. One that opened
        // it before reads nothing (no writer left) and exits; one that
        // hadn't finds no FIFO and exits. Closed first, a shell opening it
        // after would wait for a writer for ever.
        if let Some((fifo, dir)) = self.fifo.take() {
            let _ = std::fs::remove_dir_all(dir);
            drop(fifo);
        }
        let _ = self.to_pty.send(Msg::Shutdown);
    }
}

fn window_size((cols, lines): (u16, u16)) -> WindowSize {
    WindowSize {
        num_lines: lines,
        num_cols: cols,
        cell_width: 1,
        cell_height: 1,
    }
}

/// The shells: a spare, loaded ahead, and those started, by repo.
pub struct Shells {
    program: String,
    preload: bool,
    spare: Option<Shell>,
    open: HashMap<PathBuf, Shell>,
    next: u64,
    tx: Sender<(u64, Event)>,
    rx: Receiver<(u64, Event)>,
    /// The size the next spare is made (the popup's, last it was drawn).
    size: (u16, u16),
}

impl Shells {
    /// The shells for `program`, a spare started ahead if `preload` (and
    /// it's bash), the popup sized for `screen`.
    pub fn new(program: String, preload: bool, screen: Rect) -> Self {
        let (tx, rx) = unbounded();
        let preload = preload && Path::new(&program).file_name().is_some_and(|n| n == "bash");
        Shells {
            program,
            preload,
            spare: None,
            open: HashMap::new(),
            next: 0,
            tx,
            rx,
            size: inner(popup_area(screen)),
        }
    }

    /// A spare started, loading in the background, if there's none.
    pub fn preload(&mut self) -> Result<(), String> {
        if !self.preload || self.spare.is_some() {
            return Ok(());
        }
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        self.next += 1;
        self.spare = Some(Shell::spawn(
            self.next,
            &self.program,
            &home,
            true,
            self.size,
            &self.tx,
        )?);
        Ok(())
    }

    /// `cwd`'s shell, to show: the one started there before, or the spare
    /// woken there (another spare loading after it), or a shell started
    /// there now.
    pub fn show(&mut self, cwd: &Path) -> Result<(), String> {
        if !self.open.contains_key(cwd) {
            let shell = match self.spare.take() {
                Some(mut s) => {
                    s.resize(self.size);
                    s.wake(cwd);
                    s
                }
                None => {
                    self.next += 1;
                    Shell::spawn(self.next, &self.program, cwd, false, self.size, &self.tx)?
                }
            };
            self.open.insert(cwd.to_path_buf(), shell);
            self.preload()?;
        }
        Ok(())
    }

    /// What the shells' terminals said, handled: whether the popup (with
    /// `shown`'s shell) needs drawing again, and the repos whose shells
    /// ended.
    pub fn pump(&mut self, shown: Option<&Path>) -> (bool, Vec<PathBuf>) {
        let mut dirty = false;
        let mut ended = vec![];
        let shown = shown.and_then(|p| self.open.get(p)).map(|s| s.id);
        while let Ok((id, e)) = self.rx.try_recv() {
            let shell = self
                .open
                .values()
                .chain(self.spare.as_ref())
                .find(|s| s.id == id);
            match e {
                Event::Wakeup | Event::MouseCursorDirty | Event::CursorBlinkingChange => {
                    dirty |= shown == Some(id);
                    if let Some(s) = self.open.values_mut().find(|s| s.id == id) {
                        s.tidy();
                    }
                }
                Event::PtyWrite(text) => {
                    if let Some(s) = shell {
                        s.send(text.into_bytes())
                    }
                }
                Event::TextAreaSizeRequest(reply) => {
                    if let Some(s) = shell {
                        s.send(reply(window_size(s.size)).into_bytes())
                    }
                }
                Event::ChildExit(_) | Event::Exit => {
                    dirty |= shown == Some(id);
                    let gone: Vec<PathBuf> = (self.open.iter())
                        .filter(|(_, s)| s.id == id)
                        .map(|(p, _)| p.clone())
                        .collect();
                    for p in gone {
                        self.open.remove(&p);
                        ended.push(p);
                    }
                    if self.spare.as_ref().is_some_and(|s| s.id == id) {
                        // (a spare that ended while loading isn't started
                        // again: its startup files would end it again)
                        self.spare = None;
                        self.preload = false;
                    }
                }
                _ => {}
            }
        }
        (dirty, ended)
    }

    /// A key typed in the popup, for `repo`'s shell: one that scrolls
    /// (see [`scrolls`]) scrolls its view; the rest go to it, the view
    /// back at the bottom first, as a terminal's is.
    pub fn key(&mut self, repo: &Path, k: KeyEvent) {
        let Some(s) = self.open.get(repo) else {
            return;
        };
        let mut term = s.term.lock();
        let mode = *term.mode();
        if let Some(by) = scrolls(&k, mode.contains(TermMode::ALT_SCREEN)) {
            term.scroll_display(by);
            return;
        }
        if let Some(bytes) = encode(k, mode.contains(TermMode::APP_CURSOR)) {
            term.scroll_display(Scroll::Bottom);
            drop(term);
            s.send(bytes);
        }
    }

    /// The popup drawn over `screen` with `path`'s shell, resized to fit.
    pub fn draw(&mut self, f: &mut Frame, screen: Rect, path: &Path) {
        let area = popup_area(screen);
        self.size = inner(area);
        let size = self.size;
        let Some(s) = self.open.get_mut(path) else {
            return;
        };
        s.resize(size);
        f.render_widget(Clear, area);
        let title = format!(" {} ", argus_core::paths::contract_tilde(path));
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .title(title)
            .title_bottom(hint(s.term.lock().grid().display_offset()));
        let inside = block.inner(area);
        f.render_widget(block, area);
        let term = s.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let buf = f.buffer_mut();
        for c in content.display_iter {
            let line = c.point.line.0 + offset;
            let col = c.point.column.0;
            if line < 0 || line as u16 >= inside.height || col as u16 >= inside.width {
                continue;
            }
            if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let (x, y) = (inside.x + col as u16, inside.y + line as u16);
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };
            let mut sym = String::from(if c.flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                c.c
            });
            if let Some(zw) = c.zerowidth() {
                sym.extend(zw);
            }
            cell.set_symbol(&sym);
            cell.set_style(style(c.fg, c.bg, c.flags));
        }
        let cursor = content.cursor.point;
        let shown = term.mode().contains(TermMode::SHOW_CURSOR) && offset == 0;
        let (cl, cc) = (cursor.line.0, cursor.column.0 as u16);
        if shown && cl >= 0 && (cl as u16) < inside.height && cc < inside.width {
            f.set_cursor_position((inside.x + cc, inside.y + cl as u16));
        }
    }
}

fn color(c: AColor) -> Color {
    match c {
        AColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        AColor::Indexed(i) => Color::Indexed(i),
        AColor::Named(n) => {
            let n = n as usize;
            let dim = NamedColor::DimBlack as usize;
            match n {
                0..=15 => Color::Indexed(n as u8),
                _ if (dim..dim + 8).contains(&n) => Color::Indexed((n - dim) as u8),
                _ => Color::Reset,
            }
        }
    }
}

fn style(fg: AColor, bg: AColor, flags: Flags) -> Style {
    let (mut fg, mut bg) = (color(fg), color(bg));
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
        // (the default colours swapped: the terminal's own, reversed)
        if fg == Color::Reset && bg == Color::Reset {
            return Style::default().add_modifier(Modifier::REVERSED);
        }
    }
    let mut m = Modifier::empty();
    for (flag, modifier) in [
        (Flags::BOLD, Modifier::BOLD),
        (Flags::ITALIC, Modifier::ITALIC),
        (Flags::DIM, Modifier::DIM),
        (Flags::STRIKEOUT, Modifier::CROSSED_OUT),
    ] {
        if flags.contains(flag) {
            m |= modifier;
        }
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        m |= Modifier::UNDERLINED;
    }
    Style::default().fg(fg).bg(bg).add_modifier(m)
}

/// The bytes a terminal sends for `k` (xterm's), the arrows as the
/// application asked (`app_cursor`: `ESC O A` rather than `ESC [ A`).
pub fn encode(k: KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    // xterm's modifier parameter: 1 + shift 1, alt 2, ctrl 4
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let csi = |end: char| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[1;{m}{end}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{end}").into_bytes()
        } else {
            format!("\x1b[{end}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[{n};{m}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let mut out = match k.code {
        KeyCode::Char(c) if ctrl => {
            let b = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                ' ' | '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '7' => 0x1f,
                '?' | '8' => 0x7f,
                _ => return None,
            };
            vec![b]
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![if ctrl { 0x08 } else { 0x7f }],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => return Some(csi('A')),
        KeyCode::Down => return Some(csi('B')),
        KeyCode::Right => return Some(csi('C')),
        KeyCode::Left => return Some(csi('D')),
        KeyCode::Home => return Some(csi('H')),
        KeyCode::End => return Some(csi('F')),
        KeyCode::Insert => return Some(tilde(2)),
        KeyCode::Delete => return Some(tilde(3)),
        KeyCode::PageUp => return Some(tilde(5)),
        KeyCode::PageDown => return Some(tilde(6)),
        KeyCode::F(n @ 1..=4) => {
            let end = (b'P' + n - 1) as char;
            return Some(if m > 1 {
                format!("\x1b[1;{m}{end}").into_bytes()
            } else {
                format!("\x1bO{end}").into_bytes()
            });
        }
        KeyCode::F(n @ 5..=12) => {
            let code = [15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
            return Some(tilde(code));
        }
        _ => return None,
    };
    if alt {
        out.insert(0, 0x1b);
    }
    Some(out)
}

#[cfg(test)]
#[path = "shell_history_tests.rs"]
mod history_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn keys_are_sent_as_xterm_sends_them() {
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        let alt = KeyModifiers::ALT;
        let cases: &[(KeyEvent, bool, &[u8])] = &[
            (k(KeyCode::Char('a'), none), false, b"a"),
            (k(KeyCode::Char('é'), none), false, "é".as_bytes()),
            (k(KeyCode::Char('c'), ctrl), false, b"\x03"),
            (k(KeyCode::Char(' '), ctrl), false, b"\x00"),
            (k(KeyCode::Char('b'), alt), false, b"\x1bb"),
            (k(KeyCode::Enter, none), false, b"\r"),
            (k(KeyCode::Backspace, none), false, b"\x7f"),
            (k(KeyCode::Up, none), false, b"\x1b[A"),
            (k(KeyCode::Up, none), true, b"\x1bOA"),
            (k(KeyCode::Left, ctrl), true, b"\x1b[1;5D"),
            (k(KeyCode::Delete, none), false, b"\x1b[3~"),
            (
                k(KeyCode::PageDown, KeyModifiers::SHIFT),
                false,
                b"\x1b[6;2~",
            ),
            (k(KeyCode::F(1), none), false, b"\x1bOP"),
            (k(KeyCode::F(5), none), false, b"\x1b[15~"),
            (k(KeyCode::BackTab, KeyModifiers::SHIFT), false, b"\x1b[Z"),
        ];
        for (key, app, want) in cases {
            assert_eq!(encode(*key, *app).as_deref(), Some(*want), "{key:?}");
        }
        assert!(hides(&k(KeyCode::Char(']'), ctrl)));
        assert!(hides(&k(KeyCode::Char('5'), ctrl)));
        assert!(!hides(&k(KeyCode::Char(']'), none)));
    }

    #[test]
    fn the_history_verdict_reads_only_what_was_added_and_all_else_again() {
        // the same: nothing to read
        assert_eq!(history_verdict(b"a\nb\n", b"a\nb\n"), 'u');
        assert_eq!(history_verdict(b"", b""), 'u');
        // lines added after whole lines: only those
        assert_eq!(history_verdict(b"a\nb\n", b"a\nb\nc\n"), 'n');
        assert_eq!(history_verdict(b"", b"c\n"), 'n');
        // a line half written, finished: from that line (bash didn't
        // read it)
        assert_eq!(history_verdict(b"a\nb", b"a\nbc\n"), 'n');
        // trimmed, rewritten, shorter: all again
        assert_eq!(history_verdict(b"a\nb\n", b"b\nc\n"), 'r');
        assert_eq!(history_verdict(b"a\nb\n", b"a\nB\n"), 'r');
        assert_eq!(history_verdict(b"a\nb\n", b"a\n"), 'r');
        assert_eq!(history_verdict(b"a\nb\n", b""), 'r');
    }

    #[test]
    fn the_history_letter_copies_the_file_and_compares() {
        let dir = std::env::temp_dir().join(format!("argus-shell-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // no history read: `-`
        assert_eq!(history_letter(&dir), '-');
        let hist = dir.join("history");
        std::fs::write(&hist, "a\n").unwrap();
        std::fs::write(dir.join("hist.snap"), "a\n").unwrap();
        std::fs::write(
            dir.join("hist.snap.file"),
            hist.as_os_str().as_encoded_bytes(),
        )
        .unwrap();
        assert_eq!(history_letter(&dir), 'u');
        std::fs::write(&hist, "a\nb\n").unwrap();
        assert_eq!(history_letter(&dir), 'n');
        // what's read is the copy compared
        assert_eq!(std::fs::read(dir.join("hist.snap.now")).unwrap(), b"a\nb\n");
        std::fs::write(&hist, "b\n").unwrap();
        assert_eq!(history_letter(&dir), 'r');
        // gone: all again (the shell finds it gone too)
        std::fs::remove_file(&hist).unwrap();
        assert_eq!(history_letter(&dir), 'r');
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_folders_of_arguses_no_longer_running_are_removed() {
        let temp = tempfile::tempdir().unwrap();
        let t = temp.path();
        // an id no process has: a child's, waited for
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let live = std::process::id();
        let dir = |name: &str| {
            let p = t.join(name);
            std::fs::create_dir(&p).unwrap();
            std::fs::write(p.join("hist.snap"), "secret\n").unwrap();
            p
        };
        let mut stale = vec![
            dir(&format!("argus-shell-{dead}-1")),
            dir(&format!("argus-shell-{dead}-12")),
        ];
        // one whose id is another user's process now (1: root's init),
        // unless the tests run as root
        let init = rustix::process::Pid::from_raw(1).unwrap();
        if rustix::process::test_kill_process(init) == Err(rustix::io::Errno::PERM) {
            stale.push(dir("argus-shell-1-1"));
        }
        stale.sort();
        let kept = [
            dir(&format!("argus-shell-{live}-1")),
            dir(&format!("argus-shell-{dead}-")),
            dir(&format!("argus-shell-{dead}-x")),
            dir(&format!("argus-shell-x-{dead}")),
            dir(&format!("argus-shellx-{dead}-1")),
            dir(&format!("other-{dead}-1")),
        ];
        // a file, and a link to a folder, named as a dead argus's
        std::fs::write(t.join(format!("argus-shell-{dead}-2")), "").unwrap();
        let target = dir("target");
        std::os::unix::fs::symlink(&target, t.join(format!("argus-shell-{dead}-3"))).unwrap();
        let mut removed = remove_stale(t);
        removed.sort();
        assert_eq!(removed, stale);
        assert!(stale.iter().all(|p| !p.exists()));
        assert!(kept.iter().all(|p| p.join("hist.snap").exists()));
        assert!(t.join(format!("argus-shell-{dead}-2")).is_file());
        assert!(target.join("hist.snap").exists());
        assert!(t.join(format!("argus-shell-{dead}-3")).is_symlink());
        // nothing there: nothing done
        assert!(remove_stale(&t.join("absent")).is_empty());
    }

    #[test]
    fn shift_with_the_page_keys_scrolls_but_not_on_the_alternate_screen() {
        let (none, shift) = (KeyModifiers::NONE, KeyModifiers::SHIFT);
        // (Scroll has no PartialEq)
        let scrolled = |code, m, alt| scrolls(&k(code, m), alt).map(|s| format!("{s:?}"));
        for (code, by) in [
            (KeyCode::PageUp, Scroll::PageUp),
            (KeyCode::PageDown, Scroll::PageDown),
            (KeyCode::Home, Scroll::Top),
            (KeyCode::End, Scroll::Bottom),
        ] {
            assert_eq!(scrolled(code, shift, false), Some(format!("{by:?}")));
            // the program's, on the alternate screen; and unshifted, or
            // with more than Shift
            assert_eq!(scrolled(code, shift, true), None);
            assert_eq!(scrolled(code, none, false), None);
            assert_eq!(scrolled(code, shift | KeyModifiers::CONTROL, false), None);
        }
        assert_eq!(scrolled(KeyCode::Up, shift, false), None);
        assert!(hint(0).contains("Shift-PgUp scrolls"));
        assert!(hint(120).contains("120 lines up"));
    }

    /// On a live terminal: Shift-PgUp scrolls the view back through what
    /// scrolled off, and a key for the shell brings it back to the bottom.
    /// (The "shell" prints 300 lines and waits: no profile, no history.)
    #[test]
    fn shift_page_up_scrolls_back_and_typing_comes_back_down() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let prog = dir.path().join("prints-and-waits");
        std::fs::write(&prog, "#!/bin/sh\nseq 1 300\nexec cat\n").unwrap();
        std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut shells = Shells::new(
            prog.to_string_lossy().into_owned(),
            false,
            Rect::new(0, 0, 80, 24),
        );
        let cwd = dir.path();
        shells.show(cwd).unwrap();
        let state = |shells: &Shells| {
            let term = shells.open[cwd].term.lock();
            (term.grid().history_size(), term.grid().display_offset())
        };
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while state(&shells).0 < 250 {
            assert!(std::time::Instant::now() < until, "the output never came");
            shells.pump(Some(cwd));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(state(&shells).1, 0);
        shells.key(cwd, k(KeyCode::PageUp, KeyModifiers::SHIFT));
        assert!(state(&shells).1 > 0, "scrolled back");
        shells.key(cwd, k(KeyCode::Char('x'), KeyModifiers::NONE));
        assert_eq!(state(&shells).1, 0, "back at the bottom");
    }

    #[test]
    fn the_popup_fits_the_screen_with_a_margin() {
        let a = popup_area(Rect::new(0, 0, 100, 40));
        assert_eq!((a.x, a.y, a.width, a.height), (4, 2, 92, 36));
        assert_eq!(inner(a), (90, 34));
        let tiny = popup_area(Rect::new(0, 0, 10, 4));
        assert!(tiny.width <= 10 && tiny.height <= 4);
    }
}
