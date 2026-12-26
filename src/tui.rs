//! Terminal shell: owns the terminal, the input loop and the refresh thread, and draws `App`.
//! Redraws only on input or when a background refresh lands.

//!
//! The table is drawn straight into the buffer: one pass over the visible rows, no widget
//! allocations per frame. Colours come from the terminal's 16-colour palette, so a themed
//! terminal themes modelcmp too, and nothing paints a background over a transparent one but a
//! marked row's fill and the cursor's.

use crate::app::{
    App, BOXES, Download, EXCLUDED, Edit, Effect, FAV, Filter, HARNESS_CELL, Input, Kind, List, MARKED, MINE,
    MODEL_CELL, Mouse, NAME_CELL, NEW_TASK, PREFERRED, RECOMMEND, REPO, Stop, TABS, View, What, box_slot, got,
    slot_box,
};
use crate::cols::{COLS, ECI, NCOLS, NOTES, PRICE, VIA, base_col_name, group_starts, hidden, on_price, shown};
use crate::data::{self, Data, Model};
use crate::fit::{self, TASKS};
use crate::fmt::age;
use crate::keys::{HELP, bindable, bound_keys, help_rows};
use crate::launch::runs_on;
use crate::store::Store;
use crate::tiers::{TIERS, level, level_label};
use crate::view::{
    CUSTOM_WHEN, NO_ACCESS, OUT_OF_REACH, Palette, THEMES, detail_rows, found, hits, short, truncate, verdict,
    via_names, via_text,
};
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::{Buffer, Cell, CellWidth};
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode,
    KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Widget};
use ratatui::{Frame, Terminal};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufWriter, IsTerminal, Stdout};
use std::ops::Range;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// What a refresh sends: the data before its slow harnesses, when it has any to wait for, then
/// its outcome.
enum Refreshed {
    Early(Data),
    Done(Result<Data, String>, crate::launch::Tools),
}

/// A refresh under way: where its result comes, and its steps for the frame's count.
type Refresh = (Receiver<Refreshed>, data::Steps);

pub fn run(mut store: Store, force: bool) -> Result<(), String> {
    // Run by an agent or a script there is no terminal to draw on: say so before any download or
    // harness is started, not after.
    if !std::io::stdout().is_terminal() {
        return Err("the TUI needs a terminal, see modelcmp --help".into());
    }
    // The first start of a version, so the first ever or the first after an upgrade, plays the
    // intro. Noted now, while the store is fresh from the file.
    let new = store.seen != env!("CARGO_PKG_VERSION");
    if new {
        let _lock = crate::store::lock(&crate::store::path());
        store.reload_if_changed();
        store.seen = env!("CARGO_PKG_VERSION").into();
        // Unsaved, it plays again at the next start; the store's own warning says why.
        let _ = store.save();
    }
    // Asked first: reading the reply takes whatever else is queued with it, and here that is
    // nothing.
    let (term_bg, term_ansi) = if cfg!(unix) { terminal_colors() } else { (None, None) };
    // Start from the cache however old, or with no cache from an empty table, and download behind
    // the intro and the table (`--refresh` too), so nothing waits for it and a failure shows in
    // the frame.
    let mut app = App::new(data::load_cache().unwrap_or_default(), store);
    app.dir = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    (app.term_bg, app.term_ansi) = (term_bg, term_ansi);
    app.mine = data::load_mine();
    let mut rx = None;
    if (force || app.data.stale() || app.data.of_another_day()) && app.refresh().is_some() {
        rx = Some(spawn_refresh());
    }
    // After the refresh starts, which clears the status: it is your marks and notes that are at
    // stake. What the last refresh said is the frame's `⚠` and `!`'s.
    if let Some(w) = app.store.warning.take() {
        app.report(Err(w));
    }
    // With no refresh to say it, what changed in `mine` since the last time it was said: an
    // agent's refresh of the cache may have found it. Under the warning it waits, as in
    // `refreshed`.
    if rx.is_none()
        && app.status.is_empty()
        && let Some(news) = app.mine_news()
    {
        app.report(Ok(news));
    }
    // ratatui's setup (raw mode, the alternate screen, its panic hook), and a terminal of our own
    // that writes each frame in one go.
    let fail = |e| format!("the TUI needs a terminal ({e}), see modelcmp --help");
    ratatui::try_init().map_err(fail)?;
    TAKEN.store(true, Ordering::SeqCst);
    #[cfg(unix)]
    restore_on_signals();
    let mut terminal = Terminal::new(buffered(std::io::stdout())).map_err(fail)?;
    // ratatui's panic hook restores the terminal but leaves mouse reporting on, and bracketed
    // paste, which keeps pasted text (ctrl+v in some terminals) from arriving as keys. And the
    // cursor hidden, which only its terminal's drop shows again: a release build aborts instead.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste, Show);
        hook(info);
    }));
    let _ = execute!(std::io::stdout(), EnableMouseCapture, EnableBracketedPaste);
    let res = if new { intro(&app, &mut terminal).map_err(|e| e.to_string()) } else { Ok(()) }
        .and_then(|()| event_loop(&mut app, &mut terminal, rx));
    restore();
    let Some((cmds, unsaved)) = res? else { return Ok(()) };
    // On the terminal's own screen, where the upgrade's output shows.
    if let Some(e) = unsaved {
        eprintln!("modelcmp: {e}");
    }
    upgrade(&cmds)
}

/// Whether the TUI has the terminal: raw, on its own screen, with mouse reporting on.
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Give the terminal back as the TUI found it. The cursor too: the terminal shows it only when
/// dropped, after an upgrade a ^C may end. Only once, as leaving a screen it is no longer on
/// moves the cursor back to where the TUI started, over what an upgrade wrote since. Quietly, as
/// after a hang-up there is no terminal, and saying so on it panics, which aborts a release build.
fn restore() {
    if TAKEN.swap(false, Ordering::SeqCst) {
        let _ = execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste, Show);
        let _ = ratatui::try_restore();
    }
}

/// Killed from outside, by `kill`, `timeout` or a hang-up, the TUI gives the terminal back as a
/// quit does, or the shell's prompt comes back on its screen with no cursor and the pointer's
/// moves typed into it. Then it exits as the signal would, 128 and its number. A ^C in the TUI is
/// a key, so only a SIGINT sent by another process comes here.
#[cfg(unix)]
fn restore_on_signals() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP]) else { return };
    std::thread::spawn(move || {
        let Some(sig) = signals.forever().next() else { return };
        // Held to the exit, so a frame being drawn cannot land on the shell's screen after it.
        let _out = std::io::stdout().lock();
        restore();
        std::process::exit(128 + sig);
    });
}

/// The terminal drawn on.
type Term = Terminal<CrosstermBackend<BufWriter<Stdout>>>;

/// `out` behind a buffer that holds a whole frame, which ratatui flushes once it is drawn.
/// `Stdout` alone passes a frame on a kilobyte at a time, a write(2) each.
fn buffered<W: std::io::Write>(out: W) -> CrosstermBackend<BufWriter<W>> {
    CrosstermBackend::new(BufWriter::with_capacity(1 << 17, out))
}

/// The commands that upgrade the binary at `exe` to release `new`, by what installed it: Homebrew
/// keeps it in its Cellar, cargo in its `bin`. None for one put there by hand.
fn upgrade_cmds(exe: &std::path::Path, new: &str) -> Option<Vec<Vec<String>>> {
    let exe = exe.to_string_lossy();
    let tag = format!("v{new}");
    let cmds: &[&[&str]] = if exe.contains("/Cellar/") {
        // `upgrade` alone goes by a list of formulae up to a day old.
        &[&["brew", "update"], &["brew", "upgrade", "danctorres/tap/modelcmp"]]
    } else if exe.contains("/.cargo/bin/") {
        &[&["cargo", "install", "--locked", "--git", REPO, "--tag", &tag]]
    } else {
        return None;
    };
    Some(cmds.iter().map(|c| c.iter().map(|a| (*a).to_string()).collect()).collect())
}

/// Run the upgrade, then start the new modelcmp in this one's place: its intro shows the version.
fn upgrade(cmds: &[Vec<String>]) -> Result<(), String> {
    for cmd in cmds {
        let line = cmd.join(" ");
        eprintln!("$ {line}");
        match Command::new(&cmd[0]).args(&cmd[1..]).status() {
            Ok(s) if s.success() => {}
            Ok(s) => return Err(format!("{line}: {s}")),
            Err(e) => return Err(format!("{line}: {e}")),
        }
    }
    // By the name it was started with, not this binary's path: Homebrew's holds the version.
    let mut args = std::env::args_os();
    let name = args.next().unwrap_or_else(|| "modelcmp".into());
    // Homebrew's formula follows the release by some minutes: until then its upgrade does nothing
    // and says so here, where starting the same modelcmp again would wipe it off the screen.
    let version = Command::new(&name).arg("--version").output().map(|o| o.stdout).unwrap_or_default();
    if String::from_utf8_lossy(&version).trim() == concat!("modelcmp ", env!("CARGO_PKG_VERSION")) {
        return Err(concat!(
            "still modelcmp v",
            env!("CARGO_PKG_VERSION"),
            " after the upgrade, try again in a few minutes"
        )
        .into());
    }
    update_skill();
    let mut new = Command::new(name);
    new.args(args);
    #[cfg(unix)]
    return Err(format!(
        "upgraded, but could not start the new version: {}",
        std::os::unix::process::CommandExt::exec(&mut new)
    ));
    #[cfg(not(unix))]
    new.status().map(|_| ()).map_err(|e| format!("upgraded, but could not start the new version: {e}"))
}

/// Update the skill installed with `npx skills add -g`, as it names the tasks and flags of a
/// release. A failure keeps no upgrade from starting: it is said on the terminal's own screen,
/// which the new version's leaves as it is.
fn update_skill() {
    if !dirs::home_dir().is_some_and(|h| h.join(".agents/skills/modelcmp").exists()) {
        return;
    }
    let line = "npx skills update modelcmp -g";
    eprintln!("$ {line}");
    // `-y` installs the skills CLI where npx no longer has it, in place of asking.
    match Command::new("npx").args(["-y", "skills", "update", "modelcmp", "-g"]).status() {
        Ok(s) if s.success() => {}
        Ok(s) => eprintln!("modelcmp: {line}: {s}, the skill stays as it was"),
        Err(e) => eprintln!("modelcmp: {line}: {e}, the skill stays as it was"),
    }
}

/// The terminal's background colour, for a marked row's faint fill with the terminal's own
/// colours, and its 16 (OSC 4), for a pill's faded one behind a box. It is asked for with OSC 11, then for the cursor position, which every terminal
/// answers: replies come in the order asked, so once the position is in, the colour's either is
/// queued or is not coming, with no late reply read as keys. Read from the tty here, not through
/// crossterm, which waits 2 s for a position that does not come and knows no OSC reply. The fill
/// is a 24-bit colour, which the 16 never were, so a terminal that does not say it draws those is
/// not asked: one may answer here and still garble them. It says so in `COLORTERM`, or, as `ssh`
/// and `sudo` drop that, with a `TERM` only a terminal that draws them sets. Under WSL neither is
/// set, and every Windows console that runs it draws them.
/// ponytail: a reply later than the wait, a second here and two over ssh, is read as keys by the
/// table, where its `e` excludes a model. Ask the terminal ahead of the first frame if one is slower.
fn terminal_colors() -> (Option<u32>, Option<[u32; 16]>) {
    use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    use std::io::{ErrorKind, Read, Write};
    let term = std::env::var("TERM").unwrap_or_default();
    if !matches!(std::env::var("COLORTERM").as_deref(), Ok("truecolor" | "24bit"))
        && !["kitty", "alacritty", "ghostty", "foot", "wezterm", "direct"].iter().any(|t| term.contains(t))
        && std::env::var_os("WSL_DISTRO_NAME").is_none()
    {
        return (None, None);
    }
    // Not blocking, so the wait is ours. Raw, so the reply is not echoed.
    #[cfg(unix)]
    let tty = std::os::unix::fs::OpenOptionsExt::custom_flags(std::fs::OpenOptions::new().read(true), libc::O_NONBLOCK)
        .open("/dev/tty");
    #[cfg(not(unix))]
    let tty = std::fs::File::open("/dev/tty");
    let Ok(mut tty) = tty else { return (None, None) };
    if enable_raw_mode().is_err() {
        return (None, None);
    }
    let mut out = std::io::stdout();
    let mut reply = Vec::new();
    let ask: String = (0..16).map(|i| format!("\x1b]4;{i};?\x07")).collect();
    if out.write_all(format!("\x1b]11;?\x07{ask}\x1b[6n").as_bytes()).and_then(|()| out.flush()).is_ok() {
        // The most the first frame waits for them, which a terminal that answers ends at once: one
        // here in a few milliseconds, more under a loaded WSL, one over ssh in a round trip. A
        // reply later than that is read as keys, so the wait is long.
        let wait = Duration::from_secs(if std::env::var_os("SSH_CONNECTION").is_some() { 2 } else { 1 });
        let (end, mut buf) = (Instant::now() + wait, [0; 1024]);
        // ponytail: looked at every millisecond rather than waited on, as poll(2) is unsafe code.
        while !positioned(&String::from_utf8_lossy(&reply)) && Instant::now() < end {
            match tty.read(&mut buf) {
                Ok(n) if n > 0 => reply.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(1)),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                _ => break,
            }
        }
    }
    let _ = disable_raw_mode();
    let reply = String::from_utf8_lossy(&reply);
    (parse_bg(&reply), parse_ansi(&reply))
}

/// Whether the cursor position's reply, `ESC [ row ; col R`, is in: the last of those asked for.
fn positioned(reply: &str) -> bool {
    let number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    reply
        .split("\x1b[")
        .skip(1)
        .any(|s| s.split_once('R').and_then(|(at, _)| at.split_once(';')).is_some_and(|(r, c)| number(r) && number(c)))
}

/// The colour in an OSC 11 reply, `]11;rgb:1e1e/1e1e/2e2e`: the high byte of each channel. Not
/// an OSC 4 one's, `]4;11;rgb:...` included, from a terminal that answers those alone.
fn parse_bg(reply: &str) -> Option<u32> {
    let (i, _) = reply
        .match_indices("rgb:")
        .find(|&(i, _)| reply[..i].strip_suffix("11;").is_some_and(|h| !h.ends_with(';')))?;
    rgb(&reply[i + 4..])
}

/// The colour at the start of `s`, `1e1e/1e1e/2e2e`: the high byte of each channel.
fn rgb(s: &str) -> Option<u32> {
    let mut rgb = s.split('/').map(|c| u32::from_str_radix(c.get(..2)?, 16).ok());
    Some(rgb.next()?? << 16 | rgb.next()?? << 8 | rgb.next()??)
}

/// The terminal's 16 colours in the OSC 4 replies after the OSC 11 one, each `4;<slot>;rgb:...`
/// after its ESC `]` (`terminal_colors`), when it told all of them.
fn parse_ansi(reply: &str) -> Option<[u32; 16]> {
    let mut slots = [None; 16];
    let parts: Vec<&str> = reply.split("rgb:").collect();
    for w in parts.windows(2) {
        // What precedes `rgb:` ends in `4;<slot>;`, after the previous colour's digits.
        let Some((head, slot)) = w[0].strip_suffix(';').and_then(|h| h.rsplit_once(';')) else { continue };
        if let (true, Ok(i @ 0..16)) = (head.ends_with('4'), slot.parse::<usize>()) {
            slots[i] = rgb(w[1]);
        }
    }
    slots.iter().all(Option::is_some).then(|| slots.map(Option::unwrap_or_default))
}

/// Half blocks, two square pixels to a cell.
const LOGO: [&str; 8] = [
    "                          ▄▄            ███                                ",
    "                          ██             ██                                ",
    "███████▄  ▄█████▄    ▄██████   ▄█████▄   ██    ▄█████▄   ███████▄ ██▄████▄ ",
    "██ ██ ██ ██▀   ▀██  ██▀   ██  ██▀   ▀██  ██   ██▀   ▀██  ██ ██ ██ ██▀   ▀██",
    "██ ██ ██ ██     ██  ██    ██  █████████  ██   ██         ██ ██ ██ ██     ██",
    "██ ██ ██ ██▄   ▄██  ██▄   ██  ██▄   ▄▄▄  ██▄  ██▄   ▄██  ██ ██ ██ ███▄▄▄██▀",
    "██ ██ ██  ▀█████▀    ▀████▀██  ▀█████▀    ▀██  ▀█████▀   ██ ██ ██ ██ ▀▀▀▀  ",
    "                                                                  ▀▀       ",
];
/// The wordmark where the big one has no room, a tiled or split window: the same letters, smaller.
const SMALL: [&str; 4] = [
    "                    ██        ██                        ",
    "██▀██▀█▄ ▄█▀▀█▄ ▄█▀▀██ ▄████▄ ██  ▄█▀▀▀▀ ██▀██▀█▄ ██▀▀█▄",
    "██ ██ ██ ▀█▄▄█▀ ▀█▄▄██ ▀█▄▄▄▄ ▀█▄ ▀█▄▄▄▄ ██ ██ ██ ██▄▄█▀",
    "                                                  ██    ",
];
/// The wordmarks, the first that fits is shown (`logo_at`).
const LOGOS: [&[&str]; 2] = [&LOGO, &SMALL];
/// A wordmark's corner, the rows under it that the tagline and the version take, and its rows.
type At = (u16, u16, u16, &'static [&'static str]);
/// Under the wordmark, after a blank row.
const TAGLINE: &str = "the right AI model for each agent, automatically";

/// Where the wordmark `logo` goes in `a`: its corner, and the rows under it that the tagline and
/// the version take, as far as there is room for them (0, 2 or 3). It is centred with `below` more
/// rows kept free under those. None in an area too small.
fn logo_at(logo: &'static [&'static str], a: Rect, below: u16) -> Option<At> {
    let (w, rows) = (logo[0].chars().count() as u16, logo.len() as u16);
    if a.width < w || a.height < rows + below {
        return None;
    }
    // A blank row and the tagline, then the version.
    let under = match a.height - rows - below {
        0 | 1 => 0,
        2 => 2,
        _ => 3,
    };
    Some((a.x + (a.width - w) / 2, a.y + (a.height - rows - under - below) / 2, under, logo))
}

/// The wordmark with its corner at `(x, y)`, each cell in the style its column and row give, and
/// under it, where `under` leaves them room (`logo_at`), the first `typed` bytes of the tagline
/// and, once that is whole, the version. Rows past the end of `a` are left out.
fn wordmark(buf: &mut Buffer, a: Rect, (x, y, under, logo): At, typed: usize, style: impl Fn(usize, usize) -> Style) {
    for (r, row) in logo.iter().enumerate() {
        let yr = y + r as u16;
        if yr >= a.bottom() {
            break;
        }
        for (c, ch) in row.chars().enumerate() {
            buf[(x + c as u16, yr)].set_char(ch).set_style(style(c, r));
        }
    }
    let (rows, tw) = (logo.len() as u16, TAGLINE.len());
    if under > 0 && typed > 0 {
        buf.set_string(a.x + (a.width - tw as u16) / 2, y + rows + 1, &TAGLINE[..typed], fg(Color::Reset));
        if under == 3 && typed == tw {
            let v = concat!("v", env!("CARGO_PKG_VERSION"));
            buf.set_string(a.x + (a.width - v.len() as u16) / 2, y + rows + 2, v, fg(MUTED));
        }
    }
}

/// The intro of the first launch, and of the first after an upgrade: the wordmark dim, gliding up
/// from below the screen and easing to a stop in the middle, then a rainbow rolling across it on a
/// diagonal, each cell running red to blue before it settles on the accent, the tagline typing in
/// under it as the rainbow passes and the version showing under that once it is whole. Any key
/// skips it, and is not passed on. A window too small for the wordmark has the small one, and one
/// too small for that skips it too.
fn intro(app: &App, terminal: &mut Term) -> std::io::Result<()> {
    // The hue wheel up to the accent, so the last step into magenta is a small one.
    const RAINBOW: [Color; 5] = [Color::Red, Color::Yellow, Color::Green, Color::Cyan, Color::Blue];
    /// Columns the rainbow crosses per frame.
    const SPEED: usize = 2;
    /// Frames each colour lasts in a cell, so the bands are `STEP * SPEED` columns wide.
    const STEP: usize = 3;
    /// Frames the glide takes at most: it ends as soon as the wordmark rounds into place.
    const SLIDE: usize = 20;
    let tw = TAGLINE.len();
    let theme = palette(app);
    // From 1, as frame 0 would put the wordmark just off the screen.
    let mut t = 1;
    loop {
        // `end`: the last frame, 0 with no room for a wordmark.
        let (mut end, mut landed) = (0, false);
        terminal.draw(|f| {
            let a = f.area();
            let Some((x, y, under, logo)) = LOGOS.into_iter().find_map(|l| logo_at(l, a, 0)) else {
                return;
            };
            let (w, rows) = (logo[0].chars().count(), logo.len());
            // The wave reaches a cell `SLIDE + (c + 2 * (rows - 1 - r)) / SPEED` frames in, the
            // bottom row first as cells are twice as tall as wide, and the last cell settles
            // `RAINBOW.len() * STEP` frames after that.
            end = SLIDE + (w + 2 * (rows - 1)).div_ceil(SPEED) + RAINBOW.len() * STEP;
            // Ease out: from the bottom edge, fast at first and slowing into place.
            let left = 1.0 - (t.min(SLIDE) as f32 / SLIDE as f32);
            let off = (f32::from(a.bottom() - y) * left * left * left).round() as u16;
            landed = off == 0;
            // Each character as the wave's front passes over it: two rows under the bottom one,
            // so 4 columns ahead of the front there.
            let typed = if t > SLIDE { ((t - SLIDE) * SPEED + 4).saturating_sub((w - tw) / 2).min(tw) } else { 0 };
            let buf = f.buffer_mut();
            wordmark(buf, a, (x, y + off, under, logo), typed, |c, r| {
                match t.checked_sub(SLIDE + (c + 2 * (rows - 1 - r)) / SPEED) {
                    None => fg(MUTED),
                    Some(k) => fg(RAINBOW.get(k / STEP).copied().unwrap_or(ACCENT)).add_modifier(BOLD),
                }
            });
            recolor(buf, theme, app.term_bg, app.term_ansi.as_ref());
        })?;
        if end == 0 {
            return Ok(());
        }
        if landed {
            // Once it rounds into place, start the rainbow rather than hold it still.
            t = t.max(SLIDE);
        }
        // A key skips it; a pointer move or a resize does not, nor does it cut the frame short.
        // Past the deadline the wait is zero, so what is still queued is read and a key behind
        // a burst of pointer moves is not left for the table. The whole wordmark is held before
        // the table takes its place.
        let until = Instant::now() + Duration::from_millis(if t >= end { 1100 } else { 25 });
        loop {
            if !event::poll(until.saturating_duration_since(Instant::now()))? {
                break;
            }
            if matches!(event::read()?, Event::Key(k) if k.kind == KeyEventKind::Press) {
                return Ok(());
            }
        }
        if t >= end {
            return Ok(());
        }
        t += 1;
    }
}

fn spawn_refresh() -> Refresh {
    let (tx, rx) = mpsc::channel();
    let steps = data::Steps::default();
    let counted = steps.clone();
    std::thread::spawn(move || {
        let early = tx.clone();
        let res = data::refresh(&counted, Some(move |d| drop(early.send(Refreshed::Early(d)))));
        // Its search of `PATH` here, not in the event loop.
        let _ = tx.send(Refreshed::Done(res, crate::launch::tools()));
    });
    (rx, steps)
}

/// Returns at a quit, or with the commands of an upgrade to run once the screen is restored.
/// What a quit for an upgrade leaves to do: its commands, and a save that failed, said first.
type Upgrading = (Vec<Vec<String>>, Option<String>);

fn event_loop(app: &mut App, terminal: &mut Term, mut rx: Option<Refresh>) -> Result<Option<Upgrading>, String> {
    let mut dirty = true;
    // The sizes of downloads Hugging Face is asked for (`Effect::Size`), and how many are awaited.
    let (size_tx, size_rx) = mpsc::channel::<(String, Download)>();
    let mut sizing = 0usize;
    // What a copy, a new terminal or a page opened said, each done off the loop (`off`), and how
    // many are awaited.
    let (said_tx, said_rx) = mpsc::channel();
    let mut saying = 0usize;
    // The store's lock, from the first input of a batch to the save after its frame, so an agent's
    // write cannot land in between (`relock`). What that save is to write: the store, and the sizes
    // and the downloads with no copy that Hugging Face said meanwhile.
    let mut held;
    let (mut unsaved, mut sized, mut gone_now) = (false, false, vec![]);
    app.set_sizes(data::load_sizes());
    let mut gone = data::load_gone();
    app.set_gone(gone.keys().cloned());
    let ask_size = |key: String, base: String| {
        let tx = size_tx.clone();
        std::thread::spawn(move || {
            let size = data::download_size(&base, &key);
            let answer = match size {
                Ok(Some(bytes)) => Download::Size(bytes),
                Ok(None) => Download::Gone,
                Err(_) => Download::NoAnswer,
            };
            let _ = tx.send((key, answer));
        });
    };
    // The newest release, asked for by a start that refreshes nothing: a refresh asks for it too,
    // but only once a day.
    let mut newest = rx.is_none().then(|| {
        let (tx, newest) = mpsc::channel();
        std::thread::spawn(move || data::newest_release().map(|v| tx.send(v)));
        newest
    });
    // The last press on a cell, which a second one makes a double click (`double`), and the
    // screen row of the last press on a table row, which a drag extends from (`dragged`).
    let (mut click, mut press) = (None, None);
    // The scroll bar a press is on, which a drag then goes along wherever the pointer strays.
    let mut grab = None;
    loop {
        // Before the draw, so one that ended under the intro is in the first frame.
        let done = rx.as_ref().and_then(|r| match r.0.try_recv() {
            Ok(sent) => Some(sent),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Refreshed::Done(Err("refresh thread died".into()), crate::launch::tools()))
            }
        });
        dirty |= done.is_some();
        match done {
            // The refresh goes on, and its news comes with the rest.
            Some(Refreshed::Early(d)) => app.set_data(d),
            Some(Refreshed::Done(res, tools)) => {
                rx = None;
                // As another TUI may have said and kept it since.
                app.mine = data::load_mine();
                app.refreshed(res, tools);
            }
            None => {}
        }
        match newest.as_ref().map(Receiver::try_recv) {
            Some(Ok(v)) => {
                (app.data.latest, newest, dirty) = (v, None, true);
            }
            Some(Err(TryRecvError::Disconnected)) => newest = None,
            _ => {}
        }
        // One write and one rebuild for the answers that came together, not one each.
        let answers: Vec<(String, Download)> = size_rx.try_iter().collect();
        sizing -= answers.len();
        for (key, answer) in &answers {
            dirty |= *answer != Download::NoAnswer;
            match answer {
                Download::Size(_) => sized = true,
                Download::Gone => gone_now.push(key.clone()),
                _ => {}
            }
        }
        app.sized(answers.iter().map(|(k, a)| (k.as_str(), *a)));
        for said in said_rx.try_iter() {
            (saying, dirty) = (saying - 1, true);
            app.report(said);
        }
        // The count of a refresh under way moves on its own, with no key pressed.
        let progress = rx.as_ref().map_or_else(String::new, |r| data::progress(&r.1));
        if progress != app.progress {
            app.progress = progress;
            dirty = true;
        }
        let mut painted = if dirty { paint(terminal, app) } else { Ok(()) };
        // Only now, after the frame: what the input changed shows at once, not after its write.
        // Saved too when the frame could not be drawn, the terminal gone.
        if std::mem::take(&mut unsaved)
            && let Err(e) = app.store.save()
        {
            app.report(Err(format!("could not save: {e}")));
            painted = painted.and_then(|()| paint(terminal, app));
        }
        held = None;
        if std::mem::take(&mut sized) {
            data::save_sizes(&app.sizes());
        }
        if std::mem::take(&mut app.mine_changed) {
            data::save_mine(&app.mine);
        }
        if !gone_now.is_empty() {
            data::save_gone(&mut gone, gone_now.drain(..));
        }
        painted?;
        // Block on input; wake every 200ms while a refresh or the newest release is awaited, else
        // once a minute to repaint the data age in the frame.
        // A size awaited is looked for often, as `x`'s list is open for it, and so is what a copy,
        // a new terminal or a page opened says. The sizes still to ask for, of the local rows on
        // screen and the ones Via marks `↓`, are asked once the cursor has rested, not for each
        // row it passes.
        let rest = app.size_wanted();
        let timeout = match (sizing + saying > 0, rest, rx.is_some() || newest.is_some()) {
            (true, ..) => Duration::from_millis(30),
            (_, true, _) => Duration::from_millis(150),
            (.., true) => Duration::from_millis(200),
            _ => Duration::from_secs(60),
        };
        dirty = rx.is_none() && newest.is_none() && sizing + saying == 0 && !rest;
        let fire = rest && sizing == 0;
        // Handle every queued event before the next draw, so a held key never falls behind.
        let mut wait = timeout;
        while event::poll(wait).map_err(|e| e.to_string())? {
            // Woken by input: draw only if some of it changes the screen.
            if wait > Duration::ZERO {
                dirty = false;
            }
            wait = Duration::ZERO;
            let size = terminal.size().map_err(|e| e.to_string())?;
            let input = match event::read().map_err(|e| e.to_string())? {
                Event::Key(k) if k.kind == KeyEventKind::Press => {
                    click = None;
                    Some(Ok(k))
                }
                Event::Mouse(e) => {
                    // A click goes by the screen it lands on: keys before it in this batch and an
                    // agent's change of the marks are drawn first. A drag only extends the
                    // table's range, which goes by the rows, not the screen, unless it is along
                    // a scroll bar, whose cells say how far to go from where the cursor was drawn.
                    let down = matches!(e.kind, MouseEventKind::Down(_));
                    let on_bar = grab.filter(|_| matches!(e.kind, MouseEventKind::Drag(_)));
                    if down || on_bar.is_some() {
                        dirty |= relock(&mut held, app);
                        if dirty {
                            paint(terminal, app)?;
                            dirty = false;
                        }
                    }
                    let e = on_bar.map_or(e, |bar| along(&app.more, bar, e));
                    let m = hit(app, Rect::new(0, 0, size.width, size.height), e);
                    if down {
                        grab = match m {
                            Some(Mouse::Page(_)) => Some((e.column, e.row, true)),
                            Some(Mouse::Across(_)) => Some((e.column, e.row, false)),
                            _ => None,
                        };
                    }
                    match dragged(&mut press, e, m) {
                        Some(m) => match double(&mut click, m, Instant::now()) {
                            Some(m) => Some(Err(m)),
                            None => continue,
                        },
                        None => continue,
                    }
                }
                Event::Paste(text) => {
                    app.paste(&text);
                    None
                }
                // A resize redraws; a key release, a pointer move and the like do nothing.
                Event::Resize(..) => None,
                _ => continue,
            };
            // An agent may have marked or noted a model meanwhile: act on its file, not a stale
            // copy. A click did so before finding what it is on.
            relock(&mut held, app);
            let effect = match input {
                Some(Ok(k)) => app.key(k),
                Some(Err(m)) => app.mouse(m),
                None => None,
            };
            // The bounds, wherever they changed, are kept for the CLI as the dropdowns' picks are.
            unsaved |= app.take_bounds_changed() || effect == Some(Effect::Save);
            {
                match effect {
                    // No frame follows to save after.
                    Some(Effect::Quit) => {
                        save_now(app, unsaved)?;
                        return Ok(None);
                    }
                    Some(Effect::Upgrade) => {
                        // Unresolved when it cannot be, as replaced under a running TUI it cannot:
                        // its path still says what installed it.
                        let exe = std::env::current_exe().map(|p| p.canonicalize().unwrap_or(p)).unwrap_or_default();
                        if let Some(cmds) = app.data.update().and_then(|new| upgrade_cmds(&exe, new)) {
                            // A save that fails keeps no upgrade from running: it is said before.
                            return Ok(Some((cmds, save_now(app, unsaved).err())));
                        }
                        // Not Homebrew's nor cargo's to replace: the release's page has the binaries.
                        let url = format!("{REPO}/releases/latest");
                        off(&said_tx, &mut saying, move || match open::that_detached(&url) {
                            Ok(()) => Ok(format!("installed by hand, opening {url} for the new version")),
                            Err(e) => Err(format!("could not open {url}: {e}")),
                        });
                    }
                    Some(Effect::Open(url)) => off(&said_tx, &mut saying, move || open_pages(&[url])),
                    Some(Effect::OpenAll(urls)) => off(&said_tx, &mut saying, move || open_pages(&urls)),
                    Some(Effect::Copy(text)) => off(&said_tx, &mut saying, move || {
                        if copy(&text) { Ok(format!("copied {text}")) } else { Err("no clipboard tool found".into()) }
                    }),
                    Some(Effect::Keys) => open_keys(app, size.width),
                    Some(Effect::Refresh) => {
                        data::clear_gone(&mut gone);
                        rx = Some(spawn_refresh());
                    }
                    Some(Effect::Launch(cmd)) => off(&said_tx, &mut saying, move || launch(&cmd, None)),
                    Some(Effect::LaunchIn(dir, cmd)) => off(&said_tx, &mut saying, move || launch(&cmd, Some(&dir))),
                    // Off the loop: the list is open and takes the size when it comes.
                    Some(Effect::Size(key, base)) => {
                        sizing += 1;
                        ask_size(key, base);
                    }
                    // The app applies its own chooser items before they get here.
                    Some(
                        Effect::Save
                        | Effect::Fav(..)
                        | Effect::Via(..)
                        | Effect::NewTask(_)
                        | Effect::Theme(_)
                        | Effect::Harness(_)
                        | Effect::Col(_)
                        | Effect::Bench(..)
                        | Effect::TaskBench(..)
                        | Effect::Pick(..)
                        | Effect::Press(_),
                    )
                    | None => {}
                }
                // The start's warning, kept while a question was open, is said once it closes,
                // however it does, after an error the closing gave.
                if matches!(app.input, Input::None)
                    && let Some(w) = app.store.warning.take()
                {
                    app.report(Err(if app.failed { format!("{} · {w}", app.status) } else { w }));
                }
            }
            dirty = true;
        }
        // No input in that time: the cursor rested.
        if fire && wait > Duration::ZERO {
            for (key, base) in app.size_ask() {
                sizing += 1;
                ask_size(key, base);
            }
        }
    }
}

/// The store's lock for a batch of input, taken at its first (`held`): what an agent saved before
/// then is read in, and from then to the save after the frame nothing lands in between. True when
/// the store was read again.
fn relock(held: &mut Option<std::io::Result<std::fs::File>>, app: &mut App) -> bool {
    if held.is_some() {
        return false;
    }
    *held = Some(crate::store::lock(&crate::store::path()));
    let again = app.store.reload_if_changed();
    if again {
        app.load_bounds();
        app.set_cols();
        app.rebuild_in_place();
    }
    again
}

/// What the batch changed, saved before a quit or an upgrade leaves no frame to save after.
fn save_now(app: &mut App, unsaved: bool) -> Result<(), String> {
    if unsaved {
        app.store.save().map_err(|e| format!("could not save: {e}"))?;
    }
    Ok(())
}

/// Runs `f` off the loop, as the program it starts takes its time: clip.exe a tenth of a second,
/// and under WSL a search of `PATH` through Windows's folders for wt.exe as long. What it says
/// comes back on `tx`, `awaited` counting it until then.
fn off(
    tx: &mpsc::Sender<Result<String, String>>,
    awaited: &mut usize,
    f: impl FnOnce() -> Result<String, String> + Send + 'static,
) {
    *awaited += 1;
    let tx = tx.clone();
    std::thread::spawn(move || drop(tx.send(f())));
}

/// The version, right of the tabs, or the newer one that is out and the key that upgrades to it.
fn version(app: &App) -> String {
    match app.data.update() {
        Some(new) => format!(" modelcmp v{new} available: {} upgrades ", app.key_of('U')),
        None => concat!(" modelcmp v", env!("CARGO_PKG_VERSION"), " ↗ ").into(),
    }
}

/// What ends the version where a click on it opens modelcmp's GitHub page.
const LINK: &str = "↗ ";

/// Where the version is, its line and its cells: at the right end of the tabs' line where the
/// tabs leave it room. Where they do not, the bottom border is the columns' bar's, and only a
/// newer version that is out is said there, first on it.
fn version_at(app: &App, area: Rect) -> Option<(u16, Range<u16>)> {
    let w = version(app).chars().count() as u16;
    let tabs = tab_ends(app).last().unwrap_or(0) as u16;
    if tabs + 2 + w <= area.width {
        return Some((area.y + 1, area.right() - w..area.right()));
    }
    // Cut at the frame's corner, as it is drawn.
    let cells = area.x + 1..(area.x + 1 + w).min(area.right().saturating_sub(1));
    app.data.update().is_some().then_some((area.bottom() - 2, cells))
}

/// Opens each page in the browser, one at a time so the tabs open in the list's order. A
/// browser is only asked to: what it does with a page is not known here.
/// ponytail: a fixed pause, not a wait on the browser, which xdg-open can hold until it closes.
/// A tab may still land out of order on a slow launcher.
fn open_pages(urls: &[String]) -> Result<String, String> {
    let mut failed = vec![];
    for (i, url) in urls.iter().enumerate() {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if let Err(e) = open::that_detached(url) {
            failed.push(format!("{url}: {e}"));
        }
    }
    match (urls, urls.len() - failed.len()) {
        ([url], _) if failed.is_empty() => Ok(format!("opening {url}")),
        _ if failed.is_empty() => Ok(format!("opening {} pages", urls.len())),
        (_, 0) => Err(format!("could not open {}", failed.join(", "))),
        (_, n) => Err(format!("could not open {}, opening the other {n}", failed.join(", "))),
    }
}

/// Draws the app, in the theme's colours.
fn paint(terminal: &mut Term, app: &mut App) -> Result<(), String> {
    terminal
        .draw(|f| {
            draw(app, f);
            app.more = more_at(f.buffer_mut());
            recolor(f.buffer_mut(), palette(app), app.term_bg, app.term_ansi.as_ref());
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Every cell of a scroll bar in `buf` that a click does something on (`click`), and what: an
/// arrow moves a screen its way (`hit`), for a phone or a mouse with no sideways wheel, and a
/// cell of the track goes as far as it says, on a click or a drag along it.
fn more_at(buf: &Buffer) -> Vec<(u16, u16, Mouse)> {
    (buf.content.iter().enumerate())
        .filter_map(|(i, cell)| {
            let Color::Rgb(kind @ ARROW..=0xa3, hi, lo) = cell.underline_color else { return None };
            let by = (isize::from(hi) << 8 | isize::from(lo)) - 0x8000;
            let (x, y) = buf.pos_of(i);
            let m = match kind {
                ARROW => Mouse::Scroll(by),
                0xa1 => Mouse::Cols(by),
                TRACK => Mouse::Page(by),
                _ => Mouse::Across(by),
            };
            Some((x, y, m))
        })
        .collect()
}

/// How many columns compare shows: what a click on its `◀` `▶` moves, so the view moves by a
/// screen. One model in recommend.
fn across(app: &App) -> isize {
    if app.view == View::Compare { app.compare_shown.max(1) as isize } else { 1 }
}

/// What a mouse event lands on, with the same geometry `draw` uses: the frame's inner area
/// holds the header and then the rows from `app.table.offset()`.
fn hit(app: &App, area: Rect, m: MouseEvent) -> Option<Mouse> {
    let held = !m.modifiers.is_empty();
    match m.kind {
        // Shift, alt or ctrl+wheel goes sideways, for terminals and mice that send no sideways
        // wheel. Any of the three, as most terminals keep one for themselves (often shift).
        MouseEventKind::ScrollDown if held => return Some(Mouse::Cols(1)),
        MouseEventKind::ScrollUp if held => return Some(Mouse::Cols(-1)),
        MouseEventKind::ScrollDown => return Some(Mouse::Scroll(3)),
        MouseEventKind::ScrollUp => return Some(Mouse::Scroll(-3)),
        MouseEventKind::ScrollRight => return Some(Mouse::Cols(1)),
        MouseEventKind::ScrollLeft => return Some(Mouse::Cols(-1)),
        MouseEventKind::Down(MouseButton::Left | MouseButton::Right) | MouseEventKind::Drag(MouseButton::Left) => {}
        _ => return None,
    }
    // Selection works as in a file manager: a click replaces, shift extends, ctrl adds one.
    let mark = m.kind == MouseEventKind::Down(MouseButton::Right);
    let pick = m.modifiers.contains(KeyModifiers::CONTROL);
    let extend = m.kind == MouseEventKind::Drag(MouseButton::Left) || m.modifiers.contains(KeyModifiers::SHIFT);
    if area.height < 4 || area.width < 4 {
        return None;
    }
    let pos = ratatui::layout::Position::new(m.column, m.row);
    // A click on the note or the filter being written keeps it, where one anywhere else leaves
    // it as esc does.
    if (note_in_place(app) || filter_in_place(app)) && app.written_at.is_some_and(|r| r.contains(pos)) {
        return None;
    }
    let plain = m.kind == MouseEventKind::Down(MouseButton::Left) && !pick && !extend;
    // A question takes a click on the key that confirms it, in the status bar or on "q confirms"
    // in its box, and any other click cancels it, as any other key does.
    if let Some((hint, title)) = question(app) {
        let key = bound_keys(split_hint(hint).0, &app.store.keys);
        let body = Rect { y: area.y + 2, height: area.height - 3, ..area };
        let rect = overlay_rect(body, &title, &[ask_line(&key)]);
        let x = rect.x + 2;
        let w = Span::raw(format!("{key}{CONFIRMS}")).width() as u16;
        let on_box = rect.height > 2 && m.row == rect.y + 1 && (x..x + w).contains(&m.column);
        let (x, w) = asked_spot(app, area.width, hint);
        let on_bar = m.row == area.bottom() - 1 && (x..x + w).contains(&m.column);
        return if plain && (on_box || on_bar) { hint_key(hint).map(Mouse::Key) } else { Some(Mouse::Outside) };
    }
    // Under the tabs' two lines, the frame's top border and the filters' lines under it.
    let under = app.filter_lines;
    let inner = Rect::new(1, 3 + under, area.width - 2, area.height.saturating_sub(5 + under));
    let l = layout(inner.width, app);
    // A drag goes along a bar's track, and not over one behind the open panel.
    let drag = m.kind == MouseEventKind::Drag(MouseButton::Left) && app.panel.is_none_or(|r| r.contains(pos));
    let on_bar = |a: Mouse| plain || drag && matches!(a, Mouse::Page(_) | Mouse::Across(_));
    let more = app.more.iter().find(|&&(x, y, a)| on_bar(a) && (x, y) == (m.column, m.row)).map(|&(.., a)| match a {
        Mouse::Scroll(d) => Mouse::Page(d * app.page.max(1) as isize),
        // The table pages: `▶` to the first column cut off, which then starts the view, `◀` to the
        // one before the view, which then ends it, `hscroll` 0 letting `layout` bring in all it can.
        Mouse::Cols(d) if app.view == View::Table => {
            let to = if d > 0 {
                l.next.map(|c| (c - 1, c))
            } else {
                (1..=l.first).rev().find(|&c| !hidden(c)).map(|c| (0, c))
            };
            to.map_or(Mouse::Cols(d), |(h, c)| Mouse::ToCol(h, c))
        }
        Mouse::Cols(d) => Mouse::Across(d * across(app)),
        a => a,
    });
    let head = head(app);
    // A tab on the first two lines, or the edge left of it, over recommend too.
    let on_tabs = m.row <= area.y + 1 && !mark && !pick && !extend;
    let tab = tab_ends(app).position(|end| on_tabs && (1..end).contains(&usize::from(m.column))).map(Mouse::Tab);
    // A filter's × and the space either side of it drop it alone, as `c` drops them all, once
    // what is open or typed is left as a click anywhere else leaves it (`App::mouse`).
    let on_x = |r: &Rect| r.contains(pos) && m.column + 3 >= r.right();
    let unfilter = app.unfilter_at.iter().find(|(r, _)| plain && on_x(r)).map(|(_, f)| Mouse::Unfilter(*f, m.column));
    // An open list first: a click on an entry acts on it, on its frame nothing, and any click
    // outside closes it, one on a × dropping its filter too.
    let list = match &app.input {
        // Scrolled as last drawn.
        Input::Menu { col, items, list } => {
            menu_box(inner, menu_x(inner, &l, *col), *col, items).map(|(b, _)| (b, list.top, items.len(), 0))
        }
        Input::Choose { title, items, list, .. } => {
            let (within, lines) = chooser(app, area)?;
            let rect = overlay_rect(within, title, &lines);
            // The lines f's grid keeps under its rows (`draw`) are nothing to click.
            let grid = matches!(app.input, Input::Choose { kind: Kind::Fav, .. });
            let tail = lines.len() - items.len() - usize::from(grid);
            let pin = if grid { lines.len() - tail..lines.len() } else { 0..0 };
            let under = pinned(lines.len(), usize::from(rect.height.saturating_sub(2)), &pin);
            Some((rect, list.top, items.len(), under as u16))
        }
        _ => None,
    };
    if let Some((rect, top, len, under)) = list {
        if extend {
            return more.filter(|_| rect.contains(pos));
        }
        // A key in the status bar presses it, as the table's hints do.
        if plain
            && m.row == area.bottom() - 1
            && let Some(k) = hint_at(app, area.width, m.column)
        {
            return Some(k);
        }
        if !rect.contains(pos) {
            // A tab over the theme list, one itself, leaves it for that tab.
            let theme = matches!(app.input, Input::Choose { kind: Kind::Theme, .. });
            return Some(unfilter.or(tab.filter(|_| theme)).unwrap_or(Mouse::Outside));
        }
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        if !inner.contains(pos) {
            return more;
        }
        if m.row >= inner.bottom() - under {
            return None;
        }
        let k = top + (m.row - inner.y) as usize;
        // f's grid: a box is ticked, the name moves the cursor to its row, and the tiers' heading
        // and what follows the boxes are nothing to click.
        if let Input::Choose { kind: Kind::Fav, items, .. } = &app.input {
            let row = k.checked_sub(1).filter(|&r| r < len)?;
            if !matches!(items[row].1, Effect::Fav(..)) {
                return Some(Mouse::Item(row));
            }
            let x = usize::from(m.column.saturating_sub(rect.x + 2));
            let Some(col) = x.checked_sub(fav_name_w(items, edit_room(area)) + 2).map(|x| x / BOX_W) else {
                return Some(Mouse::Row(row));
            };
            return (col < BOXES).then_some(Mouse::Tick(row, col));
        }
        // The ✗ after the ✓, on an entry of Dev, Price or Via that has one, leaves it out.
        let ex = (inner.x + 3..inner.x + 5).contains(&m.column)
            && matches!(&app.input, Input::Menu { col: 1 | PRICE | VIA, items, .. } if k != 0 && k < items.len());
        return (k < len).then_some(if ex { Mouse::Exclude(k) } else { Mouse::Item(k) });
    }
    // Not while something is typed or a key is waited for, which would take the key as text.
    let idle = plain && app.input == Input::None;
    let covered = app.panel.is_some_and(|r| r.contains(pos));
    // The frame's ⚠ opens the issues, as `!` does, with a panel open too, unless it is under it.
    if idle
        && !covered
        && more.is_none()
        && m.row == area.bottom() - 2
        && app.issues_at.as_ref().is_some_and(|r| r.contains(&m.column))
    {
        return Some(Mouse::Key(KeyCode::Char('!')));
    }
    // The version opens modelcmp's GitHub page, as `O` does, or upgrades to the newer one
    // it names, as `U` does. Not under a panel drawn over it.
    let on_version = version_at(app, area).is_some_and(|(row, cells)| m.row == row && cells.contains(&m.column));
    if idle && !covered && more.is_none() && on_version {
        let key = if app.data.update().is_some() { 'U' } else { 'O' };
        return Some(Mouse::Key(KeyCode::Char(key)));
    }
    if unfilter.is_some() {
        return unfilter;
    }
    // A click outside the open panel closes it, as one outside a list does, unless it is on a
    // hint or a tab.
    let close = (!extend && app.panel.is_some_and(|r| !r.contains(pos))).then_some(Mouse::Close);
    // A hint in the status bar presses its key. Where a prompt is typed, the bar is the prompt's,
    // which a click elsewhere on it leaves be.
    if m.row == area.bottom() - 1 {
        let close = close.filter(|_| prompt(app).is_none());
        return (!mark && !extend).then(|| hint_at(app, area.width, m.column)).flatten().or(close);
    }
    if on_tabs {
        return tab.or(close);
    }
    if close.is_some() || more.is_some() {
        return close.or(more);
    }
    // In compare, recommend and the keys a click is on what is drawn under it (`App::spots`): a
    // plain one opens it on a double click (`double`), a right one selects it, as in the table,
    // and a ctrl or shift one, with no highlight there to add to, moves to it. Elsewhere it still
    // clears the status, as a click does in the table.
    if matches!(app.view, View::Compare | View::Recommend | View::Help) {
        let spot = app.spots.iter().find(|(r, _)| r.contains(pos));
        // A filter's × on recommend's `from` line drops it, once on a double click as the table's.
        if let Some((_, Stop::Unfilter(f))) = spot {
            return plain.then_some(Mouse::Unfilter(*f, m.column));
        }
        let spot = spot.map(|&(_, s)| s);
        return Some(spot.map_or(Mouse::Outside, |s| {
            if mark {
                Mouse::MarkModel(s)
            } else if extend || pick {
                Mouse::Model(s)
            } else {
                Mouse::Open(s)
            }
        }));
    }
    // A drag past the table's edges still extends the range to its nearest row; a shift click
    // there is on no row.
    if extend {
        let drag = m.kind == MouseEventKind::Drag(MouseButton::Left);
        if inner.height <= head || !(drag || (inner.y + head..inner.bottom()).contains(&m.row)) {
            return None;
        }
        let y = m.row.clamp(inner.y + head, inner.bottom() - 1);
        return Some(Mouse::Extend(app.table.offset() + (y - inner.y - head) as usize));
    }
    if !inner.contains(pos) {
        return None;
    }
    // The rule under the header, and the line `head` counts.
    if m.row > inner.y && m.row < inner.y + head {
        return None;
    }
    if m.row > inner.y {
        let n = app.table.offset() + (m.row - inner.y - head) as usize;
        // The checkbox right of the row number toggles the mark, the ☆ after it picks the
        // tasks, and the ✗ box after that excludes the model.
        let (num_w, x) = (l.name_x - 7, m.column - inner.x);
        return Some(if mark {
            Mouse::Mark(n)
        } else if (num_w + 1..num_w + 3).contains(&x) {
            Mouse::Box(n)
        } else if (num_w + 3..num_w + 5).contains(&x) {
            Mouse::Star(n)
        } else if (num_w + 5..num_w + 7).contains(&x) {
            Mouse::Exclude(n)
        } else if pick {
            Mouse::Pick(n)
        } else {
            // A cell opens what it shows, on a double click (`double`): Via the harness under
            // the pointer, and Notes the note to write.
            match col_at(&l, x) {
                Some((VIA, vx, _)) => harness_at(app, n, x - vx).map_or(Mouse::At(n, VIA), |j| Mouse::Harness(n, j)),
                Some((col, ..)) => Mouse::Cell(n, col),
                _ => Mouse::Row(n),
            }
        });
    }
    let x = m.column - inner.x;
    // The # header goes to the first row, as `gg` does; the mark columns have no header.
    if x < l.name_x {
        return (x <= l.name_x - 7).then_some(Mouse::Top);
    }
    let (col, cx, w) = col_at(&l, x)?;
    // The ▾ ends a left-aligned text header ("Dev▼ ▾") and is the last cell of a numeric one.
    let arrow = if col == 1 || col == VIA { cx + 4 + u16::from(app.sort_col == col) } else { cx + w - 1 };
    Some(if app.menu(col) && x >= arrow { Mouse::Menu(col) } else { Mouse::Header(col) })
}

/// The column `x` is on, from the model name on: its cursor index, where it starts and its width.
fn col_at(l: &Layout, x: u16) -> Option<(usize, u16, u16)> {
    let dev_x = l.name_x + l.name_w + GAP;
    if x < l.name_x {
        None
    } else if x < dev_x {
        Some((0, l.name_x, l.name_w))
    } else if x < dev_x + l.dev_w {
        Some((1, dev_x, l.dev_w))
    } else if let Some(&(i, cx, w)) = l.cols.iter().find(|&&(_, cx, w)| (cx..cx + w).contains(&x)) {
        Some((i + 2, cx, w))
    } else if let Some((vx, w)) = l.via.filter(|&(vx, w)| (vx..vx + w).contains(&x)) {
        Some((VIA, vx, w))
    } else {
        l.notes.filter(|&(nx, w)| (nx..nx + w).contains(&x)).map(|(nx, w)| (NOTES, nx, w))
    }
}

/// Which of row `n`'s harnesses is `x` cells into its Via, as `draw` lays it out: the short
/// names, a space between.
fn harness_at(app: &App, n: usize, x: u16) -> Option<usize> {
    let m = app.data.models.get(*app.rows.get(n)?).filter(|m| app.accessible(m))?;
    let mut end = 0;
    m.via.iter().position(|h| {
        let start = end;
        end += short(h).len() as u16 + 1;
        (start..end - 1).contains(&x)
    })
}

/// A drag that began on the scroll bar at `x`, `y`, the rows' if `down`, as if the pointer were
/// still on it: on its column or line, and no further than its track's ends in `more`. So a
/// drag that strays off the bar, or past an end of it, still moves it, as in an editor.
fn along(more: &[(u16, u16, Mouse)], (x, y, down): (u16, u16, bool), mut e: MouseEvent) -> MouseEvent {
    let track = more.iter().filter_map(|&(mx, my, m)| match m {
        Mouse::Page(_) if down && mx == x => Some(my),
        Mouse::Across(_) if !down && my == y => Some(mx),
        _ => None,
    });
    if let (Some(lo), Some(hi)) = (track.clone().min(), track.max()) {
        (e.column, e.row) = if down { (x, e.row.clamp(lo, hi)) } else { (e.column.clamp(lo, hi), y) };
    }
    e
}

/// `m`, what the mouse event `e` landed on, unless it is a drag that selects nothing: one not
/// begun on a table row, as off a header, or still on the row it began on, where a click that
/// slips a cell sideways is a click. `press` is the screen row of the last press on a table row,
/// until the pointer leaves it; from then on the drag extends to any row, that one too.
fn dragged(press: &mut Option<u16>, e: MouseEvent, m: Option<Mouse>) -> Option<Mouse> {
    /// A press on a scroll bar, which is on no row.
    const ON_BAR: u16 = u16::MAX - 1;
    let bar = matches!(m, Some(Mouse::Page(_) | Mouse::Across(_)));
    match e.kind {
        MouseEventKind::Down(_) => {
            let row = matches!(
                m,
                Some(
                    Mouse::Row(_)
                        | Mouse::At(..)
                        | Mouse::Cell(..)
                        | Mouse::Harness(..)
                        | Mouse::Pick(_)
                        | Mouse::Extend(_)
                )
            );
            *press = if bar { Some(ON_BAR) } else { row.then_some(e.row) };
        }
        // A drag begun on a scroll bar goes along it and selects nothing, and no other does.
        MouseEventKind::Drag(_) if *press == Some(ON_BAR) || bar => {
            return m.filter(|_| *press == Some(ON_BAR) && bar);
        }
        MouseEventKind::Drag(_) => {
            if press.is_none_or(|row| row == e.row) {
                return None;
            }
            *press = Some(u16::MAX);
        }
        _ => {}
    }
    m
}

/// How far apart the two presses of a double click may be.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A cell opens on a double click, two presses on it within `DOUBLE_CLICK`: a single press,
/// the first of the two included, is a click on its row. `last` is the press to pair with.
fn double(last: &mut Option<(Instant, Mouse)>, m: Mouse, at: Instant) -> Option<Mouse> {
    let soon = |t: Instant| at.duration_since(t) < DOUBLE_CLICK;
    // What one press opens in recommend, a dropdown or a cap or task being written, is under the
    // second press of a double click, which would close it: that press is none, as a hint's.
    let opens =
        |s: Stop| matches!(s, Stop::Menu(..) | Stop::Cap(..) | Stop::About(_) | Stop::Harness(..) | Stop::Preferred);
    if last.is_some_and(|(t, was)| matches!(was, Mouse::Open(s) if opens(s)) && soon(t)) {
        *last = None;
        return None;
    }
    let single = match m {
        Mouse::Cell(n, c) => Mouse::At(n, c),
        Mouse::Harness(n, _) => Mouse::At(n, VIA),
        Mouse::Open(s) => Mouse::Model(s),
        // A key's hint presses once on a double click: the first press puts a question's confirm
        // or `K`'s `esc` under the second, which a click out of habit must not press. A filter's
        // × too, on the same cell, where another × may be by then.
        Mouse::Key(_) | Mouse::Unfilter(..) => {
            let same = |was: Mouse| match (was, m) {
                (Mouse::Unfilter(_, a), Mouse::Unfilter(_, b)) => a == b,
                _ => matches!((was, m), (Mouse::Key(_), Mouse::Key(_))),
            };
            let again = last.is_some_and(|(t, was)| same(was) && soon(t));
            *last = (!again).then_some((at, m));
            return (!again).then_some(m);
        }
        _ => {
            *last = None;
            return Some(m);
        }
    };
    let again = last.is_some_and(|(t, was)| was == m && soon(t));
    *last = (!again).then_some((at, m));
    Some(if again { m } else { single })
}

/// Open `cmd` in a new terminal, in `dir` when one was written, and say how it went.
fn launch(cmd: &[String], dir: Option<&str>) -> Result<String, String> {
    let line = cmd.join(" ");
    let at = dir.map(|d| format!(", in {d}")).unwrap_or_default();
    match new_terminal(cmd, dir) {
        Ok(()) => Ok(format!("opened {line} in a new terminal{at}")),
        Err(e) => {
            let hint = if e.kind() == std::io::ErrorKind::NotFound { ", set $TERMINAL" } else { "" };
            Err(format!("could not open a terminal for {line}: {e}{hint}"))
        }
    }
}

/// Start `cmd` in a new terminal window in `dir`, else here, without waiting: Windows Terminal
/// under WSL, else `$TERMINAL -e`, else x-terminal-emulator.
fn new_terminal(cmd: &[String], dir: Option<&str>) -> std::io::Result<()> {
    // Windows Terminal splits its command line on `;` wherever it stands, and the ids come from
    // downloaded data: one holding a `;` would start a second command there. No real id has one.
    // A folder is refused where it is written (`App::edit_key`), and here once more under WSL.
    if cmd.iter().any(|a| a.contains(';')) || dir.is_some_and(data::splits) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a ';' in the command or folder is not allowed",
        ));
    }
    let mut term = if let Some(session) = data::wsl_session(cmd, dir) {
        let mut c = Command::new("wt.exe");
        c.arg("new-tab").args(session);
        c
    } else {
        let mut c = Command::new(std::env::var("TERMINAL").unwrap_or_else(|_| "x-terminal-emulator".into()));
        c.arg("-e").args(cmd).current_dir(dir.unwrap_or("."));
        c
    };
    let mut child = term.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    // Reap it whenever it exits.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Pipe `text` into the first clipboard tool that runs.
fn copy(text: &str) -> bool {
    let tools: &[&[&str]] = if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else {
        &[&["clip.exe"], &["wl-copy"], &["xclip", "-selection", "clipboard"], &["xsel", "--clipboard", "--input"]]
    };
    tools.iter().any(|argv| {
        let mut tool = Command::new(argv[0]);
        tool.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        let Ok(mut child) = tool.spawn() else { return false };
        let written =
            child.stdin.take().is_some_and(|mut s| std::io::Write::write_all(&mut s, text.as_bytes()).is_ok());
        written && child.wait().is_ok_and(|s| s.success())
    })
}

// ---------- drawing ----------

/// Blank columns between two table columns.
const GAP: u16 = 2;
const NAME_MIN: u16 = 16;
/// A longer name is cut with `…`, whole in the details: one fine-tune's 65 characters do not
/// widen Model for every row.
const NAME_MAX: u16 = 47;
/// Between two groups of hints in the status bar, drawn muted.
const SEP: &str = "│";
/// Every box in recommend has it, two cells wide, muted but on the cursor's: `d` opens its dropdown.
const MENU: &str = " ▾";
/// The actions on one model, in the one order every view shows them in.
const ACTIONS: [&str; 9] = [
    "enter details",
    "x launch",
    "H model's harness",
    "o open",
    "y copy name",
    "space select",
    "f fav",
    "e exclude",
    "i note",
];

/// The last group of every overlay, `esc` the last hint a narrow terminal drops.
const BACK: [&str; 2] = ["esc back", "q quit"];

/// The model actions a view offers, in `ACTIONS` order whatever order they are asked in.
fn actions(keys: &str) -> Vec<&'static str> {
    ACTIONS.into_iter().filter(|a| keys.split(' ').any(|k| a.split(' ').next() == Some(k))).collect()
}

/// Key reminders in the status bar, in groups every view keeps in the same order: moving,
/// the view's own keys, the model's actions, then the way back. Narrow terminals
/// drop them from the front, so the actions outlast the view's keys and `esc back` goes last, `q quit`
/// first, as `K` lists it (`fit_keys`).
/// `o open` and `y copy name` are `K`'s alone to show (`K_ONLY`).
/// A toggle names what pressing it does; `A a S F E R C t` are on their tabs above the frame, and
/// one cut off a terminal `width` wide is here instead; the rest of the keys are in `?`. `s` acts
/// on the column picked with `← →`.
fn hints(app: &App, width: u16) -> Vec<&'static str> {
    // A panel's search, and once it has found something the keys to go from match to match.
    let search = if app.overlay_query.is_empty() { vec!["/ search"] } else { vec!["/ search", "n N match"] };
    // On a line of `low` or `mid` in recommend, `<` writes its cap, and enter on the cap.
    let tier = app.task_sel.checked_sub(1).filter(|_| app.among.is_none() && !app.on_new_task());
    let cell = app.rec_cell();
    let cap = match tier.filter(|&c| crate::tiers::capped(TIERS[c].0)) {
        Some(_) if cell == NAME_CELL => vec![],
        Some(_) => vec!["< price cap"],
        None => vec![],
    };
    // No hint for the arrows that only move the cursor: the cursor and the scroll bars show it.
    // Recommend's search, then `P`, as recommend shows your preferred harness.
    let panel = [&search[..], &["P preferred harness"]].concat();
    let groups: Vec<Vec<&'static str>> = match app.view {
        _ if note_in_place(app) || filter_in_place(app) => vec![vec!["enter apply", "esc cancel"]],
        View::Table if app.selecting() => {
            vec![vec!["↓ ↑ G extend"], vec!["C compare"], actions("space f e"), vec!["esc cancel", "q quit"]]
        }
        View::Table => {
            let mut view = vec!["| columns", "/ filter", "s sort"];
            if app.menu(app.col) {
                view.push("d dropdown");
            }
            // On the price columns, or anywhere while it is off the default.
            let cached = data::cached() > 0.0;
            if (PRICE..ECI).contains(&app.col) || !cached {
                view.push(if cached { "% no cache" } else { app.cache_hint });
            }
            if !app.query.is_empty() || app.filtered_too() || app.task.is_some() || app.only.is_some() {
                view.push("c clear");
            }
            if app.any_marked() {
                view.push("u deselect all");
                view.push("V highlight");
            }
            if app.only == Some(FAV) {
                view.push("D unfavorite all");
            }
            // Out of `E` too while the filters exclude models, as `X` takes those back.
            if app.only == Some(EXCLUDED) || app.filters_exclude() && app.tab_has(EXCLUDED) {
                view.push("X unexclude all");
            }
            if stale(app) {
                view.push("r refresh");
            }
            // The version a click opens the GitHub page from is not shown: `K` has its key.
            if version_at(app, Rect::new(0, 0, width, 4)).is_none() {
                view.push(GITHUB);
            }
            let mut back = vec![];
            // Where esc goes back from, as in the overlays.
            if !app.query.is_empty() || app.only.is_some() || app.task.is_some() {
                back.push("esc back");
            }
            back.push("q quit");
            vec![view, actions("enter x H o y space f e i"), back]
        }
        View::Detail(_) => vec![search, actions("x H o y space f e i"), BACK.to_vec()],
        View::Issues => {
            let silence = silence(app);
            vec![[&search[..], &["r refresh"], silence.as_slice()].concat(), BACK.to_vec()]
        }
        // `?` here closes help, which `esc back` already says.
        View::Help if matches!(app.input, Input::Bind { .. }) => vec![vec!["esc cancel"]],
        View::Help => {
            // Offered on a row whose key changes. `Z` puts every key back from any row.
            let row = help_rows().nth(app.help_sel).map_or("", |r| r.0);
            let enter: &[&str] = if bindable(row).is_some() { &["enter change key"] } else { &[] };
            vec![[enter, &["Z reset keys"], &search[..]].concat(), vec!["esc back", "q quit"]]
        }
        View::Compare if app.marked_shown < 2 => vec![BACK.to_vec()],
        View::Compare => {
            vec![vec!["s sort"], search, actions("enter x H o y f e i"), BACK.to_vec()]
        }
        // On a task's name, enter ranks by it; on a tier's model, it opens the dropdown and the
        // others act on the model.
        // On the `from` line, the models it ranks.
        View::Recommend if matches!(app.input, Input::Task(_)) => vec![field_hints(&app.input).to_vec()],
        View::Recommend if matches!(app.input, Input::Cap { .. }) => vec![vec!["enter apply", "esc cancel"]],
        View::Recommend if app.among == Some(PREFERRED) => {
            vec![[&["d dropdown"], &panel[..]].concat(), BACK.to_vec()]
        }
        View::Recommend if app.among.is_some() => {
            vec![vec!["← → 0 $ which models"], [&["enter pick"], &panel[..]].concat(), BACK.to_vec()]
        }
        View::Recommend if app.on_new_task() => {
            vec![[&["enter new task"], &panel[..]].concat(), BACK.to_vec()]
        }
        View::Recommend if app.current().is_none() => {
            // A tier with no model has its cap for enter, or the dropdown that gives it one.
            let enter = match (app.task_sel, app.custom_at()) {
                (1.., _) if cell == NAME_CELL => vec!["enter price cap", "d dropdown"],
                (1.., _) => vec!["enter choose model", "d dropdown"],
                (_, Some(_)) if cell == MODEL_CELL => vec!["enter edit", "d dropdown", "D delete"],
                (_, Some(t)) => {
                    let enter =
                        if app.store.task_bench(t).is_some() { "enter cheapest pick" } else { "enter your model" };
                    vec![enter, "d dropdown", "T edit", "D delete"]
                }
                _ if app.name_menu(app.task_cur).is_some() => vec!["enter best per price", "d dropdown"],
                _ => vec!["enter best per price"],
            };
            vec![[enter, panel].concat(), cap, BACK.to_vec()]
        }
        // Enter changes what the cursor is on: a tier's cap, its model or its harness.
        View::Recommend => {
            let view = [&["d dropdown"], &panel[..]].concat();
            let model = match cell {
                NAME_CELL => [vec!["enter price cap"], actions("x H o y space f e i")].concat(),
                HARNESS_CELL => [vec!["enter model's harness"], actions("x o y space f e i")].concat(),
                _ => [vec!["enter choose model"], actions("x H o y space f e i")].concat(),
            };
            vec![view, model, cap, BACK.to_vec()]
        }
    };
    let mut groups: Vec<_> = groups.into_iter().filter(|g| !g.is_empty()).collect();
    // The tabs that do not fit above the frame, ahead of the way back, which a narrow terminal
    // drops last. Over help and the issues only the panels', whose keys work there.
    if written_in_place(app) || matches!(app.input, Input::Bind { .. }) {
        return groups.join(&SEP);
    }
    let (mut cut, last) = (vec![], groups.len() - 1);
    for (i, (&(_, _, hint), end)) in TABS.iter().zip(tab_ends(app)).enumerate() {
        // Cut where its name is: one whose name shows whole is on the row, and not here too.
        if end > usize::from(width)
            && (!matches!(app.view, View::Help | View::Issues) || i >= RECOMMEND)
            && app.tab_has(i)
            && !app.tab_on(i)
            && !groups.iter().any(|g| g.contains(&hint))
        {
            cut.push(hint);
        }
    }
    if !cut.is_empty() {
        groups.insert(last, cut);
    }
    // Ahead of the way back, which a narrow bar keeps the longest.
    if app.view != View::Help {
        groups.last_mut().unwrap().insert(0, "? help");
    }
    groups.join(&SEP)
}

/// A hint's keys and what they do, which keeps its leading space: the keys are the leading
/// words of one character, or `enter`, `esc` or `space`.
fn split_hint(hint: &str) -> (&str, &str) {
    let mut end = 0;
    for word in hint.split(' ') {
        if word.chars().count() != 1 && !["enter", "esc", "space", "tab", "ctrl+c"].contains(&word) {
            break;
        }
        end += word.len() + 1;
    }
    hint.split_at(end.saturating_sub(1).min(hint.len()))
}

/// The hint of the key that silences the issues `!` lists, or brings them back. None with no issue.
fn silence(app: &App) -> Option<&'static str> {
    app.data.warning.as_ref().map(|_| if app.loud() { "z silence" } else { "z unsilence" })
}

/// A line of keys in a box, `hint`'s parts between ` · `: muted, with each
/// part's keys in the keys' colour, as the status bar has them.
fn key_line(hint: &str, bound: &BTreeMap<char, char>) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, part) in hint.split(" · ").enumerate() {
        let text = part.trim_start();
        let (key, what) = split_hint(text);
        spans.push(Span::raw(format!("{}{}", if i == 0 { "" } else { " · " }, &part[..part.len() - text.len()])));
        spans.push(Span::styled(bound_keys(key, bound), fg(KEY).add_modifier(BOLD)));
        spans.push(Span::raw(what.to_string()));
    }
    Line::from(spans).style(fg(MUTED))
}

/// The key a click on a hint presses: a hint with a single key has one, and so one whose first
/// key is named, as `space enter toggle` and `esc t close`, whose keys do the same.
fn hint_key(hint: &str) -> Option<KeyCode> {
    let k = split_hint(hint).0;
    match k.split(' ').next()? {
        "enter" => Some(KeyCode::Enter),
        "esc" => Some(KeyCode::Esc),
        "space" => Some(KeyCode::Char(' ')),
        "tab" => Some(KeyCode::Tab),
        _ => {
            let mut chars = k.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(KeyCode::Char(c)),
                _ => None,
            }
        }
    }
}

/// The hint of `K`, which lists every key of the status bar.
const ALL_KEYS: &str = "K all keys";

/// The hint a bar too narrow for every key cuts first, wherever it is: not worth the room,
/// as `K`'s list has it.
const CUT_FIRST: [&str; 1] = ["q quit"];

/// The hints of what is seldom done, which no bar shows where `K` lists them.
const K_ONLY: [&str; 3] = ["o open", "y copy name", GITHUB];
/// The hint of `O`, where the version a click opens the page from has no room to show.
const GITHUB: &str = "O github";

/// What of `keys` fits `room` cells: whole keys dropped from the front, the way back the last to
/// go. With `all`, where `K` lists them (`App::lists_keys`), `CUT_FIRST` go first and any cut off
/// leave `K all keys` after the rest, the last of all to go, where it fits. However narrow, the
/// last key stays, which may not fit.
fn fit_keys(keys: &[&str], room: usize, all: bool) -> Vec<String> {
    let width = |k: &[&str]| Span::raw(k.join("  ")).width();
    // `K_ONLY` leave `K all keys` after the rest, as keys cut off do.
    let shown: Vec<&str> =
        if all { keys.iter().copied().filter(|k| !K_ONLY.contains(k)).collect() } else { keys.to_vec() };
    let whole = [&shown[..], if shown.len() < keys.len() { &[ALL_KEYS] } else { &[] }].concat();
    if width(&whole) <= room {
        return whole.into_iter().map(String::from).collect();
    }
    let kept: Vec<&str> = shown.into_iter().filter(|k| !all || !CUT_FIRST.contains(k)).collect();
    let keys = kept.strip_suffix(&[SEP]).unwrap_or(&kept);
    let tail: &[&str] = if all && width(&[ALL_KEYS]) <= room { &[ALL_KEYS] } else { &[] };
    let from = (0..keys.len())
        .find(|&i| keys[i] != SEP && width(&[&keys[i..], tail].concat()) <= room)
        .unwrap_or(keys.len().saturating_sub(usize::from(tail.is_empty())));
    [&keys[from..], tail].concat().into_iter().map(String::from).collect()
}

/// The hints that fit a status bar `width` wide and the column the first starts at.
fn hint_layout(app: &App, parts: &[Line], width: u16) -> (Vec<String>, u16) {
    // The pill and a space, or a space alone, then each part and its " · ".
    let left = usize::from(bar_start(app)) + parts.iter().map(|p| p.width() + 3).sum::<usize>();
    let hints = fit_keys(&hints(app, width), usize::from(width).saturating_sub(left + 1), app.lists_keys());
    let w = Span::raw(hints.join("  ")).width() as u16;
    (hints, width.saturating_sub(w))
}

/// Whether the status bar is a prompt's, or says `said` under a list or a question, and has no
/// hints.
fn in_prompt(app: &App) -> bool {
    prompt(app).is_some() || saying(app)
}

/// Every key the status bar has, as `K` lists them: a prompt's or a list's, else the hints.
fn bar_hints(app: &App, width: u16) -> Vec<String> {
    match prompt_hint(app) {
        Some(hint) if in_prompt(app) => hint.split("  ").map(String::from).collect(),
        _ => hints(app, width).into_iter().filter(|&h| h != SEP).map(String::from).collect(),
    }
}

/// The status bar's keys, as `status` lays them out: each with the column it starts at.
fn bar_layout(app: &App, width: u16) -> Vec<(u16, String)> {
    let (hints, mut x) = if in_prompt(app) {
        // After the prompt's text, which starts after the pill and a space.
        let Some((hint, x)) = bar_keys(app, bar_start(app), width) else { return vec![] };
        (hint.split("  ").map(String::from).collect(), x)
    } else if app.input == Input::None || written_in_place(app) {
        hint_layout(app, &parts(app), width)
    } else {
        return vec![];
    };
    let at = |h: String| {
        let start = x;
        x += Span::raw(&h).width() as u16 + 2;
        (h != SEP).then_some((start, h))
    };
    hints.into_iter().filter_map(at).collect()
}

/// A click on the status bar at column `x` presses the key of the hint under it, as in tuiman.
fn hint_at(app: &App, width: u16, x: u16) -> Option<Mouse> {
    let mut keys = bar_layout(app, width).into_iter();
    let (_, hint) = keys.find(|(start, h)| (*start..start + Span::raw(h).width() as u16).contains(&x))?;
    hint_key(&hint).map(Mouse::Key)
}

/// Where the status bar has the key that confirms the question asked, `hint` in its default key:
/// where the hint that asked it was (`App::asked_at`), else at the right end. Its start and width.
fn asked_spot(app: &App, width: u16, hint: &str) -> (u16, u16) {
    let w = Span::raw(hint).width() as u16;
    (app.asked_at.filter(|&x| x + w <= width).unwrap_or(width.saturating_sub(w)), w)
}

/// Data past the cache's 24h with no refresh under way: the status bar says how old, and
/// hints `r`. Only the age counts: a stale format or benchmark list refreshes at start.
fn stale(app: &App) -> bool {
    !app.refreshing && app.data.age() > data::MAX_AGE
}

/// The theme in effect: the one under the cursor in the theme panel, else the saved one.
fn palette(app: &App) -> Option<&'static Palette> {
    THEMES[crate::view::theme(app.theme_preview().unwrap_or(&app.store.theme))].1.as_ref()
}

// The terminal's own palette, so the colours are whatever the rice set. Text stays the default foreground.
const ACCENT: Color = Color::Magenta;
const KEY: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
const GOOD: Color = Color::Green;
const BAD: Color = Color::Red;
/// A marked row's fill and its ✓, the ✓ of a ticked entry in a list and the count in the
/// status bar. Light blue, and nothing else is drawn in it, so a palette's slot 12 is free to
/// be whatever parts from the muted ☐ (`the_mark_parts_from_an_empty_box`) and parts its fill
/// from the cursor's (`roles_are_told_apart`).
const MARK: Color = Color::LightBlue;
/// A favorite's ★ with no task at hand: gold, as stars are in mail clients and on GitHub.
const STAR: Color = Color::Yellow;
/// One colour per task in `TASKS` order: the ★ of its favorite and its name in recommend. Off the mark colour (light blue), the key hints' cyan, the worst
/// value's red and yellow for a match; 16 colours leave no room to also skip the best's green, but no two are a pair.
const TASK: [Color; 4] = [Color::LightCyan, Color::Green, Color::Blue, Color::LightMagenta];
/// The colours of the tasks of your own: none is a built-in task's, nor the gold of a ★ with no
/// task at hand, nor the red of the ✗ and the worst value, so its ★ and name say which.
const OWN: [Color; 3] = [Color::Magenta, Color::LightGreen, Color::Cyan];
/// What a search matched, as the filters after the tab that is on.
const MATCH: Color = Color::Yellow;
/// Developers' and harnesses' colours in the terminal's own theme: one per Via colour (`dev_color`).
const DEVS: [Color; 7] =
    [Color::Blue, Color::Yellow, Color::Cyan, Color::Magenta, Color::Green, Color::LightMagenta, Color::LightGreen];
/// Price levels (`tiers::LEVELS`) from free to the most expensive.
const LEVEL: [Color; 6] = [Color::Green, Color::Green, Color::Cyan, Color::Yellow, Color::Red, Color::Magenta];
const BOLD: Modifier = Modifier::BOLD;
/// The name of a tab that is on: bold in the text colour, its frame telling it from the others.
const TAB_ON: Style = Style::new().add_modifier(BOLD);
/// What follows the name of tab `i`: on mine `+N`, the selected models out of reach it shows too.
fn tab_plus(app: &App, i: usize) -> String {
    if i == MINE && app.marked_out > 0 { format!(" +{}", app.marked_out) } else { String::new() }
}

/// The cells tab `i` takes: its left edge, then its key and its name with a space around each,
/// the key first, as in the status bar's hints.
fn tab_width(app: &App, i: usize) -> usize {
    TABS[i].0.chars().count() + tab_plus(app, i).len() + 5
}

/// Where each tab ends, in cells from the screen's left edge, the first starting one cell in:
/// for the clicks and for the hints of the tabs cut off, which `tabs` draws `tab_width` apart.
fn tab_ends(app: &App) -> impl Iterator<Item = usize> {
    (0..TABS.len()).scan(1, |end, i| {
        *end += tab_width(app, i);
        Some(*end)
    })
}

/// The tabs on the two lines above `frame`, as a browser's: one that is on is inside a frame of
/// its own, whose sides run down into `frame`'s top line, open under it; a thin line parts
/// two that are off. A panel's, the panel a box of
/// its own over `frame`, stands on the line, closed. One with nothing to show is muted. The
/// sort, `sort_w` cells at the border's right end, stays. Returns the cells of the frame's top
/// border under the tab that is on, cut to the frame.
fn tabs(buf: &mut Buffer, frame: Rect, sort_w: u16, app: &App) -> (u16, u16) {
    // Not over the frame's right corner, nor past it; nor, on its border, over the sort.
    let put = |buf: &mut Buffer, x: u16, y: u16, text: &str, style: Style| {
        let end = frame.right().saturating_sub(1 + if y == frame.y { sort_w } else { 0 });
        put(buf, x, y, text, usize::from(end.saturating_sub(x)), style);
    };
    let panel = (RECOMMEND..TABS.len()).any(|i| app.tab_on(i));
    let (y, mut x, mut before, mut span) = (frame.y - 1, frame.x + 1, false, None::<(u16, u16)>);
    for i in 0..=TABS.len() {
        // A panel's cut off has no frame, which would be drawn in part, a corner alone at 80
        // columns: the panel's title says it is on.
        let whole = |i| i < RECOMMEND || x + tab_width(app, i) as u16 + 1 < frame.right();
        let on = i < TABS.len() && whole(i) && app.tab_on(i);
        let (top, side, down) = match (before, on) {
            // Between two that are off, the thin line a browser has there.
            (false, false) if i > 0 && i < TABS.len() => (" ", "│", "─"),
            (false, false) => (" ", " ", "─"),
            (false | true, _) if panel => (if on { "╭" } else { "╮" }, "│", "┴"),
            (false, true) => ("╭", "│", "╯"),
            (true, _) => ("╮", "│", "╰"),
        };
        put(buf, x, y - 1, top, fg(MUTED));
        put(buf, x, y, side, fg(MUTED));
        // Away from a tab that is on the frame's border is left as it is, the sort on it too.
        if before || on {
            put(buf, x, y + 1, down, fg(MUTED));
        }
        let Some(&(name, key, _)) = TABS.get(i) else { break };
        let (style, key_style) = match (app.tab_on(i), app.tab_has(i)) {
            (true, _) => (TAB_ON, fg(KEY).add_modifier(BOLD)),
            (_, true) => (Style::new(), fg(KEY).add_modifier(BOLD)),
            _ => (fg(MUTED), fg(MUTED)),
        };
        // The `+N` in the colour of the ✓ its models have.
        let (plus, len) = (tab_plus(app, i), name.chars().count() as u16);
        let k = app.key_of(key).to_string();
        let at = x + 3 + k.chars().count() as u16;
        put(buf, x + 1, y, &format!(" {k} "), key_style);
        put(buf, at, y, name, style);
        put(buf, at + len, y, &format!("{plus} "), fg(MARK).add_modifier(BOLD));
        let w = tab_width(app, i) as u16;
        if on {
            put(buf, x + 1, y - 1, &"─".repeat(usize::from(w - 1)), fg(MUTED));
            if !panel {
                put(buf, x + 1, y + 1, &" ".repeat(usize::from(w - 1)), Style::new());
            }
            span = Some((x - frame.x, x + w + 1 - frame.x));
        }
        (x, before) = (x + w, on);
    }
    span.map_or((0, 0), |(lo, hi)| (lo.min(frame.width), hi.min(frame.width)))
}

/// The cursor's fill, on a row, a column of compare or a name in recommend: between the borders
/// of a frame or a box (`cursor_ends`), or between two bars of the accent off one (`cursor`). Drawn as the accent, which tells it
/// from a marked row's, and painted as a faint grey (`fill`): a hue on a row says something of
/// it, as a marked row's blue does, and the accent's is a developer's and a price level's too.
const CURSOR: Color = ACCENT;
const FILL: Style = Style::new().bg(CURSOR);
/// The cursor's column in the table and compare, a fainter grey than its row (`COLUMN_WASH`),
/// and bold where there is no faint fill to have.
const COLUMN: Color = Color::LightMagenta;
/// The bars at the cursor's two ends.
const EDGE: Style = Style::new().fg(ACCENT).bg(CURSOR).add_modifier(BOLD);
/// The cursor's cell in a scroll bar's thumb, and an arrow with more its way: the text's colour,
/// which the grey track is not. No hue, the accent being the cursor's and the headers'.
const AT: Style = Style::new().fg(Color::Reset).add_modifier(BOLD);
/// A scroll bar's thumb, on the border that is its track.
const THUMB: Style = Style::new().fg(Color::Reset);
/// The share of the mark colour in a marked row's fill with the terminal's own colours, in
/// percent, the rest being its background: faint, as the row's colours are read on it. A theme
/// has its own (`Palette::wash`).
/// ponytail: text on it reads at 2.2:1 or better, not the 3:1 it has on the background; past
/// that the palettes need retuning (`every_theme_reads_on_its_own_background`).
const WASH: u32 = 12;
/// And of the text colour in the cursor's: the most that every theme reads on and tells from a
/// marked row's fill (`roles_are_told_apart`), about what an editor's cursor line has.
const CURSOR_WASH: u32 = 8;
/// And in the cursor's column: less than the row's, so the row stands out where they cross,
/// and as much as tells it from the background in every theme (`the_column_reads`).
const COLUMN_WASH: u32 = 6;
/// And of a pill's colour in its fill behind a box, faded as the text around it.
const PILL_FADE: u32 = 50;
/// The mark colour in that fill with the terminal's own colours, which do not tell their slot 12.
/// ponytail: one blue for a dark and a light terminal; ask for slot 12 (OSC 4) to follow the rice.
const TERM_MARK: u32 = 0x5c9cff;

/// Swap the terminal colours for the theme's after drawing, so the drawing code keeps naming
/// terminal colours: the 16, default text, and a developer's placeholder (see `dev_color`).
/// Backgrounds with no colour get the theme's; with the terminal's own colours they stay transparent.
/// `term_bg` is the terminal's background and `slots` its 16, if it told (`terminal_colors`).
fn recolor(buf: &mut Buffer, palette: Option<&Palette>, term_bg: Option<u32>, slots: Option<&[u32; 16]>) {
    let bg = palette.map(|p| Color::from_u32(p.bg));
    for cell in &mut buf.content {
        // A scroll bar's cell says what a click on it does in an underline's colour (`click`),
        // which is not for the terminal.
        cell.underline_color = Color::Reset;
        // A pill behind a box (`Modifier::DIM`) fades as the rest does, which faint does to no
        // background: its fill half mixed into the background, else, with no colours to mix,
        // its colour as text.
        if cell.fg == Color::Black && cell.bg != Color::Reset && cell.modifier.contains(Modifier::DIM) {
            let fill = match (palette, term_bg, slots) {
                (Some(p), ..) => Some((contrasting(cell.bg, p), p.bg, Color::from_u32(p.bg))),
                (None, Some(b), Some(s)) => {
                    ansi(resolve(cell.bg, None)).map(|i| (Color::from_u32(s[i]), b, Color::Black))
                }
                _ => None,
            };
            if let Some((c, bg, text)) = fill {
                (cell.fg, cell.bg) = (text, wash(c, bg, PILL_FADE));
                continue;
            }
            // A selected row's solid fill (`solid`) is black on the mark too, and stays.
            if term_bg.is_some() || cell.bg != MARK {
                (cell.fg, cell.bg) = (cell.bg, Color::Reset);
            }
        }
        // Nor a faint column: its cells are bold there, but for the rule under its header.
        if palette.is_none() && term_bg.is_none() && cell.bg == COLUMN {
            cell.bg = Color::Reset;
            if !matches!(cell.symbol(), "─" | "┼") {
                cell.modifier.insert(BOLD);
            }
        }
        // The terminal's own colours with its background unknown have no faint fill: the cursor
        // is a reverse-video bar there, its two ends part of it and colours off it so it reads
        // as one. A pill in the accent keeps its fill.
        if palette.is_none() && term_bg.is_none() && cell.bg == CURSOR && cell.fg != Color::Black {
            if matches!(cell.symbol(), "▌" | "▐") {
                cell.set_symbol(" ");
            }
            (cell.fg, cell.bg) = (Color::Reset, Color::Reset);
            cell.modifier.insert(Modifier::REVERSED);
            continue;
        }
        // A pill is the only black text (see `pill`), and the dim half of a palette is too close
        // to its own background to read on: give it the theme's background as its text and the
        // half of its fill colour that stands furthest from it, which is dark in a light theme.
        if let (Color::Black, Some(p)) = (cell.fg, palette) {
            cell.fg = Color::from_u32(p.bg);
            cell.bg = contrasting(cell.bg, p);
            continue;
        }
        cell.fg = match (cell.fg, palette) {
            (Color::Reset, Some(p)) => Color::from_u32(p.text),
            (c, p) => resolve(c, p),
        };
        // Any other text on a colour is a marked row's or the cursor's: the fill is faint, so the
        // text reads on it. The terminal's own colours have a faint one only when its background
        // is known.
        cell.bg = match (cell.bg, palette, term_bg) {
            (Color::Reset, ..) => bg.unwrap_or(Color::Reset),
            (c, Some(p), _) => fill(c, p),
            // The terminal does not tell its text colour: white on a dark background, else black.
            (c, None, Some(b)) if cell.fg != Color::Black => match grey(c) {
                Some(share) => wash(Color::from_u32(if lum(b) < 128.0 { 0xffffff } else { 0 }), b, share),
                None => wash(Color::from_u32(TERM_MARK), b, WASH),
            },
            // A pill in a harness's colour (`chip`) is in the one its name has off it.
            (c, None, _) => resolve(c, None),
        };
    }
}

/// The brighter or the dimmer half of a drawn colour, whichever is furthest from the theme's
/// background in perceived brightness, so a solid fill reads in a dark and a light theme alike.
fn contrasting(c: Color, p: &Palette) -> Color {
    let Some(i) = ansi(c) else { return resolve(c, Some(p)) };
    let (dim, bright) = (p.ansi[i % 8], p.ansi[i % 8 + 8]);
    Color::from_u32(if (lum(dim) - lum(p.bg)).abs() > (lum(bright) - lum(p.bg)).abs() { dim } else { bright })
}

/// Perceived brightness, 0 to 255.
fn lum(c: u32) -> f64 {
    0.2126 * f64::from((c >> 16) & 255) + 0.7152 * f64::from((c >> 8) & 255) + 0.0722 * f64::from(c & 255)
}

/// A fill in a theme: a marked row's is the mark colour, the cursor's the text colour, each
/// faint on the background.
fn fill(c: Color, p: &Palette) -> Color {
    match grey(c) {
        Some(share) => wash(Color::from_u32(p.text), p.bg, share),
        None => wash(resolve(c, Some(p)), p.bg, p.wash),
    }
}

/// The share of the text colour in the cursor's fills, which are grey: its row's and its column's.
fn grey(c: Color) -> Option<u32> {
    match c {
        CURSOR => Some(CURSOR_WASH),
        COLUMN => Some(COLUMN_WASH),
        _ => None,
    }
}

/// The background `bg` with `share` percent of `c` in it.
fn wash(c: Color, bg: u32, share: u32) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    let [_, x, y, z] = bg.to_be_bytes();
    let mix = |c: u8, bg: u8| ((u32::from(c) * share + u32::from(bg) * (100 - share)) / 100) as u8;
    Color::Rgb(mix(r, x), mix(g, y), mix(b, z))
}

/// A drawn colour in the theme's palette, or the terminal's own.
fn resolve(c: Color, palette: Option<&Palette>) -> Color {
    match (c, palette) {
        (Color::Indexed(k), Some(p)) => Color::from_u32(p.accents[k as usize % p.accents.len()]),
        (Color::Indexed(k), None) => DEVS[k as usize % DEVS.len()],
        (c, Some(p)) => ansi(c).map_or(c, |i| Color::from_u32(p.ansi[i])),
        (c, None) => c,
    }
}

/// The ANSI slot a named terminal colour sits in, for a palette lookup.
fn ansi(c: Color) -> Option<usize> {
    Some(match c {
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
        _ => return None,
    })
}

const fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

/// `Buffer::set_stringn`, a few times quicker for printable ASCII and a glyph of one cell, most of
/// what is drawn: each char is one cell, with no graphemes to find.
fn put(buf: &mut Buffer, x: u16, y: u16, s: impl AsRef<str>, max: usize, style: impl Into<Style>) -> (u16, u16) {
    let (s, style) = (s.as_ref(), style.into());
    let room = usize::from(buf.area.right().saturating_sub(x)).min(max);
    if !plain(s) {
        // A glyph of one cell, as a mark or a `│` is.
        let mut chars = s.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && !c.is_control()
            && s.cell_width() == 1
        {
            if room == 0 {
                return (x, y);
            }
            buf[(x, y)].set_symbol(s).set_style(style);
            return (x + 1, y);
        }
        return buf.set_stringn(x, y, s, max, style);
    }
    let n = room.min(s.len());
    if n > 0 {
        let i = buf.index_of(x, y);
        for (c, b) in buf.content[i..i + n].iter_mut().zip(s.bytes()) {
            c.set_char(char::from(b)).set_style(style);
        }
    }
    (x + n as u16, y)
}

/// Each cell of `r` in `buf`, a row at a time: several times quicker than cell by cell, as
/// `Buffer::set_style` and `Clear` go.
fn cells(buf: &mut Buffer, r: Rect, mut f: impl FnMut(&mut Cell)) {
    let r = r.intersection(buf.area);
    if r.is_empty() {
        return;
    }
    for y in r.top()..r.bottom() {
        let i = buf.index_of(r.x, y);
        buf.content[i..i + usize::from(r.width)].iter_mut().for_each(&mut f);
    }
}

/// `r` emptied for a box drawn over it, and a glyph of two cells its left edge cuts blanked: a
/// frame never sends the cell after such a glyph, so the terminal would show the glyph's right
/// half where the box's left border is.
fn clear(buf: &mut Buffer, r: Rect) {
    cells(buf, r, Cell::reset);
    let r = r.intersection(buf.area);
    if r.x > buf.area.x {
        for y in r.top()..r.bottom() {
            let c = &mut buf[(r.x - 1, y)];
            if c.cell_width() > 1 {
                c.set_symbol(" ");
            }
        }
    }
}

/// `Buffer::set_style`, quicker (`cells`).
fn restyle(buf: &mut Buffer, r: Rect, style: impl Into<Style>) {
    let style = style.into();
    cells(buf, r, |c| {
        c.set_style(style);
    });
}

/// `s` right-aligned in `w` cells from `x`, as `put` draws `format!("{s:>w$}")`, with no string
/// made for it.
fn put_right(buf: &mut Buffer, x: u16, y: u16, s: &str, w: u16, style: Style) {
    let pad = w.saturating_sub(s.chars().count() as u16);
    cells(buf, Rect::new(x, y, pad, 1), |c| {
        c.set_char(' ').set_style(style);
    });
    put(buf, x + pad, y, s, usize::from(w - pad), style);
}

/// Printable ASCII, which `put` and `put_line` draw a char to a cell.
fn plain(s: &str) -> bool {
    s.bytes().all(|b| (b' '..=b'~').contains(&b))
}

/// `line` in the row `area` as `Line::render` draws it, its plain spans the quick way (`put`).
fn put_line(buf: &mut Buffer, line: &Line, area: Rect) {
    let at = area.intersection(buf.area);
    let width = line.width();
    // Cut short, it is cut as ratatui cuts it, and ends in a `…`, as the frame's description.
    if at.is_empty() || width == 0 || width > usize::from(at.width) {
        line.render(area, buf);
        if !at.is_empty() && width > usize::from(at.width) {
            // Not on the right half of a glyph of two cells.
            // The cell after it is blanked, as no frame sends the one after such a glyph.
            let wide = at.width > 1 && buf[(at.right() - 2, at.y)].cell_width() > 1;
            buf[(at.right() - 1, at.y)].set_symbol(" ");
            buf[(at.right() - 1 - u16::from(wide), at.y)].set_symbol("…").set_style(fg(MUTED));
        }
        return;
    }
    let at = Rect { height: 1, ..at };
    restyle(buf, at, line.style);
    let mut x = at.x
        + match line.alignment {
            Some(Alignment::Center) => (at.width - width as u16) / 2,
            Some(Alignment::Right) => at.width - width as u16,
            _ => 0,
        };
    for span in &line.spans {
        let w = span.width() as u16;
        if plain(&span.content) {
            put(buf, x, at.y, &span.content, w.into(), span.style);
        } else {
            span.render(Rect { x, width: at.right() - x, ..at }, buf);
        }
        x += w;
    }
}

/// A developer's or harness's colour, as a placeholder `recolor` resolves to one of the theme's
/// accents: a Via name's place in `data::vias`, so no two share one, else the name's byte sum mod
/// 210, which keeps it mod 7, 10 and 14 (`DEVS`, `Palette::accents`). omp, a fork of pi, has
/// pi's, and llama-cli ollama's, your machine's: an eighth colour is more than the terminal's own
/// seven or gameboy's.
fn dev_color(dev: &str) -> Color {
    let dev = match dev {
        "omp" => "pi",
        crate::data::LLAMA => crate::data::OLLAMA,
        d => d,
    };
    let k = crate::data::vias().filter(|v| !matches!(*v, "omp" | crate::data::LLAMA)).position(|v| v == dev);
    Color::Indexed(k.unwrap_or_else(|| dev.bytes().map(usize::from).sum::<usize>() % 210) as u8)
}

/// A task's colour, or its tier's (`coding:low`), which is the task's; a task of your own has
/// one of `OWN`, picked by its name.
// ponytail: by name, so two of your own tasks can land on one colour; colour by place in
// `Store::custom_tasks` if that shows.
fn task_color(task: &str) -> Color {
    let task = task.split(':').next().unwrap_or(task);
    let own = || OWN[task.bytes().map(usize::from).sum::<usize>() % OWN.len()];
    TASKS.iter().position(|t| t.name == task).map_or_else(own, |i| TASK[i])
}

fn draw(app: &mut App, f: &mut Frame) {
    let area = f.area();
    if area.height < 4 || area.width < 4 {
        return;
    }
    // The cell of a note written in it in the table, and its text cursor.
    let note_at;
    // And of the search or a bound written on the line after the tab that is on, and its cells.
    let mut filter_at = None;
    // And of a dropdown's search on its box, and of a choice list's.
    let (mut menu_cursor, mut list_cursor) = (None, None);
    // The tabs have the first two lines, the frame the rest down to the status bar.
    let body = Rect { y: area.y + 2, height: area.height - 3, ..area };
    let bar = Rect { y: area.bottom() - 1, height: 1, ..area };
    {
        // The refresh state is always in view: under way, failed, or how old the data is.
        let age = format!("{} ", data_age(&app.data));
        // The ↗ in the keys' colour says a click opens the page.
        let version = match version(app).strip_suffix(LINK) {
            Some(v) => Line::from(vec![Span::styled(v.to_string(), fg(MUTED)), Span::styled(LINK, fg(KEY))]),
            None => Line::from(version(app)).style(fg(Color::Yellow)),
        };
        // On the tabs' line where they leave it room, else on the bottom border.
        let at = version_at(app, area);
        let below = at.as_ref().is_some_and(|(y, _)| *y != area.y + 1);
        // Where the count and what it waits for would run over the version, the count goes alone.
        // The columns' bar keeps its two arrows and a thumb left of it, so a narrow terminal
        // cuts what is said here, not the bar.
        let room = usize::from(body.width).saturating_sub(7 + if below { version.width() } else { 0 });
        let refreshing = |p: &str| format!("⟳ refreshing {p}{}", if p.is_empty() { "" } else { " " });
        let (state, color) = match (app.refreshing, app.refresh_failed, stale(app)) {
            (true, ..) if refreshing(&app.progress).chars().count() > room => {
                (refreshing(app.progress.split(',').next().unwrap_or_default()), Color::Yellow)
            }
            (true, ..) => (refreshing(&app.progress), Color::Yellow),
            (_, true, _) => (format!("refresh failed · {age}"), BAD),
            // Until a refresh without any: `!` lists them. Short, as the columns' bar has the rest.
            (_, _, old) if app.loud() => {
                // Without the key where naming it would run over the version.
                let named = format!("⚠ {} issues · {age}", app.key_of('!'));
                let short = [named, format!("⚠ issues · {age}"), "⚠ issues".into()];
                let said = short.into_iter().find(|s| s.chars().count() <= room).unwrap_or("⚠".into());
                (said, if old { BAD } else { Color::Yellow })
            }
            (_, _, true) => (age, BAD),
            _ => (age, MUTED),
        };
        // Last on the bottom row, against the screen's edge: no corner follows it, nor a space.
        let state = truncate(state.trim_end(), room);
        let end = body.right();
        app.issues_at =
            state.starts_with('⚠').then(|| end.saturating_sub(Line::from(state.as_str()).width() as u16)..end);
        // The sort is on its column's header. The border says it only where the header cannot: a
        // column scrolled out of view, and Via by the download's size alone, whose order is not
        // the column's text.
        let cols = layout(body.width.saturating_sub(2), app);
        let arrow = if app.descending { "↓" } else { "↑" };
        let sort = match (app.by_size(), cols.shows(app.sort_col)) {
            (true, _) => format!(" {arrow} by {} size ", app.col_name(app.sort_col)),
            (_, false) => format!(" {arrow} by {} ", app.col_name(app.sort_col)),
            _ => String::new(),
        };
        let sort_w = sort.chars().count();
        // The key that lists the issues is in the keys' colour, before its word, as a hint's.
        let lead = format!("⚠ {} ", app.key_of('!'));
        let notice = match state.strip_prefix(&lead) {
            Some(rest) => Line::from(vec![
                Span::styled(" ⚠ ", fg(color)),
                Span::styled(app.key_of('!').to_string(), fg(KEY).add_modifier(BOLD)),
                Span::styled(format!(" {rest}"), fg(color)),
            ]),
            None => Line::from(format!(" {state}")).style(fg(color)),
        };
        // The table's header is in a box, closed at its ends: the line along its top, which parts
        // it from the tabs, and the rule under it. The rows have no sides, and under them a line
        // for what is written there, or with columns out of view their bar alone, which is one.
        let under = if cols.bar.0.1 < cols.bar.0.2 { " " } else { "─" };
        // On a screen with no line for the header the box has no corners to turn down into it.
        let (left, right) = if body.height > 2 { ("╭", "╮") } else { ("─", "─") };
        let top = ratatui::symbols::border::Set {
            top_left: left,
            top_right: right,
            horizontal_top: "─",
            bottom_left: under,
            bottom_right: under,
            horizontal_bottom: under,
            ..ratatui::symbols::border::EMPTY
        };
        let mut frame = Block::bordered()
            .border_set(top)
            .border_style(fg(MUTED))
            .title_top(Line::from(sort).style(fg(MUTED)).right_aligned());
        if below {
            frame = frame.title_bottom(version.clone());
        }
        let mut inner = frame.inner(body);
        let head = head(app);
        let buf = f.buffer_mut();
        frame.render(body, buf);
        let w = (notice.width() as u16).min(body.width);
        buf.set_line(body.right() - w, body.bottom() - 1, &notice, w);
        if let Some((y, x)) = at.filter(|_| !below) {
            buf.set_line(x.start, y, &version, x.len() as u16);
        }
        let (lo, hi) = tabs(buf, body, sort_w as u16, app);
        let (lo, hi) = (usize::from(lo), usize::from(hi));
        let width = body.width as usize;
        // The filters, in yellow as a picked dropdown's ▾, each with a × a click drops it with,
        // right after the tab that is on, so a switch from mine to all shows they still narrow
        // it. While the table is in view, as a panel's box covers the line, and under the theme's
        // list, whose tab is on, after the table's tab as ever. The search or a bound
        // being typed is written there, first so it shows however many follow, scrolling
        // sideways as a note in its cell does. Whole filters only: those with no room there go
        // on lines of their own under it, in the header's box above the header, as recommend's
        // `from` line wraps them, leaving the table a row. The status bar says those that still
        // have no room, and the one typed with no room for it.
        let (typed, said) = filters(app);
        let tab = app.table_tab();
        let after = if app.tab_on(tab) { hi } else { tab_ends(app).nth(tab).map_or(0, |e| e + 1) };
        // Under the theme list they stop a line short of its tab, whose sides run into the line.
        let end = width.saturating_sub(sort_w + 2);
        let (start, end) = (after.max(1) + 1, if lo > after { end.min(lo - 1) } else { end });
        let mut cut = None;
        let cells = |s: &str| Span::raw(s).width();
        let mut unfilter = vec![];
        if app.view == View::Table {
            let (mut spans, mut x) = (vec![Span::raw(" ")], start + 1);
            if let Some((label, text, cur, unit)) = typed.filter(|t| end > start + cells(&t.0) + t.3.len() + 3) {
                let (shown, at) = in_view(cells(&label) + unit.len(), text, cur, end - start - 2);
                let tag = format!("{label}{shown}{unit}");
                let cursor = (body.x + (x + cells(&label) + at) as u16, body.y);
                filter_at = Some((cursor, Rect::new(body.x + start as u16, body.y, cells(&tag) as u16 + 2, 1)));
                x += cells(&tag);
                spans.push(Span::styled(tag, fg(MATCH)));
            }
            // Each line's spans and where they end, the frame's first. As many under it as leave
            // the table a row.
            let room = usize::from((body.height.saturating_sub(2)).saturating_sub(head + 1));
            let (mut done, mut first, mut end): (Vec<(Vec<Span>, usize)>, _, _) = (vec![], start + 1, end);
            'said: for said in said {
                // Each part with its ` ×`, a space between two.
                let wide = said.iter().map(|(s, _)| cells(s) + 3).sum::<usize>() - 1;
                // Where it starts, to take it off the lines whole where they run out on it.
                let back = (done.len(), spans.len(), x, unfilter.len());
                for (j, (mut s, f)) in said.into_iter().enumerate() {
                    // Two spaces between two filters, one between the parts of one, and room for
                    // its ` ×` and a space before the line. A filter goes whole on the next line
                    // where this one has no room for it, from the frame's line too where the next
                    // has room for it whole, and a part where this one has none for that part.
                    let mut at = if x == first {
                        x
                    } else if j == 0 {
                        x + 2
                    } else {
                        x + 1
                    };
                    if (j == 0 && at + wide >= end && (x > first || wide + 3 < width)) || at + cells(&s) + 2 >= end {
                        // On the next line, between the box's sides, cut to it where longer.
                        if x > first || done.is_empty() {
                            // The status bar says it whole, not a part of it the lines have too.
                            if done.len() == room || width < 7 {
                                if done.len() > back.0 {
                                    spans = done.drain(back.0..).next().unwrap().0;
                                }
                                spans.truncate(back.1);
                                unfilter.truncate(back.3);
                                x = back.2;
                                break 'said;
                            }
                            done.push((std::mem::replace(&mut spans, vec![Span::raw(" ")]), x));
                            (first, end, x, at) = (2, width - 1, 2, 2);
                        }
                        s = truncate_cells(&s, end - at - 3);
                    }
                    if at > x {
                        spans.push(Span::raw(" ".repeat(at - x)));
                    }
                    x = at + cells(&s) + 2;
                    let y = body.y + done.len() as u16;
                    unfilter.push((Rect::new(body.x + at as u16, y, (x + 1 - at) as u16, 1), f));
                    spans.push(Span::styled(s, fg(MATCH)));
                    spans.push(Span::styled(" ×", fg(MUTED)));
                }
            }
            done.push((spans, x));
            cut = (done[0].1 > start + 1).then_some((start - 1, done[0].1 + 2));
            // The table and its header under the lines they took.
            let under = done.len() as u16 - 1;
            (inner.y, inner.height) = (inner.y + under, inner.height - under);
            for (i, (mut spans, x)) in done.into_iter().enumerate() {
                let from = if i == 0 { start } else { 1 };
                if x > from + 1 {
                    spans.push(Span::raw(" "));
                    let at = Rect::new(body.x + from as u16, body.y + i as u16, (x + 1 - from) as u16, 1);
                    put_line(buf, &Line::from(spans), at);
                }
            }
        }
        app.filter_lines = inner.y - body.y - 1;
        app.page = inner.height.saturating_sub(head);
        app.unfilter_at = unfilter;
        // What the column under the cursor means, centred and cut to clear the sort on either
        // side; where that would run under the tab that is on or the filters, centred in the
        // widest stretch of the line they leave, the rightmost of two as wide.
        let text = format!(" {}: {} ", app.col_name(app.col), app.col_about(app.col));
        let mut end = width.saturating_sub(sort_w + 1);
        let mut about = truncate(&text, width.saturating_sub(2 * (sort_w + 2)).max(1));
        let mut x = width.saturating_sub(about.chars().count()) / 2;
        let mut cuts: Vec<(usize, usize)> = [(lo, hi)].into_iter().chain(cut).filter(|c| c.1 > c.0).collect();
        cuts.sort_unstable();
        if cuts.iter().any(|&(lo, hi)| x < hi && x + about.chars().count() > lo) {
            let (mut free, mut from) = (vec![], 1);
            for &(lo, hi) in &cuts {
                free.push((from, lo.min(end).max(from)));
                from = from.max(hi);
            }
            free.push((from, end.max(from)));
            let start;
            (start, end) = free.into_iter().max_by_key(|&(a, b)| b - a).unwrap_or((1, end));
            let room = end.saturating_sub(start);
            // Too little room says nothing, rather than a `…` alone.
            about = if room < 8 { String::new() } else { truncate(&text, room) };
            x = start + room.saturating_sub(about.chars().count()) / 2;
        }
        put(buf, body.x + x as u16, body.y, about, end.saturating_sub(x), fg(MUTED));
        let across = cols.bar;
        let typing = table_of(buf, inner, app, cols).3;
        note_at = typing;
        // The dropdown's search on its box's top line, the text cursor in it while typed.
        let mut menu_search = None;
        if let Input::Menu { col, items, list } = &app.input
            && (list.typing || !list.query.is_empty())
            && let Some((rect, _)) = menu_box(inner, menu_x(inner, &layout(inner.width, app), *col), *col, items)
        {
            menu_search = border_search(buf, rect, "", &list.query, list.typing.then_some(list.cur));
            menu_cursor = menu_search.and_then(|m| m.1);
        }
        // Where the note or the filter being written is drawn, which the details' panel draws next.
        app.written_at = typing.map(|n| n.0).or(filter_at.map(|f| f.1)).or(menu_search.map(|m| m.0));
        // The header's box closes at its two ends, by the filters' lines too, and the rule under
        // it is its foot: each where the screen has a line for it.
        for (x, foot) in [(body.x, "╰"), (body.right() - 1, "╯")] {
            for y in body.y + 1..inner.y + 2 {
                let glyph = if y > inner.y { foot } else { "│" };
                if y < inner.bottom() {
                    put(buf, x, y, glyph, 1, fg(MUTED));
                }
            }
        }
        // The frame has the bars: the rows' on its right border, and on its bottom one that of
        // the columns, between the version and the refresh state. Where those
        // leave it no room it still has its two arrows and a thumb, over them.
        let rows = usize::from(inner.height.saturating_sub(head));
        let at = (app.table.offset(), rows, app.rows.len());
        vbar(buf, body.right() - 1, inner.y + head, at, app.table.selected());
        let lo = body.x + 2 + if below { version.width() as u16 } else { 0 };
        let end = body.right();
        let hi = end.saturating_sub(Line::from(state.as_str()).width() as u16 + 2).max(body.x + 5).min(end);
        hbar(buf, body.bottom() - 1, lo.min(hi.saturating_sub(4)).max(body.x + 1)..hi, across.0, across.1, across.2);
    }
    let buf = f.buffer_mut();
    // Help and the issues show over the panel they were opened from, as every box over what is
    // behind it.
    if matches!(app.view, View::Help | View::Issues) {
        app.under_help(|app| {
            panel(app, buf, area, body, true);
        });
    }
    let text = panel(app, buf, area, body, false);
    // A choice list, before the status bar, which says its search where its box has no room.
    let mut choose_search = None;
    let chooser = chooser(app, area);
    if let (Some((within, lines)), Input::Choose { title, kind, items, list }) = (chooser, &mut app.input) {
        let rect = overlay_rect(within, title, &lines);
        let rows = items.len();
        // f's grid has its tiers' heading over the rows, and its cursor on a box, drawn with it;
        // a row being written has no box, so the cursor is the row's, as in every list.
        // ponytail: the heading scrolls off with the rows in a box too short for them all; pin
        // it if a dozen tasks of your own on a short terminal turn out to be a thing.
        let grid = *kind == Kind::Fav;
        let head = usize::from(grid);
        let none = list.no_match(items.iter().map(|e| e.0.as_str()), false);
        let (sel, top) = (&list.sel, &mut list.top);
        let shown = usize::from(rect.height.saturating_sub(2));
        // At the last entry every line to the end, so what is below them shows too, unless that
        // would scroll the cursor's line off. And at an entry being written, whose error that
        // line has.
        // ponytail: an entry more than a box's height from the end keeps it out of view; the
        // error on the line under the entry if it bites.
        // What f's grid says of the cursor's box stays under the rows of a box too short for all.
        let tail = lines.len() - rows - head;
        let pin = if grid { lines.len() - tail..lines.len() } else { 0..0 };
        let under = pinned(lines.len(), shown, &pin);
        let (shown, len) = (shown - under, lines.len() - under);
        let from = if *sel + 1 >= rows || list.edit.is_some() { len.saturating_sub(shown) } else { *top };
        let mut scroll = list_top(from, *sel + head, shown) as u16;
        let ends = (head, if under > 0 { 0 } else { tail }, pin);
        // The cells the entry being written was drawn in: what the screen has.
        let room = edit_room(within);
        let (text, at) = overlay(buf, within, title, lines, &mut scroll, ends);
        *top = usize::from(scroll);
        // Its search on its box's top line after its title, the text cursor in it while typed.
        if list.typing || !list.query.is_empty() {
            choose_search = border_search(buf, rect, title, &list.query, list.typing.then_some(list.cur));
            list_cursor = choose_search.and_then(|c| c.1);
        }
        // On the bottom border, as a dropdown says it, so it shows however the list scrolls.
        if none {
            put(buf, rect.x + 2, rect.bottom() - 1, " no match ", usize::from(rect.width / 2), fg(MUTED));
        }
        if rows > 0 {
            // The cursor fills the row between the box's borders, as in the table.
            let y = (rect.y + 1 + (*sel + head) as u16 - scroll).min(rect.bottom() - 1);
            if !grid || list.edit.is_some() {
                cursor_ends(buf, rect.x, rect.right() - 1, y);
            }
            // And every entry of the range `v` started, those in view.
            for i in list.range().into_iter().flatten().filter(|i| i != sel) {
                let y = rect.y + 1 + (i + head) as u16;
                if let Some(y) = y.checked_sub(scroll).filter(|&y| y > rect.y && y < rect.bottom() - 1) {
                    cursor_ends(buf, rect.x, rect.right() - 1, y);
                }
            }
            // An entry being written has the text cursor where `edit_line` puts it.
            if let Some(e) = &list.edit {
                let (_, before) = edit_line(e, Span::raw(edit_prefix(e)), Style::new(), room, 0);
                list_cursor = Some(((rect.x + 2 + before as u16).min(rect.right().saturating_sub(2)), y));
            }
            vbar(buf, rect.right() - 1, text.y, at, Some(*sel + head));
        }
    }
    if matches!(app.input, Input::Choose { .. }) {
        app.written_at = choose_search.map(|c| c.0);
    }
    // Under a question the status bar has the key that confirms it where the hint that asked it
    // was, found in the bar it was asked from.
    app.asked_at = question(app).and_then(|(hint, _)| {
        let at =
            app.as_asked(|app| bar_layout(app, area.width).into_iter().find(|(_, h)| hint_key(h) == hint_key(hint)));
        at.map(|(x, _)| x)
    });
    // Where the text cursor goes: in the status bar's prompt, on a note written in its place, on
    // a cap in recommend or on an entry written in a list. After the panel's lines, as finding
    // its search's match says so there.
    let mut cursor = status(buf, bar, app).map(|x| (x, bar.y)).or(note_at.map(|n| n.1)).or(filter_at.map(|f| f.0));
    if let Some(at) = text {
        cursor = at;
    }
    if let Some(at) = menu_cursor.or(list_cursor) {
        cursor = Some(at);
    }
    // `q`, `U`, `D`, `X` and `Z` ask first: the same box, confirmed by the same key again, each
    // as it is bound now.
    if let Some((hint, title)) = question(app) {
        let lines = vec![ask_line(&bound_keys(split_hint(hint).0, &app.store.keys))];
        overlay(buf, body, &title, lines, &mut 0, (0, 0, 0..0));
    }
    if let Some(at) = cursor {
        f.set_cursor_position(at);
    }
}

/// The open panel's box over the table in `body`, and the text cursor recommend has on a cap
/// being written, or details on the note: `None` leaves the status bar's cursor, `Some(None)`
/// hides it, the line being scrolled off.
fn panel(app: &mut App, buf: &mut Buffer, area: Rect, body: Rect, beneath: bool) -> Option<Option<(u16, u16)>> {
    let mut cursor = None;
    // Where compare and recommend put each model, in their lines, and recommend the cursor's task.
    let (mut spots, mut block, mut pin) = (vec![], None, 0..0);
    // Where compare is in its columns, for their bar.
    let mut across = None;
    // The lines the keys' cursor stops at, for a click on their bar.
    let mut stops = vec![];
    // The line of a panel's search `n` `N` are on, which has the cursor.
    let mut hit_line = None;
    // The text cursor, on the header of a tier whose cap is written in recommend, or on the
    // note's line in details.
    let mut text_at = None;
    let lines = match app.view {
        View::Table => None,
        View::Help => {
            let (lines, rows) = help(app);
            // The cursor's row in view, and at the first and the last row the lines above and under it.
            let at = rows[app.help_sel.min(rows.len() - 1)];
            let shown = body.height.saturating_sub(2) as usize;
            app.scroll = match app.help_sel {
                0 => 0,
                s if s + 1 == rows.len() => lines.len().saturating_sub(shown),
                _ => list_top(app.scroll as usize, at, shown),
            } as u16;
            hit_line = Some(at);
            stops.clone_from(&rows);
            spots.extend(rows.iter().enumerate().map(|(i, &l)| Spot {
                lines: l..l + 1,
                x: 0..usize::MAX,
                at: Stop::Help(i),
            }));
            Some(("keys".to_string(), lines))
        }
        View::Recommend => {
            let lines;
            (lines, block, pin, text_at) = recommend(app, (area.width as usize).saturating_sub(4), &mut spots);
            // Its cursor goes to a match, the task or model `n` `N` are on, and those alone are underlined.
            Some(("recommend".to_string(), lines))
        }
        View::Issues => {
            let issues = app.issues();
            let said = issues.as_deref().unwrap_or("none");
            let words = |w: &str| w.split(' ').map(|s| Line::from(s.to_string())).collect();
            let width = (area.width as usize).saturating_sub(4);
            // A silenced one is grey.
            let lines = said.split(data::SEP).flat_map(|w| {
                let style = if app.store.silenced.contains(w) { fg(MUTED) } else { Style::default() };
                wrapped(vec![Span::raw("• ")], words(w), &Span::raw(" "), width)
                    .into_iter()
                    .map(move |l| l.style(style))
            });
            let (mut lines, hits) = lit_lines(lines.collect(), &app.overlay_query);
            hit_line = to_hit(app, &hits);
            // Under them, the key that silences them, as the status bar may have no room for it.
            if let Some(hint) = silence(app) {
                lines.extend([Line::default(), key_line(hint, &app.store.keys)]);
            }
            Some(("issues".into(), lines))
        }
        View::Detail(_) => {
            let get = |m| (app.download(m), app.size(m));
            let lines = app.current().map(|m| detail(m, &app.store, app.any_available(), get(m)));
            lines.map(|(title, mut lines, note)| {
                // The note being written on its `note:` line, kept in view, where the box has a
                // line and a few cells for it, else the status bar takes it. The box keeps the
                // width it has with the note as kept: the text scrolls sideways in it to keep the
                // text cursor in view, padded to that width.
                let mut writing = None;
                let room = usize::from(overlay_rect(body, &title, &lines).width).saturating_sub(4);
                let lead = |l: &Line| l.spans.iter().take(2).map(Span::width).sum::<usize>();
                if let (Input::Note { text, cur, .. }, Some(l)) = (&app.input, note)
                    && room >= lead(&lines[l]) + NOTE_MIN
                    && body.height > 2
                {
                    let lead = lead(&lines[l]);
                    let (shown, at) = in_view(lead, text, *cur, room);
                    let pad = " ".repeat(room - lead - Span::raw(shown).width());
                    lines[l].spans.truncate(2);
                    lines[l].spans.push(Span::raw(format!("{shown}{pad}")));
                    text_at = Some((l, lead + at));
                    let shown = usize::from(body.height - 2);
                    app.scroll = (app.scroll as usize).clamp((l + 1).saturating_sub(shown), l) as u16;
                    writing = Some(l);
                }
                let (lines, hits) = lit_lines(lines, &app.overlay_query);
                let hit = to_hit(app, &hits);
                hit_line = writing.or(hit);
                (title, lines)
            })
        }
        View::Compare if app.marked_shown < 2 => {
            // Nothing to find, which a search is told.
            hit_line = to_hit(app, &[]);
            let key = |k: String| Span::styled(k, fg(KEY).add_modifier(BOLD));
            let n = app.marked_shown;
            let lines = vec![
                Line::from(format!("compare needs 2 or more selected models, you have {n}")),
                Line::from(""),
                Line::from(vec![key("esc".into()), Span::raw(" back to the table, then")]),
                Line::from(vec![key("space".into()), Span::raw(" selects the model under the cursor, or")]),
                Line::from(vec![
                    key(app.key_of('v').to_string()),
                    Span::raw(" or "),
                    key("shift+click".into()),
                    Span::raw(" highlights a range, and"),
                ]),
                Line::from(vec![key(app.key_of('C').to_string()), Span::raw(" compares them")]),
            ];
            Some(("compare".into(), lines))
        }
        View::Compare => {
            // `n` `N` start the view at the column whose label they found.
            let (n, jump) = app.hit;
            let searched = !app.overlay_query.is_empty();
            let sort = app.compare_sort.as_ref().map(|(l, d)| (l.as_str(), *d));
            let c = compare(
                &app.marked_models(),
                (app.any_available(), &|m| app.download(m), &app.store),
                (app.compare_sel, (app.compare_col, app.compare_x), (jump && searched).then_some(n)),
                (area.width.saturating_sub(4) as usize, sort),
                &app.overlay_query,
                |m| app.muted(m),
                &mut spots,
            );
            (app.compare_col, app.compare_x, app.compare_shown) = (c.col, c.first, c.shown);
            across = Some(((c.first, c.shown, c.of), c.col));
            if searched {
                app.hit = (n.rem_euclid(c.hits.max(1) as isize), false);
                if jump {
                    app.status = match c.hits {
                        0 => format!("no column matches {}", app.overlay_query),
                        k => format!("column {} of {k}", app.hit.0 + 1),
                    };
                }
            }
            // The cursor's model in view, and at the first and the last the lines above and under it.
            let shown = body.height.saturating_sub(2) as usize;
            app.scroll = match app.compare_sel {
                0 => list_top(0, c.at, shown),
                s if s + 1 >= app.marked_shown => c.lines.len().saturating_sub(shown),
                _ => list_top(app.scroll as usize, c.at, shown),
            } as u16;
            hit_line = Some(c.at);
            Some(("compare".into(), c.lines))
        }
    };
    app.spots.clear();
    app.panel = lines.as_ref().map(|(title, lines)| overlay_rect(body, title, lines));
    if let Some((title, lines)) = lines {
        if app.view == View::Recommend {
            // Keep the cursor's line in view, over the lines pinned under the list. A box too
            // short to pin them scrolls them with the rest, and then keeps the line being
            // written in view.
            let rows = body.height.saturating_sub(2) as usize;
            let block = match text_at {
                Some((l, _)) if pinned(lines.len(), rows, &pin) == 0 && pin.contains(&l) => Some(l..l + 1),
                _ => block,
            };
            if let Some(std::ops::Range { start, end }) = block {
                let under = pinned(lines.len(), rows, &pin);
                let (shown, len) = (rows - under, lines.len() - under);
                // No cursor goes to the lines above the first row and under the last: they
                // show with it, where they fit.
                let (first, last) = (app.task_cur == 0, app.on_new_task());
                let (start, end) = (
                    if first && end <= shown { 0 } else { start },
                    if last && len - start <= shown { len } else { end },
                );
                let lo = end.saturating_sub(shown).min(start);
                app.scroll = (app.scroll as usize).clamp(lo, start) as u16;
            }
        }
        let under = pinned(lines.len(), body.height.saturating_sub(2) as usize, &pin);
        let (text, at) = overlay(buf, body, &title, lines, &mut app.scroll, (0, 0, pin.clone()));
        // Its search on its box's top line after its title, the text cursor in it while typed.
        // Under help the panel's own, which help's typing is not.
        let typed = match app.input {
            Input::Search { cur, .. } if !beneath => Some(cur),
            _ => None,
        };
        let shown = (typed.is_some() || !app.overlay_query.is_empty()).then(|| {
            let rect = Rect::new(text.x - 2, text.y - 1, text.width + 4, text.height + 2);
            border_search(buf, rect, &title, &app.overlay_query, typed)
        });
        if !beneath {
            app.written_at = shown.flatten().map(|s| s.0);
            if let Some(c) = shown.flatten().and_then(|s| s.1) {
                cursor = Some(Some(c));
            }
        }
        // Compare's columns, on the bottom border left of where the lines are.
        if let Some((across, col)) = across {
            let footer = if at.2 > at.1 { position(at.0, at.1, at.2).chars().count() as u16 } else { 0 };
            hbar(buf, text.bottom(), text.x..text.right().saturating_sub(footer), across, Some(col), across.1);
        }
        if let Some((l, x)) = text_at {
            // A line pinned under the list is drawn after the lines shown.
            let y = match l.checked_sub(pin.start) {
                Some(k) if under > 0 && k < under => Some(text.height as usize - under + k),
                _ => l.checked_sub(app.scroll as usize).filter(|&y| y < text.height as usize),
            };
            cursor = Some(y.map(|y| ((text.x + x as u16).min(text.right().saturating_sub(1)), text.y + y as u16)));
            // The note's line in details, where a click leaves it be. One out of view leaves the
            // note to the status bar, with its cursor.
            if matches!(app.view, View::Detail(_)) {
                app.written_at = y.map(|y| Rect::new(text.x, text.y + y as u16, text.width, 1));
                cursor = cursor.flatten().map(Some);
            }
        }
        // The cursor fills the line between the box's borders, as in a list.
        if let Some(y) = hit_line.and_then(|l| l.checked_sub(app.scroll as usize)).filter(|&y| y < text.height as usize)
        {
            cursor_ends(buf, text.x - 2, text.right() + 1, text.y + y as u16);
            // The keys and compare have a cursor a click on the bar moves. A search's match in
            // details or the issues is none: the bar there moves the view.
            let cur = hit_line.filter(|_| matches!(app.view, View::Help | View::Compare));
            vbar_on(buf, text.right() + 1, text.y, at, cur, &stops);
        }
        // Where each spot landed on screen, scrolled and cut to the box, for a click to find it.
        let top = app.scroll as usize;
        app.spots = spots
            .into_iter()
            .filter_map(|p| {
                let ys = p.lines.start.max(top)..p.lines.end.min(top + text.height as usize - under);
                let xs = p.x.start..p.x.end.min(text.width as usize);
                let rect = Rect::new(
                    text.x + xs.start as u16,
                    text.y + (ys.start - top) as u16,
                    xs.len() as u16,
                    ys.len() as u16,
                );
                (!ys.is_empty() && !xs.is_empty()).then_some((rect, p.at))
            })
            .collect();
    }
    cursor
}

/// Column layout relative to the table's left edge. A numeric column is as wide as its header
/// plus the sort arrow or its widest value, so neighbours always sit `GAP` apart whatever the filter.
struct Layout {
    /// Where Model starts: right of the row numbers, the checkbox, the ☆ and the ✗ box.
    name_x: u16,
    name_w: u16,
    dev_w: u16,
    /// The numeric columns that fit: (index into `COLS`, x, width).
    cols: Vec<(usize, u16, u16)>,
    /// Where the "Via" and "Notes" columns start and their widths, if there is room.
    via: Option<(u16, u16)>,
    notes: Option<(u16, u16)>,
    /// The first column right of Model shown (0 is Dev, the last Notes), for `App::hscroll`.
    first: usize,
    /// Columns cut off on the right, which the frame's bar says.
    more: bool,
    /// Where the view is in the columns, those not left out, Model the first and always in
    /// view: the frame's bar. And the cursor's column among them.
    /// And how many are in view, whole or cut short, which the cursor's mark goes along the thumb by.
    bar: (Scrolled, Option<usize>, usize),
    /// The cursor index a click on `▶` pages to: the first column right of the view or cut short,
    /// or the one after it when it starts the view.
    next: Option<usize>,
    /// Where a `│` parts two groups of columns (`GROUPS`): after Model when scrolled, and before
    /// each group that starts right of it.
    seps: Vec<u16>,
}

/// Header of the column at cursor index `col`, its own name whatever its dropdown picked, and
/// the `*` after it while a benchmark picked there is shown in its place. Apart, as it is asked
/// of every header on every frame.
fn col_head(app: &App, col: usize) -> (&'static str, &'static str) {
    (base_col_name(col), if app.col_bench(col).is_some() { "*" } else { "" })
}

impl Layout {
    /// Whether the column at cursor index `col` has its header in view, wide enough for its sort
    /// arrow: Model always, Via and Notes where they are not cut short.
    fn shows(&self, col: usize) -> bool {
        match col {
            0 => true,
            1 => self.dev_w > 0,
            VIA | NOTES => (if col == VIA { self.via } else { self.notes }).is_some_and(|(_, w)| w >= 6),
            c => self.cols.iter().any(|&(i, ..)| i + 2 == c),
        }
    }
}

fn layout(width: u16, app: &App) -> Layout {
    let ms = &app.data.models;
    // Headers need room for the sort arrow, and a dropdown's for its " ▾".
    let widths: [u16; COLS.len()] = std::array::from_fn(|i| {
        let (name, mark) = col_head(app, i + 2);
        let head = name.chars().count() + mark.len() + 1 + if app.menu(i + 2) { 2 } else { 0 };
        head.max(app.widths[i]) as u16
    });
    let dev_w = ms.iter().map(|m| m.developer.chars().count()).max().unwrap_or(0).clamp(6, 12) as u16;
    // A shown model you have no access to says so in Via.
    let out = app.rows.iter().any(|&r| !app.accessible(&ms[r]));
    // As drawn: the short names, a space between.
    let listed = |m: &Model| m.via.iter().map(|v| short(v).len() + 1).sum::<usize>().saturating_sub(1);
    // A shown one `x` can download says that after them, or alone when out of reach.
    let got = app.rows.iter().filter_map(|&r| {
        let before = Some(listed(&ms[r])).filter(|&w| w > 0 && app.accessible(&ms[r])).map_or(0, |w| w + 1);
        Some(before + app.download(&ms[r])?.chars().count())
    });
    let via_w =
        ms.iter().map(listed).chain(got).chain(out.then_some(OUT_OF_REACH.len())).max().unwrap_or(0).max(6) as u16;
    // As wide as drawn: a CJK character or an emoji takes two cells. Of the models the data has,
    // found from the few notes rather than from every model.
    // A note being written in its cell is as wide as it would be once kept, a cell more for the
    // cursor, in place of the one it had.
    let typed = note_in_table(app);
    let noted =
        app.store.notes.iter().filter(|(k, _)| typed.is_none_or(|t| t.0 != *k) && ms.iter().any(|m| m.key == **k));
    let notes_w = noted.map(|(_, s)| Span::raw(s).width()).max().unwrap_or(0);
    let notes_w = notes_w.max(typed.map_or(0, |t| Span::raw(t.1).width() + 1)).clamp(NOTE_MIN, 40) as u16;
    // Of the models listed, not of all: one long name filtered out leaves no gap before Dev.
    let longest = app.rows.iter().map(|&r| ms[r].name.chars().count()).max().unwrap_or(0) as u16;
    // Row numbers as wide as the last one, a space, then the checkbox, the ☆ and the ✗ box,
    // each with a spare cell: some terminals draw them two cells wide, and the
    // spare keeps that off the neighbour.
    let name_x = app.rows.len().max(1).to_string().len() as u16 + 7;
    // The columns right of Model scroll sideways, Dev the first of them: only as far as it takes
    // to show the selected one, keeping the last position otherwise. Model stays put.
    let ws: Vec<u16> = widths.into_iter().chain([via_w, notes_w]).collect();
    // A column left out takes no room at all.
    let ws: Vec<u16> = ws.into_iter().enumerate().map(|(k, w)| if hidden(k + 2) { 0 } else { w }).collect();
    // By cursor index less one: Dev, the numbers, Via and Notes.
    let ws: Vec<u16> = std::iter::once(if hidden(1) { 0 } else { dev_w }).chain(ws).collect();
    // The leftmost shown: Dev, or the next one when it is left out.
    let lead = ws.iter().position(|&w| w > 0).unwrap_or(0);
    // A column starting a group has a `│` in its gap, one cell wider; so does the first shown
    // when scrolled, parting it from Model. Dev and Released, in Model's group, have neither.
    let starts = group_starts();
    let sep = |k: usize| u16::from(starts.contains(&(k + 1)));
    // Model is not cut to make room for every column: those right of it scroll, and the
    // frame's bar says so. Only for one, the widest of Dev and the numbers, so a long name never leaves the
    // table with none.
    let keep = ws[..=COLS.len()].iter().max().map_or(0, |w| w + GAP + 1);
    let name_w = longest.min(NAME_MAX).min(width.saturating_sub(name_x + GAP + keep)).max(NAME_MIN);
    let mut x = name_x + name_w + GAP;
    let room = width.saturating_sub(x) + GAP;
    // The leftmost first column that still shows column `s`. Each column brought in on
    // the left costs its width and gap, and the one it displaces as first its `│`;
    // hidden ones cost nothing and are never first.
    let reach = |s: usize| {
        let (mut lo, mut used) = (s, ws[s] + GAP);
        for k in (0..s).rev().filter(|&k| ws[k] > 0) {
            let cost = ws[k] + GAP + sep(lo);
            // Plus the first's own `│`, unless it is the leftmost.
            if used + cost + u16::from(k > lead) > room {
                break;
            }
            (lo, used) = (k, used + cost);
        }
        lo
    };
    // Never scrolled further than it takes to show the last column, so a wider
    // window brings back the columns on the left.
    let end = ws.iter().rposition(|&w| w > 0).map_or(0, reach);
    let first = app.col.checked_sub(1).map_or(0, |s| app.hscroll.clamp(reach(s), s).min(end));
    let (mut cols, mut tail, mut more, mut seps) = (Vec::with_capacity(COLS.len()), [None; 2], false, vec![]);
    // The cut column, or the one after it when it already starts the view, as a cursor index.
    let page = |k: usize| if k > first { Some(k + 1) } else { (k + 1..ws.len()).find(|&j| ws[j] > 0).map(|j| j + 1) };
    let mut next = None;
    let (mut started, mut dev_w, mut seen) = (false, 0, 0);
    for (k, &w) in ws.iter().enumerate().skip(first).filter(|(_, w)| **w > 0) {
        let part = if started { sep(k) == 1 } else { k > lead };
        x += u16::from(part);
        // Dev, Via and Notes are cut to the room left rather than dropped, so none of it is
        // blank. Not a number: cut short it reads as another number.
        let w = if (1..=COLS.len()).contains(&k) { w } else { w.min(width.saturating_sub(x)) };
        started = true;
        if w == 0 || x + w > width {
            more = true;
            next = next.or_else(|| page(k));
            break;
        }
        more = w < ws[k];
        // One cut short is in view too: the cursor on it is at the thumb's end, not out of it.
        seen += 1;
        if more {
            next = next.or_else(|| page(k));
        }
        if part {
            seps.push(x - 2);
        }
        match k.checked_sub(1).map(|n| (n, n.checked_sub(COLS.len()))) {
            None => dev_w = w,
            Some((_, Some(t))) => tail[t] = Some((x, w)),
            Some((n, None)) => cols.push((n, x, w)),
        }
        x += w + GAP;
    }
    let shown = |ws: &[u16]| ws.iter().filter(|&&w| w > 0).count();
    // Model counts, always in view and first: the cursor on it has its mark too, at the bar's start.
    let cur = app.col.checked_sub(1).map_or(0, |c| shown(&ws[..c]) + 1);
    // As many in view as leave the view its furthest at the bar's end: counted as they show,
    // wide and narrow, the thumb changed size as the view went.
    let all = shown(&ws) + 1;
    let bar = ((shown(&ws[..first]), all - shown(&ws[..end]), all), Some(cur), seen + 1);
    Layout { name_x, name_w, dev_w, cols, via: tail[0], notes: tail[1], first, more, next, seps, bar }
}

/// Lines of the table above its first row: the header, the rule and, with access to no model,
/// `NO_ACCESS`.
fn head(app: &App) -> u16 {
    2 + u16::from(app.no_access())
}

/// Header plus as many rows as fit in `area`, scrolled so the selection stays in view. Says
/// whether columns are cut off on the right and rows above and below, for the caller's border,
/// and, of a note written in its cell, the cell and the text cursor.
#[cfg(test)]
fn table(buf: &mut Buffer, area: Rect, app: &mut App) -> (bool, bool, bool, Option<NoteCell>) {
    let cols = layout(area.width, app);
    table_of(buf, area, app, cols)
}

/// `table` with the columns `layout` gave for `area`'s width.
fn table_of(buf: &mut Buffer, area: Rect, app: &mut App, cols: Layout) -> (bool, bool, bool, Option<NoteCell>) {
    if area.height == 0 {
        return (false, false, false, None);
    }
    let Layout { name_x, name_w, dev_w, cols, via, notes, first, more, next, seps, bar } = cols;
    app.hscroll = first;
    let arrow = |i: usize| match i == app.sort_col {
        // Arrows, not the triangles a dropdown's ▾ and the scroll bars have.
        true if app.descending => "↓",
        true => "↑",
        false => "",
    };
    // The column under the cursor is on a faint fill (`COLUMN`), its header and the rule too,
    // the header and the values keeping their colours.
    let header = |_: usize| fg(ACCENT).add_modifier(BOLD);
    // The marks: the checkbox, then the ☆, then the ✗ box.
    let num_w = (name_x - 7) as usize;
    let (box_x, star_x) = (area.x + num_w as u16 + 1, area.x + num_w as u16 + 3);
    let ex_x = area.x + num_w as u16 + 5;
    let (y, name_x, dev_x) = (area.y, area.x + name_x, area.x + name_x + name_w + GAP);
    // In a terminal too narrow for both they are cut at the frame, not drawn over its border.
    let room = |x: u16, w: u16| usize::from(w.min(area.right().saturating_sub(x)));
    let (nw, dw) = (room(name_x, name_w), room(dev_x, dev_w));
    put(buf, area.x, y, format!("{:>num_w$}", "#"), num_w, fg(MUTED));
    put(buf, name_x, y, format!("{:<nw$}", format!("Model{}", arrow(0))), nw, header(0));
    put(buf, dev_x, y, format!("{:<dw$}", format!("Dev{} ▾", arrow(1))), dw, header(1));
    for &(i, x, w) in &cols {
        let (name, mark) = col_head(app, i + 2);
        let text = format!("{name}{mark}{}{}", arrow(i + 2), if app.menu(i + 2) { " ▾" } else { "" });
        put(buf, area.x + x, y, format!("{text:>w$}", w = w as usize), w as usize, header(i + 2));
    }
    if let Some((x, w)) = via {
        put(buf, area.x + x, y, format!("Via{} ▾", arrow(VIA)), w as usize, header(VIA));
    }
    if let Some((x, w)) = notes {
        put(buf, area.x + x, y, format!("{}{}", app.col_name(NOTES), arrow(NOTES)), w as usize, header(NOTES));
    }

    for &x in &seps {
        put(buf, area.x + x, y, "│", 1, fg(MUTED));
    }
    let span = |c: usize| match c {
        0 => Some((name_x, name_w)),
        1 => Some((dev_x, dev_w)),
        VIA => via.map(|(x, w)| (area.x + x, w)),
        NOTES => notes.map(|(x, w)| (area.x + x, w)),
        c => cols.iter().find(|&&(i, ..)| i + 2 == c).map(|&(_, x, w)| (area.x + x, w)),
    };
    // A header whose dropdown narrows the table, by an entry picked or left out, has its ▾ in
    // the yellow the filters are said in after the tab that is on. One showing a benchmark picked
    // in it has it yellow too, though no model is hidden and the filters do not say it.
    let picked = |c: usize| match c {
        1 => !app.store.dev_pick.is_empty(),
        VIA => !app.store.via_pick.is_empty(),
        PRICE => app.price_level().is_some(),
        _ => app.col_bench(c).is_some(),
    };
    for (x, w) in (1..NCOLS).filter(|&c| picked(c) || !app.left_out(c).is_empty()).filter_map(span) {
        for x in x..(x + w).min(area.right()) {
            if buf[(x, y)].symbol() == "▾" {
                buf[(x, y)].set_fg(Color::Yellow);
            }
        }
    }
    let cur = span(app.col);
    // A rule parts the header from the rows, crossing the group lines.
    if area.height > 1 {
        put(buf, area.x, y + 1, "─".repeat(area.width as usize), area.width as usize, fg(MUTED));
        for &x in &seps {
            put(buf, area.x + x, y + 1, "┼", 1, fg(MUTED));
        }
    }

    let head = head(app);
    if head > 2 && area.height > 2 {
        put(buf, name_x, y + 2, NO_ACCESS, room(name_x, u16::MAX), fg(Color::Yellow));
    }
    // The status bar has no count to say 0: an empty table says it, as an empty list does.
    if app.rows.is_empty() && area.height > head {
        put(buf, name_x, y + head, "no match", room(name_x, u16::MAX), fg(MUTED));
    }
    let height = usize::from(area.height.saturating_sub(head));
    let sel = app.table.selected().unwrap_or(0).min(app.rows.len().saturating_sub(1));
    // Keep the selection in view, and never leave rows blank below while some are hidden above.
    let top = app.table.offset().clamp(sel.saturating_sub(height.saturating_sub(1)), sel);
    let top = top.min(app.rows.len().saturating_sub(height));
    *app.table.offset_mut() = top;
    let ext = app.ext;
    // A glyph with the gap after it, short of the frame's border on a table too narrow for both.
    let gap = |x: u16| usize::from(area.right().saturating_sub(x)).min(2);
    let faint = palette(app).is_some() || app.term_bg.is_some();
    let mut typing = None;
    for (k, &r) in app.rows.iter().enumerate().skip(top).take(height) {
        let y = area.y + head + (k - top) as u16;
        let m = &app.data.models[r];
        // The cursor, or the visual range, is a faint fill between the frame's borders; the row
        // keeps its colours on it.
        let on = k == sel || app.is_selected(k);
        // A model excluded or out of reach has its row muted: the text and the developer, harness,
        // price level, best and worst colours go grey, while the ✓, ★ and ✗ keep theirs. The
        // extremes are those of the other rows (`App::ext`), so a column does not lose them.
        let (excluded, reach) = (app.store.is_excluded(&m.key), app.accessible(m));
        let dim = excluded || !reach;
        // A marked row off the cursor is filled between the borders too, in the mark's colour.
        // The fill is faint (`WASH`), so the row keeps its colours on it. The terminal's own 16
        // have no faint one, so with them it takes a terminal that told its background; else
        // the fill is solid like a pill, with colours off it, a muted row's grey included, and
        // the filled ★ and the ✗ say favorite and excluded by their shape.
        let marked = app.store.is_marked(&m.key);
        let fill = !on && marked;
        let solid = fill && !faint;
        let base = match (on, fill) {
            (true, _) => FILL,
            (_, true) if solid => fg(Color::Black).bg(MARK),
            (_, true) => Style::new().bg(MARK),
            _ => Style::new(),
        };
        let tint = |c: Color| if solid { base } else { fg(c) };
        let text = if dim { tint(MUTED) } else { base };
        let soft = |c: Color| if dim { text } else { tint(c) };
        restyle(buf, Rect { y, height: 1, ..area }, base);
        if on && area.x > 0 {
            cursor_ends(buf, area.x - 1, area.right(), y);
        }
        // The cursor's row has its number in the text's colour, the others' being grey.
        put(buf, area.x, y, format!("{:>num_w$}", k + 1), num_w, if k == sel { base } else { tint(MUTED) });
        // Off, a mark is its own glyph in grey, as the ☆ is the ★'s, so it says what a click on
        // it does. Where colours are off (the reverse-video cursor, a solid fill) a grey one
        // would read as on, so there off is a shape of its own.
        let (unmarked, included) = if faint { ("✓", "✗") } else { ("☐", "·") };
        match marked {
            // Bold as well as blue: on a solid fill, which keeps colours off, that is all the
            // mark has left to show itself with.
            true => put(buf, box_x, y, "✓", 1, tint(MARK).add_modifier(BOLD)),
            false => put(buf, box_x, y, unmarked, 1, tint(MUTED)),
        };
        if app.starred(&m.key) {
            // In the colour of the task at hand, as its name in recommend; gold with no task, as the ★
            // then stands for any of them. Bold so it stands out as much as the ✓.
            let star = tint(app.task_at_hand().map_or(STAR, |t| task_color(t.name)));
            // The gap after it takes the colour too: a font may draw the ★ wider than its cell,
            // and a terminal paints what hangs over in the next cell's colour.
            put(buf, star_x, y, "★ ", gap(star_x), star.add_modifier(BOLD));
        } else {
            put(buf, star_x, y, "☆", 1, tint(MUTED));
        }
        // A marked model's name is bold, as the ✓, and takes no colour: the fill says the row is
        // marked, and under the cursor the ✓ and the bold do. Out of reach, its Via says so.
        let name = if marked { text.add_modifier(BOLD) } else { text };
        // A cut name says so: "Claude Sonnet 5…" is not "Claude Sonnet 5.5" misread as "5.".
        put(buf, name_x, y, truncate(&m.name, nw.max(1)), nw, name);
        put(buf, dev_x, y, &m.developer, dw, soft(dev_color(&m.developer)));
        for &(i, x, w) in &cols {
            let Some(v) = app.vals[r][i] else {
                put(buf, area.x + x + w - 1, y, "-", 1, tint(MUTED));
                continue;
            };
            let listed = app.listed[r];
            let style = match ext[i] {
                // A list price is not one you'd pay: no level, no best or worst.
                _ if listed && on_price(i) => tint(MUTED).add_modifier(Modifier::ITALIC),
                // The blended price is coloured by level, so its colour says the same thing on every screen.
                _ if i + 2 == PRICE => soft(LEVEL[level(v)]),
                // Free is green and no more, in $in, $cache and $out as in Price: every free
                // model ties for the best, and a column of them in bold says nothing of any one.
                _ if COLS[i].lower_better && v == 0.0 => soft(GOOD),
                // Nor is the largest context bold: it is a size many models share, as free is.
                Some((best, _)) if !dim && v == best && COLS[i].id == "ctx" => tint(GOOD),
                Some((best, _)) if !dim && v == best => tint(GOOD).add_modifier(BOLD),
                Some((_, worst)) if !dim && v == worst => tint(BAD),
                _ => text,
            };
            put_right(buf, area.x + x, y, &shown(i, v, listed, app.col_bench(i + crate::cols::TEXT)), w, style);
        }
        if let Some((x, w)) = via {
            let (start, end) = (area.x + x, area.x + x + w);
            let (mut x, get) = (start, app.download(m));
            if reach {
                // The harness it runs on (`H`) a chip in its colour, so a model with one shows it.
                let runs = runs_on(&app.store, m);
                for (j, h) in m.via.iter().enumerate() {
                    x += u16::from(j > 0);
                    let c = via_color(&app.store.via_not, h);
                    let style = if runs == Some(h.as_str()) { chip(if dim { MUTED } else { c }) } else { soft(c) };
                    x = put(buf, x, y, short(h), end.saturating_sub(x) as usize, style).0;
                }
            } else if get.is_none() {
                put(buf, x, y, OUT_OF_REACH, w as usize, tint(MUTED).add_modifier(Modifier::ITALIC));
            }
            // The download `x` offers, after the harnesses or alone: grey when it is too big for
            // your machine's memory, and in the text's colour when it fits, on a muted row too.
            if let Some(get) = get {
                x += u16::from(x > start);
                let style = match app.fits_here(m) {
                    Some(false) => tint(MUTED),
                    Some(true) if !excluded => base,
                    _ => text,
                };
                put(buf, x, y, get, end.saturating_sub(x) as usize, style);
            }
        }
        let mut note = app.store.note(&m.key).unwrap_or("");
        if let Some((x, w)) = notes {
            // The note being written, scrolled sideways in its cell to keep the text cursor in view.
            // A cell cut narrower leaves it to the status bar.
            if let Some((key, written, cur)) = note_in_table(app)
                && key == m.key
                && usize::from(w) >= NOTE_MIN
            {
                let (shown, at) = in_view(0, written, cur, w as usize);
                note = shown;
                typing = Some((Rect::new(area.x + x, y, w, 1), (area.x + x + at as u16, y)));
            }
            put(buf, area.x + x, y, note, w as usize, text.add_modifier(Modifier::ITALIC));
        }
        if excluded {
            put(buf, ex_x, y, "✗ ", gap(ex_x), tint(BAD).add_modifier(BOLD));
        } else {
            put(buf, ex_x, y, included, 1, tint(MUTED));
        }
        for &x in &seps {
            put(buf, area.x + x, y, "│", 1, tint(MUTED));
        }
        // What the search matched, underlined in bold; Notes may be scrolled off. On a solid
        // fill the yellow is behind the hit, as yellow text would not read there.
        // ponytail: a char is taken as one cell; wide chars would shift the underline.
        // Via is drawn as its harnesses' short names, so one a hit touches, in either of its
        // names (`via_text`), is lit whole; out of reach, it is not.
        if !app.query.is_empty()
            && let Some(mut hits) = hits(&app.query, [&m.name, &m.developer, &via_text(m), note], app.typos)
        {
            let (mut from, mut at) = (0, 0);
            hits[2] = (m.via.iter())
                .filter_map(|h| {
                    let (both, cell) = (from..from + via_names(h).len(), at..at + short(h).len());
                    (from, at) = (both.end + 2, cell.end + 1);
                    hits[2].iter().any(|r| r.start < both.end && r.end > both.start).then_some(cell)
                })
                .collect();
            let style = if solid { base.bg(MATCH) } else { tint(MATCH) }.add_modifier(BOLD | Modifier::UNDERLINED);
            let [via, note] = [via.filter(|_| reach), notes].map(|c| c.map(|(x, w)| (area.x + x, w as usize)));
            for (field, ranges) in [Some((name_x, nw)), Some((dev_x, dw)), via, note].into_iter().zip(hits) {
                let Some((x, w)) = field else { continue };
                for r in ranges.into_iter().map(|r| r.start.min(w)..r.end.min(w)) {
                    restyle(buf, Rect::new(x + r.start as u16, y, r.len() as u16, 1), style);
                }
            }
        }
    }
    if let Some((x, w)) = cur {
        let drawn = app.rows.len().saturating_sub(top).min(height) as u16;
        // The cursor's column is a fainter fill than its row (`COLUMN`), from its header down, on
        // the rows with none of their own, so the row stays the one read and a marked row its blue.
        // Not the line under the rule that says no model is in reach, which is no column's.
        for rows in [Rect::new(x, area.y, w, head.min(2)), Rect::new(x, area.y + head, w, drawn)] {
            cells(buf, rows.intersection(area), |c| {
                if c.bg == Color::Reset {
                    c.bg = COLUMN;
                }
            });
        }
    }
    let level = app.price_level().map(|l| vec![level_label(l)]).unwrap_or_default();
    let bench = if let Input::Menu { col, .. } = &app.input { app.col_bench(*col) } else { None };
    let bench: Vec<String> = bench.into_iter().map(crate::cols::bench_label).collect();
    let not = if let Input::Menu { col, .. } = &app.input { app.left_out(*col) } else { vec![] };
    if let Input::Menu { col, items, list } = &mut app.input {
        let l = Layout { name_x: name_x - area.x, name_w, dev_w, cols, via, notes, first, more, next, seps, bar };
        let picked = match *col {
            1 => &app.store.dev_pick,
            VIA => &app.store.via_pick,
            PRICE => &level,
            _ => &bench,
        };
        dropdown(buf, area, menu_x(area, &l, *col), *col, items, list, picked, &not, faint);
    }
    (more, top > 0, top + height < app.rows.len(), typing)
}

/// Screen column where the dropdown of `col` opens: under its header, or Dev's when scrolled off.
fn menu_x(area: Rect, l: &Layout, col: usize) -> u16 {
    match (col, l.via) {
        (VIA, Some((x, _))) => area.x + x,
        _ => l.cols.iter().find(|c| c.0 + 2 == col).map_or(area.x + l.name_x + l.name_w + GAP, |c| area.x + c.1),
    }
}

/// What Via calls the harness `label` of its dropdown, when not by its name: said after it there.
fn tag(col: usize, label: &str) -> Option<&str> {
    Some(short(label)).filter(|&t| col == VIA && t != label)
}

/// The dropdown's box and its entries' width, or none when fewer than one entry would fit.
fn menu_box(area: Rect, x: u16, col: usize, items: &[(String, usize)]) -> Option<(Rect, (usize, usize))> {
    let tag = |s: &str| tag(col, s).map_or(0, |t| t.len() + 1);
    let label_w = items.iter().map(|(s, _)| s.chars().count() + tag(s)).max().unwrap_or(0);
    let n_w = items.iter().map(|(_, n)| n.to_string().len()).max().unwrap_or(0);
    let n = items.len();
    // A table too short for one entry has the box higher, over the header and the tabs.
    let room = area.height.saturating_sub(1);
    let h = (n as u16 + 2).min(room.max(3));
    let y = (area.y + 1).saturating_sub(h.saturating_sub(room));
    // Room for where you are, when the entries may not all fit.
    let foot = if n + 2 > area.height.saturating_sub(1) as usize { position(n, 0, n).len() + 2 } else { 0 };
    // The ✗ box after the ✓ one, where an entry can be left out.
    let ex = if matches!(col, 1 | PRICE | VIA) { 2 } else { 0 };
    let w = ((label_w + n_w + 8 + ex).max(foot) as u16).min(area.width);
    if h < 3 || y + h > area.bottom() {
        return None;
    }
    // A box cut to the table's width cuts its labels, the counts staying.
    let label_w = label_w.min((w as usize).saturating_sub(n_w + 8 + ex));
    Some((Rect::new(x.saturating_sub(2).min(area.right() - w).max(area.x), y, w, h), (label_w, n_w)))
}

/// The list under a header opened with `d`, each entry with how many models it would show,
/// scrolled so the selection stays in view. Every entry is listed, what the search found
/// underlined. `picked` entries
/// show `✓`, the rest the mark a table row has when off, grey (`faint`) or a shape of its own.
/// Where one can be left out its `✗` follows, as on a table row: red for the ones left out (`not`).
#[allow(clippy::too_many_arguments)]
fn dropdown(
    buf: &mut Buffer,
    area: Rect,
    x: u16,
    col: usize,
    items: &[(String, usize)],
    list: &mut List,
    picked: &[String],
    not: &[String],
    faint: bool,
) {
    let range = list.range();
    // Said in the footer, short as the box keeps its width while typing.
    let none = list.no_match(items.iter().map(|e| e.0.as_str()), true);
    let (query, sel, top) = (list.query.as_str(), list.sel, &mut list.top);
    let len = items.len();
    let Some((rect, (label_w, n_w))) = menu_box(area, x, col, items) else { return };
    let shown = rect.height.saturating_sub(2) as usize;
    *top = list_top(*top, sel, shown).min(len.saturating_sub(shown));
    let top = *top;
    // Where you are, as every box says it.
    let footer = if len > shown { position(top, shown, len) } else { String::new() };
    let footer = if none { " no match ".to_string() } else { footer };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title_bottom(Line::from(footer).style(fg(MUTED)).right_aligned());
    let inner = block.inner(rect);
    // What is behind the box fades, as behind every box.
    restyle(buf, area, Style::new().add_modifier(Modifier::DIM));
    clear(buf, rect);
    block.render(rect, buf);
    for (i, (label, n)) in items.iter().enumerate().skip(top).take(shown) {
        let y = inner.y + (i - top) as u16;
        // Entries keep the colour they have in the table, under the cursor like there.
        let color = match i {
            0 => Color::Reset,
            _ if col == PRICE => LEVEL[i - 1],
            _ if col == 1 || col == VIA => dev_color(label),
            _ => Color::Reset,
        };
        // The cursor runs through the box's border, as in the table.
        if i == sel || range.as_ref().is_some_and(|r| r.contains(&i)) {
            cursor_ends(buf, rect.x, rect.right() - 1, y);
        }
        // Checkboxes as on the table's marks, in the mark's own colour there too, so a picked
        // entry does not read as an empty box in the entry's colour; "all" is ticked while
        // nothing is picked, as it is then what applies.
        let on = if i == 0 { picked.is_empty() && not.is_empty() } else { picked.contains(label) };
        let (unmarked, included) = if faint { ("✓ ", "✗") } else { ("☐ ", "·") };
        let (mark, style) = if on { ("✓ ", fg(MARK).add_modifier(BOLD)) } else { (unmarked, fg(MUTED)) };
        let mut x = put(buf, inner.x + 1, y, mark, 2, style).0;
        if matches!(col, 1 | PRICE | VIA) {
            let (s, style) = match i {
                _ if not.contains(label) => ("✗", fg(BAD).add_modifier(BOLD)),
                0 => (" ", fg(MUTED)),
                _ => (included, fg(MUTED)),
            };
            put(buf, x, y, s, 1, style);
            x += 2;
        }
        let at = x;
        let x = put(buf, x, y, format!("{:<label_w$}  ", truncate(label, label_w)), label_w + 2, fg(color)).0;
        if let Some(t) = tag(col, label).filter(|t| label.len() + 1 + t.len() <= label_w) {
            put(buf, at + label.len() as u16 + 1, y, t, t.len(), fg(MUTED));
        }
        // "all" is never a match.
        let hits = if i == 0 { vec![] } else { found(label, query) };
        for r in hits.into_iter().map(|r| r.start.min(label_w)..r.end.min(label_w)) {
            restyle(buf, Rect::new(at + r.start as u16, y, r.len() as u16, 1), hit_style(fg(color)));
        }
        put(buf, x, y, format!("{n:>n_w$}"), n_w, fg(MUTED));
    }
    vbar(buf, rect.right() - 1, inner.y, (top, shown, len), Some(sel));
}

/// The cursor on row `y`: its fill between the columns `left` and `right`, the borders of the
/// frame or the box, which stay as they are, the one at `right` being the scroll bar's.
fn cursor_ends(buf: &mut Buffer, left: u16, right: u16, y: u16) {
    restyle(buf, Rect::new(left + 1, y, right.saturating_sub(left + 1), 1), FILL);
}

/// `spans` with a cell at each end: under the cursor those are its bars and the spans are on its
/// fill, keeping their colours; else they are blank, so nothing moves when the cursor does.
fn cursor(on: bool, spans: Vec<Span<'static>>) -> Vec<Span<'static>> {
    if !on {
        return [Span::raw(" ")].into_iter().chain(spans).chain([Span::raw(" ")]).collect();
    }
    let fill = spans.into_iter().map(|s| s.patch_style(FILL));
    [Span::styled("▌", EDGE)].into_iter().chain(fill).chain([Span::styled("▐", EDGE)]).collect()
}

/// Where a view is in what it scrolls over: the first row or column shown, how many show, and
/// of how many.
type Scrolled = (usize, usize, usize);

/// What a click on a cell of a scroll bar does, kept in the cell for `more_at` to find, so a
/// box drawn over the bar takes its clicks with its cells: the colour of an underline no cell
/// has, off again before the screen is painted (`recolor`). `kind` is `ARROW` or `TRACK`, plus
/// one for the columns' bar, and `by` how far to go.
fn click(kind: u8, by: isize) -> Color {
    let v = (by.clamp(-0x8000, 0x7fff) + 0x8000) as u16;
    Color::Rgb(kind, (v >> 8) as u8, v as u8)
}
const ARROW: u8 = 0xa0;
const TRACK: u8 = 0xa2;

/// A scroll bar on the `cells` of a border, its track, where not everything shows, as an
/// editor's: an arrow at each end, in the text's colour where there is more that way, which a
/// click on it pages to, and grey where there is not, and between them a thumb as long as the
/// share that shows, three cells at least down a border, and as far along as the view is. Every
/// box that scrolls has these. The row or column `cur` the cursor is on is a block on the thumb:
/// it moves along the thumb with the cursor, and the thumb moves on once it is at its end. A click on the track, or a drag along it, takes the cursor there, or the view where
/// there is no cursor (`more_at`).
/// Where the cursor stops at some lines only, as on the keys', `stops` are those lines, and a
/// click moves it by as many stops as take it to the line clicked.
fn scrollbar(
    buf: &mut Buffer,
    cells: &[(u16, u16)],
    across: bool,
    (top, shown, n): Scrolled,
    cur: Option<usize>,
    stops: &[usize],
    seen: usize,
) {
    if shown >= n {
        return;
    }
    // Along a border an arrow has a blank cell on each side, where there is room, as the lines
    // of a screen part the ones down a border from what is above and below them.
    let pad = across && cells.len() >= 9;
    let cells = if pad {
        for i in [0, 2, cells.len() - 3, cells.len() - 1] {
            if let Some(cell) = buf.cell_mut(cells[i]) {
                cell.set_symbol(" ");
            }
        }
        &cells[1..cells.len() - 1]
    } else {
        cells
    };
    let (Some(&first), Some(&last)) = (cells.first(), cells.last()) else { return };
    // The thumb is a heavy line on the border's light one, and the cursor's cell a block on it.
    // It moves by whole cells: with half a cell at an end, and the block over one, it looked
    // longer and shorter as it went.
    let [back, on, whole] = if across { ["◀", "▶", "━"] } else { ["▲", "▼", "┃"] };
    let kind = u8::from(across);
    let mut set = |(x, y): (u16, u16), glyph: Option<(&str, Style)>, to: Option<Color>| {
        let Some(cell) = buf.cell_mut((x, y)) else { return };
        // The border is the bar's, grey under the thumb in a box too: a row's fill stops before it.
        cell.set_style(fg(MUTED).bg(Color::Reset).remove_modifier(BOLD));
        if let Some((glyph, style)) = glyph {
            cell.set_symbol(glyph).set_style(style);
        }
        cell.underline_color = to.unwrap_or(Color::Reset);
    };
    let track = if pad { &cells[2..cells.len() - 2] } else { &cells[1..cells.len().max(2) - 1] };
    if !track.is_empty() {
        let slots = track.len();
        let least = if across { 1 } else { 3 };
        let len = (shown * slots).div_ceil(n).clamp(least.min(slots), slots);
        // At an end of the track only when the view is at that end.
        let (room, steps) = (slots - len, n - shown);
        let start = (top.min(steps) * room + steps / 2) / steps;
        let start = if room > 1 { start.clamp(usize::from(top > 0), room - usize::from(top < steps)) } else { start };
        let thumb = start..start + len;
        // In the thumb while the cursor is in view, as far along it as along the view.
        let mark = cur.map(|c| match c.checked_sub(top) {
            Some(k) if k < seen => {
                // From the thumb's first cell, on the first row or column in view, to its last.
                let (lo, hi) = (start, start + len - 1);
                lo + (k * (hi - lo) + (seen - 1) / 2) / (seen - 1).max(1)
            }
            _ => (c * track.len() / n).min(track.len() - 1),
        });
        for (i, &at) in track.iter().enumerate() {
            let part = thumb.contains(&i);
            // Where a click here goes: the cursor as far down the list as the cell is down the
            // track, or with no cursor the view, the thumb's middle on the cell.
            let by = match cur {
                Some(_) if Some(i) == mark => 0,
                Some(c) => {
                    let to = i * (n - 1) / (track.len() - 1).max(1);
                    // The last stop at or before a line, the first for a line above them all.
                    let stop = |l: usize| stops.partition_point(|&s| s <= l).saturating_sub(1) as isize;
                    if stops.is_empty() { to as isize - c as isize } else { stop(to) - stop(c) }
                }
                None if part || room == 0 => 0,
                // In half cells, the thumb's middle on the cell's.
                None => {
                    (((2 * i + 1).saturating_sub(len).min(2 * room) * steps + room) / (2 * room)) as isize
                        - top as isize
                }
            };
            let glyph = match part {
                _ if Some(i) == mark => Some(("█", AT)),
                true => Some((whole, THUMB)),
                false => None,
            };
            // Every cell of the track, the cursor's too, which goes nowhere: a drag is held to
            // the track's ends by them (`along`).
            set(at, glyph, Some(click(TRACK + kind, by)));
        }
    }
    // The one with more to go to last, where a single cell has both.
    for live in [false, true] {
        for (at, glyph, more, by) in [(first, back, top > 0, -1), (last, on, top + shown < n, 1)] {
            if more == live {
                let style = if live { AT } else { fg(MUTED) };
                set(at, Some((glyph, style)), live.then(|| click(ARROW + kind, by)));
            }
        }
    }
}

/// The rows' bar, on the right border column `x` from row `y` down the rows that show.
fn vbar(buf: &mut Buffer, x: u16, y: u16, at: Scrolled, cur: Option<usize>) {
    vbar_on(buf, x, y, at, cur, &[]);
}

/// `vbar` where the cursor stops at the lines `stops` only (`scrollbar`).
fn vbar_on(buf: &mut Buffer, x: u16, y: u16, at: Scrolled, cur: Option<usize>, stops: &[usize]) {
    let cells: Vec<_> = (y..y.saturating_add(at.1 as u16)).map(|y| (x, y)).collect();
    scrollbar(buf, &cells, false, at, cur, stops, at.1);
}

/// The columns' bar, on the cells `xs` of the bottom border `y`.
/// `seen` of them are in view, which is not `at`'s share where their widths differ.
fn hbar(buf: &mut Buffer, y: u16, xs: Range<u16>, at: Scrolled, cur: Option<usize>, seen: usize) {
    let cells: Vec<_> = xs.map(|x| (x, y)).collect();
    scrollbar(buf, &cells, true, at, cur, &[], seen);
}

/// A solid label like a bar module; returns the column after it.
fn pill(buf: &mut Buffer, x: u16, y: u16, text: &str, color: Color, max: u16) -> u16 {
    put(buf, x, y, format!(" {text} "), max as usize, fg(Color::Black).bg(color).add_modifier(BOLD)).0
}

/// The status bar's left side, joined with " · ": what filters the models and what was last done.
/// No count of them: the rows are numbered and the tab says which are shown.
fn parts(app: &App) -> Vec<Line<'static>> {
    let part = |s: String, c: Color| Line::styled(s, fg(c));
    let mut parts = vec![];
    if stale(app) {
        parts.push(part(data_age(&app.data), BAD));
    }
    // The marks of models the data has, as S, C and u count them.
    let selected = format!("{} selected", app.marked_shown);
    if app.any_marked() && app.only != Some(MARKED) {
        parts.push(part(selected.clone(), MARK));
    }
    // The one of `S` `F` `E` that is on.
    let only = [(selected.as_str(), MARK), ("★ favorites", STAR), ("✗ excluded", BAD)];
    if let Some(i) = app.only {
        let (name, color) = only[i - MARKED];
        parts.push(part(format!("{name} only"), color));
    }
    // The tasks the model under the cursor is the favorite for, each ★ in its task's colour:
    // the row's single ★ does not say which.
    if let Some(m) = app.current() {
        // Once per task however many of its tiers it is for, so a few tasks still leave room.
        let mut tasks: Vec<String> =
            app.store.favorite_for(&m.key).iter().map(|s| s.split(':').next().unwrap_or(s).to_string()).collect();
        tasks.dedup();
        if !tasks.is_empty() {
            let spans = tasks.iter().enumerate().map(|(i, t)| {
                Span::styled(format!("{}★ {t}", if i > 0 { " " } else { "" }), fg(task_color(t)).add_modifier(BOLD))
            });
            parts.push(Line::from(spans.collect::<Vec<_>>()));
        }
    }
    // Why `E` shows a model with a grey ✗: the filter that hides it, which the row does not say.
    if let Some(by) = app.hidden_by() {
        parts.push(part(format!("hidden: {by}"), MUTED));
    }
    // The filters the lines after the tab that is on have no place for. A panel says them where
    // they narrow it, recommend on its `from` line, and the others show what they do whatever they are.
    for said in filters(app).1.into_iter().filter(|_| app.view == View::Table) {
        if said.iter().any(|(_, f)| !app.unfilter_at.iter().any(|u| u.1 == *f)) {
            parts.push(part(said.into_iter().map(|p| p.0).collect::<Vec<_>>().join(","), Color::Yellow));
        }
    }
    if !app.status.is_empty() {
        parts.push(part(app.status.clone(), if app.failed { BAD } else { GOOD }));
    }
    parts
}

/// `s` cut with a `…` to `n` cells on screen, where a wide letter takes two.
fn truncate_cells(s: &str, n: usize) -> String {
    let mut s = truncate(s, n);
    while Span::raw(&s).width() > n {
        s = truncate(&s, s.chars().count() - 1);
    }
    s
}

/// A filter being typed: its label, its text, the cursor's byte offset in it and its unit.
type Typed<'a> = (String, &'a str, usize, &'static str);

/// A filter as the line after the tab says it: its parts, each with the filter its × drops. A
/// list of more than one entry picked or left out in a dropdown has a part per entry, the first
/// after its kind, as `Via≠omp` `pi`, which its parts joined by a `,` say whole.
type Said = Vec<(String, Filter)>;

/// The search or the bound being typed in the table, as its label, its text, the cursor's byte
/// offset in it and its unit, then the search, the task and what the filters exclude, as the
/// CLI's note says it: the bounds the TUI's own, as one on a benchmark picked is. `c` clears them all.
fn filters(app: &App) -> (Option<Typed<'_>>, Vec<Said>) {
    let searching = matches!(app.input, Input::Search { .. }) && !app.overlay_search();
    let typed = match &app.input {
        Input::Search { cur, .. } if searching => Some(("/".to_string(), app.query.as_str(), *cur, "")),
        Input::Bound { col, min, text, cur } => {
            let label = format!("{}{}", app.bound_name(*col), if *min { "≥" } else { "≤" });
            Some((label, text.as_str(), *cur, bound_unit(*col)))
        }
        _ => None,
    };
    let query = (!app.query.is_empty() && !searching).then(|| vec![(format!("/{}", app.query), Filter::Query)]);
    let task = app.task.map(|t| vec![(format!("best for {} per price", t.name), Filter::Task)]);
    let picks = crate::view::picks_said(&app.store).into_iter().map(|(p, s)| {
        let l = crate::view::pick_list(&app.store, p);
        if l.len() < 2 {
            return vec![(s, Filter::Pick(p))];
        }
        let kind = &s[..s.len() - l.join(",").len()];
        let part =
            |(i, e): (usize, &String)| (if i == 0 { format!("{kind}{e}") } else { e.clone() }, Filter::Entry(p, i));
        l.iter().enumerate().map(part).collect()
    });
    let hide = &app.store.hide;
    let bounds = app.bounds.iter().filter(|b| crate::cols::bound_applies(b.0, hide));
    let bounds = bounds.map(|&(col, lo, hi)| {
        vec![(
            crate::view::bound_said(app.bound_name(col), col, lo, hi, app.col_bench(col)),
            Filter::Bound(col, lo.is_finite()),
        )]
    });
    (typed, query.into_iter().chain(task).chain(picks).chain(bounds).collect())
}

/// Ctx is bounded in thousands of tokens, as its cells read, `Ctx≥200k`, and Via by the
/// download's size in GB, `size≤8 GB`.
fn bound_unit(col: usize) -> &'static str {
    match col {
        VIA => " GB",
        _ if crate::cols::numeric(col).is_some_and(|c| c.id == "ctx") => "k",
        _ => "",
    }
}

/// "data 3h old", or "no data" before a new source's first download.
fn data_age(d: &Data) -> String {
    if d.fetched == 0 { "no data".into() } else { format!("data {} old", age(d.age())) }
}

/// The pill's label and colour, where the keys mean something else than the screen says: text
/// being typed, a highlighted range, a question. A panel has its tab and a list its title.
fn mode(app: &App) -> Option<(&'static str, Color)> {
    const TYPING: Color = Color::Blue;
    Some(match &app.input {
        Input::Search { .. } => ("SEARCH", TYPING),
        Input::Menu { list, .. } | Input::Choose { list, .. } if list.typing => ("SEARCH", TYPING),
        Input::Note { .. } => ("NOTE", TYPING),
        Input::Bound { .. } => ("BOUND", TYPING),
        Input::Cap { .. } => ("TIER", TYPING),
        Input::Task(_) => ("TASK", TYPING),
        Input::Bind { .. } => ("BIND", TYPING),
        Input::Menu { list, .. } | Input::Choose { list, .. } if list.visual.is_some() => ("HIGHLIGHT", Color::Yellow),
        Input::None if app.view == View::Table && app.selecting() => ("HIGHLIGHT", Color::Yellow),
        Input::Upgrade => ("UPGRADE", Color::Yellow),
        Input::Quit => ("QUIT", Color::Red),
        Input::Unfavorite => ("UNFAVORITE", Color::Red),
        Input::Unexclude => ("UNEXCLUDE", Color::Red),
        Input::DeleteTask(_) => ("DELETE", Color::Red),
        Input::Reset => ("RESET", Color::Red),
        Input::Menu { .. } | Input::Choose { .. } | Input::None => return None,
    })
}

/// The column the status bar's text starts at: after the pill and a space, else after a space.
fn bar_start(app: &App) -> u16 {
    mode(app).map_or(1, |(m, _)| m.chars().count() as u16 + 3)
}

/// Whether the note being written was drawn in its place, the table's Notes cell or the
/// details' `note:` line, rather than in the status bar: compare and recommend show no note, `|`
/// may leave Notes out, a narrow table has no room for it and its row may be scrolled off.
fn note_in_place(app: &App) -> bool {
    matches!(app.input, Input::Note { .. }) && app.written_at.is_some()
}

/// Whether the search or a bound being typed is written in its place: the table's on the line
/// after the tab that is on, a panel's on its box's top line.
fn filter_in_place(app: &App) -> bool {
    matches!(app.input, Input::Search { .. } | Input::Bound { .. }) && app.written_at.is_some()
}

/// Whether the open list's search, typed or kept, is on its box's top line.
fn list_search_in_place(app: &App) -> bool {
    app.open_list().is_some_and(|l| l.typing || !l.query.is_empty()) && app.written_at.is_some()
}

/// A box's search on its top line after its title, if it has one, ` /opus `, in the yellow a
/// match is, with the text cursor while `cur` is its byte offset. The cells it took and the
/// cursor, or none where the line has no room: the status bar has it then.
fn border_search(
    buf: &mut Buffer,
    rect: Rect,
    title: &str,
    query: &str,
    cur: Option<usize>,
) -> Option<(Rect, Option<(u16, u16)>)> {
    // The title as `overlay` puts it, ` theme? `, then a line.
    let title_w =
        if title.is_empty() { 0 } else { Span::raw(title).width().min(usize::from(rect.width.saturating_sub(4))) + 3 };
    let start = usize::from(rect.x) + 1 + title_w;
    let room = usize::from(rect.right()).saturating_sub(2).saturating_sub(start);
    if room < 8 {
        return None;
    }
    let (shown, at) = in_view(2, query, cur.unwrap_or(query.len()), room - 1);
    let text = format!(" /{shown} ");
    put(buf, start as u16, rect.y, &text, room, fg(MATCH));
    let cursor = cur.map(|_| ((start + 2 + at) as u16, rect.y));
    Some((Rect::new(start as u16, rect.y, Span::raw(&text).width() as u16, 1), cursor))
}

/// Whether text is written on its entry, a note in its place, a tier's cap or a task of your own:
/// the status bar has only its keys, which a click presses, every other key typing.
fn written_in_place(app: &App) -> bool {
    note_in_place(app) || filter_in_place(app) || matches!(app.input, Input::Cap { .. } | Input::Task(_))
}

/// The note being written in the table's Notes cell: its model's key, its text and its cursor.
fn note_in_table(app: &App) -> Option<(&str, &str, usize)> {
    match &app.input {
        Input::Note { key, text, cur, .. } if app.view == View::Table => Some((key, text, *cur)),
        _ => None,
    }
}

/// The cell a note is written in in the table, and its text cursor.
type NoteCell = (Rect, (u16, u16));

/// Notes is never narrower than this, so it is the least a note is written in.
const NOTE_MIN: usize = 6;

/// `K`: every key the status bar has, as it has them, in a list to pick one from.
fn open_keys(app: &mut App, width: u16) {
    let bound = |h: &str| {
        let (key, what) = split_hint(h);
        format!("{}{what}", bound_keys(key, &app.store.keys))
    };
    let keys = bar_hints(app, width).iter().map(|h| (bound(h), hint_key(h))).collect();
    app.list_keys(keys);
}

/// What `q`, `U`, `D`, `X` and `Z` ask: the hint of the key that confirms, in its default key,
/// and the question.
fn question(app: &App) -> Option<(&'static str, String)> {
    Some(match &app.input {
        Input::Quit => ("q quit", "quit?".into()),
        Input::Upgrade => ("U upgrade", format!("upgrade to v{}?", app.data.update()?)),
        Input::Unfavorite => ("D unfavorite all", "unfavorite every model?".into()),
        Input::DeleteTask(t) => ("D delete", format!("delete {t}?")),
        Input::Reset => ("Z reset keys", "put every key back to its default?".into()),
        Input::Unexclude if app.filters_exclude() => {
            ("X unexclude all", "unexclude every model, hidden ones included?".into())
        }
        Input::Unexclude => ("X unexclude all", "unexclude every model?".into()),
        _ => return None,
    })
}

/// What follows the key in a question's box, which a click on confirms too.
const CONFIRMS: &str = " confirms";

/// The line of a question's box, `key` confirming it.
fn ask_line(key: &str) -> Line<'static> {
    let key = Span::styled(key.to_string(), fg(KEY).add_modifier(BOLD));
    Line::from(vec![key, Span::raw(CONFIRMS), Span::raw(" · any other key cancels")])
}

/// The prompt in the status bar: its label, the text being typed and the cursor's byte offset in it.
fn prompt(app: &App) -> Option<(String, &str, usize)> {
    match &app.input {
        Input::Search { .. } | Input::Bound { .. } if filter_in_place(app) => None,
        // Its search on its box, the bar names the dropdown.
        Input::Menu { col, .. } if list_search_in_place(app) => Some((format!("{} ▾", base_col_name(*col)), "", 0)),
        Input::Search { cur, .. } => {
            let q = if app.overlay_search() { &app.overlay_query } else { &app.query };
            Some(("/".to_string(), q, *cur))
        }
        Input::Note { .. } if note_in_place(app) => None,
        Input::Note { text, cur, .. } => Some(("note: ".to_string(), text, *cur)),
        Input::Bound { col, min, text, cur } => {
            Some((format!("{} {} ", app.bound_name(*col), if *min { "≥" } else { "≤" }), text, *cur))
        }
        Input::Menu { col, list, .. } => Some(match (list.typing, list.query.is_empty()) {
            (false, true) => (format!("{} ▾", base_col_name(*col)), &list.query, list.cur),
            _ => (format!("{} ▾ /", base_col_name(*col)), &list.query, list.cur),
        }),
        // Its title is on its box.
        Input::Choose { list, .. } => Some(("/".to_string(), &list.query, list.cur)),
        Input::Quit
        | Input::Upgrade
        | Input::Unfavorite
        | Input::Unexclude
        | Input::Reset
        | Input::DeleteTask(_)
        | Input::Bind { .. }
        // Written on its line (`recommend`).
        | Input::Cap { .. }
        | Input::Task(_)
        | Input::None => None,
    }
}

/// What the status bar says under a question in a box, or a choice list with no search: what a
/// pick or a key did or could not do, which the next key clears, as a pick that opens another
/// list says what it saved, else the start's warning.
fn said(app: &App) -> Option<(&str, Style)> {
    let status = (!app.status.is_empty()).then(|| (app.status.as_str(), if app.failed { fg(BAD) } else { fg(GOOD) }));
    status.or(app.store.warning.as_deref().map(|w| (w, fg(BAD))))
}

/// Whether the status bar says `said`, and no prompt.
fn saying(app: &App) -> bool {
    matches!(
        &app.input,
        Input::Quit
            | Input::Upgrade
            | Input::Unfavorite
            | Input::Unexclude
            | Input::Reset
            | Input::DeleteTask(_)
            | Input::Choose { list: List { typing: false, .. }, .. }
    ) && app.open_list().is_none_or(|l| l.query.is_empty())
        || matches!(app.input, Input::Choose { .. }) && list_search_in_place(app)
}

/// The keys the status bar has after its text starting at `x`, a prompt or `said` under a
/// choice list, in a bar ending at `right`, and the column they start at.
fn bar_keys(app: &App, x: u16, right: u16) -> Option<(String, u16)> {
    let label = match prompt(app) {
        _ if saying(app) && !matches!(app.input, Input::Choose { .. }) => return None,
        _ if saying(app) => said(app).map_or(String::new(), |s| s.0.to_string()),
        Some((label, ..)) => label,
        None => return None,
    };
    prompt_keys(app, x, &label, right)
}

/// The keys the prompt has after its text, its `label` starting at `x` in a bar ending at
/// `right`, and the column they start at. Those that would leave the label and a few typed
/// cells too little room drop from the front, as the table's hints do (`fit_keys`).
fn prompt_keys(app: &App, x: u16, label: &str, right: u16) -> Option<(String, u16)> {
    let hint = prompt_hint(app)?;
    let width = |s: &str| Span::raw(s).width();
    let room = usize::from(right).saturating_sub(usize::from(x) + width(label) + 9);
    let hint = fit_keys(&hint.split("  ").collect::<Vec<_>>(), room, app.lists_keys()).join("  ");
    let w = width(&hint);
    (w > 0 && w <= room).then(|| (hint, right - (w as u16 + 1)))
}

/// Every key a prompt or a list has in the status bar.
fn prompt_hint(app: &App) -> Option<String> {
    Some(match &app.input {
        Input::Choose { .. } => choose_keys(app)?,
        Input::Menu { col, list, .. } => {
            let keys = match *col {
                _ if list.typing => "↓ ↑ match  enter apply  esc cancel",
                _ if list.visual.is_some() => "↓ ↑ extend  space enter toggle  e leave out  esc cancel",
                1 | VIA => "/ search  v range  space enter toggle  e leave out  esc close",
                PRICE => "/ search  space enter toggle  e leave out  esc close",
                _ => "/ search  space enter toggle  esc close",
            };
            // Not under a range, which esc cancels first and whose keys have no search.
            if list.query.is_empty() || list.typing || list.visual.is_some() { keys.into() } else { kept_hint(keys) }
        }
        _ => "enter apply  esc cancel".into(),
    })
}

/// A prompt's keys from `x` on row `y`, in their colour, as in the hints of the table's bar.
fn put_keys(buf: &mut Buffer, app: &App, hint: &str, mut x: u16, y: u16) {
    let width = |s: &str| Span::raw(s).width();
    for part in hint.split("  ") {
        let (key, what) = split_hint(part);
        let key = bound_keys(key, &app.store.keys);
        x = put(buf, x, y, &key, width(&key), fg(KEY).add_modifier(BOLD)).0;
        x = put(buf, x, y, what, width(what), fg(MUTED)).0 + 2;
    }
}

/// Returns the cursor column while a search, note or bound is being typed.
fn status(buf: &mut Buffer, area: Rect, app: &App) -> Option<u16> {
    let width = area.width as usize;
    let mode = mode(app);
    let end = mode.map_or(area.x, |(mode, color)| pill(buf, area.x, area.y, mode, color, area.width));
    let mut x = end + 1;
    if saying(app) {
        // The question is in a box in the middle of the screen. Under it `said`, and a list's
        // keys on the right, as when its search is typed, or the key that confirms the question
        // where the hint that asked it was.
        let keys = bar_keys(app, x, area.right()).or_else(|| {
            question(app).map(|(hint, _)| (hint.to_string(), area.x + asked_spot(app, area.width, hint).0))
        });
        let room = keys.as_ref().map_or(area.right(), |k| k.1.saturating_sub(1)).saturating_sub(x);
        if let Some((w, style)) = said(app) {
            put(buf, x, area.y, w, usize::from(room), style);
        }
        if let Some((hint, hx)) = keys {
            put_keys(buf, app, &hint, hx, area.y);
        }
        return None;
    }
    if let Some((label, typed, cur)) = prompt(app) {
        // The number stays as typed until enter, with its unit after it.
        let unit = match app.input {
            Input::Bound { col, .. } => bound_unit(col),
            _ => "",
        };
        let typing = match &app.input {
            Input::Menu { list, .. } | Input::Choose { list, .. } => list.typing && !list_search_in_place(app),
            _ => true,
        };
        let width = |s: &str| Span::raw(s).width();
        let keys = bar_keys(app, x, area.right());
        let hx = keys.as_ref().map_or(area.right(), |k| k.1);
        // Text too long for the room scrolls sideways, so the cursor stays in view.
        let room = usize::from(hx.saturating_sub(x));
        let (shown, at) = in_view(width(&label) + width(unit), typed, cur, room);
        put(buf, x, area.y, format!("{label}{shown}{unit}"), room, Style::new());
        if let Some((hint, hx)) = &keys {
            put_keys(buf, app, hint, *hx, area.y);
        }
        let cx = x + (width(&label) + at) as u16;
        return typing.then_some(cx.min(hx.saturating_sub(1)));
    }
    let parts = parts(app);
    // Key hints fill what the left side leaves free; whole hints drop from the front on
    // narrow terminals, `K all keys` the last to go (`fit_keys`).
    let (hints, start) = hint_layout(app, &parts, area.width);
    let limit = (area.x + start).saturating_sub(1);
    for (i, line) in parts.iter().enumerate() {
        if i > 0 {
            x = put(buf, x, area.y, " · ", limit.saturating_sub(x) as usize, fg(MUTED)).0;
        }
        for span in &line.spans {
            let style = line.style.patch(span.style);
            x = put(buf, x, area.y, &span.content, limit.saturating_sub(x) as usize, style).0;
        }
    }
    // Hints: the key in colour, what it does in plain text.
    let mut x = area.x + start;
    for (i, hint) in hints.iter().enumerate() {
        if *hint == SEP {
            x = put(buf, x, area.y, SEP, width, fg(MUTED)).0;
        } else {
            let (key, what) = split_hint(hint);
            x = put(buf, x, area.y, bound_keys(key, &app.store.keys), width, fg(KEY).add_modifier(BOLD)).0;
            x = put(buf, x, area.y, what, width, Style::new()).0;
        }
        if i + 1 < hints.len() {
            x = put(buf, x, area.y, "  ", width, Style::new()).0;
        }
    }
    // The last hint stays however narrow the bar: where it ran over the pill, the pill wins.
    if let Some((mode, color)) = mode
        && area.x + start < end
    {
        pill(buf, area.x, area.y, mode, color, area.width);
    }
    None
}

/// How a search hit is drawn, as in the table: yellow, bold and underlined.
fn hit_style(style: Style) -> Style {
    style.fg(MATCH).add_modifier(BOLD | Modifier::UNDERLINED)
}

/// `line` with what the search `query` found in it drawn as hits, across its spans as it reads.
fn lit(line: Line<'static>, query: &str) -> Line<'static> {
    let r = found(&line.to_string(), query);
    lit_at(line, &r)
}

/// `line` with the chars `r` covers, counted from its start, drawn as search hits.
fn lit_at(mut line: Line<'static>, r: &[Range<usize>]) -> Line<'static> {
    if r.is_empty() {
        return line;
    }
    let outer = line.style;
    // Each span's chars, counted from the line's start.
    let mut at = 0;
    line.spans = std::mem::take(&mut line.spans)
        .into_iter()
        .flat_map(|span| {
            let hit = hit_style(outer.patch(span.style));
            let mut out: Vec<Span<'static>> = vec![];
            for c in span.content.chars() {
                let style = if r.iter().any(|r| r.contains(&at)) { hit } else { span.style };
                at += 1;
                match out.last_mut() {
                    Some(last) if last.style == style => last.content.to_mut().push(c),
                    _ => out.push(Span::styled(c.to_string(), style)),
                }
            }
            out
        })
        .collect();
    line
}

/// `span` with what the search `query` found in it drawn as hits.
fn lit_span(span: Span<'static>, query: &str) -> Vec<Span<'static>> {
    lit(Line::from(span), query).spans
}

/// The hints while a task is written, in its name and in what it is about: enter goes from the
/// name to what it is about, and there saves both.
const TASK_HINTS: [[&str; 3]; 2] =
    [["enter description", "tab other field", "esc cancel"], ["enter apply", "tab other field", "esc cancel"]];

/// `TASK_HINTS` for the field the cursor is in, in recommend.
fn field_hints(input: &Input) -> [&'static str; 3] {
    let about = matches!(input, Input::Task(Edit { what: What::Task { about: true, .. }, .. }));
    TASK_HINTS[usize::from(about)]
}

/// What stays of an entry of a list before the text written on it: the `+` of the one that
/// names a new task, and the harness before its folder.
fn edit_prefix(e: &Edit) -> String {
    match &e.what {
        What::Task { was: None, .. } => " + ".into(),
        What::Task { .. } => " ".into(),
        What::Dir(cmd, ..) => format!(" {} in ", cmd[0]),
    }
}

/// A harness's colour, grey when it is left out in the Via dropdown (`out`): the model shows for
/// its others. The table, `x`, the details and compare all say it so.
fn via_color(out: &[String], h: &str) -> Color {
    if out.iter().any(|x| x == h) { MUTED } else { dev_color(h) }
}

/// The harness a model runs on (`H`) in Via: dark on `c`, its colour, so it stands out of the list.
fn chip(c: Color) -> Style {
    fg(Color::Black).bg(c).add_modifier(BOLD)
}

/// `said`, `view::via`'s text for `m`, in `style`, a harness left out in the Via dropdown grey
/// and the one it runs on (`H`) a `chip`, as in the table.
fn via_spans(m: &Model, any: bool, get: bool, said: &str, store: &Store, style: Style) -> Vec<Span<'static>> {
    let harnesses = crate::view::via_harnesses(m, any, get);
    let Some(rest) = said.strip_prefix(&*harnesses.join(", ")) else {
        return vec![Span::styled(said.to_string(), style)];
    };
    let runs = runs_on(store, m);
    let mut spans = vec![];
    for (i, h) in harnesses.into_iter().enumerate() {
        spans.extend((i > 0).then(|| Span::styled(", ", style)));
        let c = via_color(&store.via_not, h);
        let style = match (runs == Some(h), c == MUTED) {
            (true, _) => style.patch(chip(c)),
            (_, true) => style.fg(MUTED),
            _ => style,
        };
        spans.push(Span::styled(h.to_string(), style));
    }
    spans.push(Span::styled(rest.to_string(), style));
    spans
}

/// An entry written in place, `prefix` before it, in `room` cells, and the column of the text
/// cursor in it. A folder is one field. A task is two, its name in the style `name` and then what
/// it is about. The field the cursor is in scrolls sideways to keep it in view, what is past
/// `room` is cut, so the entry keeps its box's width, and an empty field says in grey what to
/// write there. What it is about starts at cell `about_at` where the name leaves room for it.
fn edit_line(e: &Edit, prefix: Span<'static>, name: Style, room: usize, about_at: usize) -> (Line<'static>, usize) {
    // What shows of a field, or what to write there in grey while it is empty, in `cells` cells.
    let field = |text: &str, shown: &str, cells: usize, empty: &str, style: Style| match text {
        "" => Span::styled(fit(empty, cells).to_string(), fg(MUTED)),
        _ => Span::styled(shown.to_string(), style),
    };
    // A cell is kept at the end for the text cursor.
    let (lead, room) = (prefix.width(), room.saturating_sub(1));
    let Some((n, a)) = e.fields() else {
        let (shown, x) = in_view(lead, &e.text, e.cur, room);
        let text = field(&e.text, shown, room.saturating_sub(lead), "a folder", Style::new());
        return (Line::from(vec![prefix, text]), lead + x);
    };
    let on_about = matches!(e.what, What::Task { about: true, .. });
    // While what it is about is written, the name takes half the room at most, so that has some.
    let n_room = room.saturating_sub(lead) / if on_about { 2 } else { 1 };
    let (n_shown, n_x) = if on_about { (fit(n, n_room), 0) } else { in_view(lead, n, e.cur, room) };
    let n_span = field(n, n_shown, n_room, "a name", name);
    // One space between them at least.
    let before = (lead + n_span.width() + 1).max(about_at);
    let a_room = room.saturating_sub(before);
    let (a_shown, a_x) = if on_about { in_view(before, a, e.cur, room) } else { (fit(a, a_room), 0) };
    let a = field(a, a_shown, a_room, "a description", Style::new());
    let x = if on_about { before + a_x } else { lead + n_x };
    let gap = Span::raw(" ".repeat(before - lead - n_span.width()));
    (Line::from(vec![prefix, n_span, gap, a]), x)
}

/// The cells a box of `f`'s grid takes along its row: the cursor's bars around the mark, and
/// the gap to the next.
const BOX_W: usize = 6;

/// How wide the names of `f`'s grid are: its boxes start two cells after. In `room` cells too
/// few for the longest name and every box, the names are cut, so the last box stays on screen.
/// ponytail: under 32 columns a name is cut to its `…` alone, and the line under the grid names
/// the box; boxes closer together if that turns out to be used.
fn fav_name_w(items: &[(String, Effect)], room: usize) -> usize {
    let w = items.iter().map(|(label, _)| Span::raw(label.as_str()).width()).max().unwrap_or(0);
    w.min(room.saturating_sub(BOXES * BOX_W + 1)).max(1)
}

/// The keys of an open choice list or `f`'s grid, for the status bar: the search's while one
/// is typed, `n N` and esc's clear while one is kept, and a range's while `v` highlights one,
/// whose esc cancels it and not the search.
fn choose_keys(app: &App) -> Option<String> {
    let Input::Choose { kind, items, list, .. } = &app.input else { return None };
    let keys = match (&list.edit, kind) {
        (Some(Edit { what: What::Task { about, .. }, .. }), _) => {
            return Some(TASK_HINTS[usize::from(*about)].join("  "));
        }
        (Some(_), _) => return Some("tab complete  enter opens  esc back".into()),
        _ if list.typing => return Some("↓ ↑ match  enter apply  esc cancel".into()),
        _ if list.visual.is_some() => return Some("↓ ↑ extend  space enter opens all  esc cancel".into()),
        // `T` is said once there is a task of your own. `↓ ↑`, enter and esc work too, left
        // unsaid: with them the keys are wider than 80 columns hold.
        (_, Kind::Fav) if items.iter().any(|(_, e)| matches!(e, Effect::Fav(_, t) if fit::task(t).is_none())) => {
            "/ search  space toggle  H model's harness  T edit"
        }
        (_, Kind::Fav) => "/ search  space enter toggle  H model's harness  esc f close",
        (_, Kind::Open) => "/ search  v range  space enter opens  esc o close",
        (_, Kind::Cols) => "/ search  space enter toggle  esc | close",
        (_, Kind::Theme) => "↓ ↑ preview  / search  space enter saves  esc t close",
        (_, Kind::Pick) => "/ search  space enter picks  esc close",
        (_, Kind::Harness) => "/ search  space enter picks  esc P close",
        (_, Kind::PickedVia) => "/ search  space enter picks  esc skips",
        (_, Kind::Bench) => "/ search  space enter picks  esc B close",
        (_, Kind::Via) => "/ search  space enter picks  esc back",
        (_, Kind::Launch) => "/ search  space enter opens  esc x close",
        (_, Kind::Keys) => "/ search  space enter presses  esc K close",
    };
    Some(if list.query.is_empty() { keys.into() } else { kept_hint(keys) })
}

/// A list's keys while its search is kept, as enter keeps it: `n` `N` go to the matches and esc
/// clears it.
fn kept_hint(hint: &str) -> String {
    let hint = hint.replace("/ search", "n N match");
    match hint.rsplit_once("  esc") {
        Some((keys, _)) => format!("{keys}  esc clear"),
        None => hint,
    }
}

/// `f`'s grid: the tiers' heading, a row per task with a box for each tier,
/// `✓` where the model is the favorite, `●` where another is, `☐` where none and `×` on a tier
/// it is dearer than, which cannot take it (`view::over_cap`), bold where it is the favorite
/// all the same, a cap lowered after it, the entry that
/// names a new task, what the box under the cursor holds, and the keys. Read from the store at
/// each draw, so the boxes follow a change made anywhere.
fn fav_lines(app: &App, items: &[(String, Effect)], list: &List, room: usize) -> Vec<Line<'static>> {
    let query = list.query.as_str();
    let w = fav_name_w(items, room);
    let head: String = crate::tiers::TIERS.iter().map(|t| format!(" {:<1$}", t.0, BOX_W - 1)).collect();
    let mut lines = vec![Line::from(format!(" {:w$} {head}", "").trim_end().to_string()).style(fg(MUTED))];
    // The grid is for one model: looked up once, not per box.
    let key = items.iter().find_map(|(_, e)| if let Effect::Fav(k, _) = e { Some(k) } else { None });
    let model = key.and_then(|k| app.data.models.iter().find(|m| m.key == *k));
    let runs = model.and_then(|m| runs_on(&app.store, m));
    // What the box of `task` at `col` holds, said under the grid, and the harness its favorite
    // runs on after it, in its colour as in recommend.
    let holds = |task: &str, col: usize| {
        let slot = box_slot(task, col);
        let over = model.and_then(|m| crate::view::over_cap(&app.store, &slot, m));
        let fav = app.store.favorite(&slot);
        let mine = fav.is_some() && fav == key.map(String::as_str);
        let name = |k: &str| app.data.models.iter().find(|m| m.key == k).map_or(k.to_string(), |m| m.name.clone());
        let text = match (fav, &over) {
            (Some(_), Some(why)) if mine => format!("{slot}: unused, {why}, space clears it"),
            (Some(k), _) if mine => format!("{slot}: {}", name(k)),
            (Some(k), _) => format!("{slot}: the favorite is {}", name(k)),
            (None, Some(why)) => format!("{slot}: {why}"),
            (None, None) => format!("{slot}: no favorite"),
        };
        (text, runs.filter(|_| mine && over.is_none()))
    };
    // The row being written and its name's style, drawn once the others are, in their width.
    let mut edit_at = None;
    for (i, (label, effect)) in items.iter().enumerate() {
        let on = i == list.sel;
        let Effect::Fav(key, task) = effect else {
            // The entry that names a new task.
            if list.edit.is_some() && on {
                edit_at = Some((lines.len(), Style::new()));
            }
            lines.push(Line::from(cursor(on, vec![Span::raw(label.clone())])));
            continue;
        };
        let color = task_color(task);
        if list.edit.is_some() && on {
            edit_at = Some((lines.len(), fg(color)));
            lines.push(Line::default());
            continue;
        }
        let label = truncate(label, w);
        let name = lit(Line::from(Span::styled(label.clone(), fg(color))), query);
        // Padded by the cells the name takes, so a wide one keeps its boxes under the heading.
        let pad = w.saturating_sub(Span::raw(label.as_str()).width());
        let mut spans = vec![Span::raw(" ")];
        spans.extend(name.spans);
        spans.push(Span::raw(" ".repeat(pad + 1)));
        for col in 0..BOXES {
            let slot = box_slot(task, col);
            let over = model.and_then(|m| crate::view::over_cap(&app.store, &slot, m));
            let mark = match (app.store.favorite(&slot), &over) {
                // Its own glyph, not a grey ✓, so it reads without colours too. A favorite a
                // later cap left there is bold, as a ✓ is, the cursor stopping on it so space
                // clears it. Over the cap, another model's favorite there is a `×` too: h l skip it.
                (Some(k), Some(_)) if k == key => Span::styled("×", fg(MARK).add_modifier(BOLD)),
                (Some(k), _) if k == key => Span::styled("✓", fg(MARK).add_modifier(BOLD)),
                (_, Some(_)) => Span::styled("×", fg(MUTED)),
                (Some(_), None) => Span::styled("●", fg(MUTED)),
                (None, None) => Span::styled("☐", fg(color)),
            };
            spans.extend(cursor(on && col == list.col, vec![mark]));
            if col + 1 < BOXES {
                spans.push(Span::raw(" ".repeat(BOX_W - 3)));
            }
        }
        // What a task of your own is about, in your words, cut to what the row has left of `room`.
        let left = room.saturating_sub(w + 2 + BOXES * BOX_W).min(48);
        if let Some(about) = app.store.about(task).filter(|_| left > 1) {
            spans.push(Span::styled(format!("{:1$}{2}", "", BOX_W - 3, truncate(about, left)), fg(MUTED)));
        }
        lines.push(Line::from(spans));
    }
    // As wide as the grid at most, so the box keeps its width as the cursor moves.
    let width = fav_room(&lines, room);
    // What a box holds, wrapped to the grid's width, a word too long for it cut.
    let said = |(text, runs): (String, Option<&str>)| {
        let word = |w: &str| Line::from(Span::styled(truncate(w, width.saturating_sub(2)), fg(MUTED)));
        let mut words: Vec<Line> = text.split(' ').map(word).collect();
        if let Some(h) = runs {
            words.last_mut().into_iter().for_each(|w| w.spans.push(Span::styled(",", fg(MUTED))));
            words.push(word("via"));
            words.push(Line::from(Span::styled(h.to_string(), fg(via_color(&app.store.via_not, h)))));
        }
        wrapped(vec![Span::raw(" ")], words, &Span::raw(" "), width)
    };
    // As many lines as the longest any box the cursor stops on has (`App::fav_open`, the last
    // when none), so the box keeps its height as the cursor moves.
    let stops = |t: &str, c: usize| {
        c == BOXES - 1 || model.is_none_or(|m| crate::view::can_fav(&app.store, &box_slot(t, c), m).is_ok())
    };
    let tasks = items.iter().filter_map(|(_, e)| if let Effect::Fav(_, t) = e { Some(t) } else { None });
    let boxes = tasks.flat_map(|t| (0..BOXES).map(move |c| (t, c))).filter(|(t, c)| stops(t, *c));
    let most = boxes.map(|(t, c)| said(holds(t, c)).len()).max();
    let mut under = match items.get(list.sel) {
        Some((_, Effect::Fav(_, task))) => said(holds(task, list.col.min(BOXES - 1))),
        _ => vec![],
    };
    under.resize(most.unwrap_or(1).max(under.len()), Line::default());
    lines.push(Line::default());
    lines.extend(under);
    // A name enter did not take says why, on as many lines as that needs, as wide as the grid.
    if let Some(Edit { err: Some(err), .. }) = &list.edit {
        let pad = |l: Line| Line::from(format!("{:<width$}", l.to_string()));
        let words = err.split(' ').map(|w| Line::from(w.to_string())).collect();
        let said = wrapped(vec![Span::raw(" ")], words, &Span::raw(" "), width);
        lines.extend(said.into_iter().map(|l| pad(l).style(fg(BAD))));
    }
    // The row being written, the box growing with it, as a folder in `x`'s list.
    if let (Some((at, style)), Some(e)) = (edit_at, &list.edit) {
        lines[at] = edit_line(e, Span::raw(edit_prefix(e)), style, room, 0).0;
    }
    lines
}

/// The cells the widest of `lines` takes, `room` at most: what a list's lines under its entries
/// keep to, so the box keeps its width.
fn fav_room(lines: &[Line], room: usize) -> usize {
    lines.iter().map(Line::width).max().unwrap_or(0).min(room)
}

/// The entries of a choice list, each coloured by its first word: the harness or the site.
/// `out` are the harnesses left out in the Via dropdown, grey as in the table, and `colors` a
/// tier's models' colours (`pick_colors`), an item each, and `ticks` which entries have their box
/// ticked (`App::ticked`). `f`'s grid has lines of its own, `fav_lines`.
fn choice_lines(
    items: &[(String, Effect)],
    list: &List,
    room: usize,
    fits: Option<bool>,
    out: &[String],
    colors: &[Color],
    ticks: &[bool],
) -> Vec<Line<'static>> {
    let query = list.query.as_str();
    let mut lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(n, (label, effect))| {
            let harness = crate::data::harness_of(label.split(' ').next().unwrap_or_default());
            // A harness whose folder is being written, in the harness's colour, the box growing
            // with it.
            if let Some(e) = list.edit.as_ref().filter(|_| n == list.sel) {
                return edit_line(e, Span::styled(edit_prefix(e), fg(via_color(out, harness))), Style::new(), room, 0)
                    .0;
            }
            // What has a colour in the table keeps it here: a harness. A site, a theme and a
            // source have none, so they take the text's and not one their name gives.
            let color = match effect {
                Effect::Launch(_) | Effect::Via(_, Some(_), _) | Effect::Harness(Some(_)) => via_color(out, harness),
                _ => Color::Reset,
            };
            // What the search found in the label, as the cursor goes by it, `at` chars into the line.
            let label_hits =
                |at: usize| found(label, query).into_iter().map(|r| r.start + at..r.end + at).collect::<Vec<_>>();
            // A name, then what follows it muted: a harness and the command that opens it.
            let name = match effect {
                Effect::Launch(_) | Effect::Via(_, Some(_), _) | Effect::Harness(Some(_)) | Effect::Col(_) => {
                    Some((label.find(' ').unwrap_or(label.len()), fg(color)))
                }
                _ => None,
            };
            if let Some((end, style)) = name {
                let (name, rest) = label.split_at(end);
                let mut spans = vec![Span::styled(format!(" {name}"), style)];
                // A download's size in the text's colour when it fits in your machine's memory, as in Via.
                match rest.rfind(" (").filter(|_| fits == Some(true) && got(effect).is_some()) {
                    Some(at) => spans.extend([
                        Span::styled(rest[..at].to_string(), fg(MUTED)),
                        Span::raw(format!("{} ", &rest[at..])),
                    ]),
                    None => spans.push(Span::styled(format!("{rest} "), fg(MUTED))),
                }
                // A column has its checkbox, as an entry of a dropdown: ticked while it shows.
                if let Effect::Col(_) = effect {
                    spans.insert(0, tick(ticks.get(n) == Some(&true)));
                }
                let at = 1 + if matches!(effect, Effect::Col(_)) { 2 } else { 0 };
                return lit_at(Line::from(spans), &label_hits(at));
            }
            // A tier's model in its colour with its dots grey, as in recommend's boxes, its ★ in
            // the task's colour and "recommended:" bold in the text's.
            if let Effect::Pick(slot, _) = effect {
                let mut spans = vec![Span::raw(" ")];
                let mut parts = label.split(" · ");
                let first = parts.next().unwrap_or_default();
                if let Some(name) = first.strip_prefix("★ ") {
                    spans.extend([
                        Span::styled("★ ", fg(task_color(slot)).add_modifier(BOLD)),
                        Span::raw(name.to_string()),
                    ]);
                } else if let Some(name) = first.strip_prefix("recommended: ") {
                    spans.extend([
                        Span::styled("recommended: ", fg(Color::Reset).add_modifier(BOLD)),
                        Span::raw(name.to_string()),
                    ]);
                } else {
                    spans.push(Span::raw(first.to_string()));
                }
                for part in parts {
                    spans.extend([Span::styled(" · ", fg(MUTED)), Span::raw(part.to_string())]);
                }
                spans.push(Span::raw(" "));
                let color = colors.get(n).copied().unwrap_or(Color::Reset);
                return lit_at(Line::from(spans).style(fg(color)), &label_hits(1));
            }
            // `K`'s keys as the status bar has them, the key bold.
            if let Effect::Press(_) = effect {
                let (key, what) = split_hint(label);
                let key = Span::styled(format!(" {key}"), fg(KEY).add_modifier(BOLD));
                return lit_at(Line::from(vec![key, Span::raw(format!("{what} "))]), &label_hits(1));
            }
            // A benchmark has its box too, ticked while its column shows it, as in the dropdown.
            if let Effect::Bench(..) = effect {
                let spans = vec![tick(ticks.get(n) == Some(&true)), Span::raw(format!(" {label} "))];
                return lit_at(Line::from(spans), &label_hits(3));
            }
            lit_at(Line::from(format!(" {label} ")).style(fg(color)), &label_hits(1))
        })
        .collect();
    // The entries' cells, which what tab found keeps to.
    let width = fav_room(&lines, room);
    // The folders tab found, as a shell lists them: on as many lines as they take, a few at
    // most, the ones around the folder tab is on, which stands out.
    if let Some(Edit { what: What::Dir(_, more, on), err: None, .. }) = &list.edit
        && !more.is_empty()
    {
        const MOST: usize = 6;
        // A name in the cells a line has, by what it takes on screen: a wide one takes two a letter.
        let fit = |name: &str| {
            let mut name = truncate(name, width.saturating_sub(1));
            while !name.is_empty() && Span::raw(&name).width() >= width {
                name = truncate(&name, name.chars().count() - 1);
            }
            name
        };
        // Each line's folders, and the cells they take.
        let mut rows: Vec<(Vec<usize>, usize)> = vec![];
        for (i, name) in more.iter().enumerate() {
            let w = Span::raw(fit(name)).width();
            match rows.last_mut() {
                Some((row, used)) if *used + 2 + w < width => {
                    row.push(i);
                    *used += 2 + w;
                }
                _ => rows.push((vec![i], 1 + w)),
            }
        }
        let at = on.and_then(|i| rows.iter().position(|(row, _)| row.contains(&i))).unwrap_or(0);
        let cut = rows.len() > MOST;
        let shown = if cut { MOST - 1 } else { rows.len() };
        let from = at.saturating_sub(shown - 1);
        let rest = more.len() - rows[from..from + shown].iter().map(|(row, _)| row.len()).sum::<usize>();
        for (row, used) in &rows[from..from + shown] {
            let mut spans = vec![Span::raw(" ")];
            for (k, &i) in row.iter().enumerate() {
                let style = if *on == Some(i) { Style::new().add_modifier(BOLD) } else { fg(MUTED) };
                spans.push(Span::raw(if k > 0 { "  " } else { "" }));
                spans.push(Span::styled(fit(&more[i]), style));
            }
            spans.push(Span::raw(" ".repeat(width.saturating_sub(*used))));
            lines.push(Line::from(spans));
        }
        if cut {
            lines.push(Line::from(format!("{:<width$}", format!(" … {rest} more"))).style(fg(MUTED)));
        }
        return lines;
    }
    if let Some(Edit { err: Some(err), .. }) = &list.edit {
        lines.push(Line::from(format!("{:<width$}", format!(" {err}"))).style(fg(BAD)));
    }
    lines
}

/// The first line in view of a list `shown` lines tall with the cursor on `sel`: where it was,
/// `top`, moved only as far as it takes to show the cursor, as the table scrolls.
fn list_top(top: usize, sel: usize, shown: usize) -> usize {
    top.clamp(sel.saturating_sub(shown.max(1) - 1), sel)
}

/// A list entry's checkbox, `✓` while `on`.
fn tick(on: bool) -> Span<'static> {
    if on { Span::styled(" ✓", fg(MARK).add_modifier(BOLD)) } else { Span::raw(" ☐") }
}

/// An open chooser's lines and the area its box is centred in, for `draw` and `hit` alike: the
/// frame between the tabs and the status bar. A terminal too short for a box there has it over
/// the tabs.
fn chooser(app: &App, area: Rect) -> Option<(Rect, Vec<Line<'static>>)> {
    let Input::Choose { kind, items, list, .. } = &app.input else { return None };
    let tabs = if area.height < 6 { 0 } else { 2 };
    let within = Rect { y: area.y + tabs, height: area.height - 1 - tabs, ..area };
    let lines = match kind {
        Kind::Fav => fav_lines(app, items, list, edit_room(within)),
        _ => {
            let fits = app.current().and_then(|m| app.fits_here(m)).filter(|_| *kind == Kind::Launch);
            let colors = if *kind == Kind::Pick { pick_colors(app, items) } else { vec![] };
            let out = &app.store.via_not;
            let ticks: Vec<bool> = items.iter().map(|(_, e)| app.ticked(e)).collect();
            choice_lines(items, list, edit_room(within), fits, out, &colors, &ticks)
        }
    };
    Some((within, lines))
}

/// The colours of the models `d` lists for a tier, an item each: their price level's, the first
/// line's the model the tier picks with no favorite. By the price the line shows, so the best
/// model your machine runs is not green there as on its tier's line.
fn pick_colors(app: &App, items: &[(String, Effect)]) -> Vec<Color> {
    let by_key: HashMap<&str, &Model> = app.data.models.iter().map(|m| (m.key.as_str(), m)).collect();
    let picked = |slot: &str| {
        let (task, c) = slot_box(slot);
        app.recommended(task, TIERS[c].0).0.map(|p| p.0)
    };
    (items.iter())
        .map(|(_, e)| {
            let m = match e {
                Effect::Pick(_, Some(k)) => by_key.get(k.as_str()).copied(),
                Effect::Pick(slot, None) => picked(slot),
                _ => None,
            };
            m.map_or(MUTED, |m| pick_color(app, m, false))
        })
        .collect()
}

/// The cells a line has in a box as wide as `within`, between its borders and their margins.
fn edit_room(within: Rect) -> usize {
    usize::from(within.width).saturating_sub(4)
}

/// Where text too long for `room` cells starts, `before` cells in, so that the cursor at byte
/// `cur` stays in view: the byte offset of the first character shown.
fn scrolled(before: usize, text: &str, cur: usize, room: usize) -> usize {
    let mut start = 0;
    while start < cur && before + Span::raw(&text[start..cur]).width() >= room {
        start += text[start..].chars().next().map_or(1, char::len_utf8);
    }
    start
}

/// What of `text` shows in `room` cells, `before` of them taken: from where it scrolls sideways
/// to keep the cursor at byte `cur` in view (`scrolled`), cut to the cells left. With the cells
/// from there to the cursor, which the caller adds its own `before` to.
fn in_view(before: usize, text: &str, cur: usize, room: usize) -> (&str, usize) {
    let start = scrolled(before, text, cur, room);
    (fit(&text[start..], room.saturating_sub(before)), Span::raw(&text[start..cur]).width())
}

/// The start of `text` that fits in `cells` cells, a wide character taking two.
fn fit(text: &str, cells: usize) -> &str {
    let mut w = 0;
    let past = |&(i, c): &(usize, char)| {
        w += Span::raw(&text[i..i + c.len_utf8()]).width();
        w > cells
    };
    &text[..text.char_indices().find(past).map_or(text.len(), |(i, _)| i)]
}

/// Where an overlay with these lines sits: centred, as wide as its widest line or title, or as
/// `area` where that would leave one cell on a side, the table's border showing there by its own.
fn overlay_rect(area: Rect, title: &str, lines: &[Line]) -> Rect {
    let widest = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let w = (widest + 4).max(title.chars().count() as u16 + 6);
    let w = if w + 4 > area.width { area.width } else { w };
    let h = (lines.len() as u16 + 2).min(area.height);
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

type Lines = std::ops::Range<usize>;

/// How many of an overlay's `pin` lines stay put under the others, which scroll: all of them in
/// a box too short for every line, unless they would leave the others no row.
fn pinned(lines: usize, shown: usize, pin: &Lines) -> usize {
    if lines > shown && pin.len() < shown { pin.len() } else { 0 }
}

/// Where overlay lines show something to click: cells `x` of lines `lines`, and what is there.
struct Spot {
    lines: std::ops::Range<usize>,
    x: std::ops::Range<usize>,
    at: Stop,
}

/// A centred rounded box, its border in the text's colour so it stands out from the grey table
/// frame and what is dimmed behind it, showing `lines` from `scroll` on, which is clamped to the
/// content: the accent is left to the table's headers and the cursor. The lines `pin`, which say
/// what the cursor is on, stay at the bottom of a box too short for every line (`pinned`). Returns
/// where the lines went, and where the view is in them, which its bar says (`vbar`). The rest of `area` is
/// dimmed.
fn overlay(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    mut lines: Vec<Line<'static>>,
    scroll: &mut u16,
    (head, tail, pin): (usize, usize, Lines),
) -> (Rect, Scrolled) {
    let rect = overlay_rect(area, title, &lines);
    let h = rect.height;
    let rows = h.saturating_sub(2) as usize;
    let pin: Vec<_> = if pinned(lines.len(), rows, &pin) > 0 { lines.drain(pin).collect() } else { vec![] };
    let shown = rows - pin.len();
    *scroll = (*scroll).min(lines.len().saturating_sub(shown) as u16);
    // Where you are; the keys are in the status bar. The first `head` lines, a grid's heading,
    // and the last `tail`, a list's hint, are none of what is counted.
    let (top, n) = (*scroll as usize, lines.len() - head - tail);
    let footer = if n + head > shown && shown > 0 {
        position(top.saturating_sub(head), shown - head.saturating_sub(top).min(shown), n)
    } else {
        String::new()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title_top(
            Line::from(format!(" {} ", truncate(title, usize::from(rect.width.saturating_sub(4)).max(1))))
                .style(Style::new().add_modifier(BOLD)),
        )
        .title_bottom(Line::from(footer).style(fg(MUTED)).right_aligned());
    // Inside the border, a cell of padding either side.
    let text = rect.inner(ratatui::layout::Margin::new(2, 1));
    // What is behind the box fades, so the box is what shows.
    restyle(buf, area, Style::new().add_modifier(Modifier::DIM));
    clear(buf, rect);
    block.render(rect, buf);
    let at = (top, shown, lines.len());
    for (line, y) in lines.into_iter().skip(top).take(shown).chain(pin).zip(text.y..text.bottom()) {
        put_line(buf, &line, Rect { y, height: 1, ..text });
    }
    vbar(buf, rect.right() - 1, text.y, at, None);
    (text, at)
}

/// Where a box scrolled to `top` is among its `n` lines or entries, for its bottom border.
fn position(top: usize, shown: usize, n: usize) -> String {
    format!(" {}-{} of {n} ", (top + 1).min(n), (top + shown).min(n))
}

fn heading(text: &str) -> Line<'static> {
    Line::from(text.to_string()).style(Style::new().add_modifier(BOLD))
}

/// `?`'s lines, and the line of each row of `HELP`, the cursor's stops, which alone have what
/// `/` found underlined, as `n` finds it (`App::next_hit`). A key you can move is in the keys'
/// colour, as you bound it, with its default after what it does once it is another, and the one
/// waiting for its new key says so. The rest are grey. The keys a row names are drawn as bound.
pub fn help(app: &App) -> (Vec<Line<'static>>, Vec<usize>) {
    let bound = &app.store.keys;
    let shown = |k: &str| bindable(k).map_or_else(|| bound_keys(k, bound), |d| app.key_of(d).to_string());
    let key_w = help_rows().map(|r| shown(r.0).chars().count()).max().unwrap_or(0);
    let (mut v, mut rows): (Vec<Line>, _) = (Vec::new(), vec![]);
    for (name, keys) in HELP {
        v.push(heading(name));
        for &(k, what) in keys.iter() {
            rows.push(v.len());
            let d = bindable(k);
            let waiting = match app.input {
                Input::Bind { key, wrong } if d == Some(key) => Some(wrong),
                _ => None,
            };
            let key = if waiting.is_some() { "…".to_string() } else { shown(k) };
            let style = if d.is_some() { fg(KEY).add_modifier(BOLD) } else { fg(MUTED) };
            let mut spans = vec![Span::styled(format!("{key:<key_w$}  "), style)];
            // Between backticks the keys it names, in the keys' colour.
            for (i, part) in what.split('`').enumerate() {
                spans.push(match i % 2 {
                    0 => Span::raw(part.to_string()),
                    _ => Span::styled(bound_keys(part, bound), fg(KEY)),
                });
            }
            spans.push(match (waiting, d) {
                (Some(true), _) => Span::styled("  press a letter or a symbol, esc cancels", fg(BAD)),
                (Some(false), _) => Span::styled("  press its new key", fg(MUTED)),
                (None, Some(d)) if app.key_of(d) != d => Span::styled(format!(" (default {d})"), fg(MUTED)),
                _ => Span::raw(""),
            });
            let line = Line::from(spans);
            let hits = found(&line.to_string(), &app.overlay_query);
            v.push(lit_at(line, &hits));
        }
        v.push(Line::default());
    }
    v.push(Line::from("Columns: see the top border. Green is the best shown, red the worst").style(fg(MUTED)));
    v.push(Line::from(format!("Saved in {}", crate::store::path().display())).style(fg(MUTED)));
    v.push(Line::from("Every key: github.com/danctorres/modelcmp/blob/main/KEYS.md").style(fg(MUTED)));
    v.push(Line::from("CLI: modelcmp --help").style(fg(MUTED)));
    (v, rows)
}

/// `lines` with what `/` found underlined, every line kept, and the ones it is on.
fn lit_lines(lines: Vec<Line<'static>>, query: &str) -> (Vec<Line<'static>>, Vec<usize>) {
    // Redrawn on every frame: with nothing searched, nothing to underline.
    if query.is_empty() {
        return (lines, vec![]);
    }
    let mut hits = vec![];
    let lines = (lines.into_iter().enumerate())
        .map(|(i, l)| {
            let r = found(&l.to_string(), query);
            hits.extend((!r.is_empty()).then_some(i));
            lit_at(l, &r)
        })
        .collect();
    (lines, hits)
}

/// The line of `hits` that `n` `N` are on, the panel scrolled to it when they or the search
/// just moved, which the status bar says.
fn to_hit(app: &mut App, hits: &[usize]) -> Option<usize> {
    if app.overlay_query.is_empty() {
        return None;
    }
    // From the first, round again past either end.
    let (n, jump) = app.hit;
    app.hit = (n.rem_euclid(hits.len().max(1) as isize), false);
    let at = hits.get(app.hit.0 as usize).copied();
    if jump {
        app.status = match at {
            Some(at) => {
                app.scroll = at as u16;
                // Lines, as `n` goes from line to line, not from match to match on one.
                format!("line {} of {}", app.hit.0 + 1, hits.len())
            }
            None => format!("no line matches {}", app.overlay_query),
        };
    }
    at
}

/// A list per task, the built-in ones and then your own: its name and when to use it, then a
/// line per tier with the model it picks, as `--tier` does, its price, score and harness, in
/// columns under one header, wrapped to `width`. Where each name and model is goes to `spots`,
/// and the lines of the cursor's line come back too, with the ones under the list, for `overlay`
/// to pin, and the line and cell of the text cursor while a task or a cap is written.
#[allow(clippy::type_complexity)]
fn recommend(
    app: &App,
    width: usize,
    spots: &mut Vec<Spot>,
) -> (Vec<Line<'static>>, Option<Lines>, Lines, Option<(usize, usize)>) {
    let (mut block, mut text_at) = (None, None);
    let label = |s: &'static str| vec![Span::styled(s, fg(MUTED))];
    let words = |s: &str| s.split(' ').map(|w| Line::from(w.to_string())).collect();
    // The list takes the whole width, so no name is cut that has room, the text a readable one.
    let text = width.min(130);
    let space = Span::raw(" ");
    // The models it ranks, a tab of the table's each: the one on has the filled dot, bold
    // as a tab that is on, and one with nothing to show is grey.
    let tabs = (0..FAV).map(|i| {
        let on = i == app.among_on();
        let style = match on {
            true => TAB_ON,
            _ if app.tab_has(i) => Style::new(),
            _ => fg(MUTED),
        };
        let text = format!("{} {}", if on { "●" } else { "○" }, TABS[i].0);
        Line::from(cursor(app.among == Some(i), vec![Span::styled(text, style)]))
    });
    let (mut v, at) = wrapped_at(label("from:"), tabs.collect(), &Span::styled("·", fg(MUTED)), text);
    spots.extend(at.into_iter().enumerate().map(|(i, (l, x))| Spot { lines: l..l + 1, x, at: Stop::Among(i) }));
    // The filters after them, as after the table's tab, each with its × a click drops it with,
    // on a line of its own under the tabs where the last has no room. Not the task, which
    // narrows the table's rows to its line and not the tiers.
    for said in filters(app).1.into_iter().filter(|s| s[0].1 != Filter::Task) {
        // A filter whole on the next line where the last has no room for it, and a part of one,
        // each with its ×, where it has none for that part.
        let wide = said.iter().map(|(s, _)| Span::raw(s).width() + 3).sum::<usize>() - 1;
        for (j, (said, f)) in said.into_iter().enumerate() {
            // Cut to a line of its own where longer, so its × shows.
            let said = truncate_cells(&said, text.saturating_sub("from:".len() + 3));
            let w = Span::raw(&said).width();
            let (sep, need) = if j == 0 { (2, wide) } else { (1, w + 2) };
            let last = v.last().unwrap().width();
            if last > "from:".len() && last + sep + need > text {
                v.push(Line::from(" ".repeat("from:".len())));
            }
            let (l, line) = (v.len() - 1, v.last_mut().unwrap());
            // Two spaces from what is before, one from a part of the same filter, and one where
            // that ends in one: a tab's room for the cursor's bars.
            let gap = if line.to_string().ends_with(' ') || j > 0 { " " } else { "  " };
            let x = line.width() + gap.len() + w;
            spots.push(Spot { lines: l..l + 1, x: x..x + 3, at: Stop::Unfilter(f) });
            line.push_span(Span::raw(gap));
            line.push_span(Span::styled(said, fg(MATCH)));
            line.push_span(Span::styled(" ×", fg(MUTED)));
        }
    }
    // Your preferred harness (`P`), for the models with none of their own, a dropdown: its ▾
    // grey but on the cursor's, as a tier's, and a click on it or the name opens it.
    // `none` for P's first entry, which the list spells out.
    let on = app.among == Some(PREFERRED);
    let x = "preferred harness:".len();
    let name = match app.store.harness.as_str() {
        "" => Span::raw("none"),
        h => Span::styled(h.to_string(), fg(via_color(&app.store.via_not, h))),
    };
    let menu = Span::styled(MENU, if on { Style::new() } else { fg(MUTED) });
    spots.push(Spot { lines: v.len()..v.len() + 1, x: x..x + name.width() + menu.width() + 2, at: Stop::Preferred });
    v.push(Line::from([label("preferred harness:"), cursor(on, vec![name, menu])].concat()));
    // The lines the cursor is on above the tiers, kept in view.
    let among = v.len();
    v.push(Line::default());
    let own = app.store.custom_tasks();
    // What you wrote about a task of your own is when to use it.
    let when = |t| app.store.about(t).unwrap_or(CUSTOM_WHEN);
    let tasks: Vec<(&str, &str)> =
        TASKS.iter().map(|t| (t.name, t.when)).chain(own.iter().map(|&t| (t, when(t)))).collect();
    // With the tiers the best model your machine runs took, once a frame.
    let (picks, took): (Vec<_>, Vec<_>) = (0..tasks.len()).map(|i| app.tier_picks_took(i)).unzip();
    let cur = app.among.is_none().then_some((app.task_cur, app.task_sel));
    // The cell along it the cursor is on, as `h` `l` move it.
    let cell = app.rec_cell();
    // The task being written, on its name's line.
    let edit = match &app.input {
        Input::Task(e) => app.edit_row().map(|at| (at, e)),
        _ => None,
    };
    // A tier's label with its cap, `low ≤$2`, and on the cursor's line the cap being typed (`<`).
    let editing = match &app.input {
        Input::Cap { tier, text, cur, fresh } => Some((*tier, text.as_str(), *cur, *fresh)),
        _ => None,
    };
    let tier_label = |c: usize, on: bool| match editing {
        Some((e, text, ..)) if on && e == c => format!("{} ≤${text}", TIERS[c].0),
        _ if crate::tiers::capped(TIERS[c].0) => format!("{} ≤${}", TIERS[c].0, app.store.tier_cap(TIERS[c].0)),
        _ => TIERS[c].0.to_string(),
    };
    // Each tier's model, after a ★ where it is your favorite, its price and score in the model's
    // colour, and the harness `x` starts it on (`H`).
    let tier = |i: usize, c: usize| {
        let cell = entry(app, tasks[i].0, c, picks[i][c], took[i][c], true);
        let n = cell.len().saturating_sub(4);
        let trim = |s: &Span<'static>| Span::styled(s.content.trim().to_string(), s.style);
        match picks[i][c].filter(|_| n > 0) {
            Some((m, _)) => (cell[..n].to_vec(), trim(&cell[n + 1]), trim(&cell[n + 3]), app.starts_on(m, c)),
            None => (cell, Span::raw(""), Span::raw(""), None),
        }
    };
    let rows: Vec<Vec<_>> = (0..tasks.len()).map(|i| (0..TIERS.len()).map(|c| tier(i, c)).collect()).collect();
    // The columns: the names, at most 20 cells, with room for the ▾ of a task with a column whose
    // benchmarks it lists even while it is off, so the list stays put, and the tiers' labels under
    // them, with a cell for the text cursor after a cap, so nothing moves as one is written. Then
    // the models, the prices, the scores and the harnesses, each as wide as its widest, and the
    // models' narrowed to what the others leave, where a name wraps in it.
    let wide = |s: &[Span]| s.iter().map(Span::width).sum::<usize>();
    let mark_w = |i: usize| if app.name_col(i).is_some() || i >= TASKS.len() { Span::raw(MENU).width() } else { 0 };
    let names_w = tasks.iter().enumerate().map(|(i, t)| Span::raw(t.0).width() + mark_w(i)).max().unwrap_or(0).min(20);
    let labels_w = (0..TIERS.len()).map(|c| 3 + Span::raw(tier_label(c, true).as_str()).width()).max().unwrap_or(0);
    let w = names_w.max(labels_w).max("task".len());
    let all = || rows.iter().flatten();
    let pw = all().map(|r| r.1.width()).fold("$/1M".len(), usize::max);
    let sw = all().map(|r| r.2.width()).fold("score".len(), usize::max);
    let hw = all().filter_map(|r| r.3).map(|h| h.len() + 2).fold("harness".len(), usize::max);
    // ponytail: under about 45 cells the columns are wider than the panel, which cuts them.
    let others = 2 + w + 2 + 2 + pw + 2 + sw + 2 + hw;
    let mw = all().map(|r| wide(&r.0) + 2).fold("model".len(), usize::max).min(width.saturating_sub(others).max(6));
    let (model_x, harness_x) = (1 + w + 2, 1 + w + 2 + mw + 2 + pw + 2 + sw + 2);
    let gap = || Span::raw("  ");
    let head = format!(" {:w$}  {:mw$}  {:>pw$}  {:>sw$}  harness", "task", "model", "$/1M", "score");
    v.push(Line::from(Span::styled(head, fg(MUTED))));
    // `spans` wrapped to `r` with a ▾ on the last line with room for it, so it takes no more
    // lines, else wrapped 2 narrower where that takes no more lines either, else the ▾ alone on
    // one, so no name is split for it.
    let marked = |spans: Vec<Span<'static>>, r: usize, hits: &[Range<usize>], style: Style| {
        let mut lines = wrap_spans(spans.clone(), r, hits);
        let room = |l: &Vec<Span>| wide(l) + 2 <= r;
        if !lines.iter().any(room) {
            let narrow = wrap_spans(spans, r.saturating_sub(2), hits);
            if narrow.len() <= lines.len() {
                lines = narrow;
            } else {
                lines.push(vec![]);
            }
        }
        if let Some(line) = lines.iter_mut().rev().find(|l| room(l)) {
            line.push(Span::styled(MENU, style));
        }
        lines
    };
    // A ▾ bright on the cursor's line, as a header with a dropdown has it, muted on the others.
    let menu_style = |on: bool| if on { Style::new() } else { fg(MUTED) };
    let pad = |mut spans: Vec<Span<'static>>, n: usize| {
        let room = n.saturating_sub(wide(&spans));
        spans.push(Span::raw(" ".repeat(room)));
        spans
    };
    for (i, t) in tasks.iter().enumerate() {
        // A line between tasks, so each reads as one.
        if i > 0 {
            v.push(Line::default());
        }
        let y = v.len();
        let on = cur == Some((i, 0));
        let lines = match edit.filter(|e| e.0 == i) {
            // Its name and what it is about written on its line.
            Some((_, e)) => {
                let (line, x) = edit_line(e, Span::raw(" "), fg(task_color(t.0)).add_modifier(BOLD), text, model_x);
                text_at = Some((y, x));
                vec![line]
            }
            None => {
                // Cut to the cells the column has, as it is sized: a wide character takes two.
                let fits = names_w - mark_w(i);
                let mut name = truncate(t.0, fits);
                while Span::raw(name.as_str()).width() > fits {
                    name = truncate(&name, name.chars().count() - 1);
                }
                let name_w = Span::raw(name.as_str()).width();
                let name = Span::styled(name, fg(task_color(t.0)).add_modifier(BOLD));
                let mut spans = lit_span(name, &app.overlay_query);
                // Its ▾ as a header's: yellow while a benchmark is picked in it, else a tier's.
                if let Some(picked) = app.name_marked(i) {
                    let style = if picked { fg(Color::Yellow) } else { menu_style(on) };
                    spans.push(Span::styled(MENU, style));
                    // A click on it opens the dropdown, ahead of the name's own spot.
                    let at = 2 + name_w;
                    spots.push(Spot { lines: y..y + 1, x: at..at + 1, at: Stop::Menu(i, 0) });
                }
                // When to use it, and what ranks it where that is not its own score, a benchmark
                // picked in its column or for a task of your own, or what a task with none goes
                // by, where the models start.
                let first = pad(cursor(on && cell == NAME_CELL, spans), model_x - 1);
                let mut about: Vec<Line> = words(t.1);
                let ranked = match TASKS.get(i) {
                    Some(t) => app.task_bench(t).or(t.ranked),
                    None => app.store.task_bench(t.0),
                };
                if let Some(r) = ranked {
                    // `ranked by` and what stay together on a line.
                    about.extend([Line::from("·"), Line::from(format!("ranked by {r}"))]);
                }
                let about = wrapped(vec![], about, &space, text.saturating_sub(model_x + 1));
                // The cursor on it, on one of your own, as wide on each of its lines.
                let about_w = about.iter().map(Line::width).max().unwrap_or(0);
                let lit = on && cell == MODEL_CELL;
                let lead = |k: usize| if k == 0 { first.clone() } else { vec![Span::raw(" ".repeat(model_x - 1))] };
                let put = |l: Line<'static>| match lit {
                    true => cursor(true, pad(l.spans, about_w)),
                    false => [vec![space.clone()], l.spans].concat(),
                };
                about.into_iter().enumerate().map(|(k, l)| Line::from([lead(k), put(l)].concat())).collect()
            }
        };
        // A click on what a task of your own is about writes it there.
        if i >= TASKS.len() {
            spots.push(Spot { lines: y..y + lines.len(), x: model_x..width, at: Stop::About(i) });
        }
        spots.push(Spot { lines: y..y + lines.len(), x: 0..width, at: Stop::Recommend(i, 0) });
        if on {
            block = Some(y..y + lines.len());
        }
        v.extend(lines);
        for (c, (model, price, score, harness)) in rows[i].iter().cloned().enumerate() {
            let y = v.len();
            let on = cur == Some((i, c + 1));
            let label = tier_label(c, on);
            // Where the search found the model's name, after its ★.
            let star = if model.first().is_some_and(|s| s.content == "★ ") { 2 } else { 0 };
            let hits = picks[i][c].map_or(vec![], |(m, _)| found(&m.name, &app.overlay_query));
            let hits: Vec<_> = hits.into_iter().map(|r| r.start + star..r.end + star).collect();
            let models = marked(model, mw, &hits, menu_style(on));
            let mut harness_spans = vec![];
            if let Some(h) = harness {
                harness_spans.push(Span::styled(h, fg(via_color(&app.store.via_not, h))));
                harness_spans.push(Span::styled(MENU, menu_style(on)));
            }
            let right = |s: Span<'static>, n: usize| Span::styled(format!("{:>n$}", s.content), s.style);
            // The cursor on the cell of the line it is on: its cap, its model or its harness.
            let lit = |at: usize| on && cell == at;
            for (k, m) in models.iter().enumerate() {
                let mut line = vec![gap()];
                if k == 0 {
                    // The cap it had in grey while the first character typed replaces it.
                    let label = match editing.filter(|e| on && e.0 == c && e.3) {
                        Some((_, had, ..)) => {
                            vec![Span::raw(format!("{} ≤$", TIERS[c].0)), Span::styled(had.to_string(), fg(MUTED))]
                        }
                        None => vec![Span::raw(label.clone())],
                    };
                    line.extend(cursor(lit(NAME_CELL), pad(label, w - 2)));
                } else {
                    line.push(Span::raw(" ".repeat(w)));
                }
                line.extend(cursor(lit(MODEL_CELL), pad(m.clone(), mw)));
                if k == 0 {
                    line.extend([
                        space.clone(),
                        right(price.clone(), pw),
                        gap(),
                        right(score.clone(), sw),
                        space.clone(),
                    ]);
                    line.extend(cursor(lit(HARNESS_CELL), pad(harness_spans.clone(), hw)));
                }
                // A click on the model's name or its ▾ opens its dropdown, ahead of the line's own spot.
                spots.push(Spot { lines: y + k..y + k + 1, x: model_x..model_x + wide(m), at: Stop::Menu(i, c + 1) });
                v.push(Line::from(line));
            }
            // A click on the harness or its ▾ opens `H`'s list, and one on `low` or `mid` writes its cap.
            if harness.is_some() {
                let x = harness_x..harness_x + wide(&harness_spans);
                spots.push(Spot { lines: y..y + 1, x, at: Stop::Harness(i, c + 1) });
            }
            if crate::tiers::capped(TIERS[c].0) {
                let x = 3..3 + Span::raw(label.as_str()).width();
                spots.push(Spot { lines: y..y + 1, x, at: Stop::Cap(i, c) });
            }
            // The text cursor after what is typed up to it, on the cap being written.
            if let Some((e, text, at, _)) = editing.filter(|e| on && e.0 == c) {
                text_at = Some((y, 3 + Span::raw(format!("{} ≤${}", TIERS[e].0, &text[..at]).as_str()).width()));
            }
            spots.push(Spot { lines: y..y + models.len(), x: 0..width, at: Stop::Recommend(i, c + 1) });
            if on {
                block = Some(y..y + models.len());
            }
        }
    }
    // `+ new task` after the last, where enter or space writes one of your own on its line.
    v.push(Line::default());
    let y = v.len();
    let on = cur.is_some_and(|c| c.0 == tasks.len());
    spots.push(Spot { lines: y..y + 1, x: 0..width, at: Stop::Recommend(tasks.len(), 0) });
    if on {
        block = Some(y..y + 1);
    }
    match edit.filter(|e| e.0 == tasks.len()) {
        Some((_, e)) => {
            let (line, x) = edit_line(e, Span::raw(" "), Style::new().add_modifier(BOLD), text, model_x);
            text_at = Some((y, x));
            v.push(line);
        }
        None => v.push(Line::from(cursor(on, vec![Span::raw(NEW_TASK)]))),
    }
    let pin = v.len();
    v.push(Line::default());
    let mut under = Vec::new();
    // While a task is written, why enter did not take it, or else what enter does there.
    if let Some((_, e)) = edit {
        let hint = match e.what {
            What::Task { about: false, .. } => "enter goes on to what it is about, which agents choose it by",
            What::Task { was: None, .. } => "enter adds the task, tab goes back to its name",
            _ => "enter saves both, tab goes back to its name",
        };
        let (said, style) = match &e.err {
            Some(err) => (err.as_str(), fg(BAD)),
            None => (hint, fg(MUTED)),
        };
        // Keys in the keys' colour, as in the hints.
        let key = |w: Line<'static>| match w.to_string().as_str() {
            "enter" | "tab" => Line::from(Span::styled(w.to_string(), fg(KEY).add_modifier(BOLD))),
            _ => w,
        };
        let said = words(said).into_iter().map(key).collect();
        under.extend(wrapped(vec![], said, &space, text).into_iter().map(|l| l.style(style)));
    } else if on {
        let what = words("enter adds a task of your own");
        under.extend(wrapped(vec![Span::styled(format!("{NEW_TASK}: "), fg(MUTED))], what, &space, text));
    }
    // On a favorite in place of the tier's own pick, what the tier would recommend, wrapped to the
    // panel, so the name and what it says are whole.
    if let Some((i, c)) =
        cur.filter(|c| c.0 < tasks.len() && edit.is_none()).and_then(|(i, s)| Some((i, s.checked_sub(1)?)))
    {
        let fav = picks[i][c].filter(|(m, _)| crate::view::fav_pick(&app.store, tasks[i].0, TIERS[c].0, m));
        if let Some((f, _)) = fav {
            let (rec, local) = app.recommended(tasks[i].0, TIERS[c].0);
            if let Some((m, s)) = rec.filter(|(m, _)| m.key != f.key) {
                let head = Span::styled("  recommended: ", fg(MUTED));
                let indent = head.width();
                let spans = entry(app, tasks[i].0, c, Some((m, s)), local, false);
                for (k, piece) in wrap_spans(spans, text.saturating_sub(indent), &[]).into_iter().enumerate() {
                    let lead = if k == 0 { head.clone() } else { Span::raw(" ".repeat(indent)) };
                    under.push(Line::from([vec![lead], piece].concat()));
                }
            }
        }
    }
    // While a cap is written, what the tier picks.
    if let Some((c, ..)) = editing {
        let t = TIERS[c].0;
        let def = Store::default().tier_cap(t);
        let what =
            format!("the best model up to ${} per 1M tokens, clear it for the default ${def}", app.store.tier_cap(t));
        under.push(Line::from(vec![Span::styled(format!("{t}: "), fg(MUTED)), Span::raw(what)]));
    }
    // A line whatever the cursor is on, so the panel keeps its height as it moves.
    // Blank, they scroll with the rest: a short box has no rows to keep empty.
    let said = !under.is_empty();
    under.resize(under.len().max(1), Line::default());
    v.extend(under);
    let pin = if said { pin..v.len() } else { v.len()..v.len() };
    (v, block.or(Some(0..among)), pin, text_at)
}

/// `label` then `items` joined by `glue`, broken between items at `width`, continuation
/// lines indented to the label. A break keeps the glue's punctuation ("," or " ·") at the end.
fn wrapped(
    label: Vec<Span<'static>>,
    items: Vec<Line<'static>>,
    glue: &Span<'static>,
    width: usize,
) -> Vec<Line<'static>> {
    wrapped_at(label, items, glue, width).0
}

/// `wrapped`, with the line and cells each item landed on.
fn wrapped_at(
    label: Vec<Span<'static>>,
    items: Vec<Line<'static>>,
    glue: &Span<'static>,
    width: usize,
) -> (Vec<Line<'static>>, Vec<(usize, std::ops::Range<usize>)>) {
    let indent: usize = label.iter().map(Span::width).sum();
    let end = glue.content.trim_end();
    let end_w = Span::raw(end).width();
    let (mut lines, mut at) = (Vec::new(), Vec::new());
    let (mut cur, mut w) = (label, indent);
    for item in items {
        // Room is kept for the punctuation a later break would add.
        if w > indent && w + glue.width() + item.width() + end_w > width {
            if !end.is_empty() {
                cur.push(Span::styled(end.to_string(), glue.style));
            }
            lines.push(Line::from(std::mem::replace(&mut cur, vec![Span::raw(" ".repeat(indent))])));
            w = indent;
        } else if w > indent {
            w += glue.width();
            cur.push(glue.clone());
        }
        at.push((lines.len(), w..w + item.width()));
        w += item.width();
        cur.extend(item.spans);
    }
    lines.push(Line::from(cur));
    (lines, at)
}

/// What tier `col` of `task` picks, for its line in recommend: `name · $price · score` in
/// its price level's colour as in the Price column, with no score on a task of your own, after
/// a ★ in the task's colour when it is your favorite for the tier, grey when it is out of reach
/// as its row in the table, and `-` with no model. Not `boxed`, as `recommended:` under the list,
/// the entry says why it is grey.
/// `local`: the pick is the best model your machine runs, in place of the tier's own
/// (`view::with_local`).
fn entry(
    app: &App,
    task: &str,
    col: usize,
    pick: Option<(&Model, f64)>,
    local: bool,
    boxed: bool,
) -> Vec<Span<'static>> {
    // A task of your own ranked by a benchmark has scores as a built-in one; one unranked has none.
    let r = crate::view::ranking(&app.store, task);
    let ranked = r.ranks();
    let Some((m, s)) = pick else {
        let none = if boxed {
            "-"
        } else if ranked {
            "no model"
        } else {
            "no favorite"
        };
        return vec![Span::styled(none, fg(MUTED))];
    };
    let fav = crate::view::fav_pick(&app.store, task, TIERS[col].0, m);
    let price = pick_color(app, m, local);
    let score = crate::view::line_shown(r, s);
    let (cost, score) = if local {
        // On `all`, a download that fits is free here too, once `x` fetches it.
        let at = app.size(m).filter(|_| !m.here()).map_or("here".into(), |b| format!("↓ {}", crate::data::gb(b)));
        (format!(" free {at} "), score)
    } else if ranked {
        (format!(" {} ", crate::view::price(m)), score)
    } else {
        (format!(" {}", crate::view::price(m)), String::new())
    };
    let mut spans = Vec::with_capacity(6);
    if fav {
        spans.push(Span::styled("★ ", fg(task_color(task)).add_modifier(BOLD)));
    }
    // The name, its dot, the price, then the score with its dot, apart for a line too narrow for
    // them all to wrap between the name and the price, and so recommend puts them in columns.
    // The dots are grey, only marking them off, the score's after it a no-break space, so the
    // dot stays with its number.
    let dot = if score.is_empty() { "" } else { "·\u{a0}" };
    spans.extend([
        Span::styled(m.name.clone(), fg(price)),
        Span::styled(" ·", fg(MUTED)),
        Span::styled(cost, fg(price)),
        Span::styled(dot, fg(MUTED)),
        Span::styled(score, fg(price)),
    ]);
    if !boxed {
        spans.extend(out_of_reach(app, m));
    }
    spans
}

/// A tier's model's colour in recommend, on its line and in its dropdown: its price level's as in the
/// Price column, the best your machine runs free's, and grey when out of reach or with only list
/// prices. A favorite not recommended keeps its colour.
fn pick_color(app: &App, m: &Model, local: bool) -> Color {
    match m.quoted() {
        _ if local => LEVEL[0],
        q => q.filter(|q| !(q.1 || !app.accessible(m))).map_or(MUTED, |q| LEVEL[level(q.0.blended())]),
    }
}

/// `spans` in lines of at most `width` cells: broken before a span that starts with a space, as
/// a price after its name, then between words, and a word longer than a line where it reaches the
/// end, so nothing is cut. A part that is a lone dot marks off the part after it: it goes on
/// that part's line, and is dropped where that part starts one. Each piece keeps its span's style. The chars `hits` covers in the
/// first part, where a search found the model name of a box, are drawn as hits, which leaves
/// where it wraps as it was.
fn wrap_spans(spans: Vec<Span<'static>>, width: usize, hits: &[Range<usize>]) -> Vec<Vec<Span<'static>>> {
    type Cells = Vec<(char, Style)>;
    // Back to spans, a run of one style each.
    let spans_of = |line: Cells| {
        let mut v: Vec<Span<'static>> = vec![];
        for (c, style) in line {
            match v.last_mut() {
                Some(s) if s.style == style => s.content.to_mut().push(c),
                _ => v.push(Span::styled(c.to_string(), style)),
            }
        }
        v
    };
    let fits = spans.iter().map(Span::width).sum::<usize>() <= width;
    if fits && hits.is_empty() {
        return vec![spans];
    }
    let mut parts: Vec<Cells> = vec![];
    for s in &spans {
        if parts.is_empty() || s.content.starts_with(' ') {
            parts.push(vec![]);
        }
        parts.last_mut().unwrap().extend(s.content.chars().map(|c| (c, s.style)));
    }
    if let Some(name) = parts.first_mut() {
        for r in hits {
            (name.iter_mut().take(r.end).skip(r.start)).for_each(|c| c.1 = hit_style(c.1));
        }
    }
    if fits {
        return vec![spans_of(parts.concat())];
    }
    // In cells, as the boxes are measured: a wide character takes two.
    let cell = |c: char| Span::raw(&*c.encode_utf8(&mut [0; 4])).width();
    let cells = |s: &[(char, Style)]| s.iter().map(|&(c, _)| cell(c)).sum::<usize>();
    let mut lines: Vec<Cells> = vec![vec![]];
    // On the line after a space, else on a new line, else not at all.
    let put = |lines: &mut Vec<Cells>, piece: &[(char, Style)]| {
        let w = cells(lines.last().unwrap());
        if w + usize::from(w > 0) + cells(piece) <= width {
            let line = lines.last_mut().unwrap();
            line.extend((w > 0).then_some((' ', Style::new())));
            line.extend_from_slice(piece);
        } else if cells(piece) <= width {
            lines.push(piece.to_vec());
        } else {
            return false;
        }
        true
    };
    let mut dot = None;
    for part in &parts {
        let start = part.iter().position(|c| c.0 != ' ').unwrap_or(part.len());
        let end = part.iter().rposition(|c| c.0 != ' ').map_or(start, |e| e + 1);
        let piece = &part[start..end];
        if let [('·', _)] = piece {
            dot = Some(piece);
            continue;
        }
        if let Some(d) = dot.take() {
            let w = cells(lines.last().unwrap());
            if w > 0 && w + 1 + cells(d) + 1 + cells(piece) <= width {
                put(&mut lines, d);
            } else if w > 0 {
                lines.push(vec![]);
            }
        }
        if put(&mut lines, piece) {
            continue;
        }
        for word in piece.split(|c| c.0 == ' ').filter(|w| !w.is_empty()) {
            if put(&mut lines, word) {
                continue;
            }
            if !lines.last().unwrap().is_empty() {
                lines.push(vec![]);
            }
            for &c in word {
                let line = lines.last().unwrap();
                if !line.is_empty() && cells(line) + cell(c.0) > width {
                    lines.push(vec![]);
                }
                lines.last_mut().unwrap().push(c);
            }
        }
    }
    lines.into_iter().map(spans_of).collect()
}

/// What follows a recommend entry out of reach: "not available", as its Via in the table.
fn out_of_reach(app: &App, m: &Model) -> Option<Span<'static>> {
    (!app.accessible(m)).then(|| Span::styled(format!(" {OUT_OF_REACH}"), fg(MUTED).add_modifier(Modifier::ITALIC)))
}

/// The model's name, the title, then every detail line, with `key:` labels and section headings
/// coloured, and which line is the note's.
fn detail(
    m: &Model,
    store: &Store,
    any: bool,
    (get, size): (Option<String>, Option<u64>),
) -> (String, Vec<Line<'static>>, Option<usize>) {
    let is_label = |k: &str| k.len() < 16 && k.trim().chars().all(|c| c.is_alphabetic() || c == ' ');
    let big = size.zip(crate::view::room(store)).is_some_and(|(b, r)| b > r);
    let mut lines = detail_rows(m, store, any, get.as_deref(), size).into_iter();
    let title = lines.next().map(|r| r.1).unwrap_or_default();
    let mut note = None;
    // A task's name in its colour, as its ★ in the table: on its fit line and after `favorite:`.
    let named = |t: &str| Span::styled(t.to_string(), fg(task_color(t)).add_modifier(BOLD));
    let lines = lines
        .enumerate()
        .map(|(i, (task, s))| {
            // Outside the match: an `if let` guard needs a newer Rust than Cargo.toml asks for.
            let fit = task.and_then(|t| Some((t, s.split_once(t)?)));
            match s.split_once(':') {
                Some((k, v)) if k.trim() == "favorite" && v.trim() != "-" => {
                    let pad = v.len() - v.trim_start().len();
                    let mut spans = vec![Span::styled(format!("{k}:"), fg(KEY)), Span::raw(v[..pad].to_string())];
                    for (i, t) in v.trim().split(", ").enumerate() {
                        spans.extend((i > 0).then(|| Span::raw(", ")));
                        spans.push(named(t));
                    }
                    Line::from(spans)
                }
                _ if fit.is_some() => {
                    let (t, (pre, post)) = fit.unwrap_or_default();
                    Line::from(vec![Span::raw(pre.to_string()), named(t), Span::raw(post.to_string())])
                }
                Some((k, v)) if k.trim() == "via" && s.starts_with("  ") => {
                    let (pad, said) = v.split_at(v.len() - v.trim_start().len());
                    let mut spans = vec![Span::styled(format!("{k}:"), fg(KEY)), Span::raw(pad.to_string())];
                    spans.extend(via_spans(m, any, get.is_some(), said, store, Style::new()));
                    Line::from(spans)
                }
                // Its label, the gap and the note, apart for the note to be written there.
                Some((k, v)) if k.trim() == "note" => {
                    note = Some(i);
                    let (pad, said) = v.split_at(v.len() - v.trim_start().len());
                    let label = Span::styled(format!("{k}:"), fg(KEY));
                    Line::from(vec![label, Span::raw(pad.to_string()), Span::raw(said.to_string())])
                }
                // A download's size grey when it is too big for your machine's memory, as in Via.
                Some((k, v)) if k.trim() == "size" && big => {
                    Line::from(vec![Span::styled(format!("{k}:"), fg(KEY)), Span::styled(v.to_string(), fg(MUTED))])
                }
                Some((k, v)) if s.starts_with("  ") && is_label(k) => {
                    Line::from(vec![Span::styled(format!("{k}:"), fg(KEY)), Span::raw(v.to_string())])
                }
                _ if s.ends_with(':') => heading(&s),
                _ => Line::from(s),
            }
        })
        .collect();
    (title, lines, note)
}

/// What `compare` drew, for `draw` to scroll it and `App` to move over it.
struct Compared {
    lines: Vec<Line<'static>>,
    /// The column under the cursor, for `App::compare_col`.
    col: usize,
    /// The first column shown, for `App::compare_x`, how many show, a screen for `◀` `▶`, and of
    /// how many, for the panel's bar.
    first: usize,
    shown: usize,
    of: usize,
    /// How many labels the search finds.
    hits: usize,
    /// The line of the model under the cursor.
    at: usize,
}

/// A label wraps no narrower than this, or than itself, so a column of short values still has
/// a label that reads in a line or two.
const LABEL_MIN: usize = 10;

/// `label` in lines of at most `w` chars, broken after a space, `_` or `-`, a word longer than
/// `w` on a line of its own, each with the char it starts at, for the search to underline.
fn wrap_label(label: &str, w: usize) -> Vec<(usize, String)> {
    let mut lines: Vec<(usize, String)> = vec![];
    let mut at = 0;
    for p in label.split_inclusive([' ', '_', '-']) {
        match lines.last_mut() {
            Some((_, l)) if format!("{l}{p}").trim_end().chars().count() <= w => l.push_str(p),
            _ => lines.push((at, p.to_string())),
        }
        at += p.chars().count();
    }
    lines.into_iter().map(|(a, l)| (a, l.trim_end().to_string())).collect()
}

/// The verdict, then a row per marked model and a column per value, as in the table: the best
/// of each column in green and the worst in red, of the models not `muted`, whose rows are grey,
/// and Via last, the widest. A label wraps over the header's lines, so a column is as wide as
/// its values. The cursor's column, `col` or the `jump`th label `query` finds, is marked under
/// its label and filled as in the table, and the one `sort` names, by its label and whether
/// highest first, has `▼` or `▲`, the `marked` models sorted by it as `App::compare_models`
/// sorts them. When the columns do not all fit in `avail` cells, the view starts at column
/// `first`, moved only as far as it takes to show the cursor's. Each model's row and each
/// column's label goes to `spots`. `any` is whether you have access to a model, and `get` the
/// mark of a model's download, for Via to read as in the table.
fn compare(
    marked: &[&Model],
    (any, get, store): (bool, crate::view::Get, &Store),
    (sel, (col, first), jump): (usize, (usize, usize), Option<isize>),
    (avail, sort): (usize, Option<(&str, bool)>),
    query: &str,
    muted: impl Fn(&Model) -> bool,
    spots: &mut Vec<Spot>,
) -> Compared {
    let (mut names, mut cols) = crate::view::compare_cols(marked, any, get, store);
    // Sorted here, so the rows are made once, as they are slow to make: their cells move with
    // their models.
    let mut models = marked.to_vec();
    if let Some(sort) = sort {
        let order = crate::view::compare_order(models.len(), &cols, sort);
        std::iter::once(&mut names).chain(&mut cols).for_each(|r| r.reorder(&order));
        models = order.into_iter().map(|i| marked[i]).collect();
    }
    let models = models.as_slice();
    // The sort's arrow after its label, as on the table's header.
    let arrow = |label: &str| match sort {
        Some((l, desc)) if l == label => {
            if desc {
                "↓"
            } else {
                "↑"
            }
        }
        _ => "",
    };
    let searched: Vec<String> = cols.iter().map(|c| c.label.clone()).collect();
    for c in &mut cols {
        c.label = format!("{}{}", c.label, arrow(&c.label));
    }
    let muted: Vec<bool> = models.iter().map(|m| muted(m)).collect();
    let (n, m) = (models.len(), cols.len());
    // The cells that read as the best and the worst of each column, of the models not muted: a
    // muted one holds neither, as in the table (`App::ext`), so a column does not lose them.
    let ext: Vec<Option<(&str, &str)>> = (cols.iter())
        .map(|r| {
            // None where every cell reads alike, the muted ones' too.
            r.ext?;
            let shown = (0..n).filter(|&i| !muted[i]);
            let mut it = shown.filter_map(|i| Some((r.vals.get(i).copied()??, r.cells[i].as_str())));
            let first = it.next()?;
            let (lo, hi) = it
                .fold((first, first), |(lo, hi), e| (if e.0 < lo.0 { e } else { lo }, if e.0 > hi.0 { e } else { hi }));
            let (best, worst) = if r.higher { (hi.1, lo.1) } else { (lo.1, hi.1) };
            (best != worst).then_some((best, worst))
        })
        .collect();
    let sel = sel.min(n.saturating_sub(1));
    // In cells as the terminal draws them, so a wide character keeps the columns in line.
    let cell_w = |s: &str| Span::raw(s).width();
    let name_w = names.cells.iter().map(|c| cell_w(c)).chain([names.label.chars().count()]).max().unwrap_or(0);
    let widths: Vec<usize> = cols
        .iter()
        .map(|c| {
            let vals = c.cells.iter().map(|s| cell_w(s)).max().unwrap_or(0);
            let words = wrap_label(&c.label, 0).iter().map(|(_, l)| l.chars().count()).max().unwrap_or(0);
            vals.max(words).max(LABEL_MIN.min(c.label.chars().count()))
        })
        .collect();
    let heads: Vec<_> = cols.iter().zip(&widths).map(|(c, &w)| wrap_label(&c.label, w)).collect();
    // A group of columns starts after the names and where the section changes, split from the
    // one before by a `│` in its gap, a cell wider, as in the table.
    let starts = |c: usize, f: usize| c == f || cols[c].section != cols[c - 1].section;
    let gap = |c: usize, f: usize| 2 + usize::from(starts(c, f));
    // How many columns from `f` on fit beside the names, always at least one.
    let fits = |f: usize| {
        let mut room = avail.saturating_sub(name_w);
        let ok = |&(c, w): &(usize, &usize)| {
            let fit = room >= w + gap(c, f);
            room = room.saturating_sub(w + gap(c, f));
            fit
        };
        widths.iter().enumerate().skip(f.min(m)).take_while(ok).count().max(1)
    };
    // Found in the label as it reads, after the arrow.
    let found_in = |c: usize| {
        let shift = cols[c].label.chars().count() - searched[c].chars().count();
        found(&searched[c], query).into_iter().map(|r| r.start + shift..r.end + shift).collect::<Vec<_>>()
    };
    let hits: Vec<usize> = (0..m).filter(|&c| !found_in(c).is_empty()).collect();
    let col = jump
        .and_then(|j| hits.get(j.rem_euclid(hits.len().max(1) as isize) as usize))
        .copied()
        .unwrap_or(col)
        .min(m.saturating_sub(1));
    let max_first = (0..m).find(|&f| f + fits(f) >= m).unwrap_or(0);
    let mut first = first.min(col).min(max_first);
    while col >= first + fits(first) {
        first += 1;
    }
    let shown = fits(first).min(m - first.min(m));
    let vis = first..first + shown;
    let mut out = vec![heading("verdict:")];
    out.extend(verdict_lines(models, store, avail));
    out.push(Line::default());
    if shown < m {
        out.push(key_line(&format!("columns {}-{} of {m}", first + 1, first + shown), &BTreeMap::new()));
    }
    // The labels, their last lines on the header's last, as the values under them: right
    // aligned, Via's left.
    let left = |c: usize| searched[c] == "Via";
    let h = heads.iter().map(Vec::len).max().unwrap_or(1);
    let head_top = out.len();
    for j in 0..h {
        let last = j + 1 == h;
        let name = if last { names.label.as_str() } else { "" };
        let mut spans = vec![Span::styled(format!("{name:<name_w$}"), fg(KEY))];
        for c in vis.clone() {
            if starts(c, first) {
                spans.extend([Span::raw(" "), Span::styled(SEP, fg(MUTED)), Span::raw(" ")]);
            } else {
                spans.push(Span::raw("  "));
            }
            let Some((at, piece)) = (j + heads[c].len()).checked_sub(h).map(|k| &heads[c][k]) else {
                let blank = if c == col { Style::new().bg(COLUMN) } else { Style::new() };
                spans.push(Span::styled(" ".repeat(widths[c]), blank));
                continue;
            };
            let (len, w) = (piece.chars().count(), widths[c]);
            let pad = w - len;
            let (before, after) = if left(c) { (0, pad) } else { (pad, 0) };
            // The search's matches in the label, on the piece of it this line holds.
            let lit: Vec<_> = found_in(c)
                .into_iter()
                .filter_map(|r| {
                    let (s, e) = (r.start.max(*at), r.end.min(at + len));
                    (s < e).then(|| s - at + before..e - at + before)
                })
                .collect();
            let text = format!("{}{piece}{}", " ".repeat(before), " ".repeat(after));
            // The cursor's column is filled from its header down, as in the table.
            let style = if c == col { fg(KEY).bg(COLUMN) } else { fg(KEY) };
            spans.extend(lit_at(Line::styled(text, style), &lit).spans);
        }
        out.push(Line::from(spans));
    }
    // Each label, from the gap before it, sorts by its column on a click.
    let mut x = name_w;
    for c in vis.clone() {
        let g = gap(c, first);
        spots.push(Spot { lines: head_top..out.len(), x: x + g - 1..x + g + widths[c], at: Stop::CompareCol(c) });
        x += widths[c] + g;
    }
    // The rule under the header, filled under the cursor's column and crossing the group lines,
    // as in the table. With columns off screen the panel takes the whole width, so it keeps its
    // size as it scrolls.
    let width = if shown < m { avail } else { x };
    let mut rule = vec![Span::styled("─".repeat(name_w), fg(MUTED))];
    for c in vis.clone() {
        rule.push(Span::styled(if starts(c, first) { "─┼─" } else { "──" }, fg(MUTED)));
        rule.push(Span::styled("─".repeat(widths[c]), if c == col { fg(MUTED).bg(COLUMN) } else { fg(MUTED) }));
    }
    rule.push(Span::styled("─".repeat(width.saturating_sub(x)), fg(MUTED)));
    out.push(Line::from(rule));
    let top = out.len();
    for (i, model) in models.iter().enumerate() {
        let plain = if muted[i] { fg(MUTED) } else { Style::new() };
        let name = &names.cells[i];
        let mut spans = vec![Span::styled(format!("{name}{}", " ".repeat(name_w - cell_w(name))), plain)];
        for c in vis.clone() {
            let r = &cols[c];
            let cell = r.cells[i].as_str();
            let style = match ext[c] {
                _ if muted[i] => fg(MUTED),
                // A list price, as in the table: not one you'd pay.
                _ if r.listed.get(i) == Some(&true) => fg(MUTED).add_modifier(Modifier::ITALIC),
                Some((best, _)) if cell == best => fg(GOOD).add_modifier(BOLD),
                Some((_, worst)) if cell == worst => fg(BAD),
                _ => Style::new(),
            };
            let pad = " ".repeat(widths[c] - cell_w(cell));
            if starts(c, first) {
                spans.extend([Span::raw(" "), Span::styled(SEP, fg(MUTED)), Span::raw(" ")]);
            } else {
                spans.push(Span::raw("  "));
            }
            let from = spans.len();
            if left(c) {
                if muted[i] {
                    spans.push(Span::styled(cell.to_string(), style));
                } else {
                    spans.extend(via_spans(model, any, get(model).is_some(), cell, store, style));
                }
                spans.push(Span::raw(pad));
            } else {
                spans.push(Span::styled(pad + cell, style));
            }
            // The cursor's column on a faint fill, as in the table, a chip keeping its own.
            if c == col {
                spans[from..].iter_mut().filter(|s| s.style.bg.is_none()).for_each(|s| s.style.bg = Some(COLUMN));
            }
        }
        spots.push(Spot { lines: out.len()..out.len() + 1, x: 0..usize::MAX, at: Stop::Compare(i) });
        out.push(Line::from(spans));
    }
    Compared { lines: out, col, first, shown, of: m, hits: hits.len(), at: top + sel }
}

/// The verdict as a small table: question, winner in green, margin dimmed.
/// A task's models that do not fit in `width` go on under the first, indented to it, or on the
/// lines under the winner where the panel is too narrow to have one beside it.
fn verdict_lines(models: &[&Model], store: &Store, width: usize) -> Vec<Line<'static>> {
    let rows = verdict(models, store);
    let w = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (w0, w1) = (w(0), w(1));
    let glue = Span::styled(" · ", fg(MUTED));
    rows.into_iter()
        .flat_map(|[q, win, margin]| {
            let label = vec![
                Span::styled(format!("  {q:<w0$}  "), fg(KEY)),
                Span::styled(format!("{win:<w1$}  "), fg(GOOD).add_modifier(BOLD)),
            ];
            let items: Vec<_> = margin.split(" · ").map(|m| Line::styled(m.to_string(), fg(MUTED))).collect();
            if w0 + w1 + 6 + items.iter().map(Line::width).max().unwrap_or(0) <= width {
                return wrapped(label, items, &glue, width);
            }
            let mut lines = vec![Line::from(label)];
            lines.extend(wrapped(vec![Span::raw("    ")], items, &glue, width));
            lines
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Back;
    use crate::cols::{ECI, NCOLS};
    use crate::data::Offer;
    use ratatui::crossterm::event::KeyCode;

    /// Killed from outside, the TUI gives the terminal back and exits as the signal would. The
    /// signal ends the process, so the test runs itself in a child to be killed.
    #[cfg(unix)]
    #[test]
    fn a_kill_gives_the_terminal_back() {
        if std::env::var_os("MODELCMP_KILLED").is_some() {
            TAKEN.store(true, Ordering::SeqCst);
            restore_on_signals();
            let _ = signal_hook::low_level::raise(signal_hook::consts::SIGTERM);
            std::thread::sleep(Duration::from_secs(5));
            return;
        }
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tui::tests::a_kill_gives_the_terminal_back", "--nocapture"])
            .env("MODELCMP_KILLED", "1")
            .output()
            .unwrap();
        let screen = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(128 + 15), "the status a shell gives a SIGTERM");
        assert!(screen.contains("\x1b[?1000l") && screen.contains("\x1b[?2004l"), "mouse reporting and paste off");
        assert!(screen.contains("\x1b[?25h") && screen.contains("\x1b[?1049l"), "the cursor shown, the shell's screen");
    }

    #[test]
    fn the_upgrade_is_the_installer_s() {
        let cmd = |exe: &str| upgrade_cmds(std::path::Path::new(exe), "0.2.0").map(|c| c.last().unwrap().join(" "));
        let brew = Some("brew upgrade danctorres/tap/modelcmp".to_string());
        assert_eq!(cmd("/opt/homebrew/Cellar/modelcmp/0.1.0/bin/modelcmp"), brew);
        assert_eq!(cmd("/home/linuxbrew/.linuxbrew/Cellar/modelcmp/0.1.0/bin/modelcmp"), brew);
        let cargo = format!("cargo install --locked --git {REPO} --tag v0.2.0");
        assert_eq!(cmd("/home/you/.cargo/bin/modelcmp"), Some(cargo));
        assert_eq!(cmd("/usr/local/bin/modelcmp"), None, "put there by hand: nothing to run");
        assert_eq!(cmd(""), None, "the path is not known");
    }

    #[test]
    fn the_logo_rows_line_up() {
        for logo in LOGOS {
            let w = logo[0].chars().count();
            assert!(logo.iter().all(|r| r.chars().count() == w), "centring and the band assume one width");
            assert!(
                TAGLINE.is_ascii() && TAGLINE.len() <= w,
                "the intro slices it by byte and centres it in that width"
            );
        }
    }

    fn model(name: &str, dev: &str, eci: Option<f64>, price: f64) -> Model {
        Model {
            key: name.into(),
            name: name.into(),
            developer: dev.into(),
            available: true,
            via: vec!["opencode".into()],
            eci,
            epoch: eci.map(|_| name.into()),
            context: 200_000,
            offers: vec![Offer {
                provider: "p".into(),
                id: name.into(),
                input: price,
                output: price,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn app() -> App {
        let models = vec![model("opus", "anthropic", Some(150.0), 5.0), model("flash", "google", Some(120.0), 0.1)];
        let fetched = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let mut a = App::new(Data { models, fetched, ..Default::default() }, Store::default());
        // No Arena scores here, so by ECI.
        (a.col, a.sort_col) = (ECI, ECI);
        a.rebuild();
        a.table.select(Some(0));
        a
    }

    #[test]
    fn an_empty_table_says_no_match() {
        let mut a = app();
        assert!(!render(&mut a, 120, 6).1.concat().contains("no match"));
        for c in "/zzz".chars() {
            a.key(KeyCode::Char(c).into());
        }
        a.key(KeyCode::Enter.into());
        let (_, lines) = render(&mut a, 120, 6);
        // Drawn with no line after the tabs, the status bar says it.
        assert!(lines[2].contains("no match") && lines[5].starts_with(" /zzz"), "{lines:?}");
        // The search is said after the tab that is on, not in the status bar.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 6)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let (top, bar) = (text(term.backend().buffer())[2].clone(), text(term.backend().buffer())[5].clone());
        assert!(top.starts_with("╭╯        ╰─ /zzz × ─") && !bar.contains("/zzz"), "{top} {bar}");
        // A click on its × drops it alone.
        let on = |x| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(hit(&a, Rect::new(0, 0, 120, 6), on(18)), Some(Mouse::Unfilter(Filter::Query, 18)));
        assert_eq!(hit(&a, Rect::new(0, 0, 120, 6), on(15)), None, "on its text");
        a.mouse(Mouse::Unfilter(Filter::Query, 18));
        assert!(a.query.is_empty() && a.rows.len() == 2);
    }

    #[test]
    fn the_filters_with_no_room_on_the_line_go_on_one_under_it() {
        let mut a = app();
        a.query = "o".into();
        a.store.dev_not = vec!["google".into()];
        a.bounds = vec![(PRICE, f64::NEG_INFINITY, 9.0)];
        a.rebuild();
        let lines = |a: &mut App, width, height| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            text(term.backend().buffer())
        };
        let l = lines(&mut a, 120, 6);
        assert!(l[2].starts_with("╭╯        ╰─ /o ×  Dev≠google ×  Price≤9.0 × ─"), "{}", l[2]);
        assert!(!l[5].contains("/o") && !l[5].contains("Price≤"), "{}", l[5]);
        // Whole filters only, the rest on a line under it in the header's box, which takes the
        // header and the rows down with the clicks on them, and a click on its × drops it.
        let l = lines(&mut a, 44, 12);
        assert!(l[2].starts_with("╭╯        ╰─ /o ×  Dev≠google × ─") && !l[2].contains("Price"), "{}", l[2]);
        assert!(l[3].starts_with("│ Price≤9.0 × ") && l[3].ends_with('│') && l[4].starts_with("│#"), "{l:?}");
        assert!(!l[11].contains("Price≤"), "not in the status bar too: {}", l[11]);
        let click = |a: &App, column, row| {
            let e = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            };
            hit(a, Rect::new(0, 0, 44, 12), e)
        };
        assert_eq!(click(&a, 12, 3), Some(Mouse::Unfilter(Filter::Bound(PRICE, false), 12)));
        assert_eq!([click(&a, 12, 4), click(&a, 12, 6)], [Some(Mouse::Header(0)), Some(Mouse::Cell(0, 0))]);
        // A screen with no row to spare for it leaves it to the status bar, and one with no room
        // for any on the line leaves them all there. Help, which they do not narrow, says none.
        let l = lines(&mut a, 44, 6);
        assert!(!l[2].contains("Price") && l[5].starts_with(" Price≤9.0"), "{l:?}");
        let l = lines(&mut a, 16, 6);
        assert!(!l[2].contains("/o") && l[5].starts_with(" /o"), "{l:?}");
        a.key(KeyCode::Char('?').into());
        let l = lines(&mut a, 120, 6);
        assert!(a.unfilter_at.is_empty() && !l[5].contains("/o") && !l[5].contains("Price≤"), "{}", l[5]);
        a.key(KeyCode::Esc.into());
        lines(&mut a, 44, 6);
        // Each × drops its own filter, a dropdown's saved, a bound kept as `rebuild` keeps it.
        let at = a.unfilter_at.clone();
        assert_eq!(
            at.iter().map(|p| p.1).collect::<Vec<_>>(),
            [Filter::Query, Filter::Pick(crate::view::Pick::DevNot)]
        );
        assert_eq!(a.mouse(Mouse::Unfilter(Filter::Pick(crate::view::Pick::DevNot), 0)), Some(Effect::Save));
        assert!(a.store.dev_not.is_empty() && a.query == "o" && a.bounds.len() == 1);
        assert_eq!(a.mouse(Mouse::Unfilter(Filter::Bound(PRICE, true), 0)), None);
        assert_eq!(a.bounds.len(), 1, "a minimum, which it has none of, leaves its maximum");
        assert_eq!(a.mouse(Mouse::Unfilter(Filter::Bound(PRICE, false), 0)), None);
        assert!(a.bounds.is_empty() && a.query == "o" && a.take_bounds_changed());
    }

    #[test]
    fn a_x_on_an_entry_of_a_list_takes_that_entry_back_alone() {
        use crate::view::Pick;
        let mut a = app();
        a.store.dev_not = ["google", "openai", "meta"].map(String::from).to_vec();
        a.rebuild();
        let lines = |a: &mut App, width, height| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            text(term.backend().buffer())
        };
        let l = lines(&mut a, 120, 6);
        assert!(l[2].starts_with("╭╯        ╰─ Dev≠google × openai × meta × ─"), "{}", l[2]);
        let at: Vec<_> = a.unfilter_at.iter().map(|u| u.1).collect();
        assert_eq!(at, (0..3).map(|i| Filter::Entry(Pick::DevNot, i)).collect::<Vec<_>>());
        // The cell clicked, the space after the ×, which tells a double click by the cell, not by
        // the × that moves under it as the line closes up.
        let x = a.unfilter_at[1].0.right() - 1;
        let e = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        let m = hit(&a, Rect::new(0, 0, 120, 6), e);
        assert_eq!(m, Some(Mouse::Unfilter(Filter::Entry(Pick::DevNot, 1), x)));
        assert_eq!(a.mouse(m.unwrap()), Some(Effect::Save));
        assert_eq!(a.store.dev_not, ["google", "meta"]);
        // Whole on the line under where the frame's has no room for all of it, and in the status
        // bar, as the CLI says it, where the screen has no line for it.
        let l = lines(&mut a, 30, 12);
        assert!(!l[2].contains("Dev") && l[3].starts_with("│ Dev≠google × meta × "), "{l:?}");
        let l = lines(&mut a, 30, 6);
        assert!(!l[2].contains("Dev") && l[5].starts_with(" Dev≠google,meta "), "{l:?}");
        // Lines that run out on it leave it whole to the status bar, none of it on them.
        a.store.dev_not = ["google", "openai", "meta", "xai"].map(String::from).to_vec();
        let l = lines(&mut a, 30, 9);
        assert!(
            !l[2].contains("Dev") && l[3].starts_with("│#") && l[8].starts_with(" Dev≠google,openai,meta"),
            "{l:?}"
        );
        assert!(a.unfilter_at.is_empty() && a.filter_lines == 0);
        // A part longer than its line is cut by the cells it takes, a wide letter two.
        assert_eq!(truncate_cells("/日本語の検索", 6), "/日本…");
        assert_eq!(truncate_cells("/abc", 6), "/abc");
    }

    #[test]
    fn the_filters_stay_after_the_table_tab_under_the_theme_list() {
        let mut a = app();
        a.query = "o".into();
        a.rebuild();
        let top = |a: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 8)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            text(term.backend().buffer())[2].clone()
        };
        assert!(top(&mut a).starts_with("╭╯        ╰─ /o × ─"), "{}", top(&mut a));
        a.key(KeyCode::Char('t').into());
        assert!(a.tab_on(TABS.len() - 1) && !a.tab_on(MINE), "the theme's tab is on");
        assert!(top(&mut a).starts_with(&format!("╭{} /o × ─", "─".repeat(11))), "{}", top(&mut a));
    }

    #[test]
    fn a_click_on_a_x_leaves_what_is_typed_or_open_and_drops_that_filter() {
        let mut a = app();
        a.query = "o".into();
        let reset = |a: &mut App| {
            a.bounds = vec![(PRICE, f64::NEG_INFINITY, 9.0)];
            a.rebuild();
        };
        // The ×'s cell on the line as drawn, and what a click there is.
        let click = |a: &mut App, i: usize| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            let (x, y) = (a.unfilter_at[i].0.right() - 2, a.unfilter_at[i].0.y);
            let on = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            };
            let m = hit(a, Rect::new(0, 0, 120, 20), on);
            (text(term.backend().buffer())[2].clone(), m)
        };
        // While a search is typed: it is kept, as enter keeps it.
        reset(&mut a);
        a.query.clear();
        "/op".chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        let (top, m) = click(&mut a, 0);
        assert!(top.starts_with("╭╯        ╰─ /op  Price≤9.0 × ─"), "{top}");
        let m = m.unwrap();
        assert!(matches!(m, Mouse::Unfilter(Filter::Bound(PRICE, false), _)), "{m:?}");
        a.mouse(m);
        assert!(a.input == Input::None && a.query == "op" && a.bounds.is_empty());
        // While a bound is typed: it goes, as esc takes it, and the × still drops its filter.
        reset(&mut a);
        a.col = ECI;
        ">6".chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        let (_, m) = click(&mut a, 1);
        a.mouse(m.unwrap());
        assert!(a.input == Input::None && a.bounds.is_empty(), "{:?}", a.bounds);
        // Under the theme list: the list closes and the filter goes.
        reset(&mut a);
        a.key(KeyCode::Char('t').into());
        let (_, m) = click(&mut a, 1);
        a.mouse(m.unwrap());
        assert!(a.input == Input::None && a.bounds.is_empty() && a.query == "op");
        // A second press of a double click on the same cell is none, the next filter's × taking
        // its place there, and one on another × is a click of its own.
        let (mut last, t) = (None, Instant::now());
        let soon = t + Duration::from_millis(200);
        assert_eq!(double(&mut last, Mouse::Unfilter(Filter::Query, 18), t), Some(Mouse::Unfilter(Filter::Query, 18)));
        assert_eq!(double(&mut last, Mouse::Unfilter(Filter::Task, 18), soon), None);
        let (mut last, other) = (None, Mouse::Unfilter(Filter::Task, 30));
        double(&mut last, Mouse::Unfilter(Filter::Query, 18), t);
        assert_eq!(double(&mut last, other, soon), Some(other));
    }

    #[test]
    fn recommend_says_the_filters_on_its_from_line_and_a_x_drops_one() {
        let mut a = app();
        a.query = "o".into();
        a.rebuild();
        a.key(KeyCode::Char('R').into());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let lines = text(term.backend().buffer());
        let from = lines.iter().position(|l| l.contains("from:")).unwrap();
        assert!(lines[from].contains("○ ✓ selected  /o ×"), "{}", lines[from]);
        assert!(!lines[19].contains("/o"), "not in the status bar too: {}", lines[19]);
        let x = Span::raw(&lines[from][..lines[from].find('×').unwrap()]).width() as u16;
        let on = |column| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: from as u16,
            modifiers: KeyModifiers::NONE,
        };
        let m = hit(&a, Rect::new(0, 0, 120, 20), on(x));
        assert_eq!(m, Some(Mouse::Unfilter(Filter::Query, x)));
        a.mouse(m.unwrap());
        assert!(a.query.is_empty() && a.view == View::Recommend);
    }

    #[test]
    fn under_the_theme_list_the_filters_stop_before_its_tab() {
        let mut a = app();
        // 70 characters: it fits before the theme's tab, and the bound after it would run under
        // it, so it goes on the line under.
        a.query = "a search long enough that the bound after it would run under the tab..".into();
        a.bounds = vec![(PRICE, f64::NEG_INFINITY, 9.0)];
        a.rebuild();
        a.key(KeyCode::Char('t').into());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        let lo = tab_ends(&a).nth(TABS.len() - 2).unwrap() as u16;
        assert_eq!(buf[(lo, 2)].symbol(), "┴", "{}", text(buf)[2]);
        let at = &a.unfilter_at;
        assert!(at.len() == 2 && at[0].0.right() < lo && at[1].0.y == 3, "{at:?}");
    }

    #[test]
    fn a_long_prompt_scrolls_and_keeps_its_cursor_off_the_hint() {
        // A note compare shows no place for is written in the status bar.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 8)).unwrap();
        let mut a = app();
        a.store.marked = vec!["opus".into(), "flash".into()];
        a.view = View::Compare;
        let text = "🔥 a note far longer than the room it has".to_string();
        let back = (a.col, a.hscroll);
        a.input = Input::Note { key: "opus".into(), cur: text.len(), text, back };
        term.draw(|f| draw(&mut a, f)).unwrap();
        let pos = term.get_cursor_position().unwrap();
        let buf = term.backend().buffer();
        let line: String = (0..60).map(|x| buf[(x, pos.y)].symbol()).collect();
        let hint = Span::raw(&line[..line.find("enter apply").expect("the prompt's keys")]).width() as u16;
        assert!(pos.y == 7 && pos.x < hint && line.contains("room it has"), "cursor at {} on {line:?}", pos.x);
    }

    #[test]
    fn a_panel_or_list_search_is_typed_on_its_box_after_its_title() {
        let draw_at = |a: &mut App, w: u16| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 16)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            let pos = term.get_cursor_position().unwrap();
            let lines = text(term.backend().buffer());
            (pos, lines[pos.y as usize].clone(), lines[15].clone())
        };
        let type_in = |a: &mut App, keys: &str| keys.chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        // Help's, long: scrolled sideways, the cursor after what was typed, the bar only its keys.
        let mut a = app();
        type_in(&mut a, "?/a search far longer than the room it has, so it scrolls sideways");
        let (pos, line, bar) = draw_at(&mut a, 60);
        assert!(line.contains("╭ keys ─ /") && line.contains("sideways ") && !line.contains("a search"), "{line}");
        assert_eq!(pos.x, Span::raw(&line[..line.find("sideways").unwrap() + 8]).width() as u16, "{line}");
        assert!(bar.starts_with(" SEARCH ") && !bar.contains("/a search") && bar.ends_with("esc cancel"), "{bar}");
        // After enter it stays on the box, with no cursor there.
        a.key(KeyCode::Enter.into());
        let (_, _, bar) = draw_at(&mut a, 60);
        assert!(!bar.contains("sideways"), "{bar}");
        // A dropdown's, which has no title, the bar naming the dropdown.
        let mut a = app();
        a.col = 1;
        type_in(&mut a, "d/an");
        let (pos, line, bar) = draw_at(&mut a, 120);
        assert!(line.contains("╭ /an ─"), "{line}");
        assert_eq!(pos.x, Span::raw(&line[..line.find("/an").unwrap() + 3]).width() as u16, "{line}");
        assert!(bar.contains("Dev ▾") && !bar.contains("/an"), "{bar}");
        // A choice list's, after its title.
        let mut a = app();
        type_in(&mut a, "t/no");
        let (_, line, bar) = draw_at(&mut a, 120);
        assert!(line.contains("╭ theme? ─ /no ─"), "{line}");
        assert!(!bar.contains("/no") && bar.ends_with("esc cancel"), "{bar}");
        // With no room on the box's line the status bar has it.
        let mut a = app();
        type_in(&mut a, "t/no");
        let (pos, _, bar) = draw_at(&mut a, 18);
        assert!(pos.y == 15 && bar.contains("/no"), "{bar}");
    }

    #[test]
    fn old_data_says_so_in_the_status_bar() {
        let mut a = app();
        a.col = PRICE;
        let (_, lines) = render(&mut a, 200, 4);
        assert!(!lines[3].contains(" old") && !lines[3].contains("r refresh"), "fresh: {}", lines[3]);
        a.data.fetched -= data::MAX_AGE.as_secs() + 3600;
        let (buf, lines) = render(&mut a, 200, 4);
        assert!(lines[3].starts_with(" data 25h old"), "{}", lines[3]);
        assert_eq!(buf[(cell(&lines[3], "data"), 3)].fg, BAD);
        assert!(
            lines[3].contains("% no cache  r refresh  │  enter details  x launch  H model's harness"),
            "{}",
            lines[3]
        );
        a.refreshing = true;
        data::set_cached(0.0);
        let (_, lines) = render(&mut a, 200, 4);
        assert!(
            lines[3].contains("s sort  d dropdown  % 90% cached  │"),
            "off the default, the way back: {}",
            lines[3]
        );
        assert!(!lines[3].contains(" old") && !lines[3].contains("r refresh"), "refreshing: {}", lines[3]);
    }

    #[test]
    fn via_fits_every_harness_of_a_model() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models[0].via = crate::data::vias().map(String::from).collect();
        a.set_data(data);
        let (_, lines) = render(&mut a, 222, 5);
        let via = lines[0].find("Via").unwrap();
        assert!(lines[2].trim_end().ends_with("│ oc pi omp cc cx gem cp oll llm"), "one line, short: {lines:?}");
        // A click finds the harness under it, as `draw` puts the frame around the table.
        let (area, x) = (Rect::new(0, 0, 224, 10), lines[0][..via].chars().count() as u16 + 1);
        let click = |column| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row: 5,
            modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
        };
        assert_eq!(hit(&a, area, click(x + 13)), Some(Mouse::Harness(0, 4)), "cx is codex");
        assert_eq!(hit(&a, area, click(x + 12)), Some(Mouse::At(0, VIA)), "the gap before it is none");
        // A search by the harness's name underlines its short one, whole.
        a.query = "codex".into();
        let (buf, _) = render(&mut a, 215, 5);
        let on = |x: u16| buf[(x, 2)].modifier.contains(Modifier::UNDERLINED);
        let x = x - 1 + 13;
        assert!(on(x) && on(x + 1) && !on(x - 1) && !on(x + 2), "cx alone");
        // And so does one by the short name itself.
        a.query = "cx".into();
        a.rebuild();
        let (buf, _) = render(&mut a, 215, 5);
        let on = |x: u16| buf[(x, 2)].modifier.contains(Modifier::UNDERLINED);
        assert!(a.rows.len() == 1 && on(x) && on(x + 1) && !on(x + 3), "cx finds codex");
        a.query.clear();
        a.rebuild();
        // A harness left out in the dropdown is grey, the model still showing for its others.
        a.store.via_not = vec!["codex".into()];
        let (buf, lines) = render(&mut a, 215, 5);
        let at = |s: &str| lines[2][..lines[2].find(s).unwrap()].chars().count() as u16;
        let (cx, oc) = (at("cx gem"), at("oc pi"));
        assert_eq!((buf[(cx, 2)].fg, buf[(oc, 2)].fg), (MUTED, dev_color("opencode")), "cx grey, oc not");
        a.store.via_not.clear();
        // The dropdown says which harness a short name is.
        a.col = VIA;
        a.key(KeyCode::Char('d').into());
        let (_, lines) = render(&mut a, 200, 14);
        assert!(lines.iter().any(|l| l.contains("☐ · opencode oc ")), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("☐ · pi  ")), "pi is pi: {lines:#?}");
    }

    fn render(app: &mut App, width: u16, height: u16) -> (Buffer, Vec<String>) {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        table(&mut buf, Rect { height: height - 1, ..area }, app);
        status(&mut buf, Rect { y: height - 1, height: 1, ..area }, app);
        let lines = text(&buf);
        (buf, lines)
    }

    /// Each line of `buf` as it reads.
    fn text(buf: &Buffer) -> Vec<String> {
        let a = buf.area;
        (a.y..a.bottom())
            .map(|y| (a.x..a.right()).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_owned())
            .collect()
    }

    #[test]
    fn theme_swaps_colours_and_paints_its_background() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        buf[(0, 0)].set_fg(Color::Black).set_bg(Color::LightBlue);
        buf[(1, 0)].set_fg(Color::Reset);
        buf[(2, 0)].set_fg(BAD).set_bg(Color::LightBlue);
        recolor(&mut buf, THEMES[crate::view::theme("nord")].1.as_ref(), None, None);
        // A marked row's ✗: nord's red, on its background with a little of the light blue in it.
        assert_eq!((buf[(2, 0)].fg, buf[(2, 0)].bg), (Color::from_u32(0xbf616a), Color::from_u32(0x3c4654)));
        // A pill: nord's background as the text, and the light blue kept, being the half of blue
        // that stands furthest from it.
        assert_eq!((buf[(0, 0)].fg, buf[(0, 0)].bg), (Color::from_u32(0x2e3440), Color::from_u32(0xa3d0e8)));
        assert_eq!((buf[(1, 0)].fg, buf[(1, 0)].bg), (Color::from_u32(0xd8dee9), Color::from_u32(0x2e3440)));
        let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
        recolor(&mut buf, None, None, None);
        assert_eq!(buf[(0, 0)].bg, Color::Reset, "the terminal's own colours keep its background");
        // A harness's chip is filled with the colour its name has when it is not the chosen one.
        for theme in [None, THEMES[crate::view::theme("nord")].1.as_ref()] {
            for term_bg in [None, Some(0x1e1e2e)] {
                let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
                buf[(0, 0)].set_style(fg(dev_color("claude")));
                buf[(1, 0)].set_style(chip(dev_color("claude")));
                recolor(&mut buf, theme, term_bg, None);
                assert_eq!(buf[(1, 0)].bg, buf[(0, 0)].fg, "{term_bg:?}");
                let full = buf[(1, 0)].bg;
                // Behind a box, its fill half mixed into the background, so it fades as the text
                // around it, once there are colours to mix: else its colour as text.
                let slots: [u32; 16] = std::array::from_fn(|i| 0x0f0f0f * i as u32);
                for s in [None, Some(&slots)] {
                    let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
                    buf[(0, 0)].set_style(fg(dev_color("claude")).add_modifier(Modifier::DIM));
                    buf[(1, 0)].set_style(chip(dev_color("claude")).add_modifier(Modifier::DIM));
                    recolor(&mut buf, theme, term_bg, s);
                    let (name, pill) = (&buf[(0, 0)], &buf[(1, 0)]);
                    let mixed = match (theme, term_bg, s) {
                        (Some(p), ..) => Some(wash(full, p.bg, PILL_FADE)),
                        (None, Some(b), Some(s)) => Some(wash(Color::from_u32(s[ansi(full).unwrap()]), b, PILL_FADE)),
                        _ => None,
                    };
                    match mixed {
                        Some(c) => assert_eq!(pill.bg, c, "{term_bg:?} {s:?}"),
                        None => assert_eq!((pill.fg, pill.bg), (name.fg, name.bg), "{term_bg:?}"),
                    }
                }
            }
        }
        let reply = "]11;rgb:1e1e/1e1e/2e2e".to_string()
            + &(0..16).map(|i| format!("]4;{i};rgb:{i:02x}{i:02x}/0000/ffff\\")).collect::<String>();
        let slots = parse_ansi(&reply).unwrap();
        assert_eq!((slots[0], slots[11], slots[15]), (0x0000ff, 0x0b00ff, 0x0f00ff));
        assert_eq!(parse_bg(&reply), Some(0x1e1e2e), "the background's reply comes first");
        assert_eq!(parse_bg(&reply[22..]), None, "a slot's colour is not the background");
        assert_eq!(parse_ansi("]11;rgb:1e1e/1e1e/2e2e]4;0;rgb:0000/0000/0000"), None, "all 16 or none");
        // As the tty sends them, each ended by BEL or ST, and the cursor's position last.
        let raw = "\x1b]11;rgb:1e1e/1e1e/2e2e\x07".to_string()
            + &(0..16).map(|i| format!("\x1b]4;{i};rgb:{i:02x}{i:02x}/0000/ffff\x1b\\")).collect::<String>();
        assert_eq!((parse_bg(&raw), parse_ansi(&raw)), (Some(0x1e1e2e), Some(slots)));
        assert!(!positioned(&raw) && !positioned(&format!("{raw}\x1b[24;1")), "not until its R is in");
        assert!(positioned(&format!("{raw}\x1b[24;1R")), "then nothing more is waited for");
        assert!(!positioned("\x1b[A\x1b[1;5A"), "an arrow key is no position");
        // A marked row with them: a solid fill, or a faint one mixed from the terminal's
        // background once it told it, which leaves a pill as it is.
        let mut buf = Buffer::empty(Rect::new(0, 0, 2, 1));
        buf[(0, 0)].set_fg(BAD).set_bg(MARK);
        buf[(1, 0)].set_fg(Color::Black).set_bg(MARK);
        recolor(&mut buf, None, None, None);
        assert_eq!(buf[(0, 0)].bg, MARK);
        let mut behind = Buffer::empty(Rect::new(0, 0, 1, 1));
        behind[(0, 0)].set_style(fg(Color::Black).bg(MARK).add_modifier(Modifier::DIM));
        recolor(&mut behind, None, None, None);
        assert_eq!(behind[(0, 0)].bg, MARK, "a selected row behind a box keeps its fill");
        recolor(&mut buf, None, parse_bg("]11;rgb:1e1e/1e1e/2e2eg"), None);
        assert_eq!((buf[(0, 0)].fg, buf[(0, 0)].bg), (BAD, Color::from_u32(0x252d47)));
        assert_eq!(buf[(1, 0)].bg, MARK);
        // The cursor's is a grey: white in a dark background, black in a light one, or the
        // theme's text colour in its background.
        for (theme, bg, fill) in [(None, 0x1e1e2e, 0x30303e), (None, 0xffffff, 0xeaeaea), (Some("nord"), 0, 0x3b414d)] {
            let mut buf = Buffer::empty(Rect::new(0, 0, 1, 1));
            buf[(0, 0)].set_bg(CURSOR);
            recolor(&mut buf, theme.and_then(|t| THEMES[crate::view::theme(t)].1.as_ref()), Some(bg), None);
            assert_eq!(buf[(0, 0)].bg, Color::from_u32(fill), "{theme:?} on {bg:06x}");
        }
        assert_eq!([parse_bg(""), parse_bg("rgb:ff/00")], [None, None], "no reply, or half of one");
    }

    /// Text a theme paints must be legible on what is behind it: the WCAG ratio for bold text,
    /// 3:1, for every colour a row or a pill can take, and 2.2:1 on a marked row's faint fill.
    /// Dark text on a light background is thinner to the eye than light on dark, so a light
    /// theme's colours need 5:1, or they are thin next to its plain text; gameboy's four shades
    /// of one green have no room for it.
    #[test]
    fn every_theme_reads_on_its_own_background() {
        let lum = |c: u32| {
            let f = |s: u32| {
                let v = f64::from((c >> s) & 255) / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
        };
        let ratio = |a: u32, b: u32| (lum(a).max(lum(b)) + 0.05) / (lum(a).min(lum(b)) + 0.05);
        for (name, p) in THEMES.iter().filter_map(|(n, p)| p.as_ref().map(|p| (n, p))) {
            // A marked row's fill, or the cursor's when that leaves a colour harder to read.
            let fills = [MARK, CURSOR].map(|c| hex(fill(c, p)));
            let on_fill = |c: u32| fills.iter().map(|f| ratio(c, *f)).fold(f64::MAX, f64::min);
            let min = if lum(p.bg) > 0.5 && *name != "gameboy" { 5.0 } else { 3.0 };
            for c in p.accents.iter().chain([&p.text]) {
                assert!(ratio(*c, p.bg) >= min, "{name}: {c:06x} on the background, {:.1}:1", ratio(*c, p.bg));
                assert!(on_fill(*c) >= 2.2, "{name}: {c:06x} on a fill, {:.1}:1", on_fill(*c));
            }
            // Every colour the drawing code names, as text on the background and as a pill's fill.
            for c in [
                Color::Red,
                Color::Green,
                Color::Yellow,
                Color::Blue,
                Color::Magenta,
                Color::Cyan,
                Color::LightRed,
                Color::LightGreen,
                Color::LightYellow,
                Color::LightBlue,
                Color::LightMagenta,
                Color::LightCyan,
            ] {
                let (text, fill) = (hex(resolve(c, Some(p))), hex(contrasting(c, p)));
                assert!(ratio(text, p.bg) >= min, "{name}: {c:?} as text, {:.1}:1", ratio(text, p.bg));
                assert!(ratio(fill, p.bg) >= 3.0, "{name}: {c:?} as a pill, {:.1}:1", ratio(fill, p.bg));
                assert!(on_fill(text) >= 2.2, "{name}: {c:?} on a fill, {:.1}:1", on_fill(text));
            }
            assert!(ratio(p.ansi[8], p.bg) >= 2.5, "{name}: muted text, {:.1}:1", ratio(p.ansi[8], p.bg));
            assert!(on_fill(p.ansi[8]) >= 2.2, "{name}: muted on a fill, {:.1}:1", on_fill(p.ansi[8]));
        }
    }

    /// Two developers must not get colours that look the same: the accents stay apart by the
    /// weighted RGB distance (a redmean approximation), and their count divides `dev_color`'s 210
    /// so a developer keeps its colour from theme to theme where the counts share a factor.
    #[test]
    fn accents_are_told_apart() {
        for (name, p) in THEMES.iter().filter_map(|(n, p)| p.as_ref().map(|p| (n, p))) {
            assert_eq!(210 % p.accents.len(), 0, "{name}: {} accents do not divide 210", p.accents.len());
            for (i, &x) in p.accents.iter().enumerate() {
                for &y in &p.accents[i + 1..] {
                    assert!(apart(x, y) >= 60.0, "{name}: {x:06x} and {y:06x} look alike, {:.0}", apart(x, y));
                }
            }
        }
    }

    fn chan(c: u32, shift: u32) -> f64 {
        f64::from((c >> shift) & 255)
    }

    fn apart(x: u32, y: u32) -> f64 {
        let (dr, dg, db) = (chan(x, 16) - chan(y, 16), chan(x, 8) - chan(y, 8), chan(x, 0) - chan(y, 0));
        let rm = (chan(x, 16) + chan(y, 16)) / 2.0;
        ((2.0 + rm / 256.0) * dr * dr + 4.0 * dg * dg + (3.0 - rm / 256.0) * db * db).sqrt()
    }

    /// A ticked entry in a list shows it by the colour of its ✓, so that colour cannot look like
    /// a muted ☐. Slot 12 is the mark's and slot 8 the muted one's.
    #[test]
    fn the_mark_parts_from_an_empty_box() {
        for (name, p) in THEMES.iter().filter_map(|(n, p)| p.as_ref().map(|p| (n, p))) {
            let d = apart(p.ansi[12], p.ansi[8]);
            assert!(d >= 130.0, "{name}: ✓ {:06x} and ☐ {:06x} look alike, {d:.0}", p.ansi[12], p.ansi[8]);
        }
    }

    fn hex(c: Color) -> u32 {
        match c {
            Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
            c => panic!("not a theme colour: {c:?}"),
        }
    }

    /// What a row says by colour has to hold in every theme: a best, a worst, a plain and a
    /// muted value are four colours, a task's ★ is its own and not the muted ☆'s, no developer
    /// is in the grey of a model out of reach, and the cursor's fill is not a marked row's.
    #[test]
    fn roles_are_told_apart() {
        for (name, p) in THEMES.iter().filter_map(|(n, p)| p.as_ref().map(|p| (n, p))) {
            let of = |c: Color| hex(resolve(c, Some(p)));
            let far = |what: &str, x: u32, y: u32, min: f64| {
                assert!(apart(x, y) >= min, "{name}: {what} {x:06x} and {y:06x} look alike, {:.0}", apart(x, y));
            };
            let values = [of(GOOD), of(BAD), p.text, of(MUTED)];
            for (i, &x) in values.iter().enumerate() {
                values[i + 1..].iter().for_each(|&y| far("values", x, y, 100.0));
            }
            let tasks = TASK.map(of);
            for (i, &x) in tasks.iter().enumerate() {
                tasks[i + 1..].iter().for_each(|&y| far("tasks", x, y, 60.0));
                far("a task and muted", x, of(MUTED), 60.0);
            }
            p.accents.iter().for_each(|&x| far("a developer and muted", x, of(MUTED), 60.0));
            let [mark, cursor] = [MARK, CURSOR].map(|c| hex(fill(c, p)));
            far("the fills", mark, cursor, 14.0);
            // A match is told from the name around it by its yellow, as a gold ★ and a mid price
            // are from plain text. Amber is one hue, where the underline and the bold say it.
            if *name != "amber" {
                far("yellow and plain text", of(MATCH), p.text, 100.0);
            }
        }
    }

    /// The cursor's column is told from the background in every theme, its row more so.
    #[test]
    fn the_column_reads() {
        for (name, p) in THEMES.iter().filter_map(|(n, p)| p.as_ref().map(|p| (n, p))) {
            let [column, cursor] = [COLUMN, CURSOR].map(|c| hex(fill(c, p)));
            let (col, row) = (apart(column, p.bg), apart(cursor, p.bg));
            assert!(col >= 20.0, "{name}: the column's fill {column:06x} looks like the background, {col:.0}");
            assert!(row > col, "{name}: the row's fill is no stronger than the column's");
        }
    }

    /// `dev_color` gives each Via name its own place, so every theme needs a colour for each.
    #[test]
    fn every_theme_keeps_the_harnesses_apart() {
        let n = crate::data::vias().map(dev_color).collect::<std::collections::HashSet<_>>().len();
        assert_eq!(n, crate::data::vias().count() - 2, "only omp shares one, pi's, and llama-cli ollama's");
        assert!(DEVS.len() >= n, "the terminal's own: {} for {n}", DEVS.len());
        for (name, p) in THEMES.iter().filter_map(|(n, p)| p.as_ref().map(|p| (n, p))) {
            assert!(p.accents.len() >= n, "{name}: {} accents for {n}", p.accents.len());
        }
    }

    #[test]
    fn f_and_e_hint_the_key_that_empties_them() {
        let mut a = app();
        a.store.toggle_favorite("coding:high", "flash");
        a.store.toggle_excluded("flash");
        a.rebuild();
        for (tab, hint) in [('F', "D unfavorite all"), ('E', "X unexclude all")] {
            assert!(!hints(&a, 200).contains(&hint), "{hint}: not outside {tab}");
            a.key(KeyCode::Char(tab).into());
            assert!(hints(&a, 200).contains(&hint), "{hint}: a hint in {tab}");
            a.key(KeyCode::Char(tab).into());
        }
        a.store.excluded.clear();
        a.store.dev_not = vec!["anthropic".into()];
        a.rebuild();
        assert!(hints(&a, 200).contains(&"X unexclude all"), "out of E too while a dropdown hides models");
        a.key(KeyCode::Char('E').into());
        assert!(hints(&a, 200).contains(&"X unexclude all"), "for the ones a dropdown leaves out too");
    }

    #[test]
    fn marked_row_is_checked_and_coloured() {
        let mut a = app();
        a.store.marked = vec!["flash".into()];
        let (buf, lines) = render(&mut a, 120, 5);
        let row = |m: &str| lines.iter().position(|l| l.contains(m)).unwrap() as u16;
        let (opus, flash) = (row("opus"), row("flash"));
        assert!(lines[flash as usize].contains('✓') && lines[opus as usize].contains('☐'), "checkboxes: {lines:?}");
        a.rebuild();
        let deselect = |a: &App| ["u deselect all", "V highlight"].iter().all(|h| hints(a, 200).contains(h));
        assert!(deselect(&a) && !deselect(&app()), "u and V are hints while a model is selected");
        let filled = |y: u16| (0..120).all(|x| buf[(x, y)].bg == MARK && buf[(x, y)].fg == Color::Black);
        assert!(filled(flash), "the row is filled from end to end, black on the mark colour");
        assert!((0..120).all(|x| buf[(x, opus)].bg != MARK), "and only that row");
        assert!(buf[(cell(&lines[flash as usize], "flash"), flash)].modifier.contains(BOLD));
        // Out of reach and not marked: the row is muted, but for what says the same on every row.
        let mut data = std::mem::take(&mut a.data);
        data.models[0].available = false;
        a.set_data(data);
        a.key(KeyCode::Char('a').into());
        a.key(KeyCode::Char('G').into()); // off the cursor, which has a fill of its own
        let (buf, lines) = render(&mut a, 203, 5);
        let opus = lines.iter().position(|l| l.contains("opus")).unwrap() as u16;
        let at = |pat: &str| buf[(cell(&lines[opus as usize], pat), opus)].fg;
        assert_eq!(at("opus"), MUTED, "{lines:?}");
        assert_eq!(at("anthropic"), MUTED, "the developer's colour gives way");
        assert_eq!(at("5.0"), MUTED, "and so does the price level's");
        assert_eq!(at("150"), MUTED, "and the best's: the extremes are of the models to use");
        // Marked as well, a favorite and excluded: filled all the same. With the terminal's own
        // colours the fill is solid, so the ★ and the ✗ are black too.
        a.store.marked.push("opus".into());
        a.store.toggle_favorite("coding:high", "opus");
        a.store.toggle_excluded("opus");
        let (buf, lines) = render(&mut a, 203, 5);
        assert!(lines[opus as usize].contains('★') && lines[opus as usize].contains('✗'), "{lines:?}");
        assert!((0..203).all(|x| buf[(x, opus)].bg == MARK && buf[(x, opus)].fg == Color::Black), "{lines:?}");
        assert!(buf[(cell(&lines[opus as usize], "opus"), opus)].modifier.contains(BOLD));
        assert!(lines[opus as usize].contains("not available"), "{lines:?}");
        // A search hit on the fill has the yellow behind it, still black.
        a.query = "opus".into();
        let (buf, lines) = render(&mut a, 203, 5);
        let hit = &buf[(cell(&lines[opus as usize], "opus"), opus)];
        assert_eq!((hit.fg, hit.bg), (Color::Black, MATCH), "{lines:?}");
        // A theme's fill is faint (`recolor`), so there the row keeps its colours on it.
        a.store.theme = "nord".into();
        let (buf, lines) = render(&mut a, 203, 5);
        let at = |pat: &str| buf[(cell(&lines[opus as usize], pat), opus)].fg;
        assert!((0..203).all(|x| buf[(x, opus)].bg == MARK), "{lines:?}");
        assert_eq!([at("✓"), at("★"), at("✗"), at("opus")], [MARK, STAR, BAD, MATCH], "{lines:?}");
        a.query.clear();
        let (buf, lines) = render(&mut a, 203, 5);
        let at = |pat: &str| buf[(cell(&lines[opus as usize], pat), opus)].fg;
        assert_eq!([at("opus"), at("anthropic")], [MUTED, MUTED], "muted as off the fill: {lines:?}");
        a.store.theme.clear();
        // And so with the terminal's own colours, once it told its background.
        a.term_bg = Some(0);
        let (buf, lines) = render(&mut a, 203, 5);
        assert_eq!(buf[(cell(&lines[opus as usize], "★"), opus)].fg, STAR, "{lines:?}");
        a.term_bg = None;
        // In compare its row is muted.
        let rows = compare(
            &a.marked_models(),
            (a.any_available(), &|_| None, &a.store),
            (0, (0, 0), None),
            (200, None),
            "",
            |m| a.muted(m),
            &mut vec![],
        )
        .lines;
        let row = rows.iter().rfind(|l| l.to_string().contains("opus")).unwrap();
        assert!(row.spans.iter().all(|s| s.content.trim().is_empty() || s.style.fg == Some(MUTED)), "{row:?}");
        // Back in the available view it shows only for being marked, and says so.
        a.key(KeyCode::Char('m').into());
        let (_, lines) = render(&mut a, 203, 5);
        let opus = lines.iter().position(|l| l.contains("opus")).unwrap();
        assert!(lines[opus].contains("not available"), "{lines:?}");
        assert!(lines[4].starts_with(" 2 selected"), "the bar has no count of the models: {}", lines[4]);
        // Its tab counts it, and a click past the count is still on the next tab.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(181, 20)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let tabs = &text(term.backend().buffer())[1];
        assert!(tabs.contains(" m mine +1 "), "{tabs}");
        assert_eq!(tab_ends(&a).next(), Some(13));
    }

    #[test]
    fn the_frame_says_a_sort_by_size() {
        let mut a = app();
        let top = |a: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 12)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            text(term.backend().buffer()).join("\n")
        };
        (a.sort_col, a.descending) = (VIA, false);
        a.rebuild();
        assert!(top(&mut a).contains(" ↑ by Via "), "{}", top(&mut a));
        a.store.via_pick = vec![crate::launch::DOWNLOAD.into()];
        a.rebuild();
        assert!(top(&mut a).contains(" ↑ by Via size "), "{}", top(&mut a));
        // Dev scrolled out of view has no header to say its sort on.
        let mut cols = layout(200, &a);
        assert!(cols.shows(1));
        cols.dev_w = 0;
        assert!(!cols.shows(1));
    }

    #[test]
    fn a_click_on_the_more_marker_pages_past_a_column_cut_short_at_the_start() {
        // A narrow screen and a wide Via: Via starts the view cut short, and `▶` still goes on to
        // Notes rather than to Via again.
        let mut a = app();
        a.data.models[0].via = crate::data::vias().map(String::from).collect();
        a.col = VIA;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(44, 12)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        a.more = more_at(term.backend().buffer());
        let l = layout(42, &a);
        assert_eq!((l.first, l.next), (VIA - 1, Some(NOTES)), "Via starts the view, cut short");
        let &(column, row, _) = a.more.iter().find(|(.., m)| *m == Mouse::Cols(1)).expect("a ▶");
        let e =
            MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column, row, modifiers: KeyModifiers::NONE };
        a.mouse(hit(&a, Rect::new(0, 0, 44, 12), e).unwrap());
        term.draw(|f| draw(&mut a, f)).unwrap();
        assert_eq!((a.col, a.hscroll), (NOTES, NOTES - 1));
    }

    #[test]
    fn a_click_on_a_more_marker_scrolls_that_way() {
        // A phone's terminal sends taps and no sideways wheel: the `▶` pages the columns, the
        // first one cut off starting the view, and `◀` back, the one before it ending the view.
        let mut a = app();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12)).unwrap();
        let area = Rect::new(0, 0, 60, 12);
        let mut draw_at = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            a.more = more_at(term.backend().buffer());
        };
        let click = |a: &App, dir: isize| {
            let &(column, row, _) = a.more.iter().find(|(.., m)| *m == Mouse::Cols(dir)).expect("a marker");
            let e = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            };
            hit(a, area, e)
        };
        draw_at(&mut a);
        let cut = layout(58, &a).next.expect("columns cut off");
        assert_eq!(click(&a, 1), Some(Mouse::ToCol(cut - 1, cut)));
        a.mouse(Mouse::ToCol(cut - 1, cut));
        draw_at(&mut a);
        assert_eq!((a.col, layout(58, &a).first), (cut, cut - 1), "the first column cut off starts the view");
        let Some(Mouse::ToCol(0, back)) = click(&a, -1) else { panic!("{:?}", click(&a, -1)) };
        assert!(back < cut);
        a.mouse(Mouse::ToCol(0, back));
        draw_at(&mut a);
        assert_eq!((a.col, layout(58, &a).next), (back, Some(cut)), "the one before the view ends it");
        // Under a prompt it is a click, which leaves it, where the wheel is still.
        a.key(KeyCode::Char('/').into());
        a.mouse(Mouse::Cols(1));
        assert!(matches!(a.input, Input::Search { .. }));
        a.mouse(click(&a, -1).unwrap());
        assert_eq!(a.input, Input::None);
    }

    #[test]
    fn a_click_on_the_down_marker_moves_one_page() {
        // As `PgDn` does: a page, not the wheel's three of them.
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.extend((0..40).map(|i| model(&format!("m{i}"), "x", Some(i as f64), 1.0)));
        a.set_data(data);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        a.more = more_at(term.backend().buffer());
        let down = a.more.iter().find(|&&(x, _, m)| x == 79 && m == Mouse::Scroll(1));
        let &(column, row, _) = down.expect("a ▼ on the right border");
        let e =
            MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column, row, modifiers: KeyModifiers::NONE };
        let before = a.table.selected().unwrap_or(0);
        a.mouse(hit(&a, Rect::new(0, 0, 80, 16), e).unwrap());
        assert_eq!(a.table.selected().unwrap_or(0) - before, a.page as usize);
    }

    #[test]
    fn a_click_on_a_key_in_help_moves_to_it() {
        let mut a = app();
        a.key(KeyCode::Char('?').into());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let (rect, _) = *a.spots.iter().find(|(_, s)| *s == Stop::Help(2)).expect("a spot per row");
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        };
        let hit = hit(&a, Rect::new(0, 0, 120, 30), click);
        assert_eq!(hit, Some(Mouse::Open(Stop::Help(2))));
        a.mouse(double(&mut None, hit.unwrap(), Instant::now()).unwrap());
        assert_eq!(a.help_sel, 2);
    }

    #[test]
    fn access_to_no_model_says_so_above_the_first_row() {
        let mut a = app();
        assert!(!render(&mut a, 120, 6).1.concat().contains(NO_ACCESS));
        let mut data = std::mem::take(&mut a.data);
        data.models.iter_mut().for_each(|m| m.available = false);
        a.set_data(data);
        let (buf, lines) = render(&mut a, 120, 6);
        assert!(lines[2].contains(NO_ACCESS) && buf[(cell(&lines[2], "no harness"), 2)].fg == Color::Yellow);
        assert!(lines[3].contains("opus") && !lines[5].contains("available"), "{lines:?}");
        a.key(KeyCode::Char('a').into());
        assert!(!a.all && a.status == NO_ACCESS, "and the key says so: {}", a.status);
        // The clicks on the rows start under it too; the tabs and the frame put them three lines further down.
        let click = |row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 12,
            row,
            modifiers: KeyModifiers::NONE,
        };
        let on = |row| hit(&a, Rect::new(0, 0, 120, 9), click(row));
        assert_eq!((on(5), on(6)), (None, Some(Mouse::Cell(0, 0))));
    }

    /// The cell where `pat` starts on `line`, which may hold multi-byte glyphs before it.
    fn cell(line: &str, pat: &str) -> u16 {
        line[..line.find(pat).unwrap()].chars().count() as u16
    }

    fn words(line: &str) -> Vec<&str> {
        line.split_whitespace().collect()
    }

    #[test]
    fn search_hits_are_underlined() {
        let mut a = app();
        a.query = "goo fla".into();
        a.rebuild();
        let (buf, lines) = render(&mut a, 120, 4);
        let row = &lines[2];
        let (name, dev) = (cell(row, "flash"), cell(row, "google"));
        let under = |x: u16| buf[(x, 2)].modifier.contains(Modifier::UNDERLINED);
        assert!((name..name + 3).all(under) && !under(name + 3), "fla of flash");
        assert!((dev..dev + 3).all(under) && !under(dev + 3), "goo of google");
        a.store.set_note("opus", "good at refactors");
        a.query = "refac".into();
        a.rebuild();
        let (buf, lines) = render(&mut a, 215, 4);
        assert_eq!((a.rows.len(), words(&lines[2])[4]), (1, "opus"), "notes are searched");
        let x = cell(&lines[2], "refactors");
        let under = |x: u16| buf[(x, 2)].modifier.contains(Modifier::UNDERLINED);
        assert!((x..x + 5).all(under) && !under(x + 5), "refac of the note");
        a.query = "openc".into();
        a.rebuild();
        let (buf, lines) = render(&mut a, 215, 4);
        assert_eq!(a.rows.len(), 2, "Via is searched");
        let x = cell(&lines[2], "│ oc") + 2;
        assert!(buf[(x, 2)].modifier.contains(Modifier::UNDERLINED), "openc is the Via column's oc");
    }

    #[test]
    fn wide_table_shows_every_column_and_extremes() {
        let mut a = app();
        let (buf, lines) = render(&mut a, 229, 6);
        let header =
            "# Model Dev ▾ Released │ Price ▾ $in $cache $out Ctx │ ECI↓ ▾ Coding ▾ Agentic ▾ │ Tok/s │ Via ▾ Notes";
        assert_eq!(words(&lines[0]), words(header));
        // A rule under the header, crossing the lines between the groups of columns.
        assert!(lines[1].starts_with('─') && lines[1].matches('┼').count() == 4, "{}", lines[1]);
        let sep = cell(&lines[0], "│");
        assert_eq!((cell(&lines[1], "┼"), cell(&lines[3], "│")), (sep, sep), "the group lines run straight down");
        assert_eq!(buf[(sep, 3)].fg, MUTED, "and are muted");
        let via = lines[3].rfind("oc").expect(&lines[3]);
        assert_eq!(
            buf[(lines[3][..via].chars().count() as u16, 3)].fg,
            dev_color("opencode"),
            "harnesses are coloured"
        );
        assert_eq!(&words(&lines[2])[..11], ["1", "☐", "☆", "·", "opus", "anthropic", "-", "│", "5.0", "5.0", "5.0"]);
        assert_eq!(&words(&lines[3])[..11], ["2", "☐", "☆", "·", "flash", "google", "-", "│", "0.10", "0.10", "0.10"]);
        assert!(!lines[5].contains("available"), "no count of the models: {}", lines[5]);
        assert!(
            lines[5].ends_with(
                "| columns  / filter  s sort  d dropdown  │  enter details  x launch  H model's harness  space select  f fav  e exclude  i note  │  ? help  q quit  K all keys"
            ),
            "{}",
            lines[5]
        );
        assert_eq!(buf[(cell(&lines[5], "│"), 5)].fg, MUTED, "groups are split by a muted rule");
        assert!((0..200).all(|x| buf[(x, 2)].bg == CURSOR), "row 0 is under the cursor");
        assert_eq!(buf[(cell(&lines[2], "anthropic"), 2)].fg, dev_color("anthropic"), "and keeps its colours");
        assert_eq!(buf[(0, 3)].fg, MUTED, "row numbers are muted");
        assert_eq!(buf[(cell(&lines[3], "flash"), 3)].fg, Color::Reset, "names are plain text");
        assert_eq!(buf[(cell(&lines[3], "☆"), 3)].fg, MUTED, "the empty ☆ is muted");
        // Where colours show, an off mark is its own glyph in grey, as the ☆.
        a.term_bg = Some(0);
        let (buf, lines) = render(&mut a, 200, 6);
        assert_eq!(&words(&lines[3])[..4], ["2", "✓", "☆", "✗"]);
        assert_eq!([buf[(cell(&lines[3], "✓"), 3)].fg, buf[(cell(&lines[3], "✗"), 3)].fg], [MUTED, MUTED]);
        a.term_bg = None;
        let (buf, lines) = render(&mut a, 200, 6);
        assert_eq!(buf[(lines[3].find("google").unwrap() as u16, 3)].fg, dev_color("google"));
        // Screen column of a byte offset: `▾` takes several bytes.
        let x = |i: usize| lines[3][..i].chars().count() as u16;
        assert_eq!(buf[(x(lines[3].find("120").unwrap()), 3)].fg, BAD, "the lowest ECI shown is red");
        assert_eq!(buf[(x(lines[3].rfind("0.10").unwrap()), 3)].fg, GOOD, "the cheapest $out is green");
        assert_eq!(
            buf[(x(lines[3].find("0.10").unwrap()), 3)].fg,
            LEVEL[1],
            "the blended price takes its level's colour"
        );
        // A task shows its own scores, so its columns offer no dropdown while one is picked.
        a.col = ECI + 1;
        let (_, lines) = render(&mut a, 206, 6);
        assert!(lines[0].matches('▾').count() == 6 && lines[5].contains("d dropdown"), "{lines:?}");
        a.task = fit::task("agentic");
        let (_, lines) = render(&mut a, 206, 6);
        assert!(lines[0].matches('▾').count() == 3 && !lines[5].contains("d dropdown"), "{lines:?}");
        // An entry left out or picked turns its header's ▾ yellow, and that one alone.
        let yellow = |a: &mut App| {
            let (buf, lines) = render(a, 206, 6);
            let on = |x: &u16| buf[(*x, 0)].symbol() == "▾" && buf[(*x, 0)].fg == Color::Yellow;
            let at =
                |h: &str| lines[0][..lines[0].find(h).unwrap()].chars().count() as u16 + h.chars().count() as u16 - 1;
            ((0..206).filter(on).collect::<Vec<_>>(), at("Dev ▾"), at("Price ▾"), at("Via ▾"))
        };
        a.store.price_not = Some(0);
        let (on, dev, price, via) = yellow(&mut a);
        assert_eq!(on, [price], "left out");
        (a.store.price_not, a.store.dev_pick, a.store.via_not) = (None, vec!["OpenAI".into()], vec!["claude".into()]);
        assert_eq!(yellow(&mut a).0, [dev, via], "picked on Dev, left out on Via");
        // A benchmark picked keeps the header's name, marked `*`, its ▾ yellow.
        (a.task, a.store.dev_pick, a.store.via_not) = (None, vec![], vec![]);
        for k in [KeyCode::Char('d'), KeyCode::Char('G'), KeyCode::Char(' '), KeyCode::Esc] {
            a.key(k.into());
        }
        let bench = a.col_bench(a.col).expect("a benchmark picked");
        let (on, lines) = (yellow(&mut a).0, render(&mut a, 206, 6).1);
        let coding = lines[0][..lines[0].find("Coding* ▾").unwrap()].chars().count() as u16 + 8;
        assert!(on == [coding] && !lines[0].contains(bench), "{on:?} {lines:?}");
    }

    #[test]
    fn dropdown_opens_under_its_header() {
        let mut a = app();
        a.col = 1;
        let (_, lines) = render(&mut a, 170, 8);
        assert!(lines[7].contains("  d dropdown  "), "{}", lines[7]);
        a.key(KeyCode::Char('d').into());
        let (buf, lines) = render(&mut a, 170, 8);
        let dev = cell(&lines[0], "Dev") as usize - 2;
        let from = |l: &str| l.chars().skip(dev).collect::<String>();
        assert!(from(&lines[1]).starts_with("╭──────────────────╮"), "{}", lines[1]);
        assert_eq!(buf[(dev as u16, 1)].fg, Color::Reset, "its border in the text's colour, as every box's");
        assert_eq!(&words(&lines[2])[5..10], ["│", "✓", "all", "2", "│"], "all is ticked, and has no ✗ box");
        assert_eq!(cell(&lines[2], "all"), cell(&lines[3], "anthropic"), "the names line up all the same");
        assert_eq!(&words(&lines[3])[5..10], ["│", "☐", "·", "anthropic", "1"]);
        let ex = dev as u16 + 4;
        assert_eq!((buf[(ex, 3)].symbol(), buf[(ex, 3)].fg), ("·", MUTED), "grey until left out");
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ex + 1,
            row: 6,
            modifiers: KeyModifiers::NONE,
        };
        // On the screen the table is inside the frame, under the tabs.
        let area = Rect::new(0, 0, 172, 12);
        assert_eq!(hit(&a, area, click), Some(Mouse::Exclude(1)), "a click on the ✗ box leaves the entry out");
        assert_eq!(hit(&a, area, MouseEvent { column: ex - 1, ..click }), Some(Mouse::Item(1)), "elsewhere picks it");
        assert_eq!(hit(&a, area, MouseEvent { row: 5, ..click }), Some(Mouse::Item(0)), "all has no ✗: picked too");
        a.mouse(Mouse::Exclude(1));
        let (out, _) = render(&mut a, 170, 8);
        assert_eq!((out[(ex, 3)].symbol(), out[(ex, 3)].fg), ("✗", BAD), "red when left out");
        a.mouse(Mouse::Exclude(1));
        assert_eq!(buf[(dev as u16 + 2, 2)].bg, CURSOR, "all is under the cursor");
        assert_eq!((buf[(dev as u16 + 2, 2)].fg, buf[(dev as u16 + 2, 3)].fg), (MARK, MUTED), "off, the mark is grey");
        assert_eq!(buf[(dev as u16 + 6, 3)].fg, dev_color("anthropic"), "the name keeps its colour");
        // Where grey shows, off is the mark's own glyph, as on a row of the table.
        a.term_bg = Some(0);
        let (grey, _) = render(&mut a, 170, 8);
        assert_eq!([2, 4].map(|x| grey[(dev as u16 + x, 3)].symbol()), ["✓", "✗"]);
        assert_eq!([2, 4].map(|x| grey[(dev as u16 + x, 3)].fg), [MUTED, MUTED]);
        a.term_bg = None;
        assert_eq!(buf[(dev as u16 + 1, 2)].bg, CURSOR, "the cursor's fill, inside the border");
        assert_ne!(buf[(dev as u16, 2)].bg, CURSOR);
        assert_ne!(buf[(dev as u16 + 1, 3)].bg, CURSOR);
        assert!(lines[7].starts_with(" Dev ▾"), "{}", lines[7]);
        let (_, short) = render(&mut a, 170, 6);
        assert!(short.iter().any(|l| l.contains(" 1-2 of 3 ")), "a list scrolled says where it is: {short:?}");
        for c in "/anth".chars() {
            a.key(KeyCode::Char(c).into());
        }
        let (buf, lines) = render(&mut a, 170, 8);
        let y = lines.iter().position(|l| l.contains("anthropic")).unwrap();
        assert_eq!(&words(&lines[y])[5..10], ["│", "☐", "·", "anthropic", "1"]);
        assert_eq!(buf[(dev as u16 + 1, y as u16)].bg, CURSOR, "the cursor on the match");
        assert!(lines.iter().any(|l| l.contains("google")), "every entry stays");
        assert!(lines[7].starts_with(" SEARCH  Dev ▾ /anth"), "{}", lines[7]);
        a.key(KeyCode::Char('z').into());
        let (_, lines) = render(&mut a, 170, 8);
        assert!(lines.iter().any(|l| l.contains(" no match ")), "{lines:?}");
    }

    #[test]
    fn recommend_underlines_what_n_stops_on() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
        let mut a = app();
        a.view = View::Recommend;
        let mut underlined = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            term.backend().buffer().content().iter().filter(|c| c.modifier.contains(Modifier::UNDERLINED)).count()
        };
        a.overlay_query = "price".into();
        assert_eq!(underlined(&mut a), 0, "the legend says price, but n stops on no legend");
        a.overlay_query = "-".into();
        assert_eq!(underlined(&mut a), 0, "nor on an empty box's -");
        a.overlay_query = "coding".into();
        assert!(underlined(&mut a) > 0, "a task's name is underlined");
    }

    #[test]
    fn help_underlines_what_n_stops_on_and_shows_the_keys_you_set() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 120)).unwrap();
        let mut a = app();
        a.key(KeyCode::Char('?').into());
        let mut screen = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            let lit = buf.content().iter().filter(|c| c.modifier.contains(Modifier::UNDERLINED)).count();
            (lit, text(buf).join("\n"))
        };
        a.overlay_query = "see the top".into();
        assert_eq!(screen(&mut a).0, 0, "the footer says see the top, but n stops on no footer");
        a.overlay_query = "column".into();
        assert!(screen(&mut a).0 > 0, "a key's row is underlined");
        // A key named in what a row does, and the box `q` opens, are drawn as bound.
        a.store.keys = BTreeMap::from([('C', 'z'), ('z', 'C'), ('q', 'Q')]);
        a.store.keys.remove(&'z');
        let help = screen(&mut a).1;
        assert!(help.contains("select the model, z compares the selected"), "{help}");
        a.input = Input::Quit;
        assert!(screen(&mut a).1.contains("Q confirms"), "the key that confirms");
    }

    #[test]
    fn a_click_on_a_hint_presses_its_key() {
        use ratatui::crossterm::event::KeyModifiers;
        assert_eq!(split_hint("← → 0 $ model"), ("← → 0 $", " model"));
        assert_eq!(split_hint("enter best per price"), ("enter", " best per price"));
        // Under a list, each part's keys in their colour and the rest muted.
        let line = key_line(" ↓ ↑ move · esc t close · ctrl+c quits", &BTreeMap::new());
        assert_eq!(line.to_string(), " ↓ ↑ move · esc t close · ctrl+c quits");
        let keys = line.spans.iter().filter(|s| s.style.fg == Some(KEY)).map(|s| &*s.content);
        assert_eq!(keys.collect::<Vec<_>>(), ["↓ ↑", "esc t", "ctrl+c"]);
        assert_eq!(
            (hint_key("s sort"), hint_key("esc back"), hint_key("space select"), hint_key("↓ ↑ scroll")),
            (Some(KeyCode::Char('s')), Some(KeyCode::Esc), Some(KeyCode::Char(' ')), None)
        );
        assert_eq!(hint_key("esc t close"), Some(KeyCode::Esc), "keys that do the same: the first");
        let mut a = app();
        // Too narrow for the help tab, so its hint is in the bar: compare's, which has room for it.
        a.view = View::Compare;
        let (w, h) = (100, 6);
        let (_, lines) = render(&mut a, w, h);
        let bar = &lines[h as usize - 1];
        let x = bar[..bar.find("? help").unwrap()].chars().count() as u16;
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: h - 1,
            modifiers: KeyModifiers::NONE,
        };
        let hit = hit(&a, Rect::new(0, 0, w, h), click);
        assert_eq!(hit, Some(Mouse::Key(KeyCode::Char('?'))));
        a.mouse(hit.unwrap());
        assert_eq!(a.view, View::Help);
    }

    #[test]
    fn the_mouse_quits_and_k_lists_every_key() {
        use ratatui::crossterm::event::KeyModifiers;
        let (mut w, h) = (100, 12);
        // A left click where `pat` last shows on a screen `w` wide, after a draw.
        let click = |a: &mut App, w: u16, pat: &str| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            let lines = text(term.backend().buffer());
            let y = lines.iter().rposition(|l| l.contains(pat)).unwrap_or_else(|| panic!("{pat}: {lines:#?}"));
            let x = lines[y][..lines[y].find(pat).unwrap()].chars().count() as u16;
            let e = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: x,
                row: y as u16,
                modifiers: KeyModifiers::NONE,
            };
            hit(a, Rect::new(0, 0, w, h), e)
        };
        // `q quit` in the bar asks, and every cell of it then quits, as `qq` does, however wide the
        // bar and whatever follows `q quit` in it. In a panel too, where a click elsewhere on the
        // bar only cancels and leaves the panel open. The bar has `q quit` where every key fits.
        let on = |a: &mut App, w: u16, x: u16, y: u16| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            let e = MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            };
            hit(a, Rect::new(0, 0, w, h), e)
        };
        let key_q = Mouse::Key(KeyCode::Char('q'));
        let q = Some(key_q);
        let views: [(u16, fn() -> View); 3] =
            [(220, || View::Table), (150, || View::Recommend), (100, || View::Compare)];
        for (w, view) in views {
            let mut a = app();
            a.view = view();
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| draw(&mut a, f)).unwrap();
            let bar = &text(term.backend().buffer())[h as usize - 1];
            let x = bar[..bar.find("q quit").unwrap()].chars().count() as u16;
            assert_eq!(on(&mut a, w, x, h - 1), q, "{w}: {bar}");
            a.mouse(key_q);
            assert_eq!(a.input, Input::Quit);
            for x in x..x + 6 {
                assert_eq!(on(&mut a, w, x, h - 1), q, "{w} {:?}: the same cell quits", a.view);
            }
            assert_eq!(on(&mut a, w, 12, h - 1), Some(Mouse::Outside), "{w}: the rest of the bar cancels");
            a.mouse(Mouse::Outside);
            assert_eq!((&a.input, &a.view), (&Input::None, &view()), "{w}: and leaves the panel open");
        }
        let mut a = app();
        a.input = Input::Quit;
        assert_eq!(click(&mut a, w, "q confirms"), q, "the box's q confirms too");
        assert_eq!(click(&mut a, w, "s ·"), q, "and so does the end of its \"q confirms\"");
        assert_eq!(click(&mut a, w, "· any"), Some(Mouse::Outside), "the rest cancels");
        assert_eq!(a.mouse(key_q), Some(Effect::Quit));

        // Too narrow for every hint: `K all keys` on the right lists them all, one a line, and a pick
        // presses its key. The room is for keys worth showing: `q quit` goes first, `? help` stays.
        let mut a = app();
        assert_eq!(click(&mut a, w, "K all keys"), Some(Mouse::Key(KeyCode::Char('K'))));
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let bar = text(term.backend().buffer())[h as usize - 1].trim_end().to_string();
        assert!(bar.ends_with("i note  │  ? help  K all keys"), "{bar}");
        assert!(!bar.contains("q quit") && !bar.contains("t theme"), "theme's tab shows whole, so no hint: {bar}");
        assert_eq!(a.mouse(Mouse::Key(KeyCode::Char('K'))), Some(Effect::Keys));
        open_keys(&mut a, w);
        let Input::Choose { kind: Kind::Keys, items, .. } = &a.input else { panic!("{:?}", a.input) };
        let has = |k: &str| items.iter().any(|(i, _)| i == k);
        assert!(has("/ filter") && has("q quit") && has("? help") && !has(ALL_KEYS), "every key of the bar but K's");
        term.draw(|f| draw(&mut a, f)).unwrap();
        let lines = text(term.backend().buffer());
        let row = lines.iter().find(|l| l.contains("| columns")).unwrap();
        assert!(!row.contains("s sort"), "one a line: {lines:#?}");
        a.key(KeyCode::Char('j').into());
        assert!(matches!(&a.input, Input::Choose { list, .. } if list.sel == 1), "j moves down");
        let m = click(&mut a, w, "| columns").unwrap();
        a.mouse(m);
        assert!(matches!(a.input, Input::Choose { kind: Kind::Cols, .. }), "a click on | listed the columns");
        a.key(KeyCode::Esc.into());

        // Over a dropdown it goes back to the dropdown, to press it there.
        w = 60;
        a.col = 1;
        a.key(KeyCode::Char('d').into());
        assert_eq!(click(&mut a, w, "K all keys"), Some(Mouse::Key(KeyCode::Char('K'))));
        assert_eq!(a.key(KeyCode::Char('K').into()), Some(Effect::Keys));
        open_keys(&mut a, w);
        a.key(KeyCode::Char('K').into());
        assert!(matches!(a.input, Input::Menu { col: 1, .. }), "K again goes back to it");
        open_keys(&mut a, w);
        let Input::Choose { items, .. } = &a.input else { panic!() };
        let close = items.iter().position(|(k, _)| k == "esc close").unwrap();
        a.mouse(Mouse::Item(close));
        assert_eq!(a.input, Input::None, "and esc close closes it");

        // With room for every hint, `o open` and `y copy name` are still `K`'s alone to list.
        assert!(click(&mut a, 220, "q quit").is_some());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(220, h)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let bar = &text(term.backend().buffer())[h as usize - 1];
        assert!(bar.ends_with("i note  │  ? help  q quit  K all keys") && !bar.contains("o open"), "{bar}");
        assert!(bar_hints(&a, 220).iter().any(|h| h == "o open"), "K lists it");
        assert_eq!(a.key(KeyCode::Char('K').into()), Some(Effect::Keys));

        // A screen too short for every row: they scroll with the cursor, `▼` saying more are below,
        // and a click on the box's bottom border presses nothing.
        let (w, h) = (30, 9);
        let mut a = app();
        open_keys(&mut a, w);
        let screen = |a: &mut App| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            text(term.backend().buffer())
        };
        let lines = screen(&mut a);
        // On the list's own right border, under its corner: the table's bar has a `▼` too.
        let corner = lines.iter().find(|l| l.contains("all keys")).and_then(|l| l.chars().position(|c| c == '╮'));
        assert!(corner.is_some_and(|x| lines.iter().any(|l| l.chars().nth(x) == Some('▼'))), "{lines:#?}");
        let border = lines.iter().rposition(|l| l.contains('╰')).unwrap() as u16;
        let e = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 4,
            row: border,
            modifiers: KeyModifiers::NONE,
        };
        assert!(!matches!(hit(&a, Rect::new(0, 0, w, h), e), Some(Mouse::Item(_))), "{lines:#?}");
        a.key(KeyCode::Char('G').into());
        let Input::Choose { items, .. } = &a.input else { panic!() };
        let last = items.last().unwrap().0.clone();
        assert!(screen(&mut a).iter().any(|l| l.contains(&last)), "the last key scrolled into view");
        // A hint of several keys says so, as a click on it in the bar presses none: a range's
        // `↓ ↑ G extend`, the first of its bar.
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Char('v').into());
        open_keys(&mut a, w);
        a.key(KeyCode::Char('g').into());
        a.key(KeyCode::Char('g').into());
        a.key(KeyCode::Enter.into());
        assert_eq!((&a.input, a.failed, a.status.contains("several keys")), (&Input::None, true, true), "{}", a.status);
    }

    #[test]
    fn a_click_in_compare_and_recommend_is_on_the_model_under_it() {
        let mut a = app();
        let data = std::mem::take(&mut a.data);
        a.set_data(data);
        let (w, h) = (120, 32);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        // Where `pat` last shows on screen, as `draw` puts it.
        let mut at = |a: &mut App, pat: &str, mods: KeyModifiers| {
            term.draw(|f| draw(a, f)).unwrap();
            let lines = text(term.backend().buffer());
            let y = lines.iter().rposition(|l| l.contains(pat)).unwrap();
            let x = lines[y][..lines[y].find(pat).unwrap()].chars().count() as u16;
            let e =
                MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y as u16, modifiers: mods };
            hit(a, Rect::new(0, 0, w, h), e)
        };
        "  j C".chars().skip(1).for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        let none = KeyModifiers::NONE;
        // The model row, under the verdict, which names them too.
        assert_eq!(
            (at(&mut a, "opus", none), at(&mut a, "flash", none)),
            (Some(Mouse::Open(Stop::Compare(0))), Some(Mouse::Open(Stop::Compare(1))))
        );
        assert_eq!(at(&mut a, "verdict:", none), Some(Mouse::Outside), "above the model row no model");
        let click =
            |column, row| MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column, row, modifiers: none };
        let on = |x, y| hit(&a, Rect::new(0, 0, w, h), click(x, y));
        assert_eq!(on(0, 5), Some(Mouse::Close), "beside the panel: closes it");
        assert_eq!(on(w - 1, 0), Some(Mouse::Close), "past the tabs too");
        assert_eq!(on(w - 1, h - 1), Some(Mouse::Key(KeyCode::Char('K'))), "a hint is still its key");
        assert_eq!(on(9, 0), Some(Mouse::Tab(0)), "a tab is still that tab");
        assert_eq!(
            at(&mut a, "flash", KeyModifiers::CONTROL),
            Some(Mouse::Model(Stop::Compare(1))),
            "a ctrl click moves"
        );
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Char('R').into());
        // Overall's tiers: none for free, flash for low, then opus for mid and high. A click on a
        // model's name opens its dropdown, on low's or mid's label writes its cap, elsewhere on
        // its line it is on the tier.
        assert_eq!(
            (at(&mut a, "$5.0", none), at(&mut a, "$0.10", none)),
            (Some(Mouse::Open(Stop::Recommend(0, 4))), Some(Mouse::Open(Stop::Recommend(0, 2))))
        );
        assert_eq!(at(&mut a, "flash ▾", none), Some(Mouse::Open(Stop::Menu(0, 2))));
        let cap = at(&mut a, "low ≤$2", none);
        assert!(matches!(cap, Some(Mouse::Open(Stop::Cap(_, 1)))), "{cap:?}");
        assert_eq!(at(&mut a, "✓ selected", none), Some(Mouse::Open(Stop::Among(MARKED))), "a tab of the from line");
        let name = Some(Mouse::Open(Stop::Recommend(1, 0)));
        assert_eq!(at(&mut a, TASKS[1].name, none), name, "a task's name is its task");
        let empty = at(&mut a, " - ", none);
        assert!(
            matches!(empty, Some(Mouse::Open(Stop::Recommend(_, 1..)))),
            "a tier with no model is still its tier: {empty:?}"
        );
        a.mouse(Mouse::Model(Stop::Recommend(1, 0)));
        assert_eq!((a.task_cur, a.task_sel, a.current().is_none()), (1, 0, true), "a click moves to the task");
        a.mouse(Mouse::Model(Stop::Compare(2)));
        assert_eq!((a.task_cur, a.task_sel), (1, 0), "compare's stop is none of recommend's");
        a.mouse(Mouse::Model(Stop::Recommend(0, 3)));
        assert_eq!((a.task_cur, a.current().unwrap().key.as_str()), (0, "opus"), "a click moves to the model");
        let was = a.store.is_marked("flash");
        assert_eq!(a.mouse(Mouse::MarkModel(Stop::Recommend(0, 2))), Some(Effect::Save));
        assert_ne!(a.store.is_marked("flash"), was, "a right click toggles its selection, as space does");
        a.mouse(Mouse::Open(Stop::Recommend(0, 2)));
        assert!(
            matches!(a.input, Input::Choose { .. }) && a.current().unwrap().key == "flash",
            "a double click on a tier opens its dropdown, as enter does"
        );
        a.key(KeyCode::Esc.into());
        assert_eq!((&a.view, a.task_sel), (&View::Recommend, 2), "esc goes back to it");
        a.mouse(Mouse::Open(Stop::Recommend(0, 0)));
        assert_eq!(a.view, View::Table, "a double click on a task ranks by it");
        a.store.toggle_favorite("debugging:high", "flash");
        "RG5k".chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        assert!(hints(&a, 200).contains(&"enter edit"), "on what a task of your own is about, enter writes it");
        a.key(KeyCode::Char('h').into());
        assert!(hints(&a, 200).contains(&"enter your model"), "on its name, enter goes to its model");
    }

    #[test]
    fn a_cell_takes_a_double_click() {
        let (t, ms) = (Instant::now(), Duration::from_millis);
        let (cell, row) = (Mouse::Cell(3, PRICE), Mouse::At(3, PRICE));
        let mut last = None;
        assert_eq!(double(&mut last, cell, t), Some(row), "one press takes the cursor to its row and column");
        assert_eq!(double(&mut last, cell, t + ms(200)), Some(cell), "a second on the cell opens it");
        assert_eq!(double(&mut last, cell, t + ms(300)), Some(row), "a third starts over");
        assert_eq!(double(&mut last, cell, t + ms(800)), Some(row), "too slow: two clicks");
        assert_eq!(
            double(&mut last, Mouse::Harness(3, 0), t + ms(900)),
            Some(Mouse::At(3, VIA)),
            "another cell: a click"
        );
        assert_eq!(double(&mut last, Mouse::Extend(4), t + ms(950)), Some(Mouse::Extend(4)), "a drag is itself");
        let (open, model) = (Mouse::Open(Stop::Compare(1)), Mouse::Model(Stop::Compare(1)));
        assert_eq!(double(&mut last, open, t + ms(1000)), Some(model), "a model: a click moves");
        assert_eq!(double(&mut last, open, t + ms(1100)), Some(open), "and a double click opens");
        assert_eq!(
            double(&mut last, Mouse::Harness(3, 0), t + ms(999)),
            Some(Mouse::At(3, VIA)),
            "and breaks the pair"
        );
        // A hint presses once on a double click, as the second would land on what the first opened.
        let (d, k, esc) = (Mouse::Key(KeyCode::Char('D')), Mouse::Key(KeyCode::Char('K')), Mouse::Key(KeyCode::Esc));
        assert_eq!(double(&mut last, d, t + ms(2000)), Some(d), "a hint presses its key");
        assert_eq!(double(&mut last, d, t + ms(2200)), None, "not its confirm at once");
        assert_eq!(double(&mut last, d, t + ms(2300)), Some(d), "a third click does");
        assert_eq!(double(&mut last, k, t + ms(3000)), Some(k));
        assert_eq!(double(&mut last, esc, t + ms(3200)), None, "and K's list stays open");
        // A model's ▾ in recommend opens on one press, and the second of a double click, on the
        // dropdown it opened, leaves it open.
        let menu = Mouse::Open(Stop::Menu(0, 2));
        assert_eq!(double(&mut last, menu, t + ms(4000)), Some(Mouse::Model(Stop::Menu(0, 2))));
        assert_eq!(double(&mut last, Mouse::Outside, t + ms(4200)), None, "not closed at once");
        assert_eq!(double(&mut last, Mouse::Outside, t + ms(4300)), Some(Mouse::Outside), "a third click does");
    }

    #[test]
    fn k_all_keys_shows_only_where_it_fits() {
        let keys = ["/ search", "esc close"];
        assert_eq!(fit_keys(&keys, 12, true), ["K all keys"], "K the last to go");
        assert_eq!(fit_keys(&keys, 9, true), ["esc close"], "too narrow for K: the last key");
        assert_eq!(fit_keys(&keys, 19, true), keys, "every key fits: no K");
        // Cut, the bar is for keys worth showing: `q quit` goes first, as K's list has it, and no
        // `│` is left hanging. `? help` stays, and without K both do, the last to go.
        let keys = ["/ search", SEP, "q quit", "? help"];
        assert_eq!(fit_keys(&keys, 27, true), keys, "every key fits");
        assert_eq!(fit_keys(&keys, 26, true), ["? help", "K all keys"]);
        assert_eq!(fit_keys(&keys, 26, false), ["q quit", "? help"]);
    }

    #[test]
    fn a_drag_selects_once_it_leaves_the_row_it_began_on() {
        let at = |kind, row| MouseEvent { kind, column: 9, row, modifiers: KeyModifiers::NONE };
        let (down, drag) = (MouseEventKind::Down(MouseButton::Left), MouseEventKind::Drag(MouseButton::Left));
        let (cell, to) = (Some(Mouse::Cell(1, PRICE)), |n| Some(Mouse::Extend(n)));
        let mut press = None;
        assert_eq!(dragged(&mut press, at(down, 4), cell), cell, "a press is itself");
        assert_eq!(dragged(&mut press, at(drag, 4), to(1)), None, "a slip along the row is no drag");
        assert_eq!(dragged(&mut press, at(drag, 5), to(2)), to(2), "off the row it extends");
        assert_eq!(dragged(&mut press, at(drag, 4), to(1)), to(1), "and back onto it too");
        assert_eq!(dragged(&mut press, at(down, 4), cell), cell);
        assert_eq!(
            dragged(&mut press, at(MouseEventKind::ScrollDown, 4), Some(Mouse::Scroll(3))),
            Some(Mouse::Scroll(3))
        );
        assert_eq!(dragged(&mut press, at(drag, 4), to(1)), None, "a new press starts over, whatever the wheel did");
        assert_eq!(dragged(&mut press, at(down, 1), Some(Mouse::Header(2))), Some(Mouse::Header(2)));
        assert_eq!(dragged(&mut press, at(drag, 5), to(2)), None, "a drag off a header selects nothing");
        assert_eq!(dragged(&mut press, at(down, 0), None), None);
        assert_eq!(dragged(&mut press, at(drag, 5), to(2)), None, "nor one off the frame");
    }

    #[test]
    fn clicks_land_on_rows_headers_and_dropdown_entries() {
        use ratatui::crossterm::event::KeyModifiers;
        let mut a = app();
        let (w, h) = (204, 12);
        let area = Rect::new(0, 0, w, h);
        // `draw` puts the tabs on rows 0 and 1 and under them the frame, which `click` counts
        // from: the header on its row 1, its rule on row 2 and the first model on row 3, one cell in.
        let (_, lines) = render(&mut a, w - 2, h - 5);
        // Screen column of a header, one cell in: `▾` takes several bytes.
        let col = |s: &str| lines[0][..lines[0].find(s).unwrap()].chars().count() as u16 + 1;
        let click = |x, y| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: y + 2,
            modifiers: KeyModifiers::NONE,
        };
        // " │ m mine │ a all │ S ✓ selected │ F ★ favorites │ E ✗ excluded │ R recommend │ C compare │ t theme  ": a tab, the edge left
        // of it too, and nothing right of the last one.
        assert_eq!(
            [9, 10, 18, 64, 78, 90, 100].map(|x| hit(&a, area, MouseEvent { row: x % 2, ..click(x, 0) })),
            [Some(0), Some(1), Some(2), Some(5), Some(6), Some(7), None].map(|i| i.map(Mouse::Tab))
        );
        // Cut off a narrow terminal, a tab is a hint in the status bar instead. The help, on no
        // tab, is always there, ahead of the way back.
        let cut = |w| hints(&a, w).into_iter().filter(|h| TABS.iter().any(|t| t.2 == *h)).collect::<Vec<_>>();
        assert_eq!((cut(100), cut(99), cut(77)), (vec![], vec!["t theme"], vec!["R recommend", "t theme"]));
        assert_eq!(hints(&a, 200).iter().rev().nth(1), Some(&"? help"));
        // Over the open theme list a click on a tab is that tab, and elsewhere outside the list.
        a.key(KeyCode::Char('t').into());
        assert_eq!(
            [9, 150].map(|x| hit(&a, area, MouseEvent { row: 1, ..click(x, 0) })),
            [Some(Mouse::Tab(0)), Some(Mouse::Outside)]
        );
        a.key(KeyCode::Esc.into());
        assert_eq!(hit(&a, area, click(12, 4)), Some(Mouse::Cell(1, 0)));
        assert_eq!(hit(&a, area, click(col("Dev"), 4)), Some(Mouse::Cell(1, 1)));
        assert_eq!(hit(&a, area, click(1, 4)), Some(Mouse::Row(1)), "the row number is no cell");
        assert_eq!(hit(&a, area, click(3, 4)), Some(Mouse::Box(1)), "a click on the checkbox cycles it");
        assert_eq!(hit(&a, area, click(5, 4)), Some(Mouse::Star(1)), "and on the ☆ picks tasks");
        assert_eq!(hit(&a, area, click(7, 4)), Some(Mouse::Exclude(1)), "and on the ✗ box excludes the model");
        let right = |x, y| MouseEvent { kind: MouseEventKind::Down(MouseButton::Right), ..click(x, y) };
        assert_eq!(hit(&a, area, right(12, 4)), Some(Mouse::Mark(1)), "right click marks");
        let ctrl = |x, y| MouseEvent { modifiers: KeyModifiers::CONTROL, ..click(x, y) };
        assert_eq!(hit(&a, area, ctrl(12, 4)), Some(Mouse::Pick(1)), "ctrl click picks");
        let drag = |x, y| MouseEvent { kind: MouseEventKind::Drag(MouseButton::Left), ..click(x, y) };
        assert_eq!(hit(&a, area, drag(3, 5)), Some(Mouse::Extend(2)));
        let shift = |x, y| MouseEvent { modifiers: KeyModifiers::SHIFT, ..click(x, y) };
        assert_eq!(hit(&a, area, shift(3, 5)), Some(Mouse::Extend(2)), "shift click extends like a drag");
        assert_eq!(hit(&a, area, drag(3, 0)), Some(Mouse::Extend(0)), "a drag above the table: the first row");
        assert_eq!(hit(&a, area, shift(3, 0)), None, "a shift click on the tabs is on no row");
        assert_eq!(hit(&a, area, drag(3, h)), Some(Mouse::Extend(h as usize - 8)), "below: the last row");
        assert_eq!(hit(&a, Rect::new(0, 0, w, 7), drag(3, 2)), None, "no rows to extend over");
        assert_eq!(hit(&a, area, click(1, 1)), Some(Mouse::Top), "the # header: the first row");
        assert_eq!([3, 5, 7].map(|x| hit(&a, area, click(x, 1))), [None; 3], "no header over the marks");
        assert_eq!(hit(&a, area, click(9, 1)), Some(Mouse::Header(0)));
        assert_eq!(hit(&a, area, click(3, 2)), None, "the rule under the header");
        assert_eq!(hit(&a, area, click(col("Dev"), 1)), Some(Mouse::Header(1)));
        assert_eq!(hit(&a, area, click(col("Dev") + 4, 1)), Some(Mouse::Menu(1)), "the ▾ after Dev");
        assert_eq!(hit(&a, area, click(col("Price"), 1)), Some(Mouse::Header(PRICE)));
        assert_eq!(hit(&a, area, click(col("Price") + 6, 1)), Some(Mouse::Menu(PRICE)), "the ▾ after Price");
        assert_eq!(hit(&a, area, click(col("Coding"), 1)), Some(Mouse::Header(9)));
        assert_eq!(hit(&a, area, click(0, 0)), None, "the frame");
        assert_eq!(hit(&a, area, click(3, h - 2)), None, "the status bar");
        let (k, via) = lines.iter().enumerate().find_map(|(k, l)| Some((k, l.rfind("│ oc")? + "│ ".len()))).unwrap();
        let (x, y) = (lines[k][..via].chars().count() as u16 + 1, k as u16 + 1);
        assert_eq!(hit(&a, area, click(x + 1, y)), Some(Mouse::Harness(k - 2, 0)), "a harness in Via");
        assert_eq!(hit(&a, area, click(x + 2, y)), Some(Mouse::At(k - 2, VIA)), "past its name: the row and Via");
        assert_eq!(hit(&a, area, ctrl(x, y)), Some(Mouse::Pick(k - 2)), "ctrl click still picks");
        assert_eq!(hit(&a, area, click(col("Coding"), 4)), Some(Mouse::Cell(1, 9)), "a benchmark score");
        assert_eq!(hit(&a, area, click(col("Price"), 4)), Some(Mouse::Cell(1, PRICE)), "a price");
        assert_eq!(hit(&a, area, click(col("Notes"), 4)), Some(Mouse::Cell(1, NOTES)), "the note to write");
        let wheel = |kind| MouseEvent { kind, column: 0, row: 0, modifiers: KeyModifiers::NONE };
        assert_eq!(hit(&a, area, wheel(MouseEventKind::ScrollLeft)), Some(Mouse::Cols(-1)));
        let shifted = MouseEvent { modifiers: KeyModifiers::SHIFT, ..wheel(MouseEventKind::ScrollDown) };
        assert_eq!(hit(&a, area, shifted), Some(Mouse::Cols(1)), "shift+wheel goes sideways");
        let alt = MouseEvent { modifiers: KeyModifiers::ALT, ..wheel(MouseEventKind::ScrollUp) };
        assert_eq!(hit(&a, area, alt), Some(Mouse::Cols(-1)), "as alt+wheel does, where shift is the terminal's");
        a.mouse(Mouse::Menu(1));
        let (_, lines) = render(&mut a, w - 2, h - 4);
        let any = lines[2][..lines[2].find("all").unwrap()].chars().count() as u16 + 1;
        assert_eq!(hit(&a, area, click(any, 3)), Some(Mouse::Item(0)));
        assert_eq!(hit(&a, area, click(any, 4)), Some(Mouse::Item(1)));
        assert_eq!(hit(&a, area, click(any, 5)), Some(Mouse::Item(2)));
        assert_eq!(hit(&a, area, click(any, 6)), None, "the box's bottom border");
        assert_eq!(hit(&a, area, right(any, 4)), Some(Mouse::Item(1)), "either button");
        assert_eq!(hit(&a, area, drag(any, 4)), None, "a drag over a list does nothing");
        assert_eq!(hit(&a, area, right(w - 2, 3)), Some(Mouse::Outside), "any click outside closes it");
        assert_eq!(hit(&a, area, click(w - 2, 3)), Some(Mouse::Outside), "outside: closes it");
        // f's grid: a click on a box ticks it, on the name goes to its row, on the heading nothing.
        a.mouse(Mouse::Outside);
        a.mouse(Mouse::Star(0));
        let (within, lines) = chooser(&a, area).unwrap();
        // `click` is two rows down, under the tabs.
        let rect = overlay_rect(within, "favorite for which tasks?", &lines);
        let rect = Rect { y: rect.y - 2, ..rect };
        let Input::Choose { items, .. } = &a.input else { panic!("f's grid is open") };
        let boxes = rect.x + 2 + fav_name_w(items, usize::MAX) as u16 + 2;
        assert_eq!(hit(&a, area, click(boxes + 2 * BOX_W as u16 + 1, rect.y + 3)), Some(Mouse::Tick(1, 2)));
        assert_eq!(hit(&a, area, click(rect.x + 3, rect.y + 3)), Some(Mouse::Row(1)), "the name");
        let favs = a.store.favorite.clone();
        a.mouse(Mouse::Row(2));
        assert!(matches!(&a.input, Input::Choose { list, .. } if list.sel == 2), "the cursor to its row");
        assert_eq!(a.store.favorite, favs, "ticking nothing");
        assert_eq!(hit(&a, area, click(boxes + BOXES as u16 * BOX_W as u16, rect.y + 3)), None, "past the boxes");
        assert_eq!(hit(&a, area, click(boxes, rect.y + 1)), None, "the tiers' heading");
    }

    #[test]
    fn favorite_models_get_a_star() {
        let mut a = app();
        a.store.toggle_favorite("coding:mid", "opus");
        a.store.toggle_favorite("coding:high", "opus");
        a.store.toggle_favorite("agentic:high", "opus");
        let (_, lines) = render(&mut a, 120, 5);
        let row = |m: &str| lines.iter().find(|l| l.contains(m)).unwrap().clone();
        assert!(row("opus").contains("★") && !row("flash").contains("★"), "★ before the favorite model's name");
        // The status bar names the tasks for the model under the cursor.
        for _ in 0..2 {
            let (_, lines) = render(&mut a, 120, 5);
            match a.current().unwrap().key.as_str() {
                // Once each, for however many tiers.
                "opus" => assert!(lines[4].contains("★ coding ★ agentic"), "status names the tasks: {}", lines[4]),
                _ => assert!(!lines[4].contains('★'), "flash is the favorite for nothing: {}", lines[4]),
            }
            a.key(KeyCode::Char('j').into());
        }
    }

    #[test]
    fn star_takes_its_tasks_colour() {
        assert_eq!(TASK.len(), TASKS.len(), "a colour per task");
        let mut a = app();
        a.store.toggle_favorite("coding:high", "opus");
        a.store.toggle_favorite("agentic:high", "flash");
        a.key(KeyCode::Char('j').into()); // the cursor is on flash, off opus
        let (buf, lines) = render(&mut a, 120, 5);
        // The cell where `pat` starts on line `y`; the lines hold wide glyphs before it.
        let at = |y: usize, pat: &str| (lines[y][..lines[y].find(pat).unwrap()].chars().count() as u16, y as u16);
        let star = |m: &str| buf[at(lines.iter().position(|l| l.contains(m)).unwrap(), "★")].fg;
        assert_eq!(star("opus"), STAR, "no task picked: a gold ★ that says favorite for some task");
        // Every header is one colour.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 10)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let (wide, rows) = (term.backend().buffer(), text(term.backend().buffer()));
        // The first cell of `pat`, a header's.
        let cell = |pat: &str| {
            let y = rows.iter().position(|l| l.contains("Released")).unwrap();
            wide[(rows[y][..rows[y].find(pat).unwrap()].chars().count() as u16, y as u16)].fg
        };
        for pat in ["Price", "ECI", "Coding", "Agentic"] {
            assert_eq!(cell(pat), ACCENT, "{pat}");
        }
        assert_eq!(buf[at(4, "★")].fg, task_color("agentic"), "and in the status bar");
        let opus = lines.iter().position(|l| l.contains("opus")).unwrap();
        let name_x = at(opus, "opus").0;
        a.store.toggle_favorite("vision:high", "opus");
        let (_, lines) = render(&mut a, 120, 5);
        assert_eq!(lines[opus].matches('★').count(), 1, "one ★ however many tasks: {}", lines[opus]);
        assert_eq!(at(opus, "opus").0, name_x, "so the names never shift");
        a.key(KeyCode::Char('k').into()); // the bar on opus: the status bar names its tasks
        let (buf, lines) = render(&mut a, 120, 5);
        assert!(lines[4].contains("★ coding ★ vision"), "each in the status bar too: {}", lines[4]);
        let sx = lines[4].find("★ vision").map(|i| lines[4][..i].chars().count() as u16).unwrap();
        assert_eq!(buf[(sx, 4)].fg, task_color("vision"));
        // With a task picked, the ★ is that task's favorite in that task's colour.
        a.task = fit::task("agentic");
        for k in ['k', 'j'] {
            // Off flash, as the other checks are off the cursor.
            if a.current().unwrap().key == "flash" {
                a.key(KeyCode::Char(k).into());
            }
        }
        let (buf, lines) = render(&mut a, 120, 5);
        let opus = lines.iter().position(|l| l.contains("opus")).unwrap();
        let flash = 5 - opus;
        assert!(!lines[opus].contains('★') && lines[flash].contains('★'), "only agentic's favorite: {lines:?}");
        let x = lines[flash][..lines[flash].find('★').unwrap()].chars().count() as u16;
        assert_eq!(buf[(x, flash as u16)].fg, task_color("agentic"));
        assert_eq!(buf[(x + 1, flash as u16)].fg, task_color("agentic"), "and the gap, for a ★ wider than its cell");
        // The recommend panel: the task name and the favorite's ★ in the task's colour, the model in its price level's.
        let mut data = std::mem::take(&mut a.data);
        for (m, pct) in data.models.iter_mut().zip([90.0, 60.0]) {
            m.scores.insert("FrontierCode".into(), pct / 100.0);
        }
        a.set_data(data);
        let lines = recommend(&a, 200, &mut vec![]).0;
        let spans: Vec<&Span> = lines.iter().flat_map(|l| l.spans.iter()).collect();
        let name = spans.iter().find(|s| s.content == "coding").unwrap();
        assert_eq!(name.style.fg, Some(task_color("coding")));
        let star = spans.iter().position(|s| s.content == "★ " && s.style.fg == Some(task_color("coding"))).unwrap();
        assert!(spans[star + 1].content == "opus", "★ then the name: {:?}", spans[star + 1]);
        assert_eq!(spans[star + 1].style.fg, Some(LEVEL[level(5.0)]), "the name keeps its price level");
        // A favorite off the frontier, flash dearer than opus and scoring less, keeps its price
        // level's colour.
        let mut data = std::mem::take(&mut a.data);
        for o in &mut data.models.iter_mut().find(|m| m.key == "flash").unwrap().offers {
            (o.input, o.output) = (6.0, 6.0);
        }
        a.store.toggle_favorite("coding:high", "flash");
        a.set_data(data);
        // High's: at $6 it fits no other tier.
        (a.view, a.among, a.task_cur, a.task_sel) = (View::Recommend, None, 1, 4);
        let lines = recommend(&a, 200, &mut vec![]).0;
        let spans: Vec<&Span> = lines.iter().flat_map(|l| l.spans.iter()).collect();
        let flash: Vec<usize> = (1..spans.len())
            .filter(|&i| spans[i].content == "flash" && spans[i - 1].style.fg == Some(task_color("coding")))
            .collect();
        assert_eq!(flash.len(), 1, "on its line alone, not again under the list: {spans:?}");
        assert_eq!(spans[flash[0]].style.fg, Some(LEVEL[level(6.0)]), "{spans:?}");
        // Under the list, the model the tier would recommend.
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert!(text.iter().any(|l| l.starts_with("  recommended: opus")), "{text:?}");
        // Wrapped in a narrow panel, its name and what it says whole.
        let narrow: Vec<String> = recommend(&a, 26, &mut vec![]).0.iter().map(ToString::to_string).collect();
        let at = narrow.iter().position(|l| l.starts_with("  recommended:")).unwrap();
        assert_eq!(narrow[at..at + 2], ["  recommended: opus", "               $5.0 ·\u{a0}90"], "{narrow:#?}");
        // `d`'s dropdown has each model in its price level's colour, its ★ in the task's.
        a.key(KeyCode::Char('d').into());
        let lines = chooser(&a, Rect::new(0, 0, 120, 30)).unwrap().1;
        let line = |m: &str| lines.iter().find(|l| l.to_string().contains(m)).unwrap();
        assert_eq!(line("recommended: opus").style.fg, Some(LEVEL[level(5.0)]));
        assert_eq!(
            line("recommended: opus").spans[1].style.fg,
            Some(Color::Reset),
            "recommended: in the text's colour"
        );
        assert!(line("recommended: opus").spans[1].style.add_modifier.contains(BOLD), "and bold");
        let flash = line("★ flash");
        assert_eq!(flash.style.fg, Some(LEVEL[level(6.0)]), "colour by price, the list being what the tier takes");
        assert_eq!(flash.spans[1].style.fg, Some(task_color("coding")));
        a.key(KeyCode::Esc.into());
        // With the recommended one the favorite, no such line.
        a.store.toggle_favorite("coding:high", "opus");
        a.rebuild();
        let text: Vec<String> = recommend(&a, 200, &mut vec![]).0.iter().map(|l| l.to_string()).collect();
        assert!(!text.iter().any(|l| l.contains("recommended:")), "{text:?}");
        // A tier's line says the harness x starts its model on, while one has the model.
        a.store.set_runs_on("opus", Some("claude"));
        let text: Vec<String> = recommend(&a, 200, &mut vec![]).0.iter().map(|l| l.to_string()).collect();
        assert!(!text.iter().any(|l| l.contains("claude")), "claude does not have it: {text:?}");
        let opus = a.data.models.iter_mut().find(|m| m.key == "opus").unwrap();
        opus.via.push("claude".into());
        opus.offers[0].via.push("claude".into());
        let mut spots = vec![];
        let lines = recommend(&a, 200, &mut spots).0;
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        let mid = ["mid", "≤$5", "opus", "▾", "$5.0", "150", "claude", "▾"];
        assert!(text.iter().any(|l| l.split_whitespace().eq(mid)), "on opus's lines: {text:#?}");
        let claude = lines.iter().flat_map(|l| &l.spans).find(|s| s.content.trim() == "claude").unwrap();
        assert_eq!((claude.style.fg, claude.style.bg), (Some(dev_color("claude")), None), "its colour, no chip");
        // It and its ▾ click, opening H's list for the line's model.
        let spot = spots.iter().find(|s| matches!(s.at, Stop::Harness(..))).expect("a spot on the harness's ▾");
        let line: Vec<char> = text[spot.lines.start].chars().collect();
        assert_eq!(line[spot.x.clone()].iter().collect::<String>(), "claude ▾", "the harness and its ▾");
        a.mouse(Mouse::Model(spot.at));
        assert!(matches!(a.input, Input::Choose { kind: Kind::Via, .. }), "{:?}", a.input);
        assert_eq!(a.current().map(|m| m.key.as_str()), Some("opus"));
        a.key(KeyCode::Esc.into());
        // And under `f`'s grid, on the tier it is the favorite of.
        let items = vec![("coding".to_string(), Effect::Fav("opus".into(), "coding".into()))];
        let lines = fav_lines(&a, &items, &List { col: 3, ..Default::default() }, 200);
        let line = lines.iter().find(|l| l.to_string().contains("coding:high")).unwrap();
        assert!(line.to_string().ends_with("via claude"), "{line}");
        let style = line.spans.last().unwrap().style;
        assert_eq!((style.fg, style.bg), (Some(dev_color("claude")), None), "its colour, no chip");
    }

    #[test]
    fn via_chips_the_harness_a_model_runs_on() {
        let mut a = app();
        let m = &mut a.data.models[0];
        m.via = vec!["opencode".into(), "claude".into()];
        m.offers[0].via = m.via.clone();
        let (m, bold) = (m.clone(), |s: &Span| s.style.add_modifier.contains(BOLD));
        let said = crate::view::via(&m, true, None);
        assert!(!via_spans(&m, true, false, &said, &a.store, Style::new()).iter().any(bold), "none chosen");
        a.store.set_runs_on(&m.key, Some("claude"));
        let spans = via_spans(&m, true, false, &said, &a.store, Style::new());
        let bolded: Vec<&str> = spans.iter().filter(|s| bold(s)).map(|s| &*s.content).collect();
        assert_eq!(bolded, ["claude"]);
        let claude = spans.iter().find(|s| s.content == "claude").unwrap();
        assert_eq!((claude.style.fg, claude.style.bg), (Some(Color::Black), Some(dev_color("claude"))), "a chip");
    }

    #[test]
    fn a_long_name_leaves_room_for_a_column() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.push(model(&"n".repeat(47), "openai", Some(100.0), 0.5));
        a.set_data(data);
        assert_eq!(layout(200, &a).name_w, 47, "whole where there is room");
        let mut data = std::mem::take(&mut a.data);
        data.models.push(model(&"n".repeat(65), "openai", Some(100.0), 0.5));
        a.set_data(data);
        assert_eq!(layout(200, &a).name_w, NAME_MAX, "one longer still is cut, not the column widened");
        for col in 2..NCOLS {
            a.col = col;
            for w in 60..200 {
                let l = layout(w, &a);
                assert!(l.cols.len() + usize::from(l.via.is_some()) + usize::from(l.notes.is_some()) > 0, "{col} {w}");
            }
        }
    }

    #[test]
    fn narrow_table_drops_columns_and_hints_without_panicking() {
        let mut a = app();
        let (_, lines) = render(&mut a, 46, 4);
        assert_eq!(
            words(&lines[0]),
            ["#", "Model", "│", "Ctx", "│", "ECI↓", "▾"],
            "the cursor starts on the index, and Dev scrolls off"
        );
        assert!(layout(46, &a).more, "columns cut off on the right");
        assert!(!layout(400, &a).more, "all columns fit");
        assert_eq!(layout(400, &a).first, 0, "a window made wide again shows the columns scrolled off on the left");
        for w in 46..400 {
            let l = layout(w, &a);
            assert_eq!(l.name_w, layout(400, &a).name_w, "names are whole at any width: {w}");
        }
        let l = layout(400, &a);
        assert_eq!(l.cols[0].1, l.name_x + l.name_w + GAP + l.dev_w + GAP, "Released a gap after Dev, as in a group");
        // Dev left out in `|`: Released takes its place, with no `│` and nothing scrolled off.
        let seps = l.seps.len();
        a.store.hide.insert("dev".into());
        a.set_cols();
        let l = layout(400, &a);
        assert_eq!((l.dev_w, l.cols[0].1, l.seps.len()), (0, l.name_x + l.name_w + GAP, seps));
        let scrolled = a.hscroll;
        let (_, wide) = render(&mut a, 400, 4);
        assert_eq!(words(&wide[0])[..3], ["#", "Model", "Released"]);
        a.store.hide.clear();
        a.set_cols();
        a.hscroll = scrolled;
        // Rows above or below the window are reported for the frame's ▲ ▼.
        for w in 46..400 {
            let l = layout(w, &a);
            assert_eq!(l.name_w, layout(400, &a).name_w, "names are whole at any width: {w}");
        }
        let l = layout(400, &a);
        assert_eq!(l.cols[0].1, l.name_x + l.name_w + GAP + l.dev_w + GAP, "Released a gap after Dev, as in a group");
        let mut data = std::mem::take(&mut a.data);
        data.models.push(model("mini", "openai", Some(100.0), 0.5));
        a.set_data(data);
        let mut buf = Buffer::empty(Rect::new(0, 0, 46, 3));
        assert_eq!(table(&mut buf, Rect::new(0, 0, 46, 3), &mut a), (true, false, true, None), "one row hidden below");
        a.key(KeyCode::Char('G').into());
        assert_eq!(table(&mut buf, Rect::new(0, 0, 46, 3), &mut a), (true, true, false, None), "then above");
        let mut buf = Buffer::empty(Rect::new(0, 0, 46, 9));
        assert_eq!(table(&mut buf, Rect::new(0, 0, 46, 9), &mut a), (true, false, false, None), "all rows fit");
        assert!(lines[3].ends_with("? help  K all keys"), "{}", lines[3]);
        assert!(!lines[3].contains("space select"), "hints that do not fit are dropped whole");
        // Moving past the right edge scrolls the columns right of Model, Dev too; Model stays.
        a.col = NCOLS - 1;
        let (_, lines) = render(&mut a, 46, 4);
        assert_eq!(words(&lines[0]), ["#", "Model", "│", "Via", "▾", "Notes"]);
        // A column wider than the room right of Model is cut, not dropped.
        a.store.set_note("opus", &"x".repeat(40));
        for w in 44..80 {
            let l = layout(w, &a);
            assert!(l.notes.is_some_and(|(x, nw)| nw > 0 && x + nw <= w), "Notes under the cursor shows: {w}");
        }
        a.store.set_note("opus", "");
        a.col = VIA;
        let (_, lines) = render(&mut a, 47, 4);
        assert_eq!(words(&lines[0]), ["#", "Model", "│", "Via", "▾", "Notes"]);
        for _ in 0..2 {
            a.key(KeyCode::Char('h').into());
        }
        let (_, lines) = render(&mut a, 51, 4);
        let shown = ["│", "Agentic", "▾", "│", "Tok/s", "│", "Vi"];
        assert_eq!(words(&lines[0])[2..], shown, "scrolls back only as far as needed");
        a.key(KeyCode::Char('l').into());
        let (_, lines) = render(&mut a, 51, 4);
        assert_eq!(words(&lines[0])[2..], shown, "{}", lines[0]);
        a.col = 0;
        let (_, lines) = render(&mut a, 48, 4);
        assert_eq!(words(&lines[0]), ["#", "Model", "Dev", "▾", "Released"], "no │ in Dev's group");
        for (w, h) in [(1, 1), (3, 2), (0, 0), (30, 3), (12, 1)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            table(&mut buf, area, &mut a);
            status(&mut buf, area, &a);
        }
    }

    #[test]
    fn selected_column_is_faint_with_no_accent() {
        let mut a = app();
        a.col = ECI;
        let area = Rect::new(0, 0, 200, 4);
        let mut buf = Buffer::empty(area);
        table(&mut buf, area, &mut a);
        let l = layout(200, &a);
        let &(_, x, w) = l.cols.iter().find(|&&(i, ..)| i + 2 == ECI).unwrap();
        let &(_, px, _) = l.cols.iter().find(|&&(i, ..)| i + 2 == PRICE).unwrap();
        assert_eq!((buf[(x, 1)].symbol(), buf[(px, 1)].symbol()), ("─", "─"), "the rule is the same under it");
        let head = &buf[(x + w - 1, 0)];
        assert_eq!((head.fg, head.bg), (ACCENT, COLUMN), "its header is filled too, in its own colour");
        assert_eq!(buf[(x + w - 1, 3)].bg, COLUMN, "its cells are filled");
        assert_eq!(buf[(px + 1, 3)].bg, Color::Reset, "other columns are not");
        let drawn = buf.clone();
        recolor(&mut buf, None, Some(0x1e1e1e), None);
        let cell = &buf[(x + w - 1, 3)];
        assert!(cell.bg != Color::from_u32(0x1e1e1e) && !cell.modifier.contains(BOLD), "a faint fill, not bold");
        let mut buf = drawn;
        recolor(&mut buf, None, None, None);
        let cell = &buf[(x + w - 1, 3)];
        assert!(cell.bg == Color::Reset && cell.modifier.contains(BOLD), "bold with no faint fill to have");
        assert!(!buf[(px + 1, 3)].modifier.contains(BOLD), "other columns are not");
        assert!(!buf[(x, 1)].modifier.contains(BOLD), "nor the rule under its header");
    }

    #[test]
    fn a_list_price_is_marked_and_muted() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        // Yours lists no price; another provider's does.
        let via = vec!["opencode".into()];
        let yours = Offer { provider: "g".into(), unpriced: true, available: true, via, ..Default::default() };
        data.models[1].offers.insert(0, yours);
        a.set_data(data);
        let (buf, lines) = render(&mut a, 200, 6);
        let y = lines.iter().position(|l| l.contains("flash")).unwrap();
        assert_eq!(lines[y].matches("~0.10").count(), 4, "Price, $in, $cache and $out: {}", lines[y]);
        assert_eq!(lines[y].matches('~').count(), 4, "{}", lines[y]);
        let x = lines[y].chars().position(|c| c == '~').unwrap() as u16;
        let cell = &buf[(x, y as u16)];
        assert!(cell.modifier.contains(Modifier::ITALIC) && cell.fg == MUTED, "as not available");
        assert!(!lines.iter().any(|l| l.contains("opus") && l.contains('~')), "a price of yours is not");
    }

    #[test]
    fn scrolls_to_keep_the_selection_visible() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.extend((0..20).map(|i| model(&format!("m{i}"), "x", Some(i as f64), 1.0)));
        a.set_data(data);
        a.table.select(Some(15));
        let (_, lines) = render(&mut a, 60, 6);
        assert_eq!(words(&lines[4])[..5], ["16", "☐", "☆", "·", "m6"], "row 15 (m6) is the last of the 3 visible rows");
        a.table.select(Some(0));
        let (_, lines) = render(&mut a, 60, 6);
        assert_eq!(words(&lines[2])[..5], ["1", "☐", "☆", "·", "opus"], "scrolls back up");
    }

    #[test]
    fn prompts_show_the_text_and_the_cursor() {
        let mut a = app();
        a.input = Input::Search { cur: 3, was: String::new() };
        a.query = "gem".into();
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        assert_eq!(status(&mut buf, Rect::new(0, 0, 40, 1), &a), Some(8 + 1 + 4));
        let line: String = (0..14).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(line, " SEARCH  /gem ");
        a.input = Input::Search { cur: 1, was: String::new() };
        assert_eq!(status(&mut buf, Rect::new(0, 0, 40, 1), &a), Some(8 + 1 + 2), "the cursor sits inside the text");
        a.input = Input::Bound { col: PRICE + 1, min: true, text: "4".into(), cur: 1 };
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 1));
        status(&mut buf, Rect::new(0, 0, 40, 1), &a);
        assert_eq!((0..15).map(|x| buf[(x, 0)].symbol()).collect::<String>(), " BOUND  $in ≥ 4");
        a.input = Input::Bound { col: ECI - 1, min: true, text: "200".into(), cur: 3 };
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 1));
        assert_eq!(status(&mut buf, Rect::new(0, 0, 60, 1), &a), Some(8 + 6 + 3), "the k is after the cursor");
        assert_eq!((0..18).map(|x| buf[(x, 0)].symbol()).collect::<String>(), " BOUND  Ctx ≥ 200k", "in thousands");
        a.input = Input::Bound { col: VIA, min: false, text: "8".into(), cur: 1 };
        let mut buf = Buffer::empty(Rect::new(0, 0, 60, 1));
        assert_eq!(status(&mut buf, Rect::new(0, 0, 60, 1), &a), Some(8 + 7 + 1), "the GB is after the cursor");
        assert_eq!(
            (0..20).map(|x| buf[(x, 0)].symbol()).collect::<String>(),
            " BOUND  size ≤ 8 GB ",
            "the download's size"
        );
    }

    #[test]
    fn a_launch_refuses_an_id_windows_terminal_would_split() {
        let cmd = ["opencode", "--model", "p/x;new-tab"].map(String::from);
        let e = new_terminal(&cmd, None).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "refused before anything is spawned: {e}");
    }

    #[test]
    fn compare_colours_every_tied_cell() {
        let mk = |n: &str, context| Model { name: n.into(), context, ..Default::default() };
        let (a, b, c) = (mk("a", 1_000_000), mk("b", 200_000), mk("c", 200_000));
        let lines = compare(
            &[&a, &b, &c],
            (false, &|_| None, &Store::default()),
            (0, (0, 0), None),
            (200, None),
            "",
            |_| false,
            &mut vec![],
        )
        .lines;
        let fgs: Vec<_> = lines[lines.len() - 3..]
            .iter()
            .map(|l| l.spans.iter().find(|s| s.content.trim().ends_with(['M', 'k'])).unwrap().style.fg)
            .collect();
        assert_eq!(fgs, [Some(GOOD), Some(BAD), Some(BAD)], "a column per value, a row per model");
        // The cursor's column is filled in each model's row, as in the table, and not over it.
        let filled = |l: &Line| l.spans.iter().any(|s| s.style.bg == Some(COLUMN) && !s.content.trim().is_empty());
        assert!(lines[lines.len() - 3..].iter().all(filled), "{lines:#?}");
        assert!(lines[..lines.len() - 3].iter().any(filled), "and its header");
        // A harness left out in Via is grey, as in the table.
        let m = Model { name: "m".into(), via: vec!["codex".into(), "pi".into()], ..Default::default() };
        let mut store = Store::default();
        store.via_not = vec!["codex".into()];
        let lines =
            compare(&[&m], (false, &|_| None, &store), (0, (0, 0), None), (200, None), "", |_| false, &mut vec![])
                .lines;
        let row = lines.last().unwrap();
        let fg = |h: &str| row.spans.iter().find(|s| s.content == h).map(|s| s.style.fg);
        assert_eq!((fg("codex"), fg("pi")), (Some(Some(MUTED)), Some(None)), "{row:?}");
    }

    #[test]
    fn compare_takes_no_best_or_worst_from_a_muted_model() {
        let offer = |p: f64| Offer { input: p, output: p, ..Default::default() };
        let mk =
            |n: &str, p: f64| Model { key: n.into(), name: n.into(), offers: vec![offer(p)], ..Default::default() };
        let ms = [mk("cheapest", 0.1), mk("cheap", 1.0), mk("dear", 5.0), mk("dearest", 9.0)];
        let ms: Vec<&Model> = ms.iter().collect();
        let muted = |m: &Model| ["cheapest", "dearest"].contains(&m.key.as_str());
        let at = (0, (0, 0), None);
        let c = compare(&ms, (false, &|_| None, &Store::default()), at, (200, None), "", muted, &mut vec![]);
        // Price, the first column: its cell after the name and the `│` before it.
        let fgs: Vec<_> = c.lines[c.at..].iter().map(|l| l.spans[4].style.fg).collect();
        assert_eq!(
            fgs,
            [Some(MUTED), Some(GOOD), Some(BAD), Some(MUTED)],
            "the others' best and worst: {:#?}",
            c.lines
        );
    }

    #[test]
    fn a_verdict_too_wide_goes_on_under_itself() {
        let offer = |p: f64| Offer { input: p, output: p, ..Default::default() };
        let mk = |n: &str, coding: f64, p: f64| Model {
            name: n.into(),
            scores: [("FrontierCode".to_string(), coding / 100.0)].into(),
            offers: vec![offer(p)],
            ..Default::default()
        };
        let ms = [mk("big", 90.0, 10.0), mk("mid", 70.0, 5.0), mk("small", 50.0, 1.0)];
        let ms: Vec<&Model> = ms.iter().collect();
        let lines: Vec<String> = verdict_lines(&ms, &Store::default(), 40).iter().map(Line::to_string).collect();
        let at = lines.iter().position(|l| l.trim_start().starts_with("coding")).unwrap();
        assert!(lines[at].ends_with(" ·") && lines[at + 1].trim_start().starts_with("mid"), "{lines:#?}");
        assert!(lines.iter().all(|l| l.chars().count() <= 40), "{lines:#?}");
    }

    #[test]
    fn compare_wraps_labels_over_the_header() {
        assert_eq!(wrap_label("$ cached in / 1M", 8), [(0, "$ cached".into()), (9, "in / 1M".into())]);
        assert_eq!(wrap_label("terminalbench_scicode_mean", 14)[0].1, "terminalbench_", "a word breaks after _");
        assert_eq!(wrap_label("context", 3), [(0, "context".into())], "a word longer than the width keeps its line");
    }

    #[test]
    fn compare_sorts_by_a_column() {
        let mut a = app();
        a.store.marked = vec!["opus".into(), "flash".into()];
        a.rebuild();
        let keys = |a: &App| a.compare_models().iter().map(|m| m.key.clone()).collect::<Vec<_>>();
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 40)).unwrap();
        a.key(KeyCode::Char('C').into());
        term.draw(|f| draw(&mut a, f)).unwrap();
        assert_eq!(keys(&a), ["opus", "flash"], "in the order they were selected");
        // The first column is the price: cheapest first, the cursor staying on its model.
        a.key(KeyCode::Char('s').into());
        assert_eq!((keys(&a), a.current().unwrap().key.as_str()), (vec!["flash".into(), "opus".into()], "opus"));
        term.draw(|f| draw(&mut a, f)).unwrap();
        let lines = text(term.backend().buffer());
        let screen = lines.join("\n");
        assert!(screen.contains("Price↑"), "{screen}");
        // Drawn in that order, as clicks find them.
        let row = |i| a.spots.iter().find(|s| s.1 == Stop::Compare(i)).map(|s| &lines[usize::from(s.0.y)]);
        assert!(row(0).is_some_and(|l| l.contains("flash")) && row(1).is_some_and(|l| l.contains("opus")), "{screen}");
        a.key(KeyCode::Char('s').into());
        assert_eq!(keys(&a), ["opus", "flash"], "again reverses");
        a.key(KeyCode::Char('$').into());
        assert_eq!(a.compare_col, a.compare_cols() - 1, "$ to the last column");
        a.mouse(Mouse::Open(Stop::CompareCol(4)));
        assert_eq!(a.compare_col, 4, "a click on a label sorts by it");
        assert!(a.compare_sort.as_ref().is_some_and(|s| s.0 == "Ctx"), "the fifth column, after the four prices");
    }

    #[test]
    fn compare_scrolls_columns_sideways() {
        let a = app();
        let ms: Vec<&Model> =
            ["opus", "flash"].iter().map(|k| a.data.models.iter().find(|m| m.key == *k).unwrap()).collect();
        let draw = |col, avail, query, jump| {
            let mut spots = vec![];
            let at = (1, (col, 0), jump);
            let c =
                compare(&ms, (false, &|_| None, &Store::default()), at, (avail, None), query, |_| false, &mut spots);
            (c, spots)
        };
        let (full, spots) = draw(0, 200, "", None);
        assert_eq!((full.first, full.lines.len()), (0, full.at + 1), "everything fits, flash's row last");
        assert!(full.lines[full.at].to_string().starts_with("flash"), "the cursor's row");
        assert_eq!(full.shown, full.of, "all fit, so the panel has no bar");
        assert_eq!(
            spots
                .iter()
                .filter(|s| matches!(s.at, Stop::Compare(_)))
                .map(|s| (s.lines.start, s.at))
                .collect::<Vec<_>>(),
            [(full.at - 1, Stop::Compare(0)), (full.at, Stop::Compare(1))]
        );
        let label = spots.iter().find(|s| s.at == Stop::CompareCol(0)).unwrap();
        assert_eq!(label.lines.end, full.at - 2, "a column's label, over the rule, is its spot");
        let rule = &full.lines[full.at - 2];
        assert!(rule.to_string().starts_with("──────┼────"), "a rule under the header: {rule}");
        let crossed = |l: &Line| l.to_string().chars().filter(|&c| c == '│' || c == '┼').count();
        assert!(full.lines[full.at - 2..].iter().all(|l| crossed(l) > 1), "group lines run down the panel");
        let (cut, _) = draw(0, 40, "", None);
        assert!(cut.shown < full.shown && (cut.first, cut.of) == (0, full.shown), "the bar is told where the view is");
        assert!(cut.lines.iter().any(|l| l.to_string().starts_with(&format!("columns 1-{} of", cut.shown))));
        let (moved, _) = draw(cut.shown, 40, "", None);
        assert!(moved.first > 0, "the view follows the cursor");
        assert_eq!(moved.col, cut.shown);
        let size = |c: &Compared| (c.lines.len(), c.lines.iter().map(Line::width).max());
        assert_eq!(size(&moved), size(&cut), "the panel keeps its size as it scrolls");
        let (end, _) = draw(usize::MAX, 40, "", None);
        assert_eq!(end.first + end.shown, full.shown, "no further than the last");
        let (found, _) = draw(0, 40, "eci", Some(0));
        assert_eq!(found.hits, 1);
        assert!(found.first > 0 && found.col > 0, "a match moves the cursor to its column");
        let lit = found.lines.iter().flat_map(|l| &l.spans).any(|s| s.content == "ECI" && s.style != fg(KEY));
        assert!(lit, "and its label is drawn as found");
        assert_eq!((draw(0, 200, "rice", None).0.hits, draw(0, 200, "prce", None).0.hits), (1, 0), "no typo");
    }

    /// One check per defect a review found in the drawing.
    #[test]
    fn review_fixes_hold() {
        assert_eq!(list_top(0, 5, 3), 3, "going down, the cursor is on the last line shown");
        assert_eq!(list_top(3, 4, 3), 3, "back up inside the window, the list keeps still, as the table does");
        assert_eq!(list_top(3, 2, 3), 2, "and past it, the cursor is on the first line");
        let mut a = app();
        // The table in the left 30 columns of a wider buffer, as inside its frame.
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 6));
        table(&mut buf, Rect::new(0, 0, 30, 6), &mut a);
        let past: String = (0..6).flat_map(|y| (30..40).map(move |x| (x, y))).map(|at| buf[at].symbol()).collect();
        assert_eq!(past.trim(), "", "Model and Dev stop at the frame");
        a.col = 1;
        a.key(KeyCode::Char('d').into());
        let (_, lines) = render(&mut a, 50, 7);
        let bar = lines.last().unwrap();
        assert!(bar.contains("Dev ▾"), "the prompt wins over its key hint: {bar}");
        assert_eq!(scrolled(4, "abcdefgh", 8, 8), 5, "text past its room starts where the cursor still shows");
        assert_eq!(scrolled(4, "abc", 3, 8), 0, "and text that fits, at its start");
        // Recommend's warning has no cursor: it shows with the first task, and a task's name and
        // what it is about with its tiers, the lines under the list with the last.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16)).unwrap();
        let mut a = app();
        let mut screen = |a: &mut App, keys: &str| {
            keys.chars().for_each(|c| drop(a.key(KeyCode::Char(c).into())));
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            (0..16).map(|y| (0..80).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>().join("\n")
        };
        let last = screen(&mut a, "RG");
        assert!(last.contains("+ new task: "), "{last}");
        let first = screen(&mut a, "gg");
        assert!(first.contains("preferred harness: none"), "{first}");
        let top = screen(&mut a, "jjj");
        assert!(top.contains("overall") && top.contains("a tiebreaker"), "{top}");
        let last = screen(&mut a, "Gk");
        assert!(last.contains("screenshots, UI mockups") && !last.contains("from:"), "{last}");
        // f's keys fit the status bar of a terminal 80 columns wide, with a task of your own too.
        let items = vec![("debugging".to_string(), Effect::Fav("k".into(), "debugging".into()))];
        a.input = Input::Choose { title: String::new(), kind: Kind::Fav, items, list: List::default() };
        let keys = prompt_keys(&a, bar_start(&a), "/", 80).map(|k| k.0);
        assert!(keys.as_ref().is_some_and(|k| k.contains("T edit")), "{keys:?}");
    }

    #[test]
    fn frame_counts_the_steps_of_a_refresh() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 8)).unwrap();
        let mut a = app();
        a.refreshing = true;
        let mut border = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            (0..100).map(|x| buf[(x, 6)].symbol()).collect::<String>()
        };
        assert!(border(&mut a).ends_with(" ⟳ refreshing"), "before the first count, against the edge");
        a.progress = "7/9, waiting for opencode".into();
        assert!(border(&mut a).ends_with(" ⟳ refreshing 7/9, waiting for opencode"));
        // Too long for the border, the count goes alone. The version is not on it.
        a.progress = format!(
            "7/9, waiting for {}",
            "artificialanalysis.ai, epoch.ai, and a very long name of a site that no border has room for"
        );
        let line = border(&mut a);
        // Columns are out of view, so their bar is the line there.
        assert!(!line.contains('─') && !line.contains("modelcmp"), "{line}");
        assert!(line.ends_with(" ⟳ refreshing 7/9"), "{line}");
        // Done with a warning, the frame keeps saying so, as the next start does from the cache.
        a.refreshed(
            Ok(Data { warning: Some("copilot did not list its models".into()), ..Data::default() }),
            (vec![], vec![]),
        );
        assert!(border(&mut a).contains("  ⚠ ! issues ·"), "after the status is cleared too");
        a.refreshed(Ok(Data::default()), (vec![], vec![]));
        assert!(!border(&mut a).contains("⚠ issues"), "until a refresh without any");
    }

    #[test]
    fn issues_open_on_a_key_and_on_a_click_of_the_frames_mark() {
        let (w, h) = (100, 12);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        let mut a = app();
        let mut screen = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>()
        };
        let bang = |a: &mut App| a.key(ratatui::crossterm::event::KeyEvent::from(KeyCode::Char('!')));
        bang(&mut a);
        assert!(a.view == View::Table && a.status == "no issues to list");
        a.data.warning = Some("copilot did not list its models · openrouter.ai did not list its models".into());
        let lines = screen(&mut a);
        let x = lines[h as usize - 2][..lines[h as usize - 2].find("⚠").unwrap()].chars().count() as u16;
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x + 3,
            row: h - 2,
            modifiers: KeyModifiers::NONE,
        };
        let got = hit(&a, Rect::new(0, 0, w, h), click);
        assert_eq!(got, Some(Mouse::Key(KeyCode::Char('!'))));
        // The version, right of the tabs on a screen wide enough. On one that is not, the bottom
        // border says only a newer one that is out, which a click upgrades to.
        assert_eq!(version_at(&a, Rect::new(0, 0, w, h)), None, "the bottom border is the bar's");
        // `K`'s list then has the key that opens the page, for a mouse alone.
        assert!(hints(&a, w).contains(&GITHUB) && !hints(&a, 200).contains(&GITHUB));
        for (w, new) in [(w, true), (200, false)] {
            let area = Rect::new(0, 0, w, h);
            a.data.latest = if new { "999.0.0".into() } else { String::new() };
            let (row, cells) = version_at(&a, area).unwrap();
            assert_eq!(row, if w == 200 { 1 } else { h - 2 }, "{w} wide");
            let on_version = hit(&a, area, MouseEvent { column: cells.start + 2, row, ..click });
            let key = if new { 'U' } else { 'O' };
            assert_eq!(on_version, Some(Mouse::Key(KeyCode::Char(key))), "upgrades, or opens the GitHub page");
            // A search being typed takes no `O` from a click on it, nor a `!` from one on the ⚠.
            a.key(KeyCode::Char('/').into());
            for at in [MouseEvent { column: cells.start + 2, row, ..click }, click] {
                assert!(!matches!(hit(&a, area, at), Some(Mouse::Key(_))), "{w} wide");
            }
            a.key(KeyCode::Esc.into());
        }
        a.mouse(got.unwrap());
        assert_eq!(a.view, View::Issues);
        let lines = screen(&mut a);
        assert!(lines.iter().any(|l| l.contains("• copilot did not list its models")), "one a line");
        assert!(lines.iter().any(|l| l.contains("• openrouter.ai did not list its models")));
        assert!(lines.iter().any(|l| l.trim_matches(['│', ' ']) == "z silence"), "the list says how");
        // `z` silences them: the frame's ⚠ goes, `!` still lists them, and a new one shows again.
        a.key(KeyCode::Char('z').into());
        assert!(!a.loud() && a.store.silenced.len() == 2 && a.view == View::Issues);
        let lines = screen(&mut a);
        assert!(
            !lines.iter().any(|l| l.contains("⚠")) && lines.iter().any(|l| l.trim_matches(['│', ' ']) == "z unsilence")
        );
        a.data.warning = Some("copilot did not list its models · epoch.ai sent no scores".into());
        assert!(a.loud() && screen(&mut a).iter().any(|l| l.contains("⚠")), "a new issue is said");
        a.key(KeyCode::Char('z').into());
        a.key(KeyCode::Char('z').into());
        assert!(a.loud() && a.store.silenced.is_empty(), "again brings them back");
        bang(&mut a);
        assert_eq!(a.view, View::Table, "`!` closes it too");
    }

    #[test]
    fn tabs_leave_the_column_s_description_in_view() {
        let mut a = app();
        let key = a.data.models[0].key.clone();
        a.store.toggle_excluded(&key);
        a.store.toggle_marked(&a.data.models[1].key.clone());
        a.rebuild();
        "SE".chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        let rows = |a: &mut App, w: u16| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 20)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            (0..20).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>()
        };
        // ✗'s tab, on, opens the line up to its corner at 60 columns and short of it at 70. The sort is on
        // its header alone.
        for (w, right) in [(60, "╯         ╮"), (70, "╯              ╰────╮")] {
            let lines = rows(&mut a, w);
            let about = " ECI: Epoch AI's overall index ";
            assert!(lines[2].contains(about) && lines[2].ends_with(right), "{}", lines[2]);
            assert!(lines[19].contains("✗ excluded"), "E left S: {}", lines[19]);
        }
        // ✓'s, further left, is clear of the description, which stays centred on the frame.
        a.key(KeyCode::Char('S').into());
        let top = &rows(&mut a, 100)[2];
        assert!(
            top.contains("╯              ╰ ECI: Epoch AI's overall index ──────────────────────────────────╮"),
            "right of it: {top}"
        );
        // A panel's tab stands on the line, closed, and a cut one is a hint there too.
        a.key(KeyCode::Char('C').into());
        let top = &rows(&mut a, 120)[2];
        assert!(top.contains("┴───────────┴") && !top.contains('╯'), "{top}");
        let cut = hints(&a, 20);
        assert!(cut.contains(&"t theme") && !cut.contains(&"a all"), "a's key does nothing in a panel: {cut:?}");
    }

    #[test]
    fn theme_list_scrolls_to_the_cursor() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 9)).unwrap();
        let mut a = app();
        a.key(KeyCode::Char('t').into());
        // Mid-list the cursor is on the last row shown, where the bar's ▼ is, on the right border.
        for _ in 0..8 {
            a.key(KeyCode::Char('j').into());
        }
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        let text: String = (0..9).flat_map(|y| (0..60).map(move |x| buf[(x, y)].symbol())).collect();
        assert!(text.contains(&format!(" of {} ", THEMES.len())), "the hint is not one of the themes counted: {text}");
        let below = buf.content.iter().find(|c| c.symbol() == "▼" && c.underline_color != Color::Reset);
        assert_eq!(below.map(|c| c.fg), Some(Color::Reset), "themes below the cursor");
        let tabs: String = (0..2).flat_map(|y| (0..60).map(move |x| buf[(x, y)].symbol())).collect();
        assert!(tabs.contains("mine") && !tabs.contains('╮'), "a list too tall leaves the tabs in view: {tabs}");
        for _ in 9..THEMES.len() {
            a.key(KeyCode::Char('j').into());
        }
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        let text: String = (0..9).flat_map(|y| (0..60).map(move |x| buf[(x, y)].symbol())).collect();
        assert!(text.contains(THEMES[THEMES.len() - 1].0) && text.contains('▲'), "{text}");
        let n = THEMES.len();
        assert!(text.contains(&format!("-{n} of {n} ")), "at the last theme, none below it: {text}");
        // With one row to show, it is the cursor's and not the hint, so the cursor is off the border.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 4)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        let row = |y: u16| (0..60).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert!(row(0).contains('╭') && row(0).contains('╮'), "{}", row(0));
        assert!(row(1).contains(THEMES[THEMES.len() - 1].0) && (0..60).any(|x| buf[(x, 1)].bg == CURSOR), "{}", row(1));
    }

    #[test]
    fn the_search_and_a_bound_are_typed_after_the_tab_that_is_on() {
        let mut a = app();
        let draw_at = |a: &mut App, width| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 8)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            let pos = term.get_cursor_position().unwrap();
            let lines = text(term.backend().buffer());
            (pos, lines[2].clone(), lines[7].clone())
        };
        a.key(KeyCode::Char('/').into());
        for c in "🔥 a search far longer than the room it has".chars() {
            a.key(KeyCode::Char(c).into());
        }
        // Scrolled sideways, the cursor after what was typed and the status bar only its keys.
        let (pos, top, bar) = draw_at(&mut a, 60);
        assert!(top.starts_with("╭╯        ╰─ /") && top.contains("room it has "), "{top}");
        let end = Span::raw(&top[..top.find("has").unwrap() + 3]).width() as u16;
        assert_eq!((pos.x, pos.y), (end, 2), "{top}");
        assert!(!bar.contains("search") && bar.ends_with("enter apply  esc cancel"), "{bar}");
        // A click on it keeps it.
        let on = |x| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: x,
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(hit(&a, Rect::new(0, 0, 60, 8), on(20)), None);
        // With no room on that line it is typed in the status bar.
        let (pos, _, bar) = draw_at(&mut a, 16);
        assert!(pos.y == 7 && bar.contains("/"), "{bar}");
        a.key(KeyCode::Enter.into());
        a.col = PRICE;
        for c in "<3".chars() {
            a.key(KeyCode::Char(c).into());
        }
        // A bound being typed comes first, then the search.
        let (pos, top, _) = draw_at(&mut a, 120);
        assert!(top.starts_with("╭╯        ╰─ Price≤3  /🔥"), "{top}");
        assert_eq!((pos.x, pos.y), (13 + 7, 2));
    }

    #[test]
    fn a_note_is_written_in_its_cell_and_on_its_details_line() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 8)).unwrap();
        let mut a = app();
        let (col, typed) = (a.col, "🔥 a note far longer than the room it has");
        a.key(KeyCode::Char('i').into());
        for c in typed.chars() {
            a.key(KeyCode::Char(c).into());
        }
        term.draw(|f| draw(&mut a, f)).unwrap();
        let pos = term.get_cursor_position().unwrap();
        let buf = term.backend().buffer();
        let row = |y: u16| (0..70).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert_eq!(a.col, NOTES, "the cursor goes to the Notes cell");
        assert!(pos.y < 7 && row(pos.y).contains("room it has"), "on its row: {}", row(pos.y));
        assert_eq!(buf[(pos.x - 1, pos.y)].symbol(), "s", "the text cursor after the text");
        // Only the keys that work while typing, which a click presses.
        let bar = row(7);
        assert!(!bar.contains("note:") && bar.contains("esc cancel") && !bar.contains("help"), "{bar}");
        let keys: Vec<_> = (0..70).filter_map(|x| hint_at(&a, 70, x)).collect();
        assert!(keys.contains(&Mouse::Key(KeyCode::Enter)) && keys.contains(&Mouse::Key(KeyCode::Esc)), "{keys:?}");
        let click = |column, row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(hit(&a, Rect::new(0, 0, 70, 8), click(pos.x - 2, pos.y)), None, "a click on it keeps it");
        a.key(KeyCode::Esc.into());
        assert_eq!(a.col, col, "esc puts the column back");

        // Details on a wide screen: the box keeps its width, the note scrolling in it.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 40)).unwrap();
        a.key(KeyCode::Enter.into());
        term.draw(|f| draw(&mut a, f)).unwrap();
        let wide = a.panel.unwrap();
        a.key(KeyCode::Char('i').into());
        for _ in 0..300 {
            a.key(KeyCode::Char('x').into());
        }
        term.draw(|f| draw(&mut a, f)).unwrap();
        let pos = term.get_cursor_position().unwrap();
        let buf = term.backend().buffer();
        let row = |y: u16| (0..200).map(|x| buf[(x, y)].symbol()).collect::<String>();
        assert!(matches!(a.view, View::Detail(_)));
        assert_eq!(a.panel, Some(wide), "the box keeps its width");
        assert!(row(pos.y).contains("note:") && row(pos.y).contains("xxx"), "{}", row(pos.y));
        assert_eq!((buf[(pos.x - 1, pos.y)].symbol(), buf[(pos.x, pos.y)].symbol()), ("x", " "), "after the text");
        assert!(pos.x < wide.right() - 2, "inside the box");
        assert!(!row(39).contains("note:"), "{}", row(39));
        assert_eq!(hit(&a, Rect::new(0, 0, 200, 40), click(pos.x - 2, pos.y)), None, "a click on its line keeps it");
        a.key(KeyCode::Enter.into());
        assert_eq!((a.col, a.store.note(&a.current().unwrap().key)), (col, Some("x".repeat(300).as_str())));

        // A kept note the widest line: the box keeps that width while it is written shorter.
        let key = a.current().unwrap().key.clone();
        a.store.set_note(&key, &"y".repeat(120));
        term.draw(|f| draw(&mut a, f)).unwrap();
        let wide = a.panel.unwrap();
        a.key(KeyCode::Char('i').into());
        for _ in 0..30 {
            a.key(KeyCode::Backspace.into());
        }
        term.draw(|f| draw(&mut a, f)).unwrap();
        let pos = term.get_cursor_position().unwrap();
        let buf = term.backend().buffer();
        assert_eq!(a.panel, Some(wide), "the box keeps its width");
        assert_eq!((buf[(pos.x - 1, pos.y)].symbol(), buf[(pos.x, pos.y)].symbol()), ("y", " "), "after the text");
    }

    #[test]
    fn a_note_with_no_place_shown_is_written_in_the_status_bar() {
        // A table with no room for Notes, or one too narrow to write in, and compare, which shows
        // no note.
        for (w, view) in [(28, View::Table), (31, View::Table), (60, View::Compare)] {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 8)).unwrap();
            let mut a = app();
            a.store.marked = vec!["opus".into(), "flash".into()];
            if view == View::Table {
                a.key(KeyCode::Char('i').into());
                for c in "abc".chars() {
                    a.key(KeyCode::Char(c).into());
                }
            } else {
                a.view = view;
                let back = (a.col, a.hscroll);
                a.input = Input::Note { key: "opus".into(), text: "abc".into(), cur: 3, back };
            }
            term.draw(|f| draw(&mut a, f)).unwrap();
            let pos = term.get_cursor_position().unwrap();
            let bar: String = (0..w).map(|x| term.backend().buffer()[(x, 7)].symbol()).collect();
            assert!(pos.y == 7 && bar.contains("note: abc"), "{w} {:?}: {bar}", a.view);
            // A click on the typed text keeps it, and one on `enter apply` keeps the note.
            let click = |column| MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row: 7,
                modifiers: KeyModifiers::NONE,
            };
            let area = Rect::new(0, 0, w, 8);
            assert_eq!(hit(&a, area, click(pos.x - 1)), None, "{w} {:?}: on the text", a.view);
            if let Some(x) = (0..w).find(|&x| hint_at(&a, w, x) == Some(Mouse::Key(KeyCode::Enter))) {
                a.mouse(hit(&a, area, click(x)).unwrap());
                assert_eq!((&a.input, a.store.note("opus")), (&Input::None, Some("abc")), "{w} {:?}", a.view);
            } else {
                assert!(w < 40, "{w} {:?}: enter apply fits: {bar}", a.view);
            }
        }
        // Details with no room for a few cells of it, on a small screen.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(16, 12)).unwrap();
        let mut a = app();
        a.key(KeyCode::Enter.into());
        for c in "iabc".chars() {
            a.key(KeyCode::Char(c).into());
        }
        term.draw(|f| draw(&mut a, f)).unwrap();
        let pos = term.get_cursor_position().unwrap();
        let bar: String = (0..16).map(|x| term.backend().buffer()[(x, 11)].symbol()).collect();
        assert!(matches!(a.view, View::Detail(_)) && pos.y == 11 && bar.contains("note: bc"), "{bar}");
    }

    #[test]
    fn cursor_fills_between_the_borders() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 10)).unwrap();
        let mut a = app();
        let on = |term: &ratatui::Terminal<ratatui::backend::TestBackend>, x: u16, y: u16| {
            term.backend().buffer()[(x, y)].bg == CURSOR
        };
        term.draw(|f| draw(&mut a, f)).unwrap();
        assert_eq!([on(&term, 1, 5), on(&term, 50, 5), on(&term, 98, 5), on(&term, 1, 6)], [true, true, true, false]);
        assert_eq!([on(&term, 0, 5), on(&term, 99, 5)], [false, false], "the borders are not the cursor's");
        let buf = term.backend().buffer();
        assert_eq!((buf[(0, 5)].symbol(), buf[(99, 5)].symbol()), (" ", " "), "and have no bar, nor a line");
        // Its number is in the text's colour, the other rows' grey.
        let num = |y| (1..9).map(|x| &buf[(x, y)]).find(|c| c.symbol() != " ").unwrap().fg;
        assert_eq!((num(5), num(6)), (Color::Reset, MUTED));
        a.key(KeyCode::Char('v').into());
        a.key(KeyCode::Char('j').into());
        term.draw(|f| draw(&mut a, f)).unwrap();
        assert_eq!([on(&term, 1, 5), on(&term, 98, 6)], [true, true], "the visual range too");
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Char('t').into());
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        // The overlay's top-left corner, under the tabs and right of the frame's; the cursor is
        // on the row under it, the first entry.
        let (x, y) = (2..10).flat_map(|y| (2..100).map(move |x| (x, y))).find(|&p| buf[p].symbol() == "╭").unwrap();
        assert!(on(&term, x + 1, y + 1) && buf[(x, y + 1)].symbol() == "│", "and the choice list's");
        // With the terminal's own colours and its background unknown, a reverse-video bar with
        // colours off it, between the borders too; a pill in the accent stays one.
        let mut buf = buf.clone();
        buf[(x + 1, y)].set_fg(Color::Black).set_bg(ACCENT);
        recolor(&mut buf, None, None, None);
        let (end, text) = (&buf[(x, y + 1)], &buf[(x + 2, y + 1)]);
        assert_eq!((end.symbol(), end.fg, end.bg), ("│", Color::Reset, Color::Reset));
        assert!(!end.modifier.contains(Modifier::REVERSED) && text.modifier.contains(Modifier::REVERSED));
        assert_eq!((text.fg, text.bg, buf[(x + 1, y)].bg), (Color::Reset, Color::Reset, ACCENT));
    }

    #[test]
    fn list_keys_in_the_status_bar() {
        let mut a = app();
        let m = a.data.models.iter().position(|m| Some(&m.key) == a.current().map(|c| &c.key)).unwrap();
        a.data.models[m].openrouter = Some("x/y".into());
        a.key(KeyCode::Char('o').into());
        // Too narrow for them all, the first drop, esc the last to go.
        let (_, lines) = render(&mut a, 50, 10);
        assert!(
            lines[9].trim_end().ends_with("esc o close  K all keys") && !lines[9].contains("/ search"),
            "{}",
            lines[9]
        );
        // A click on one presses it.
        let (_, lines) = render(&mut a, 100, 10);
        let column = cell(&lines[9], "v range");
        let click =
            MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column, row: 9, modifiers: KeyModifiers::NONE };
        assert_eq!(hit(&a, Rect::new(0, 0, 100, 10), click), Some(Mouse::Key(KeyCode::Char('v'))));
        // f's grid says what the box under the cursor holds within its width, on as many lines as
        // the longest takes, wherever the cursor is.
        let mut a = app();
        a.data.models[1].name = "a model with a name far too long for one line".into();
        a.store.set_favorite(&box_slot("coding", BOXES - 1), "flash");
        let items = vec![("coding".to_string(), Effect::Fav("opus".into(), "coding".into()))];
        let at = |col| fav_lines(&a, &items, &List { col, ..Default::default() }, 200);
        let (on, off) = (at(BOXES - 1), at(BOXES - 2));
        assert!(on.len() >= 5 && on.len() == off.len(), "{on:?}");
        assert!(on.iter().all(|l| l.width() <= on[0].width()), "{on:?}");
        assert_eq!(crate::view::truncate("abc", 0), "", "no cells, no text");
    }

    #[test]
    fn range_in_o_list_is_drawn() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 10)).unwrap();
        let mut a = app();
        let m = a.data.models.iter().position(|m| Some(&m.key) == a.current().map(|c| &c.key)).unwrap();
        a.data.models[m].openrouter = Some("x/y".into());
        let keys = |a: &mut App, keys: &str| keys.chars().for_each(|c| drop(a.key(KeyCode::Char(c).into())));
        // The box's corner and the screen's text.
        let mut drawn = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer().clone();
            let corner = (2..10).flat_map(|y| (2..100).map(move |x| (x, y))).find(|&p| buf[p].symbol() == "╭");
            let text: String = buf.content().iter().map(|c| c.symbol()).collect();
            (buf, corner.unwrap(), text)
        };
        keys(&mut a, "o");
        let (_, before, _) = drawn(&mut a);
        keys(&mut a, "vj");
        let (buf, (x, y), _) = drawn(&mut a);
        assert_eq!((x, y), before, "the box keeps its width");
        let on = |y| buf[(x + 1, y)].bg == CURSOR;
        assert_eq!([on(y + 1), on(y + 2)], [true, true], "both sites highlighted");
        assert_eq!(mode(&a).map(|m| m.0), Some("HIGHLIGHT"));
        // Under a search kept, esc cancels the range first, and the hint says so.
        a.key(KeyCode::Esc.into());
        keys(&mut a, "/epoch");
        a.key(KeyCode::Enter.into());
        keys(&mut a, "v");
        let (_, _, text) = drawn(&mut a);
        assert!(text.contains("esc cancel") && !text.contains("esc clear"), "{text}");
    }

    #[test]
    fn details_search_underlines_and_keeps_every_line() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 60)).unwrap();
        let mut a = app();
        a.key(KeyCode::Enter.into());
        assert_eq!(a.view, View::Detail(Back::Table));
        term.draw(|f| draw(&mut a, f)).unwrap();
        let all = text(term.backend().buffer());
        a.overlay_query = "price".into();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        // But for the status bar, whose hints add `n N match`, and the box's top line, which says
        // the search after the title.
        let now = text(buf);
        let title = all.iter().position(|l| l.contains("╭ opus ")).unwrap();
        assert!(now[title].contains("╭ opus ─ /price ─"), "{}", now[title]);
        let but = |l: &[String]| {
            l[..59].iter().enumerate().filter(|&(i, _)| i != title).map(|p| p.1.clone()).collect::<Vec<_>>()
        };
        assert_eq!(but(&now), but(&all), "every line still shows");
        assert!(buf.content.iter().any(|c| c.fg == MATCH && c.modifier.contains(Modifier::UNDERLINED)), "{all:#?}");

        // Too short for every line: a search scrolls to its first match and `n` to the next.
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 12)).unwrap();
        a.overlay_query.clear();
        let type_in = |a: &mut App, keys: &str| keys.chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        type_in(&mut a, "/5.0");
        a.key(KeyCode::Enter.into());
        // The scroll, the status and the line with the box's cursor, whose fill is not dimmed as
        // the table's behind the box is.
        let mut at = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            let lit = |x, y| buf[(x, y)].bg == CURSOR && !buf[(x, y)].modifier.contains(Modifier::DIM);
            let y = (0..12).find(|&y| (1..119).any(|x| lit(x, y)));
            (a.scroll, a.status.clone(), y.map(|y| text(buf)[y as usize].clone()))
        };
        let (scroll, status, on) = at(&mut a);
        assert_eq!((scroll, status.as_str()), (3, "line 1 of 2"), "the price line, the title not counted");
        assert!(on.unwrap().contains("price:"), "the cursor on it");
        a.key(KeyCode::Char('n').into());
        let (scroll, status, on) = at(&mut a);
        assert_eq!((scroll, status.as_str()), (11, "line 2 of 2"), "the providers' row, as far down as it scrolls");
        let on = on.unwrap();
        assert!(on.contains("5.0  opus"), "the cursor on it, not at the top: {on}");
        a.key(KeyCode::Char('n').into());
        assert_eq!(at(&mut a).0, 3, "round again after the last");
        a.key(KeyCode::Char('N').into());
        assert_eq!(at(&mut a).0, 11, "N the previous, round to the last");
        a.key(KeyCode::Char('N').into());
        assert_eq!(at(&mut a).1, "line 1 of 2");
        type_in(&mut a, "/zzz");
        let (_, status, on) = at(&mut a);
        assert_eq!((status.as_str(), on), ("no line matches zzz", None), "no cursor on no match");
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Char('n').into());
        assert!(a.status.contains("/ searches first") && a.input == Input::None, "{}", a.status);
        a.key(KeyCode::Char('i').into());
        assert!(matches!(a.input, Input::Note { .. }), "i writes a note");
    }

    #[test]
    fn help_shows_over_the_panel_it_was_opened_from() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 30)).unwrap();
        let mut frame = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            (term.backend().buffer().clone(), a.panel.expect("a box"))
        };
        let mut a = app();
        a.key(KeyCode::Char('R').into());
        // On a task of your own with a long description, so recommend is wider than help.
        a.store.set_about("notes", &"a long description of the task ".repeat(5));
        (a.among, a.task_cur) = (None, TASKS.len());
        let (before, rec) = frame(&mut a);
        a.key(KeyCode::Char('?').into());
        let (after, help) = frame(&mut a);
        let behind: Vec<_> = rec.positions().filter(|p| !help.contains(*p)).collect();
        assert!(!behind.is_empty(), "{rec:?} is under {help:?}");
        assert!(behind.iter().all(|&p| after[p].symbol() == before[p].symbol()), "recommend is behind help");
        assert!(after[behind[0]].modifier.contains(Modifier::DIM), "and dimmed");
        a.key(KeyCode::Char('?').into());
        assert_eq!(frame(&mut a).0, before, "closing help leaves recommend as it was");
    }

    #[test]
    fn help_and_compare_search_keep_every_line() {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        let mut a = app();
        let type_in = |a: &mut App, keys: &str| keys.chars().for_each(|c| _ = a.key(KeyCode::Char(c).into()));
        // As the status bar shows it, drawn in the frame that found the match.
        let mut status = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            let buf = term.backend().buffer();
            let bar: String = (0..buf.area.width).map(|x| buf[(x, buf.area.height - 1)].symbol()).collect();
            // While typing, the bar is the prompt's.
            if a.input == Input::None {
                assert!(bar.contains(&a.status), "{bar:?} says {:?}", a.status);
            }
            a.status.clone()
        };
        type_in(&mut a, "?/column");
        a.key(KeyCode::Enter.into());
        let first = status(&mut a);
        let n: usize = first.rsplit(' ').next().unwrap().parse().unwrap();
        assert!(first.starts_with("match 1 of ") && n > 2, "{first}");
        let at = a.help_sel;
        assert!(at > 0, "the cursor goes to the first key with column");
        a.key(KeyCode::Char('n').into());
        assert_eq!(status(&mut a), format!("match 2 of {n}"));
        a.key(KeyCode::Char('N').into());
        assert_eq!((status(&mut a), a.help_sel), (format!("match 1 of {n}"), at));
        type_in(&mut a, "2n");
        assert_eq!(status(&mut a), format!("match 3 of {n}"), "a count goes that many matches on");
        a.key(KeyCode::Char('N').into());
        a.key(KeyCode::Char('N').into());
        status(&mut a);
        let line = Line::from(vec![Span::raw("price: "), Span::raw("$5")]);
        assert_eq!(lit_lines(vec![line], "price: $").1, [0], "a match across spans, as the line reads");
        assert_eq!(lit_lines(help(&a).0, "sort").0.len(), help(&a).0.len(), "every line stays");
        a.key(KeyCode::Char('n').into());
        status(&mut a);
        let on = a.help_sel;
        type_in(&mut a, "/zzzz");
        status(&mut a);
        a.key(KeyCode::Esc.into());
        status(&mut a);
        assert_eq!((a.overlay_query.as_str(), a.help_sel), ("column", on), "esc goes back to where it was");
        type_in(&mut a, "/");
        a.key(KeyCode::Down.into());
        assert!(!a.status.contains("searches first"), "nothing typed yet, ↓ moves: {}", a.status);
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Esc.into());
        a.store.marked = vec!["opus".into(), "flash".into()];
        a.rebuild();
        type_in(&mut a, "C/eci");
        a.key(KeyCode::Enter.into());
        assert_eq!(status(&mut a), "column 1 of 1", "compare's columns, by their labels");
        type_in(&mut a, "/contxt");
        assert_eq!(status(&mut a), "no column matches contxt", "plain text, as every panel finds it");
    }

    #[test]
    fn narrow_boxes_cut_clean() {
        let mut a = app();
        let rows = |a: &mut App, w: u16| {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 12)).unwrap();
            term.draw(|f| draw(a, f)).unwrap();
            text(term.backend().buffer())
        };
        // A panel's tab cut off leaves no corner of its frame over the table's.
        a.key(KeyCode::Char('C').into());
        let lines = rows(&mut a, 80);
        assert!(!lines[0].contains('╭') && !lines[2].contains('┴'), "{lines:#?}");
        a.key(KeyCode::Esc.into());
        // A line too long for its box ends in a `…`.
        a.key(KeyCode::Char('?').into());
        assert!(rows(&mut a, 40)[4].trim_end().ends_with("… █"), "{:#?}", rows(&mut a, 40));
        // `esc back` outlasts `? help` on a bar with room for one.
        a.key(KeyCode::Esc.into());
        a.key(KeyCode::Enter.into());
        let bar = rows(&mut a, 28).pop().unwrap();
        assert!(bar.contains("esc back") && !bar.contains("? help"), "{bar}");
        a.key(KeyCode::Esc.into());
        // The key that opens a list closes it.
        a.key(KeyCode::Char('f').into());
        assert!(matches!(a.input, Input::Choose { .. }), "f opens");
        a.key(KeyCode::Char('f').into());
        assert_eq!(a.input, Input::None, "f closes");
    }

    #[test]
    fn every_view_draws_at_any_size() {
        // Each with the solid fill and the faint one.
        for (w, h, term_bg) in [(120, 30), (60, 10), (20, 5), (4, 4), (3, 3)]
            .into_iter()
            .flat_map(|(w, h)| [(w, h, None), (w, h, Some(0))])
        {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            for view in [View::Table, View::Help, View::Detail(Back::Table), View::Compare, View::Recommend] {
                let mut a = app();
                a.store.marked = vec!["opus".into(), "flash".into()];
                (a.view, a.term_bg) = (view, term_bg);
                a.task_cur = 3;
                term.draw(|f| draw(&mut a, f)).unwrap();
                // What `recolor` tells a cell by: a colour behind text that is not
                // black is the cursor's fill, its column's or a selected row's, and nothing else.
                let odd = term
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .find(|c| c.fg != Color::Black && ![Color::Reset, CURSOR, COLUMN, MARK].contains(&c.bg));
                assert_eq!(odd, None, "{:?} at {w}x{h}", a.view);
            }
        }
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(101, 10)).unwrap();
        let mut a = app();
        a.col = ECI;
        term.draw(|f| draw(&mut a, f)).unwrap();
        let row = |term: &ratatui::Terminal<ratatui::backend::TestBackend>, y: u16| {
            (0..101).map(|x| term.backend().buffer()[(x, y)].symbol()).collect::<String>()
        };
        // The tab that is on has a frame of its own, which runs down into the table's, open under it.
        assert_eq!(row(&term, 0).trim_end(), " ╭────────╮");
        let tabs = row(&term, 1);
        assert!(
            tabs.starts_with(
                " │ m mine │ a all │ S ✓ selected │ F ★ favorites │ E ✗ excluded │ R recommend │ C compare │ t theme"
            ),
            "{tabs}"
        );
        let top = row(&term, 2);
        assert!(!top.contains(" by ECI"), "the sort is on its header alone: {top}");
        assert!(top.starts_with("╭╯        ╰───") && top.ends_with("──╮"), "the header's box, closed: {top}");
        let (l, r) = top.split_once(" ECI: Epoch AI's overall index ").unwrap();
        assert!(l.chars().count().abs_diff(r.chars().count()) <= 1, "centred: {top}");
        // Recommend's tab is the one on over its panel.
        a.view = View::Recommend;
        term.draw(|f| draw(&mut a, f)).unwrap();
        let on = (0..101).filter(|&x| {
            term.backend().buffer()[(x, 1)].modifier.contains(BOLD)
                && row(&term, 1).chars().nth(x as usize) == Some('r')
        });
        assert_eq!(on.count(), 1, "{}", row(&term, 1));
        a.view = View::Table;
        term.draw(|f| draw(&mut a, f)).unwrap();
        let bottom: String = (0..101).map(|x| term.backend().buffer()[(x, 8)].symbol()).collect();
        assert!(bottom.contains("  data ") && !bottom.contains("models.dev"), "{bottom}");
        // The tabs leave the version no room on their line: it is not shown, the bottom border
        // being the columns' bar's, unless a newer one is out.
        assert!(bottom.starts_with("   ◀ ") && !bottom.contains("modelcmp"), "{bottom}");
        a.data.latest = "999.0.0".into();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let newer: String = (0..101).map(|x| term.backend().buffer()[(x, 8)].symbol()).collect();
        assert!(newer.starts_with("  modelcmp v999.0.0 available: U upgrades  "), "{newer}");
        a.data.latest.clear();
        let mut wide = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 10)).unwrap();
        wide.draw(|f| draw(&mut a, f)).unwrap();
        let lines = text(wide.backend().buffer());
        let (tabs, bottom) = (&lines[1], &lines[8]);
        let version = concat!("    modelcmp v", env!("CARGO_PKG_VERSION"), " ↗");
        assert!(tabs.trim_end().ends_with(version) && tabs.contains("│ t theme"), "right of the tabs: {tabs}");
        assert!(bottom.starts_with("───") && !bottom.contains("modelcmp"), "{bottom}");
        assert_eq!(a.page, 3, "10 lines minus the tabs, status bar, two borders, the header and its rule");
        // The bottom border's bar says columns are off to the right, the right one's rows below,
        // then above.
        let mut data = std::mem::take(&mut a.data);
        for i in 0..6 {
            data.models.push(model(&format!("m{i}"), "openai", Some(100.0), 0.5));
        }
        a.set_data(data);
        term.draw(|f| draw(&mut a, f)).unwrap();
        let edge = |term: &ratatui::Terminal<ratatui::backend::TestBackend>, x: u16, y: u16| {
            term.backend().buffer()[(x, y)].symbol().to_string()
        };
        let live = |term: &ratatui::Terminal<ratatui::backend::TestBackend>, x: u16, y: u16| {
            term.backend().buffer()[(x, y)].modifier.contains(BOLD)
        };
        let marks =
            [edge(&term, 0, 4), edge(&term, 100, 4), edge(&term, 0, 5), edge(&term, 100, 5), edge(&term, 100, 7)];
        assert_eq!(marks, ["╰", "╯", " ", "▲", "▼"], "the header's box closes, no line down the rows' sides");
        assert_eq!((live(&term, 100, 5), live(&term, 100, 7)), (false, true), "rows below only");
        let across = (1..100).find(|&x| edge(&term, x, 8) == "▶").expect("a ▶ on the bottom border");
        assert!(live(&term, across, 8), "columns off to the right");
        let back = (a.col, a.hscroll);
        a.col = 0;
        term.draw(|f| draw(&mut a, f)).unwrap();
        assert!((1..across).any(|x| edge(&term, x, 8) == "█"), "the cursor on Model has its mark on the bar");
        // The thumb is as long wherever the view is, with wide columns in it or narrow ones.
        for w in [60, 40] {
            let mut small = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 10)).unwrap();
            let mut lens = std::collections::BTreeSet::new();
            for col in 0..=NOTES {
                a.col = col;
                small.draw(|f| draw(&mut a, f)).unwrap();
                lens.insert((0..w).filter(|&x| ["━", "█"].contains(&edge(&small, x, 8).as_str())).count());
                // On the last column the mark is at the thumb's end.
                let mark = (0..w).find(|&x| edge(&small, x, 8) == "█").expect("the cursor's mark");
                assert!(col < NOTES || edge(&small, mark + 1, 8) != "━", "column {col} at {w}");
            }
            assert_eq!(lens.len(), 1, "{lens:?} at {w}");
        }
        (a.col, a.hscroll) = back;
        term.draw(|f| draw(&mut a, f)).unwrap();
        a.key(KeyCode::Char('G').into());
        term.draw(|f| draw(&mut a, f)).unwrap();
        assert_eq!([edge(&term, 100, 5), edge(&term, 0, 7)], ["▲", " "]);
        assert!(live(&term, 100, 5) && !live(&term, 100, 7), "rows above only");
        // On a marked row the ▲ is the bar's, off the row's fill.
        a.store.marked = a.data.models.iter().map(|m| m.key.clone()).collect();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let top = &term.backend().buffer()[(100, 5)];
        assert_eq!((top.symbol(), top.fg, top.bg), ("▲", Color::Reset, Color::Reset));
        // And its fill is between the borders, as the cursor's: none on the left one either.
        let buf = term.backend().buffer();
        assert_eq!([buf[(0, 6)].bg, buf[(1, 6)].bg, buf[(100, 6)].bg], [Color::Reset, MARK, Color::Reset]);
        a.store.marked.clear();
        // A tall overlay stops above the status bar, which shows its keys.
        a.key(KeyCode::Char('?').into());
        term.draw(|f| draw(&mut a, f)).unwrap();
        let bar: String = (0..100).map(|x| edge(&term, x, 9)).collect();
        assert!(bar.contains("enter change key"), "{bar}");
    }

    #[test]
    fn a_frame_reaches_the_terminal_in_one_write() {
        // Each write as the terminal gets it, a write(2) on `Stdout`.
        struct Writes<'a>(&'a std::cell::RefCell<Vec<usize>>);
        impl std::io::Write for Writes<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.borrow_mut().push(b.len());
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let writes = std::cell::RefCell::new(Vec::new());
        let viewport = ratatui::Viewport::Fixed(Rect::new(0, 0, 200, 50));
        let mut term =
            Terminal::with_options(buffered(Writes(&writes)), ratatui::TerminalOptions { viewport }).unwrap();
        term.draw(|f| draw(&mut app(), f)).unwrap();
        let lens = writes.take();
        assert_eq!(lens.len(), 1, "{lens:?}");
        assert!(lens[0] > 1024, "more than `Stdout` holds: {lens:?}");
    }

    #[test]
    fn a_scroll_bar_says_where_the_view_is() {
        let draw = |cells: u16, at: Scrolled, cur: Option<usize>| {
            let mut buf = Buffer::empty(Rect::new(0, 0, cells, 1));
            hbar(&mut buf, 0, 0..cells, at, cur, at.1);
            buf
        };
        // The cursor's cell is the text's colour: it moves along the thumb, which moves on at its end.
        let mark = |at: Scrolled, cur: usize| {
            // Ten cells of track, after an arrow with a blank cell on each side of it.
            let buf = draw(16, at, Some(cur));
            (1..11).filter(|&x| buf[(x + 2, 0)].modifier.contains(BOLD)).collect::<Vec<_>>()
        };
        assert_eq!([mark((0, 5, 10), 0), mark((0, 5, 10), 4), mark((5, 5, 10), 9)], [[1], [5], [10]]);
        assert_eq!([mark((0, 3, 5), 0), mark((0, 3, 5), 2)], [[1], [6]], "from one end of the thumb to the other");
        assert_eq!(mark((0, 5, 10), 9), [10], "out of view, where it is in the whole");
        // Where the cursor stops at some lines only, a click moves it by stops: from the first
        // of six to the third, the last at or before line 9, and to the last.
        let mut buf = Buffer::empty(Rect::new(0, 0, 1, 5));
        vbar_on(&mut buf, 0, 0, (1, 5, 20), Some(1), &[1, 2, 3, 11, 12, 18]);
        let by: Vec<_> = more_at(&buf).into_iter().map(|(_, y, m)| (y, m)).collect();
        let up = (0, Mouse::Scroll(-1));
        assert_eq!(by, [up, (1, Mouse::Page(0)), (2, Mouse::Page(2)), (3, Mouse::Page(5)), (4, Mouse::Scroll(1))]);
        // Down a border the thumb is as long wherever it is, cursor on it or not: whole cells only.
        for (top, cur) in (0..=80).flat_map(|top| [(top, None), (top, Some(top)), (top, Some(top + 19))]) {
            let mut buf = Buffer::empty(Rect::new(0, 0, 1, 20));
            vbar(&mut buf, 0, 0, (top, 20, 100), cur);
            let thumb: String = (1..19).map(|y| buf[(0, y)].symbol()).collect();
            assert_eq!(thumb.replace('█', "┃").trim(), "┃┃┃┃", "at {top}, cursor {cur:?}: {thumb:?}");
        }
        let bar = |cells: u16, at: Scrolled| {
            let buf = draw(cells, at, None);
            let live =
                (0..cells).filter(|&x| buf[(x, 0)].modifier.contains(BOLD)).map(|x| buf[(x, 0)].symbol().to_string());
            ((0..cells).map(|x| buf[(x, 0)].symbol()).collect::<String>(), live.collect::<String>())
        };
        assert_eq!(bar(16, (0, 5, 5)), (" ".repeat(16), String::new()), "none where everything shows");
        assert_eq!(bar(16, (0, 5, 10)), (" ◀ ━━━━━      ▶ ".into(), "▶".into()), "half shows, from the start");
        assert_eq!(bar(16, (5, 5, 10)), (" ◀      ━━━━━ ▶ ".into(), "◀".into()), "to the end");
        assert_eq!(bar(16, (1, 5, 10)), (" ◀  ━━━━━     ▶ ".into(), "◀▶".into()), "off the start once scrolled");
        assert_eq!(bar(16, (1, 10, 20)), (" ◀  ━━━━━     ▶ ".into(), "◀▶".into()), "by whole cells, no half ends");
        assert_eq!(bar(16, (500, 10, 1000)), (" ◀      ━     ▶ ".into(), "◀▶".into()), "never without a thumb");
        assert_eq!(bar(2, (3, 1, 9)), ("◀▶".into(), "◀▶".into()), "two cells have the arrows");
        assert_eq!(bar(8, (1, 5, 10)).0, "◀ ━━━  ▶", "too short for the blank cells, it goes without");
        assert_eq!(bar(1, (0, 1, 9)), ("▶".into(), "▶".into()), "and one the way there is more");
        assert_eq!(bar(1, (8, 1, 9)), ("◀".into(), "◀".into()));
    }

    #[test]
    fn a_scroll_bar_takes_clicks_and_drags() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.extend((0..40).map(|i| model(&format!("m{i}"), "x", Some(i as f64), 1.0)));
        a.set_data(data);
        let area = Rect::new(0, 0, 80, 16);
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 16)).unwrap();
        let mut show = |a: &mut App| {
            term.draw(|f| draw(a, f)).unwrap();
            a.more = more_at(term.backend().buffer());
        };
        show(&mut a);
        let at = |kind, row| MouseEvent { kind, column: 79, row, modifiers: KeyModifiers::NONE };
        let (down, drag) = (MouseEventKind::Down(MouseButton::Left), MouseEventKind::Drag(MouseButton::Left));
        // The rows are on lines 5 to 13: the arrows on the first and last, the track between.
        let (n, mut press) = (a.rows.len(), None);
        let m = hit(&a, area, at(down, 12));
        a.mouse(dragged(&mut press, at(down, 12), m).expect("a click on the track"));
        assert_eq!(a.table.selected(), Some(n - 1), "the track's last cell is the last row");
        show(&mut a);
        let m = hit(&a, area, at(drag, 9));
        a.mouse(dragged(&mut press, at(drag, 9), m).expect("a drag along it"));
        assert_eq!(a.table.selected(), Some((n - 1) / 2), "and its middle the middle one");
        show(&mut a);
        // A second click on the same cell of the columns' bar stays where the first went.
        let cell = a.more.iter().find(|(.., m)| matches!(m, Mouse::Across(n) if *n > 0)).copied().expect("its track");
        let click = MouseEvent { column: cell.0, row: cell.1, ..at(down, 0) };
        a.mouse(hit(&a, area, click).unwrap());
        let col = a.col;
        show(&mut a);
        a.mouse(hit(&a, area, click).unwrap());
        assert_eq!(a.col, col, "nowhere further");
        // A drag that strays off the bar, or past its end, is still along it.
        let stray = MouseEvent { column: 30, ..at(drag, 15) };
        assert_eq!(along(&a.more, (79, 9, true), stray), at(drag, 12), "held to the track's last cell");
        // A drag that began on a row selects, and one on the bar from there is none.
        let row = MouseEvent { column: 20, ..at(down, 6) };
        dragged(&mut press, row, hit(&a, area, row));
        assert_eq!(dragged(&mut press, at(drag, 12), hit(&a, area, at(drag, 12))), None);
        // What the bar keeps in its cells is off before the terminal has them.
        let mut buf = term.backend().buffer().clone();
        recolor(&mut buf, None, None, None);
        assert!(more_at(&buf).is_empty());
    }

    #[test]
    fn overlays_fit_and_scroll() {
        let area = Rect::new(0, 0, 30, 6);
        let mut buf = Buffer::empty(area);
        let mut scroll = 99;
        overlay(&mut buf, area, "keys", help(&app()).0, &mut scroll, (0, 0, 0..0));
        assert_eq!(buf[(0, 0)].symbol(), "╭");
        assert_eq!(buf[(0, 0)].fg, Color::Reset, "a box's border is in the text's colour, unlike the grey table frame");
        assert_eq!(scroll as usize, help(&app()).0.len() - 4, "scroll is clamped to the content");
        let ends =
            |buf: &Buffer| [1, 4].map(|y| (buf[(29, y)].symbol().to_string(), buf[(29, y)].modifier.contains(BOLD)));
        assert_eq!(ends(&buf), [("▲".into(), true), ("▼".into(), false)], "at the end: lines above only");
        assert_eq!((buf[(29, 2)].symbol(), buf[(29, 3)].symbol()), ("┃", "┃"), "a track of two cells is all thumb");
        scroll = 0;
        overlay(&mut buf, area, "keys", help(&app()).0, &mut scroll, (0, 0, 0..0));
        assert_eq!(ends(&buf), [("▲".into(), false), ("▼".into(), true)], "at the top: lines below only");
        // A grid's heading is no row: the border counts the rows under it, 20 here in a box of 4 lines.
        let grid = |scroll: &mut u16| {
            let mut buf = Buffer::empty(area);
            let lines = (0..22).map(|i| Line::from(format!("{i:<20}"))).collect();
            overlay(&mut buf, area, "f", lines, scroll, (1, 1, 0..0));
            (0..30).map(|x| buf[(x, 5)].symbol()).collect::<String>()
        };
        assert!(grid(&mut 0).contains(" 1-3 of 20 "), "{}", grid(&mut 0));
        assert!(grid(&mut 5).contains(" 5-8 of 20 "), "{}", grid(&mut 5));
        let a = app();
        let text: Vec<String> = detail(&a.data.models[0], &a.store, a.any_available(), (None, None))
            .1
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(text.iter().any(|l| l.starts_with("  developer:  anthropic")), "{text:?}");
        let mut m = a.data.models[0].clone();
        m.country = "USA".into();
        let text: Vec<String> =
            detail(&m, &a.store, a.any_available(), (None, None)).1.iter().map(ToString::to_string).collect();
        assert!(text.iter().any(|l| l == "  country:    USA"), "{text:?}");
        m.scores.insert("FrontierCode".into(), 50.0 / 100.0);
        let lines = detail(&m, &a.store, a.any_available(), (None, None)).1;
        let coding = lines.iter().flat_map(|l| &l.spans).find(|s| s.content == "coding").expect("a coding fit line");
        assert_eq!(coding.style.fg, Some(task_color("coding")), "a task's name is in its colour");
        // A harness left out in Via is grey, the others not.
        let mut store = a.store.clone();
        (m.via, store.via_not) = (vec!["codex".into(), "pi".into()], vec!["codex".into()]);
        let lines = detail(&m, &store, true, (None, None)).1;
        let fg = |h: &str| lines.iter().flat_map(|l| &l.spans).find(|s| s.content == h).map(|s| s.style.fg);
        assert_eq!((fg("codex"), fg("pi")), (Some(Some(MUTED)), Some(None)), "{lines:?}");
        let rows = compare(
            &a.marked_models(),
            (a.any_available(), &|_| None, &a.store),
            (0, (0, 0), None),
            (200, None),
            "",
            |_| false,
            &mut vec![],
        )
        .lines;
        assert!(rows[0].to_string().starts_with("verdict"), "the verdict comes first");
        assert!(rows.iter().any(|l| l.to_string().starts_with("Model")));
    }

    #[test]
    fn a_box_over_a_wide_glyph_shows_its_left_border() {
        // A CJK note behind the box, its last glyph cut by the box's left edge: the terminal is
        // sent the border, not the glyph's right half.
        let area = Rect::new(0, 0, 30, 6);
        let lines = vec![Line::from("q confirms")];
        let r = overlay_rect(area, "quit?", &lines);
        let note = |buf: &mut Buffer| {
            for y in 0..6 {
                buf.set_string(r.x - 1, y, "日本語", Style::new());
            }
        };
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(30, 6)).unwrap();
        term.draw(|f| note(f.buffer_mut())).unwrap();
        term.draw(|f| {
            note(f.buffer_mut());
            overlay(f.buffer_mut(), area, "quit?", lines.clone(), &mut 0, (0, 0, 0..0));
        })
        .unwrap();
        let left: Vec<_> = (r.y..r.bottom()).map(|y| term.backend().buffer()[(r.x, y)].symbol()).collect();
        assert_eq!(left, ["╭", "│", "╰"]);
    }

    #[test]
    fn a_box_nearly_as_wide_as_the_screen_spans_it() {
        // Recommend wraps its text to the screen, which leaves its box a cell or so short of it
        // at many widths: there it spans the screen, so the table's border shows nowhere beside
        // the box's own, as `╮╮` or `││`.
        let mut a = app();
        a.view = View::Recommend;
        for w in 60..=200 {
            let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
            term.draw(|f| draw(&mut a, f)).unwrap();
            let row = text(term.backend().buffer()).into_iter().find(|l| l.contains("╭ recommend ")).unwrap();
            // Its corners, by cell: the row has no wide character.
            let cells: Vec<char> = row.chars().collect();
            let left = row[..row.find("╭ recommend ").unwrap()].chars().count();
            let right = usize::from(w) - 1 - (left..cells.len()).find(|&x| cells[x] == '╮').unwrap();
            assert!((left, right) == (0, 0) || left.min(right) >= 2, "{w} wide: {row}");
        }
    }

    #[test]
    fn wrapped_breaks_between_items_and_keeps_punctuation() {
        let label = vec![Span::raw("  b: ")];
        let items = ["aa", "bb", "cc", "dd"].map(Line::from).to_vec();
        let text: Vec<String> = wrapped(label, items, &Span::raw(", "), 13).iter().map(ToString::to_string).collect();
        assert_eq!(text, ["  b: aa, bb,", "     cc, dd"], "the kept comma stays inside the width");
        let text: Vec<String> = wrapped(vec![], vec![Line::from("a"), Line::from("b")], &Span::raw(" "), 2)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(text, ["a", "b"], "a space at a break is dropped");
    }

    /// An entry of a list has a colour where the table has one for it: a harness, and not a
    /// site, a theme or a source, whose names would give one that says nothing.
    #[test]
    fn a_list_colours_what_the_table_does() {
        let fgs = |label: &str, effect| {
            let lines = choice_lines(&[(label.to_string(), effect)], &List::default(), 80, None, &[], &[], &[]);
            lines[0].spans.iter().map(|s| lines[0].style.patch(s.style).fg).collect::<Vec<_>>()
        };
        assert_eq!(fgs("nord", Effect::Theme("nord")), [Some(Color::Reset)]);
        assert_eq!(fgs("epoch.ai", Effect::Open(String::new())), [Some(Color::Reset)]);
        let pi = fgs("pi --model x", Effect::Launch(vec![]));
        assert_eq!(pi, [Some(dev_color("pi")), Some(MUTED)], "the harness as in Via, its command muted");
        let items = [("pi --model x".to_string(), Effect::Launch(vec!["pi".into()]))];
        let lines = choice_lines(&items, &List::default(), 80, None, &["pi".into()], &[], &[]);
        assert_eq!(lines[0].style.patch(lines[0].spans[0].style).fg, Some(MUTED), "left out in Via, grey");
        // llama.cpp's command starts with the binary the machine has, and `H`'s list grey too.
        let llama = |bin: &str| (format!("{bin} -hf x"), Effect::Launch(vec![bin.into()]));
        let via = ("pi --model x".to_string(), Effect::Via("k".into(), Some("pi".into()), None));
        let items = [llama("llama-server"), llama("llama"), via];
        let out = [crate::data::LLAMA.into(), "pi".into()];
        let lines = choice_lines(&items, &List::default(), 80, None, &out, &[], &[]);
        assert!(lines.iter().all(|l| l.style.patch(l.spans[0].style).fg == Some(MUTED)), "{lines:?}");
        let lines = choice_lines(&items[..1], &List::default(), 80, None, &[], &[], &[]);
        assert_eq!(lines[0].style.patch(lines[0].spans[0].style).fg, Some(dev_color(crate::data::LLAMA)));
        let get = || Effect::Launch(["modelcmp", "get", "x"].map(String::from).to_vec());
        let size = |fits| {
            let items = [("ollama download and run (2.5 GB)".to_string(), get())];
            let lines = choice_lines(&items, &List::default(), 80, fits, &[], &[], &[]);
            lines[0].spans.iter().map(|s| (s.content.to_string(), lines[0].style.patch(s.style).fg)).next_back()
        };
        assert_eq!(size(Some(true)), Some((" (2.5 GB) ".into(), None)), "a download that fits, in the text's colour");
        assert_eq!(size(Some(false)).unwrap().1, Some(MUTED), "one too big stays muted");
    }

    #[test]
    fn searches_show_what_matched() {
        let lit_text = |lines: &[Line]| -> Vec<String> {
            let hit = |s: &&Span| s.style.add_modifier.contains(Modifier::UNDERLINED);
            lines.iter().flat_map(|l| l.spans.iter().filter(hit).map(|s| s.content.to_string())).collect()
        };
        assert_eq!(found("Gruvbox gRUV", "ruv"), [1..4, 9..12]);
        let hits = lit_text(&lit_lines(help(&app()).0, "THEME").0);
        assert!(!hits.is_empty() && hits.iter().all(|h| h.eq_ignore_ascii_case("theme")), "{hits:?}");
        let items = vec![("nord".to_string(), Effect::Theme("nord")), ("gruvbox".into(), Effect::Theme("gruvbox"))];
        let search = |q: &str| List { query: q.into(), typing: true, ..Default::default() };
        let lines = choice_lines(&items, &search("uv"), 80, None, &[], &[], &[]);
        assert_eq!(lit_text(&lines), ["uv"]);
        // Under the cursor too a hit is yellow, as the cursor keeps colours.
        let lines = choice_lines(&items, &List { sel: 1, ..search("gr") }, 80, None, &[], &[], &[]);
        let hit = lines[1].spans.iter().find(|s| s.content == "gr").unwrap();
        assert_eq!(hit.style.fg, Some(MATCH));
        // f's grid marks what it searches, the task's name.
        let a = app();
        let items = vec![("coding".to_string(), Effect::Fav("k".into(), "coding".into()))];
        assert_eq!(lit_text(&fav_lines(&a, &items, &search("od"), 80)), ["od"]);
        // A wide name takes the cells it shows in, so its boxes stay under the heading.
        let wide = vec![
            ("調整".to_string(), Effect::Fav("k".into(), "調整".into())),
            ("debugging".to_string(), Effect::Fav("k".into(), "debugging".into())),
        ];
        let rows = fav_lines(&a, &wide, &List::default(), 80);
        assert_eq!(rows[1].width(), rows[2].width());
        // A row being written shows the text, and a name not taken why, as wide as the grid, the
        // heading here, as the row being written takes none.
        let text = |what: What, text: &str, err: Option<&str>| {
            let edit = Some(Edit { what, text: text.into(), cur: 0, err: err.map(String::from) });
            let lines = fav_lines(&a, &items, &List { edit, ..Default::default() }, 80);
            [lines[1].to_string(), lines.last().unwrap().to_string()]
        };
        let wide = fav_lines(&a, &items, &List::default(), 80)[0].width();
        let task = |other: &str, about| What::Task { was: Some("x".into()), other: other.into(), about };
        assert_eq!(text(task("", false), "y", None)[0], " y a description");
        // How to leave it is in the status bar.
        let mut b = app();
        let edit = Some(Edit { what: task("", false), text: "y".into(), cur: 0, err: None });
        b.input = Input::Choose {
            title: String::new(),
            kind: Kind::Fav,
            items: vec![("coding".into(), Effect::Fav("k".into(), "coding".into()))],
            list: List { edit, ..Default::default() },
        };
        assert_eq!(choose_keys(&b).as_deref(), Some("enter description  tab other field  esc cancel"));
        assert_eq!(
            text(task("x", true), "", Some("no")),
            [" x a description".to_string(), format!("{:<wide$}", " no")]
        );
        let new = Edit {
            what: What::Task { was: None, other: String::new(), about: false },
            text: String::new(),
            cur: 0,
            err: None,
        };
        assert_eq!(edit_prefix(&new), " + ");
        // What is written grows the box, within the screen's room however long it is, and a long
        // name leaves what it is about room to show.
        let widest = |lines: &[Line]| lines.iter().map(Line::width).max().unwrap_or(0);
        let long = Some(Edit { what: task("", true), text: "y".repeat(300), cur: 300, err: None });
        let edited = fav_lines(&a, &items, &List { edit: long, ..Default::default() }, 200);
        assert!((100..=200).contains(&widest(&edited)), "{}", widest(&edited));
        let e = Edit { what: task(&"n".repeat(100), true), text: "bugs".into(), cur: 4, err: None };
        let (line, x) = edit_line(&e, Span::raw(""), Style::new(), 40, 0);
        assert!(line.to_string().ends_with(" bugs") && x < 40, "{line}");
    }

    #[test]
    fn recommend_writes_a_tier_cap_on_its_line() {
        let mut a = app();
        let text = |a: &App| recommend(a, 200, &mut vec![]).0.iter().map(ToString::to_string).collect::<Vec<_>>();
        let has = |a: &App, s: &str| text(a).iter().filter(|l| l.contains(s)).count();
        assert_eq!(
            (has(&a, " low ≤$2 "), has(&a, " mid ≤$5 ")),
            (TASKS.len(), TASKS.len()),
            "each task's, with its cap"
        );
        a.store.tiers.insert("mid".into(), 8.0);
        assert_eq!(has(&a, " mid ≤$8 "), TASKS.len(), "your cap");
        let mut spots = vec![];
        recommend(&a, 200, &mut spots);
        let caps: Vec<_> =
            spots.iter().filter_map(|p| if let Stop::Cap(t, c) = p.at { Some((t, c)) } else { None }).collect();
        assert_eq!(caps[..2], [(0, 1), (0, 2)], "low's and mid's labels take a click");
        (a.view, a.among, a.task_sel) = (View::Recommend, None, 2);
        assert!(hints(&a, 300).contains(&"< price cap"), "on a low or mid line");
        a.task_sel = 4;
        assert!(!hints(&a, 300).contains(&"< price cap"), "not on high's");
        // Fresh, the cap it had is grey, as the first character typed replaces it.
        (a.task_sel, a.input) = (2, Input::Cap { tier: 1, text: "2".into(), cur: 1, fresh: true });
        let lines = recommend(&a, 200, &mut vec![]).0;
        let had = lines.iter().flat_map(|l| &l.spans).find(|s| s.content == "2").expect("the cap it had");
        assert_eq!(had.style.fg, Some(MUTED));
        (a.task_sel, a.rec_col, a.input) =
            (2, NAME_CELL, Input::Cap { tier: 1, text: "35".into(), cur: 1, fresh: false });
        let (lines, _, _, at) = recommend(&a, 200, &mut vec![]);
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        let (l, x) = at.unwrap();
        assert!(text[l].starts_with("  ▌low ≤$35 "), "written in place, in the cursor's bars: {}", text[l]);
        let before: String = text[l].chars().take(x).collect();
        assert!(before.ends_with("low ≤$3"), "the text cursor after what is typed up to it: {before:?}");
        // As wide as the cap it had, so the columns stay put as it is written.
        a.input = Input::None;
        let was: Vec<String> = recommend(&a, 200, &mut vec![]).0.iter().map(ToString::to_string).collect();
        a.input = Input::Cap { tier: 1, text: "2".into(), cur: 1, fresh: false };
        let now: Vec<String> = recommend(&a, 200, &mut vec![]).0.iter().map(ToString::to_string).collect();
        assert_eq!(now[l].find("flash"), was[l].find("flash"), "{} / {}", now[l], was[l]);
        assert_eq!(text.iter().filter(|l| l.contains(" low ≤$2 ")).count(), TASKS.len() - 1, "the others as they are");
        assert!(text.iter().any(|l| l.starts_with("low: the best model up to $2")), "under the list, what it picks");
    }

    #[test]
    fn recommend_panel_is_a_list_per_task() {
        let mut a = app();
        // Unscored, so no tier has a model, at 60 columns too.
        let mut data = std::mem::take(&mut a.data);
        for m in &mut data.models {
            (m.eci, m.arena) = (None, None);
            m.scores.clear();
        }
        a.set_data(data);
        (a.view, a.task_cur) = (View::Recommend, TASKS.iter().position(|t| t.name == "vision").unwrap());
        let lines = recommend(&a, 60, &mut vec![]).0;
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert_eq!(
            text[0], "from: ● mine · ○ all · ○ ✓ selected ",
            "the models it ranks come first, the dot on the ones in use"
        );
        let gap = text.iter().position(String::is_empty).unwrap();
        // Then your preferred harness, P's, a dropdown, its name in its colour as in Via.
        assert_eq!(text[1], "preferred harness: none ▾ ", "P's entry for none by its first word");
        assert!(hints(&a, 400).contains(&"P preferred harness"), "and P says how to change it");
        a.store.harness = "pi".into();
        let mut spots = vec![];
        let pi = recommend(&a, 60, &mut spots).0.swap_remove(1);
        assert_eq!((pi.to_string().as_str(), pi.spans[2].style), ("preferred harness: pi ▾ ", fg(dev_color("pi"))));
        let spot = spots.iter().find(|s| s.at == Stop::Preferred).expect("a click opens it");
        assert_eq!((spot.lines.clone(), spot.x.clone()), (1..2, 18..24), "on the name and its ▾");
        // j from the from line is on it, its ▾ out of grey, and d, enter or space opens P's list.
        let was = (a.among, a.task_cur);
        a.among = Some(MINE);
        a.key(KeyCode::Char('j').into());
        assert_eq!(a.among, Some(PREFERRED));
        let on = recommend(&a, 60, &mut vec![]).0.swap_remove(1);
        assert_eq!((on.spans[1].content.as_ref(), on.spans[3].style.fg), ("▌", None), "{on:?}");
        assert!(["d dropdown", "P preferred harness"].iter().all(|h| hints(&a, 400).contains(h)));
        for k in ['d', '\n', ' '] {
            a.key(if k == '\n' { KeyCode::Enter } else { KeyCode::Char(k) }.into());
            assert!(matches!(a.input, Input::Choose { kind: Kind::Harness, .. }), "{k:?}: {:?}", a.input);
            a.key(KeyCode::Esc.into());
        }
        a.key(KeyCode::Char('j').into());
        assert_eq!((a.among, a.task_cur, a.task_sel), (None, 0, 0), "then the first task's name");
        a.store.harness.clear();
        (a.among, a.task_cur) = (was.0, was.1);
        assert_eq!(gap, 2, "then the tasks: {:?}", &text[..gap]);
        let head = gap + 1;
        assert_eq!(
            text[head].split_whitespace().collect::<Vec<_>>(),
            ["task", "model", "$/1M", "score", "harness"],
            "one header over the columns"
        );
        // Each task's name and when to use it, its tiers under it, a line between tasks and
        // + new task last, the cursor on vision's name alone.
        let col = |l: &str, pat: &str| l.find(pat).map(|b| l[..b].chars().count());
        let names: Vec<&String> =
            text[head + 1..].iter().filter(|l| l.chars().nth(1).is_some_and(|c| c != ' ')).collect();
        let bare: Vec<&str> =
            names.iter().map(|n| n.split_whitespace().next().unwrap().trim_matches(['▌', '▐'])).collect();
        assert_eq!(bare, TASKS.iter().map(|t| t.name).chain(["+"]).collect::<Vec<_>>());
        assert_eq!(names.iter().filter(|n| n.starts_with('▌')).count(), 1, "{names:#?}");
        let at = text.iter().position(|l| l.starts_with("▌vision▐")).unwrap();
        let cursor = &lines[at].spans[1];
        assert_eq!(
            (cursor.content.as_ref(), cursor.style.fg, cursor.style.bg),
            ("vision", Some(TASK[a.task_cur]), Some(CURSOR))
        );
        assert!(text[at].ends_with("diagrams as input ·") && text[at + 1].trim() == "ranked by overall", "{text:#?}");
        assert_eq!(
            col(&text[at + 1], "ranked"),
            col(&text[at], "screenshots"),
            "the rank's words together, under the use"
        );
        assert_eq!(col(&text[at], "screenshots"), col(&text[at + 2], "-"), "what it is about where the models are");
        let tiers: Vec<String> =
            text[at + 2..at + 6].iter().map(|l| l.split(" -").next().unwrap().trim().into()).collect();
        assert_eq!(tiers, ["free", "low ≤$2", "mid ≤$5", "high"], "a line per tier, with its cap");
        assert!(text[at - 1].is_empty(), "a line between tasks");
        let long: Vec<&String> = text.iter().filter(|l| l.chars().count() > 60).collect();
        assert!(long.is_empty(), "wrapped to the width: {long:?}");
        let mut b = app();
        let data = std::mem::take(&mut b.data);
        b.set_data(data);
        (b.view, b.task_sel) = (View::Recommend, 3);
        // On the `from` line it is on a tab alone, the one in use bold, and the filters follow, each with its ×.
        (b.among, b.query) = (Some(1), "o".into());
        let (top, block, ..) = recommend(&b, 200, &mut vec![]);
        let on: Vec<&Span> = top.iter().flat_map(|l| l.spans.iter()).filter(|s| s.style.bg == Some(CURSOR)).collect();
        assert!(on.len() == 3 && on[1].content == "○ all" && block == Some(0..2), "{on:?} {block:?}");
        let mine = top[0].spans.iter().find(|s| s.content == "● mine").unwrap();
        assert!(mine.style == TAB_ON && top[0].to_string().ends_with("  /o ×"), "{}", top[0]);
        let mut spots = vec![];
        let narrow = recommend(&b, 40, &mut spots).0;
        assert_eq!(narrow[1].to_string(), "      /o ×", "it wraps where the tabs fill the line");
        let x = spots.iter().find(|s| s.at == Stop::Unfilter(Filter::Query)).map(|s| (s.lines.clone(), s.x.clone()));
        assert_eq!(x, Some((1..2, 8..11)), "its × a click drops it with");
        // Not the task, which narrows the table's rows to its line and not the tiers.
        b.task = fit::task("agentic");
        let top = recommend(&b, 200, &mut vec![]).0[0].to_string();
        assert!(!top.contains("best for") && top.ends_with("  /o ×"), "{top}");
        b.task = None;
        // On a tier, the cursor is on the cell of its line `h` `l` put it on: the model, the cap.
        (b.among, b.query) = (None, String::new());
        let lit = |b: &App| {
            let all = recommend(b, 200, &mut vec![]).0;
            let on = all.iter().flat_map(|l| l.spans.iter()).filter(|s| s.style.bg == Some(CURSOR));
            on.map(|s| s.content.to_string())
                .collect::<String>()
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(lit(&b), ["▌opus", "▾", "▐"], "its model, with its dropdown's ▾");
        b.rec_col = NAME_CELL;
        assert_eq!(lit(&b), ["▌mid", "≤$5", "▐"], "its cap");
        b.rec_col = MODEL_CELL;
        let mut spots = vec![];
        let all = recommend(&b, 200, &mut spots).0;
        // A click on a model's name or its ▾ opens its dropdown, the line's other cells move the
        // cursor to it. A task's name has one too, on overall, coding and agentic.
        for tier in [true, false] {
            let at = |p: &&Spot| matches!(p.at, Stop::Menu(_, c) if (c > 0) == tier);
            let menu = spots.iter().find(at).expect("a spot on the ▾");
            let line = all[menu.lines.start].to_string();
            assert_eq!(line.chars().nth(menu.x.end - 1), Some('▾'), "{line}");
        }
        let marks: Vec<&Span> = all.iter().flat_map(|l| l.spans.iter()).filter(|s| s.content.ends_with('▾')).collect();
        let muted = marks.iter().filter(|s| s.style.fg == Some(MUTED)).count();
        assert!(marks.len() > 1 && muted == marks.len() - 1, "every ▾, muted off the cursor's line: {marks:?}");
        let clicks = spots.iter().filter(|p| matches!(p.at, Stop::Menu(..) | Stop::Preferred)).count();
        assert_eq!(clicks, marks.len(), "each ▾ clicks, the preferred harness's too");
        let text: Vec<String> = all.iter().map(ToString::to_string).collect();
        let at = text.iter().position(|l| l.starts_with(" overall")).unwrap();
        let picks: Vec<bool> =
            [(2, "flash ▾"), (3, "opus ▾"), (4, "opus ▾")].iter().map(|&(k, m)| text[at + k].contains(m)).collect();
        assert_eq!(picks, [true; 3], "what each tier picks, low, mid and high: {text:#?}");
        assert_eq!(col(&text[at + 2], "$0.10"), col(&text[at + 3], " $5.0"), "prices right-aligned");
        assert!(!text.iter().any(|l| l.starts_with("  mid:")), "a tier is not said again under the list");
        // An entry wider than its room wraps between the name and its price, else between words, and a word
        // wider than it where it ends: nothing is cut.
        let text = |l: &Vec<Span>| l.iter().map(|s| &*s.content).collect::<String>();
        let wrap = |w| {
            wrap_spans(entry(&b, "overall", 2, b.tier_picks(0)[2], false, true), w, &[])
                .iter()
                .map(text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (wrap(17), wrap(12), wrap(9)),
            (
                vec!["opus · $5.0 ·\u{a0}150".to_string()],
                vec!["opus".into(), "$5.0 ·\u{a0}150".into()],
                vec!["opus".into(), "$5.0".into(), "·\u{a0}150".into()]
            ),
            "the dot before the price dropped where the price starts a line"
        );
        assert_eq!(wrap(3), ["opu", "s", "$5.", "0", "·\u{a0}1", "50"], "nothing cut");
        // In a narrow panel a model's name wraps in its column, whole, its ▾ on a line of its own.
        let narrow: Vec<String> = recommend(&b, 40, &mut vec![]).0.iter().map(ToString::to_string).collect();
        let at = narrow.iter().position(|l| l.contains("flash")).unwrap();
        assert!(narrow[at].split_whitespace().any(|w| w == "flash") && narrow[at + 1].trim() == "▾", "{narrow:#?}");
        assert!(!narrow.concat().contains('…'), "{narrow:#?}");
        // Among all, a model out of reach is grey, as its row in the table, one of yours keeps its price's colour.
        let mut data = std::mem::take(&mut b.data);
        data.models[0].available = false;
        b.set_data(data);
        b.all = true;
        b.rebuild();
        let all = recommend(&b, 200, &mut vec![]).0;
        let of = |n: &str| all.iter().flat_map(|l| l.spans.iter()).find(|s| s.content == n).unwrap().style;
        assert!(of("opus").fg == Some(MUTED) && of("flash").fg != Some(MUTED), "{:?} {:?}", of("opus"), of("flash"));
        // A search underlines in the name, and it wraps where it did.
        let long = || vec![Span::raw("Claude Opus 4.5"), Span::raw(" $5")];
        let lit = wrap_spans(long(), 12, &found("Claude Opus 4.5", "claude"));
        assert_eq!(
            lit.iter().map(text).collect::<Vec<_>>(),
            wrap_spans(long(), 12, &[]).iter().map(text).collect::<Vec<_>>()
        );
        assert!(lit[0][0].style.add_modifier.contains(Modifier::UNDERLINED), "{lit:?}");
        // A wide character takes two cells.
        let wide: Vec<String> = wrap_spans(vec![Span::raw("通义千问 Max")], 5, &[]).iter().map(text).collect();
        assert_eq!(wide, ["通义", "千问", "Max"]);
        // A task of your own is the last, in a colour of its own, with what you wrote it is about,
        // each tier with the model you gave it.
        a.store.toggle_favorite("debugging:mid", "opus");
        a.store.toggle_favorite("debugging:high", "opus");
        a.store.set_about("debugging", "finding and fixing a bug");
        (a.view, a.task_cur, a.rec_col) = (View::Recommend, TASKS.len(), NAME_CELL);
        let lines = recommend(&a, 80, &mut vec![]).0;
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        // Its ▾ as a built-in task's, for the benchmarks that can rank it.
        let own = text.iter().position(|l| l.starts_with("▌debugging ▾▐")).unwrap();
        // `l` puts the cursor on what it is about, and leaves the name.
        a.rec_col = MODEL_CELL;
        let about = recommend(&a, 80, &mut vec![]).0[own].to_string();
        assert!(about.starts_with(" debugging ▾ ") && about.ends_with("▌finding and fixing a bug▐"), "{about}");
        a.rec_col = NAME_CELL;
        assert_eq!(
            (lines[own].spans[1].style.fg, text[own + 5].as_str(), text[own + 6].trim()),
            (Some(task_color("debugging")), "", "+ new task"),
            "+ new task after it, a line between"
        );
        assert!(text[own].ends_with("finding and fixing a bug"), "what you wrote is when to use it: {}", text[own]);
        assert_ne!(task_color("debugging"), task_color("docs"), "tasks of your own can differ in colour");
        assert!(
            OWN.iter().all(|c| !TASK.contains(c) && ![STAR, BAD].contains(c)),
            "and none has a built-in task's, nor the gold ★'s, nor the red ✗'s"
        );
        let words = |l: &str| l.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(words(&text[own + 3]), ["mid", "≤$5", "★", "opus", "▾", "$5.0"], "mid's, with no score");
        assert_eq!(words(&text[own + 4]), ["high", "★", "opus", "▾", "$5.0"]);
        // A click on what it is about writes it there.
        let mut spots = vec![];
        recommend(&a, 80, &mut spots);
        let spot = spots.iter().find(|p| p.at == Stop::About(TASKS.len())).expect("a spot on what it is about");
        assert_eq!((spot.lines.start, text[own].chars().nth(spot.x.start)), (own, Some('f')), "{}", text[own]);
        a.mouse(Mouse::Model(Stop::About(TASKS.len())));
        assert!(
            matches!(&a.input, Input::Task(e) if matches!(e.what, What::Task { about: true, .. })),
            "{:?}",
            a.input
        );
        a.input = Input::None;
        // Its name and what it is about are written on its line, the text cursor after what is
        // typed, its tiers keeping their models.
        let what = What::Task { was: Some("debugging".into()), other: "debugging".into(), about: true };
        a.input = Input::Task(Edit { what, text: "bugs".into(), cur: 4, err: None });
        let (lines, _, _, at) = recommend(&a, 80, &mut vec![]);
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        let about_at = text[own + 3].chars().position(|c| c == '★');
        assert_eq!((text[own].as_str(), at), (" debugging    bugs", Some((own, 18))), "where it shows: {about_at:?}");
        assert_eq!(text[own].find("bugs"), about_at, "what it is about where the models are");
        assert!(text[own + 3].contains("opus"), "{}", text[own + 3]);
        assert!(text.iter().any(|l| l.starts_with("enter saves both")), "and under the list what enter does");
        let what = What::Task { was: Some("debugging".into()), other: "bugs".into(), about: false };
        a.input = Input::Task(Edit { what, text: "debug".into(), cur: 5, err: None });
        let text: Vec<String> = recommend(&a, 80, &mut vec![]).0.iter().map(ToString::to_string).collect();
        assert_eq!(
            (text[own].split_whitespace().collect::<Vec<_>>(), text[own].find("bugs")),
            (vec!["debug", "bugs"], about_at)
        );
        // A new task's on `+ new task`.
        let what = What::Task { was: None, other: String::new(), about: false };
        (a.input, a.task_cur) = (Input::Task(Edit { what, text: "quick".into(), cur: 5, err: None }), TASKS.len() + 1);
        let text: Vec<String> = recommend(&a, 80, &mut vec![]).0.iter().map(ToString::to_string).collect();
        assert!(text[own + 6].starts_with(" quick"), "{}", text[own + 6]);
        (a.input, a.task_cur) = (Input::None, TASKS.len());
        // A tier's model is on that tier's line.
        a.store.toggle_favorite("debugging:low", "flash");
        let text: Vec<String> = recommend(&a, 80, &mut vec![]).0.iter().map(ToString::to_string).collect();
        assert_eq!(words(&text[own + 2]), ["low", "≤$2", "★", "flash", "▾", "$0.10"]);
    }

    /// A task of your own ranked by a benchmark reads as a built-in task: `ranked by` after what
    /// it is about, a yellow ▾ on its name, and each tier's pick with its score.
    #[test]
    fn a_task_of_your_own_ranked_by_a_benchmark_shows_its_scores() {
        let mut a = app();
        a.store.set_about("debugging", "finding and fixing a bug");
        a.store.set_task_bench("debugging", Some("ECI"));
        a.rebuild();
        a.view = View::Recommend;
        let lines = recommend(&a, 80, &mut vec![]).0;
        let text: Vec<String> = lines.iter().map(ToString::to_string).collect();
        let own = text.iter().position(|l| l.starts_with(" debugging ▾")).unwrap_or_else(|| panic!("{text:#?}"));
        assert!(text[own].ends_with("finding and fixing a bug · ranked by ECI"), "{}", text[own]);
        let yellow = |s: &Span| s.content.contains('▾') && s.style.fg == Some(Color::Yellow);
        assert!(lines[own].spans.iter().any(yellow), "a benchmark picked: yellow, as a header's");
        assert_eq!(words(&text[own + 2]), ["low", "≤$2", "flash", "▾", "$0.10", "120"], "picked on merit, scored");
        assert_eq!(words(&text[own + 3]), ["mid", "≤$5", "opus", "▾", "$5.0", "150"]);
        // Under a favorite that is not the tier's pick, what it would recommend, as for a built-in task.
        a.store.set_favorite("debugging:mid", "flash");
        a.rebuild();
        (a.task_cur, a.task_sel) = (TASKS.len(), 3);
        let text: Vec<String> = recommend(&a, 80, &mut vec![]).0.iter().map(ToString::to_string).collect();
        assert!(text[own + 3].contains("★ flash"), "{}", text[own + 3]);
        assert!(text.iter().any(|l| l.starts_with("  recommended:") && l.contains("opus")), "{text:#?}");
    }

    #[test]
    fn a_wide_task_name_keeps_its_tiers_in_their_columns() {
        let mut a = app();
        // 13 characters in 26 cells, more than the 20 the names' column takes with its ▾: cut, its
        // ▾s are drawn where a click opens their dropdowns, at the end of a model's name.
        a.store.set_about("コードレビューと修正の作業", "reviewing code");
        a.store.toggle_favorite("コードレビューと修正の作業:high", "opus");
        a.view = View::Recommend;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 60)).unwrap();
        term.draw(|f| draw(&mut a, f)).unwrap();
        let buf = term.backend().buffer();
        let off: Vec<String> = (a.spots.iter())
            .map(|(r, s)| (r.x + r.width - 1, r.y, s))
            .filter(|&(x, y, s)| matches!(s, Stop::Menu(..)) && buf[(x, y)].symbol() != "▾")
            .map(|(x, y, s)| format!("{s:?} ending at {x},{y} is on {:?}", buf[(x, y)].symbol()))
            .collect();
        assert!(off.is_empty(), "{}", off.join("\n"));
        let lines = recommend(&a, 200, &mut vec![]).0;
        assert!(lines.iter().any(|l| l.to_string().contains(" コードレビューと… ▾ ")), "cut where it says so");
    }

    #[test]
    fn a_kept_search_keeps_the_list_keys() {
        let theme = "↓ ↑ preview  / search  space enter saves  esc t close";
        assert_eq!(kept_hint(theme), "↓ ↑ preview  n N match  space enter saves  esc clear");
        let dev = "/ search  v range  space enter toggle  e leave out  esc close";
        assert_eq!(kept_hint(dev), "n N match  v range  space enter toggle  e leave out  esc clear");
    }
}
