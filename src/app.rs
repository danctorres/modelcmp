//! TUI state and key handling. No I/O here: side effects come back to the shell as `Effect`s,
//! so every key is unit-testable.

use crate::data::{Data, Model};
use crate::fit::{TASKS, Task};
use crate::store::{Bound, Store};
use crate::view::{
    self, LEVELS, NO_ACCESS, NO_SELECTED, OUT_OF_REACH, THEMES, TIERS, ctx, hits, in_reach, level_label, money, ranked,
    score, shown_via, signed, task_score, within,
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// A numeric column. The text columns (model name, developer) come first and are not listed here.
pub struct Col {
    name: &'static str,
    /// The column's name on the command line: `--sort`, `--min`, `--max`.
    pub id: &'static str,
    /// What the column means, for the top border and `?`.
    about: &'static str,
    pub lower_better: bool,
    /// Whether one end of its values is the better one: a release date has no best or worst.
    pub ranked: bool,
    pub get: fn(&Model) -> Option<f64>,
    pub show: fn(f64) -> String,
    /// A bound as typed, a maximum when the flag is set; none when it is not a value of the column.
    pub read: fn(&str, bool) -> Option<f64>,
    /// It hangs on the price, so a list price shows in it after a `~` (`on_price`).
    pub price: bool,
}

impl Col {
    pub fn head(&self) -> &'static str {
        self.name
    }

    pub fn about(&self) -> &'static str {
        self.about
    }
}

const fn col(name: &'static str, id: &'static str, about: &'static str, get: fn(&Model) -> Option<f64>) -> Col {
    Col {
        name,
        id,
        about,
        lower_better: false,
        ranked: true,
        get,
        show: |v| score(Some(v)),
        read: |s, _| s.parse().ok().filter(|v: &f64| !v.is_nan()),
        price: false,
    }
}

/// The benchmarks the dropdown of the task column `id` lists, after the entry for the task's
/// score (ECI's own or the task's measure, `Task::bench`), each shown alone when picked. Arena's
/// go where they belong: its chat rating in ECI's, its WebDev rating in Coding's, and the signals
/// its agent score is made of first in Agentic's.
fn benched(id: &str) -> Option<(&'static str, Vec<&'static str>)> {
    let [chat, webdev] = crate::data::ARENA_BOARDS.map(|b| b.0);
    if id == "eci" {
        return Some(("ECI", [crate::fit::OVERALL_BENCHES, &[chat]].concat()));
    }
    let t = crate::fit::task(id)?;
    let benches = match id {
        "coding" => [t.benches, &[webdev]].concat(),
        "agentic" => crate::data::ARENA_MORE.iter().map(|s| s.0).chain(t.benches.iter().copied()).collect(),
        _ => t.benches.to_vec(),
    };
    Some((t.bench?, benches))
}

/// Every benchmark the task columns' dropdowns list, each column's own score first: what a
/// task of your own can be ranked by (`Store::task_bench`).
pub fn all_benches() -> &'static [&'static str] {
    // Asked on every frame, so found once.
    static ALL: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        let of = |c| col_benches(c).map(|(own, more)| std::iter::once(own).chain(more));
        TASK_COLS.into_iter().filter_map(of).flatten().collect()
    });
    &ALL
}

/// The entries of a benchmark list with their counts in a column of their own, as in the
/// dropdown, each with its effect.
fn counted(entries: Vec<(String, usize, Effect)>) -> Vec<(String, Effect)> {
    let w = entries.iter().map(|(l, ..)| l.chars().count()).max().unwrap_or(0);
    let nw = entries.iter().map(|(_, n, _)| n.to_string().len()).max().unwrap_or(0);
    entries.into_iter().map(|(l, n, e)| (format!("{l:<w$}  {n:>nw$}"), e)).collect()
}

/// A benchmark's entry in a task column's dropdown: its name and the source that runs it.
pub fn bench_label(b: &str) -> String {
    format!("{b} · {}", if arena_bench(b) { "Arena" } else { "Epoch AI" })
}

/// Whether `b` is Arena's: its agent score, one of its signals or another of its leaderboards.
fn arena_bench(b: &str) -> bool {
    b == crate::data::ARENA_AGENT || crate::data::ARENA_MORE.iter().any(|s| s.0 == b) || arena_board(b)
}

/// Whether `b` is one of `ARENA_BOARDS`, rated and not in percent.
fn arena_board(b: &str) -> bool {
    crate::data::ARENA_BOARDS.iter().any(|s| s.0 == b)
}

fn positive(x: f64) -> Option<f64> {
    (x > 0.0).then_some(x)
}

/// "2026-09-18" as 20260918 and "2026-09" as 20260900, typed with `-` or `.` and with or without
/// leading zeros; none when it is not a date.
fn ymd(text: &str) -> Option<u32> {
    let mut parts = text.split(['-', '.']);
    let year = parts.next()?.parse::<u32>().ok().filter(|y| *y < 10000)?;
    let mut part = |max| parts.next().map_or(Some(0), |p| p.parse().ok().filter(|n| (1..=max).contains(n)));
    let (month, day) = (part(12)?, part(31)?);
    parts.next().is_none().then_some(year * 10000 + month * 100 + day)
}

/// "2026-09-18" as 2026.0918: sorted by the day, shown by the month (`month`).
fn released(m: &Model) -> Option<f64> {
    ymd(&m.release).map(|d| f64::from(d) / 1e4)
}

/// A bound on Released, typed as the column reads: a maximum runs to the end of the year or
/// the month it names, so `<` `2026-06` keeps June's models.
fn release_bound(text: &str, max: bool) -> Option<f64> {
    let d = ymd(text)?;
    let end = match (d / 100 % 100, d % 100) {
        _ if !max => 0,
        (0, _) => 1231,
        (_, 0) => 31,
        _ => 0,
    };
    Some(f64::from(d + end) / 1e4)
}

/// 2026.0918 as "2026-09", and a bound on the year alone, 2026, as "2026".
fn month(v: f64) -> String {
    let date = (v * 1e4).round() as u32;
    match date / 100 % 100 {
        0 => (date / 10000).to_string(),
        m => format!("{}-{m:02}", date / 10000),
    }
}

/// The release, beside Dev, then prices from the offer you'd pay and context, the ECI and
/// Arena's score, the two overall scores side by side, then the task scores, then the speed.
pub const COLS: [Col; 10] = [
    Col {
        ranked: false,
        show: month,
        read: release_bound,
        ..col("Released", "release", "release date, year and month", released)
    },
    Col {
        lower_better: true,
        price: true,
        show: money,
        ..col("Price", "price", "USD per 1M tokens, blended", |m| m.cost())
    },
    Col {
        lower_better: true,
        price: true,
        show: money,
        ..col("$in", "in", "USD per 1M input tokens, cheapest available provider", |m| Some(m.priced_offer()?.input))
    },
    Col {
        lower_better: true,
        price: true,
        show: money,
        ..col("$cache", "cache", "USD per 1M cached input tokens ($in when the provider has no discount)", |m| {
            m.priced_offer().map(|o| o.cache_read.unwrap_or(o.input))
        })
    },
    Col {
        lower_better: true,
        price: true,
        show: money,
        ..col("$out", "out", "USD per 1M output tokens, cheapest available provider", |m| {
            Some(m.priced_offer()?.output)
        })
    },
    Col {
        show: |v| ctx((v * 1000.0) as u64),
        // Typed in tokens, as an agent does: no window is 10M tokens wide.
        read: |s, _| s.parse().ok().filter(|v: &f64| !v.is_nan()).map(|v| if v >= 10_000.0 { v / 1000.0 } else { v }),
        ..col("Ctx", "ctx", "context window, in tokens", |m| positive(m.context as f64 / 1000.0))
    },
    col("ECI", "eci", "Epoch AI's overall index", |m| task_score(m, "overall")),
    col("Coding", "coding", "FrontierCode, % of coding tasks solved", |m| task_score(m, "coding")),
    col("Agentic", "agentic", "Arena's agent score, %", |m| task_score(m, "agentic")),
    Col { show: |v| format!("{v:.0}"), ..col("Tok/s", "tps", "output tokens per second, median", |m| m.tps) },
];

/// The task the column `COLS[c]` scores, when it scores one: ECI is overall's.
pub fn col_task(c: usize) -> Option<&'static str> {
    match COLS.get(c)?.id {
        "eci" => Some("overall"),
        id => crate::fit::task(id).map(|t| t.name),
    }
}

/// Whether `COLS[i]` hangs on the price: Price, $in, $cache and $out, and Value, which divides by it.
pub fn on_price(i: usize) -> bool {
    COLS[i].price
}

/// How `COLS[i]` shows a value with `bench` picked in its dropdown: a task's score as its line
/// shows it (`view::tenths`), Arena's agent score and signals signed to a tenth, the other
/// scores and Arena's ratings whole.
pub fn show(i: usize, bench: Option<&str>) -> fn(f64) -> String {
    match col_task(i).and_then(crate::fit::task) {
        Some(t) if crate::view::tenths(view::Ranking { task: Some(t), bench }) => signed,
        Some(_) => |v| score(Some(v)),
        None => COLS[i].show,
    }
}

/// A value of `COLS[i]` as its cell shows it, with `bench` picked: after a `~` when it comes from
/// a list price (`Model::listed`).
pub fn shown(i: usize, v: f64, listed: bool, bench: Option<&str>) -> String {
    let s = show(i, bench)(v);
    if listed && on_price(i) { format!("~{s}") } else { s }
}

/// Text columns before the numbers: 0 is the model name, 1 its developer. `VIA` follows them.
pub const TEXT: usize = 2;
/// Column index of the blended price, the frontier's sort.
pub const PRICE: usize = TEXT + 1;
/// The sort the table starts with, and that `c` and leaving a task go back to: Arena's agent
/// score, best first. The cursor starts on that column too, and `list` sorts by it.
pub fn default_sort() -> (usize, bool) {
    (AGENTIC, true)
}
/// `default_sort`, or ECI while Agentic is left out with `|` (`hide`), or names A-Z with both out.
pub fn shown_sort(hide: &BTreeSet<String>) -> (usize, bool) {
    [default_sort(), (ECI, true)].into_iter().find(|&(c, _)| bound_applies(c, hide)).unwrap_or((0, false))
}
/// Column index of ECI.
pub const ECI: usize = TEXT + 6;
/// Column index of Tok/s, what a run measured: speed.
const MEASURED: usize = TEXT + 9;
/// First column of each group: names and release, price and context, scores, measured, your own.
pub const GROUPS: [usize; 5] = [0, PRICE, ECI, MEASURED, VIA];
/// Column index of where you have access.
pub const VIA: usize = TEXT + COLS.len();
/// Column index of your note, the last one.
pub const NOTES: usize = VIA + 1;
pub const NCOLS: usize = NOTES + 1;

/// The columns turned off in `|`, a bit per cursor index: one process-wide setting, like
/// `data::source`.
#[cfg(not(test))]
static OFF: AtomicU32 = AtomicU32::new(0);
#[cfg(test)]
thread_local!(static OFF: AtomicU32 = const { AtomicU32::new(0) });

fn off() -> u32 {
    #[cfg(test)]
    return OFF.with(|o| o.load(Relaxed));
    #[cfg(not(test))]
    OFF.load(Relaxed)
}

fn set_off(mask: u32) {
    #[cfg(test)]
    OFF.with(|o| o.store(mask, Relaxed));
    #[cfg(not(test))]
    OFF.store(mask, Relaxed);
}

/// Whether the column at cursor index `col` is left out: turned off in `|`.
pub fn hidden(col: usize) -> bool {
    off() >> col & 1 == 1
}

/// Whether a bound or a pick on the column at cursor index `col` applies: not while it is
/// hidden with `|`, which keeps it for when it is back.
pub fn bound_applies(col: usize, hide: &BTreeSet<String>) -> bool {
    !hide.contains(col_id(col))
}

/// The column at cursor index `col` as `Store::hide` names it. Model always shows.
fn col_id(col: usize) -> &'static str {
    match col {
        1 => "dev",
        VIA => "via",
        NOTES => "notes",
        _ => numeric(col).map_or("", |c| c.id),
    }
}

/// The first shown column of each of `GROUPS`.
pub fn group_starts() -> Vec<usize> {
    let end = |i: usize| GROUPS.get(i + 1).copied().unwrap_or(NCOLS);
    GROUPS.iter().enumerate().filter_map(|(i, &g)| (g..end(i)).find(|&c| !hidden(c))).collect()
}

/// Cursor index `col` moved `n` shown columns right, or left when negative: a counted move,
/// or the wheel stops at the last / first column, and one from there wraps.
fn step_col(col: usize, n: isize) -> usize {
    nth_hit(col, NCOLS, n, |&c| !hidden(c)).unwrap_or(col)
}

/// The numeric column at cursor index `col`, if it is one.
pub fn numeric(col: usize) -> Option<&'static Col> {
    COLS.get(col.checked_sub(TEXT)?)
}

/// Header of the column at cursor index `col`.
pub fn base_col_name(col: usize) -> &'static str {
    match col {
        0 => "Model",
        1 => "Dev",
        VIA => "Via",
        NOTES => "Notes",
        _ => numeric(col).map_or("", Col::head),
    }
}

/// Whether the header of the column at cursor index `col` opens a dropdown with `d`.
pub fn has_menu(col: usize) -> bool {
    col == 1 || col == PRICE || col == VIA || TASK_COLS.contains(&col)
}

/// Column index of Agentic, Arena's agent score.
const AGENTIC: usize = ECI + 2;

/// ECI, Coding and Agentic: the columns `col_benches` has benchmarks for. Asked of every header
/// on every frame, so not looked up.
const TASK_COLS: [usize; 3] = [ECI, ECI + 1, AGENTIC];

/// The benchmarks the dropdown of the task column at cursor index `col` lists.
fn col_benches(col: usize) -> Option<(&'static str, Vec<&'static str>)> {
    benched(numeric(col)?.id)
}

/// The benchmark `store` has picked for the column at cursor index `col`, when its dropdown
/// lists it.
pub fn stored_bench(store: &Store, col: usize) -> Option<&'static str> {
    let b = store.bench.get(numeric(col)?.id)?;
    col_benches(col)?.1.into_iter().find(|x| x == b)
}

/// Whether `store` picked a benchmark for the column at cursor index `col` that its dropdown no
/// longer lists, as one Epoch dropped: the bounds typed for it go with it (`load_bounds`), and are
/// not put on the column's own value. Not one that is now the column's own benchmark: the
/// column shows it.
pub fn pick_gone(store: &Store, col: usize) -> bool {
    let own = col_benches(col).map(|b| b.0);
    numeric(col).and_then(|c| store.bench.get(c.id)).is_some_and(|b| Some(b.as_str()) != own)
        && stored_bench(store, col).is_none()
}

/// A bound the store keeps, on the column at cursor index `col`, as `App::bounds` has it.
fn loaded(col: usize, b: &Bound) -> (usize, f64, f64) {
    (col, b.min.unwrap_or(f64::NEG_INFINITY), b.max.unwrap_or(f64::INFINITY))
}

/// The benchmark `store` has picked in task `t`'s column, which ranks its line.
pub fn task_bench(store: &Store, t: &Task) -> Option<&'static str> {
    stored_bench(store, TEXT + task_col(t)?)
}

/// The index in `COLS` of task `t`'s column: ECI for overall.
fn task_col(t: &Task) -> Option<usize> {
    (0..COLS.len()).position(|c| col_task(c) == Some(t.name))
}

/// What `COLS[at]` shows for `m` with `store`'s picks: a benchmark picked in its dropdown, else
/// its own value. Bounds go by it.
pub fn col_value(m: &Model, at: usize, store: &Store) -> Option<f64> {
    match stored_bench(store, TEXT + at) {
        Some(b) => m.picked(b),
        None => (COLS[at].get)(m),
    }
}

/// Whether `v`, a value of `COLS[at]`, is within a bound from `lo` to `hi`. A score counts as
/// its cell shows it (`view::line_rounded`), so a model shown at 64 meets a minimum of 64.
pub fn meets(at: usize, bench: Option<&str>, v: f64, lo: f64, hi: f64) -> bool {
    let v = match col_task(at).and_then(crate::fit::task) {
        Some(t) => crate::view::line_rounded(view::Ranking { task: Some(t), bench }, v),
        None => v,
    };
    v >= lo && v <= hi
}

/// What the column at cursor index `col` means.
pub fn base_col_about(col: usize) -> String {
    match col {
        0 => "model name (dimmed if Via is empty)".into(),
        1 => "company that trained the model".into(),
        VIA => "harnesses listing it (↓ can be downloaded, grey if too big for your memory)".into(),
        NOTES => "your own note on the model".into(),
        // The share cached is said, as `%` changes it.
        PRICE => {
            format!("{}, {:.0}% cached, ~ = list price", COLS[PRICE - TEXT].about, crate::data::cached() * 100.0)
        }
        _ => numeric(col).map_or("", Col::about).to_string(),
    }
}

pub const REPO: &str = "https://github.com/danctorres/modelcmp";

/// The keys, in groups, each with what it does, the keys it names between backticks. A row
/// whose key is one letter or sign is that key's action, which enter in `?` moves to another
/// key, and the rest keep theirs.
pub const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "General",
        &[
            ("?", "this list of keys, `enter` on one sets a new key for it, `/` finds one"),
            ("Z", "in `?`, put every key back to its default, asks first"),
            ("esc", "back: close the panel, then drop the highlight, filter, `S` `F` `E`, task"),
            ("q", "quit, asks first"),
            ("K", "all keys of the status bar in a list, `enter` presses one"),
            ("r", "refresh data now (auto at a day's first start, and after 24h)"),
            ("!", "list warnings from the last refresh, or click the ⚠"),
            ("z", "silence those warnings until a new one, again brings them back"),
            ("U", "upgrade modelcmp when a newer version is out, asks first"),
            ("O", "open modelcmp's GitHub page, or click the version's ↗"),
        ],
    ),
    (
        "Move",
        &[
            ("j", "down (or `↓`), a count repeats it, `3j` goes down 3 rows"),
            ("k", "up (or `↑`)"),
            ("h", "column left (or `←`), in recommend along the line"),
            ("l", "column right (or `→`)"),
            ("_", "first column (or `0`)"),
            ("$", "last column"),
            ("w", "next group of columns"),
            ("b", "previous group of columns"),
            ("g", "`gg` goes to the top, `3gg` to row 3"),
            ("G", "bottom"),
            ("(", "half a page up (or `^u`)"),
            (")", "half a page down (or `^d`)"),
            ("]", "next selected model, or the next ticked entry in a list"),
            ("[", "previous selected model, or the previous ticked entry in a list"),
            ("}", "next available model"),
            ("{", "previous available model"),
            ("v", "highlight a range, `space` `e` `C` act on all of it"),
            ("V", "highlight the selected models, then `e` excludes them all"),
        ],
    ),
    (
        "Filter and sort",
        &[
            ("s", "sort by the column, press again to reverse"),
            ("/", "filter the models, or search in a panel or a list"),
            ("n", "next match in a panel or a list, also `↓` while typing"),
            ("N", "previous match in a panel or a list, also `↑` while typing"),
            (">", "minimum for the column, e.g. `>` 60 `enter`"),
            ("<", "maximum for the column, or a tier's price cap in recommend"),
            ("d", "dropdown on a ▾: a header, or a tier or task in recommend, `space` `enter` toggle"),
            ("B", "find a benchmark of any task column and show it in its column"),
            ("|", "columns to show, `space` `enter` toggle"),
            ("a", "all models, including ones you have no access to"),
            ("m", "mine only"),
            ("tab", "next tab, `shift+tab` back"),
            ("%", "switch Price between no input cached and the share modelcmp started with"),
            ("c", "clear filters, bounds, dropdowns, task and `S` `F` `E`, selected models stay"),
        ],
    ),
    (
        "Selected ✓, favorite ★, excluded ✗",
        &[
            ("✓", "selected: your shortlist, kept until you deselect it"),
            ("★", "favorite: your choice for a task's tier, always in its recommendation"),
            ("✗", "excluded: you have it but cannot use it, and recommendations skip it"),
            ("space", "select the model, `C` compares the selected"),
            ("f", "favorite the model for a task's tier, or for a task you add"),
            ("T", "edit a task you added in `R` or `f`: its name and its description"),
            ("R: D", "delete a task you added, asks first"),
            ("e", "exclude the model"),
            ("u", "deselect every model"),
            ("D", "unfavorite every model, asks first"),
            ("X", "unexclude every model, asks first"),
            ("S", "selected only"),
            ("F", "favorites only"),
            ("E", "excluded or hidden only"),
        ],
    ),
    (
        "Model under the cursor",
        &[
            ("i", "write a note on the model, agents read it"),
            ("y", "copy the model name"),
            ("Y", "copy the model id"),
            ("o", "open the model's page on a site, or several"),
            ("x", "open a harness on the model in a new terminal"),
            ("H", "choose this model's own harness, for `x`, `Y`, --cmd and agents"),
            ("P", "choose your preferred harness, for the models with none of their own"),
        ],
    ),
    (
        "Panels",
        &[
            ("enter", "details: every benchmark, price per provider"),
            ("C", "compare the selected models"),
            ("R", "recommend: the model for each task at each price tier"),
            ("t", "theme"),
        ],
    ),
    (
        "Input and mouse",
        &[
            ("typing", "`^a` `^e` `^←` `^→` move, `^w` `^u` `^k` delete"),
            ("mouse", "click highlights, double click opens, right click selects"),
        ],
    ),
];

/// `HELP`'s rows, the stops of `?`'s cursor.
pub fn help_rows() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    HELP.iter().flat_map(|g| g.1.iter())
}

/// Whether `c` can be a key of an action: a letter or a sign. Space, enter, esc, tab, the
/// arrows and the digits keep theirs, and with them `0`, as `_` is its own.
pub fn bindable_char(c: char) -> bool {
    c.is_ascii_graphic() && !c.is_ascii_digit()
}

/// The key of a row of `HELP` you can move to another: one letter or sign (`bindable_char`).
pub fn bindable(keys: &str) -> Option<char> {
    let mut c = keys.chars();
    c.next().filter(|&k| c.next().is_none() && bindable_char(k))
}

/// The default keys of the actions you can move, in `HELP`'s order.
pub fn actions() -> impl Iterator<Item = char> {
    help_rows().filter_map(|r| bindable(r.0))
}

/// What the action of the default key `d` does, as `?` says it.
fn action(d: char) -> &'static str {
    help_rows().find(|r| bindable(r.0) == Some(d)).map_or("", |r| r.1)
}

/// `keys`, the keys of a hint or of `?`, as `bound` has them (`Store::keys`): each word that is
/// a key, `s`, `gg`, `3gg` or `f:`, and not `^u`, `enter` or `↓`.
/// ponytail: a key named in a status message (`c clears`) is still its default, run those
/// through this too if a bound key there misleads.
pub fn bound_keys(keys: &str, bound: &BTreeMap<char, char>) -> String {
    if bound.is_empty() {
        return keys.to_string();
    }
    let word = |w: &str| {
        let key = w.trim_start_matches(|c: char| c.is_ascii_digit()).trim_end_matches(':');
        match key.chars().next() {
            Some(c) if key.chars().all(|k| k == c) && w != "0" => {
                w.replace(c, &bound.get(&c).copied().unwrap_or(c).to_string())
            }
            _ => w.to_string(),
        }
    };
    keys.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

/// The Via dropdown's entries that are no harness, after the harnesses: the models your machine
/// runs through ollama or llama.cpp, and the ones `x` can download.
pub const DOWNLOAD: &str = "↓ downloadable";

/// The first entry of `H`'s list when no harness the model is on fits: what a model runs on then (`command`).
const ANY_HARNESS: &str = "any harness (its developer's default)";
/// The first entry of `P`'s list: no preferred harness, so a model runs on its developer's own first, the rest on the first that has them.
pub const NO_PREFERENCE: &str = "none (each model on its developer's default harness)";

/// The tabs above the table, each with its name, its key and its hint in the status bar while
/// it is cut off: mine, all, the selected, favorite and excluded only, then the panels,
/// recommend and compare, and the theme list. The help is no tab: `? help` is in the status bar.
pub const TABS: [(&str, char, &str); 8] = [
    ("mine", 'm', "m mine"),
    ("all", 'a', "a all"),
    ("✓ selected", 'S', "S selected only"),
    ("★ favorites", 'F', "F favorites only"),
    ("✗ excluded", 'E', "E excluded only"),
    ("recommend", 'R', "R recommend"),
    ("compare", 'C', "C compare"),
    ("theme", 't', "t theme"),
];
/// Where each tab is in `TABS`; the panels' are from recommend's on.
pub const MINE: usize = 0;
const ALL: usize = 1;
pub const MARKED: usize = 2;
pub const FAV: usize = 3;
pub const EXCLUDED: usize = 4;
pub const RECOMMEND: usize = 5;
const COMPARE: usize = 6;
const THEME: usize = 7;
/// `App::among` on recommend's preferred harness line, under its `from` line, past every tab.
pub const PREFERRED: usize = usize::MAX;
/// The columns of recommend's cursor along a line (`App::rec_col`): a task's name or a tier's
/// cap, what a task of your own is about or a tier's model, and the harness the tier starts it on.
pub const NAME_CELL: usize = 0;
pub const MODEL_CELL: usize = 1;
pub const HARNESS_CELL: usize = 2;

/// What hides a model from the table (`App::failing`): the entries picked in the dropdown of
/// column 1 (Dev), `PRICE` or `VIA`, or the bound at that index of `App::bounds`.
enum Fail {
    Pick(usize),
    Bound(usize),
}

/// Where esc leaves details for: the table, or the overlay they were opened from at its scroll.
#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Back {
    Table,
    Compare(u16),
}

#[derive(PartialEq, Debug)]
pub enum View {
    Table,
    /// Details, and where esc goes back to.
    Detail(Back),
    Compare,
    Help,
    Recommend,
    /// What the last refresh warned of, one issue a line.
    Issues,
}

#[derive(PartialEq, Debug)]
pub enum Input {
    None,
    /// Typing `App::query`; `cur` is the cursor's byte offset in it, `was` the query esc
    /// goes back to.
    Search {
        cur: usize,
        was: String,
    },
    /// `key`: the model the note is for, as the rows can move under it. Written in its Notes
    /// cell in the table and on its `note:` line in details, else in the status bar. `back`: the
    /// column and the sideways scroll enter and esc go back to, as `i` moves to Notes.
    Note {
        key: String,
        text: String,
        cur: usize,
        back: (usize, usize),
    },
    /// Typing a minimum (`>`) or maximum (`<`) for column `col`.
    Bound {
        col: usize,
        min: bool,
        text: String,
        cur: usize,
    },
    /// Typing the price cap of tier `tier`, `low` or `mid`, on its line in recommend. `fresh`
    /// until a key changes it: the cap it had, which the first character typed replaces.
    Cap {
        tier: usize,
        text: String,
        cur: usize,
        fresh: bool,
    },
    /// Naming a task of your own on recommend's `+ new task` row, then what it is about.
    Task(Edit),
    /// The dropdown under the Dev or $ header: each entry and how many models it would show,
    /// "all" first.
    Menu {
        col: usize,
        items: Vec<(String, usize)>,
        list: List,
    },
    /// `q` asks before quitting.
    Quit,
    /// `U` asks before upgrading.
    Upgrade,
    /// `D` asks before unfavoriting every model.
    Unfavorite,
    /// `X` asks before unexcluding every model.
    Unexclude,
    /// `D` on a task of your own in recommend asks before deleting it.
    DeleteTask(String),
    /// `Z` in `?` asks before putting every key back.
    Reset,
    /// Enter on a key in `?` waits for its new key, pressed on its row; `wrong` once one that
    /// cannot be was.
    Bind {
        key: char,
        wrong: bool,
    },
    /// A choice of what to do, `list.sel` under the cursor: `x` on a model several harnesses
    /// have launches one, `o` opens one of the model's pages. Each item is its label and effect.
    Choose {
        title: String,
        kind: Kind,
        items: Vec<(String, Effect)>,
        list: List,
    },
}

/// What enter in a task's name comes to (`App::named`).
enum Named {
    /// On to what the task is about.
    Next,
    /// A new task with nothing written: none.
    Nothing,
    /// A new task named as the one there is, which is gone to.
    Taken(String),
    /// A name that cannot be, and why.
    Wrong(String),
}

/// What a choice list chooses: the key that opened it.
#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Kind {
    /// `f`: the tasks a model is the favorite for, a row each with a box per tier; space or
    /// enter ticks the box under the cursor and the grid stays open.
    Fav,
    /// `o`: the site to open the model on.
    Open,
    /// `x`: the harness to open on the model, then the folder to open it in, written on its entry.
    Launch,
    /// `H`: the harness the model runs on; picking one goes back to where it was opened.
    Via,
    /// The same, opened on the model just picked with `d` or ticked in `f`'s grid, which esc skips.
    PickedVia,
    /// `t`: the theme, previewed under the cursor.
    Theme,
    /// `P`: your preferred harness.
    Harness,
    /// `|`: the columns the table shows; space or enter ticks one and the list stays open.
    Cols,
    /// `d` on a tier in recommend: the model it picks, your favorite there or the recommended one.
    Pick,
    /// `B`: every benchmark of the task columns shown, picked in its column.
    Bench,
    /// `K`: every key the status bar has, in a list, picked to press it where `K` was.
    Keys,
}

/// The cursor and the search of an open list, a dropdown or a choice list.
#[derive(PartialEq, Debug, Default)]
pub struct List {
    /// The cursor, among the entries matching `query`.
    pub sel: usize,
    /// The first entry in view, kept by the draw (`tui::list_top`) as the table keeps its own.
    pub top: usize,
    /// Filter on the entries, typed after `/`.
    pub query: String,
    /// The cursor's byte offset in `query`.
    pub cur: usize,
    /// Typing into `query`, after `/`.
    pub typing: bool,
    /// The search `/` started from, which esc while typing puts back.
    pub was: String,
    /// The cursor when `/` started, which esc while typing goes back to.
    pub from: usize,
    /// The entry under the cursor being written in place, in `f`'s grid.
    pub edit: Option<Edit>,
    /// The box under the cursor along a row of `f`'s grid: its tier's, in `view::TIERS` order.
    pub col: usize,
    /// Entry where `v` started a range in the Dev or Via dropdown or `o`'s list; it runs to the cursor.
    pub visual: Option<usize>,
}

/// An entry of a list written where it is, the list staying open: in `f`'s grid a task of your
/// own being named, renamed or described, in `x`'s list the folder to open the harness in.
#[derive(PartialEq, Debug)]
pub struct Edit {
    pub what: What,
    pub text: String,
    /// The cursor's byte offset in `text`.
    pub cur: usize,
    /// Why enter did not take the text, said under the list.
    pub err: Option<String>,
}

/// What an `Edit` writes.
#[derive(PartialEq, Debug)]
pub enum What {
    /// A task's name and what it is about, written together: of the task of your own `was`
    /// (`T`), or of a new one (`+ new task`). `text` is the field the cursor is in, what it is
    /// about when `about`, and `other` the other field's.
    Task { was: Option<String>, other: String, about: bool },
    /// The folder to open this command in, on a harness of `x`'s list, the folders tab could
    /// not choose between, and the one of them tab is on, which the text ends with.
    Dir(Vec<String>, Vec<String>, Option<usize>),
}

impl Edit {
    /// Starting from `text`, the cursor at its end.
    fn new(what: What, text: String) -> Self {
        Edit { what, cur: text.len(), text, err: None }
    }

    /// `T` on the task of your own `task`: its name and what it is about, as they are, the
    /// cursor at the end of what it is about when `about`, which is what changes most, else of
    /// its name.
    pub fn task(task: String, store: &Store, about: bool) -> Self {
        let said = store.about(&task).unwrap_or("").to_string();
        let was = Some(task.clone());
        match about {
            true => Edit::new(What::Task { was, other: task, about }, said),
            false => Edit::new(What::Task { was, other: said, about }, task),
        }
    }

    /// `+ new task`: both fields empty.
    fn new_task() -> Self {
        Edit::new(What::Task { was: None, other: String::new(), about: false }, String::new())
    }

    /// A task's name and what it is about, whichever field the cursor is in.
    pub fn fields(&self) -> Option<(&str, &str)> {
        let What::Task { other, about, .. } = &self.what else { return None };
        Some(if *about { (other, &self.text) } else { (&self.text, other) })
    }

    /// Tab: the cursor to the other field of a task, at its end.
    fn switch(&mut self) {
        if let What::Task { other, about, .. } = &mut self.what {
            std::mem::swap(&mut self.text, other);
            *about = !*about;
            (self.cur, self.err) = (self.text.len(), None);
        }
    }

    /// Why enter did not take a task, the cursor in the field it is about.
    fn fail(&mut self, about: bool, err: String) {
        if matches!(self.what, What::Task { about: on, .. } if on != about) {
            self.switch();
        }
        self.err = Some(err);
    }

    /// A key typed into a task's name, or what it is about: `:` sets a tier apart, so no name
    /// has one.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers) {
        self.err = None;
        let about = matches!(self.what, What::Task { about: true, .. });
        edit(&mut self.text, &mut self.cur, code, mods, |c| about || c != ':');
    }
}

impl List {
    fn at(sel: usize) -> Self {
        List { sel, ..Default::default() }
    }

    /// Entries of the range `v` started.
    pub fn range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let a = self.visual?;
        Some(a.min(self.sel)..=a.max(self.sel))
    }

    /// Whether its keys move and pick: nothing is being typed, a search or an entry.
    fn idle(&self) -> bool {
        !self.typing && self.edit.is_none()
    }

    /// The entry enter picks: the cursor's, and none while a search matches nothing, as the
    /// cursor is then on no match. `names` and `any` as for `key`.
    fn picked(&self, names: &[&str], any: bool) -> Option<usize> {
        (self.sel < names.len() && !self.no_match(names.iter().copied(), any)).then_some(self.sel)
    }

    /// Whether a search is typed that no entry matches, among `names` as for `key`.
    pub fn no_match<'a>(&self, names: impl IntoIterator<Item = &'a str>, any: bool) -> bool {
        !self.query.is_empty() && list_hits(names, &self.query, any).is_empty()
    }

    /// Write `edit` on entry `at`: a search is dropped, its keys being typed in the entry.
    fn write(&mut self, at: usize, edit: Edit) {
        *self = List { sel: at, top: self.top, col: self.col, edit: Some(edit), ..Default::default() };
    }

    /// The cursor to the `n`th next match of the search among `names`, as `n` does in a panel,
    /// the `n`th previous for a negative `n`. `names` and `any` as for `key`.
    fn hit(&mut self, names: &[&str], any: bool, n: isize) {
        let hits = list_hits(names.iter().copied(), &self.query, any);
        if let Some(r) = nth_hit(self.sel, names.len(), n, |i| hits.contains(i)) {
            self.sel = r;
        }
    }

    /// The keys a list takes whatever it lists, as a panel does: `/` starts a search, which
    /// underlines what matches and puts the cursor on the first, ↓ ↑ on the next / previous.
    /// Enter keeps it, esc goes back to the search and the cursor before it, and the rest is
    /// typed. A search kept, esc clears it. `names` are the entries'; with `any` the first is
    /// never a match, as a dropdown's "all". False when the key is none of these.
    fn key(&mut self, code: KeyCode, mods: KeyModifiers, names: &[&str], any: bool) -> bool {
        let hits = |q: &str| list_hits(names.iter().copied(), q, any);
        match code {
            // With nothing typed yet a move as ever, as in a panel.
            KeyCode::Down | KeyCode::Up if self.typing => {
                let n = if code == KeyCode::Down { 1 } else { -1 };
                if self.query.is_empty() { self.sel = step(self.sel, n, names.len()) } else { self.hit(names, any, n) }
            }
            KeyCode::Enter if self.typing => (self.typing, self.cur) = (false, 0),
            KeyCode::Esc if self.typing => {
                (self.typing, self.cur, self.sel) = (false, 0, self.from);
                self.query = std::mem::take(&mut self.was);
            }
            _ if self.typing => {
                let was = self.query.clone();
                // The first match; a move within the text keeps the cursor.
                if edit(&mut self.query, &mut self.cur, code, mods, |_| true)
                    && self.query != was
                    && let Some(&first) = hits(&self.query).first()
                {
                    self.sel = first;
                }
            }
            KeyCode::Esc if !self.query.is_empty() => self.query.clear(),
            // A new search, as `/` again in the table. It would change the entries under a range,
            // so it ends it.
            KeyCode::Char('/') => {
                self.was = std::mem::take(&mut self.query);
                (self.typing, self.cur, self.from, self.visual) = (true, 0, self.sel, None);
            }
            _ => return false,
        }
        true
    }
}

impl Input {
    /// A choice list with the cursor on `sel` and nothing searched yet.
    fn choose(title: impl Into<String>, kind: Kind, items: Vec<(String, Effect)>, sel: usize) -> Self {
        Self::Choose { title: title.into(), kind, items, list: List::at(sel) }
    }
}

/// Where a panel was when `/` started its search: its match, scroll and recommend's cursor.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct SearchFrom {
    hit: isize,
    scroll: u16,
    among: Option<usize>,
    task_cur: usize,
    task_sel: usize,
    rec_col: usize,
    help_sel: usize,
}

/// The names of a list's entries, as `List::key` takes them.
fn names<T>(items: &[(String, T)]) -> Vec<&str> {
    items.iter().map(|e| e.0.as_str()).collect()
}

/// The entries of a list whose name has `query`, any case, past a dropdown's "all" with `any`:
/// where a search moves the cursor, every entry staying.
pub fn list_hits<'a>(names: impl IntoIterator<Item = &'a str>, query: &str, any: bool) -> Vec<usize> {
    let hit = |(i, n): &(usize, &str)| !(any && *i == 0) && !found(n, query).is_empty();
    names.into_iter().enumerate().filter(hit).map(|(i, _)| i).collect()
}

/// The char ranges where `q` occurs in `s`, any case: what a search of a panel or a list
/// matched, the one test of it everywhere, what is underlined as what the cursor goes to.
pub fn found(s: &str, q: &str) -> Vec<std::ops::Range<usize>> {
    if q.is_empty() {
        return vec![];
    }
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let (s, q): (Vec<char>, Vec<char>) = (s.chars().map(low).collect(), q.chars().map(low).collect());
    (0..(s.len() + 1).saturating_sub(q.len())).filter(|&i| s[i..i + q.len()] == q[..]).map(|i| i..i + q.len()).collect()
}

/// The last entry of `f`'s grid: it asks the name of a task of your own.
pub const NEW_TASK: &str = "+ new task";

/// The boxes along a row of `f`'s grid: one per tier.
pub const BOXES: usize = crate::view::TIERS.len();

/// The favorite slot of box `col` on the row of `task`.
pub fn box_slot(task: &str, col: usize) -> String {
    crate::store::slot(task, crate::view::TIERS[col.min(BOXES - 1)].0)
}

/// A slot's task and the box it has on that task's row, the first for a task alone.
pub fn slot_box(slot: &str) -> (&str, usize) {
    let (task, tier) = slot.split_once(':').map_or((slot, None), |(t, x)| (t, Some(x)));
    (task, tier.and_then(|x| crate::view::TIERS.iter().position(|t| t.0 == x)).unwrap_or(0))
}

/// The `n`th index after `cur` that `hit` holds for among `len`, before it for a negative `n`:
/// as `step` does, a move stops at the last such one, and one that starts there wraps around to
/// the first. None when that leaves the cursor where it is.
fn nth_hit(cur: usize, len: usize, n: isize, hit: impl Fn(&usize) -> bool) -> Option<usize> {
    let count = n.unsigned_abs();
    let to = if n > 0 {
        (cur + 1..len).filter(&hit).take(count).last().or_else(|| (0..len).find(&hit))
    } else {
        (0..cur.min(len)).rev().filter(&hit).take(count).last().or_else(|| (0..len).rev().find(&hit))
    };
    to.filter(|&r| r != cur)
}

/// The `n`th match on, `at` being the first one a move reaches: round again past either end as
/// often as it takes, so a count costs one move.
fn round(at: usize, n: isize, len: usize) -> usize {
    (at as isize + n - n.signum()).rem_euclid(len as isize) as usize
}

/// Index `i` moved by `n` in a list of `len`: a move stops at an end, and one that starts
/// there wraps around to the other end.
fn step(i: usize, n: isize, len: usize) -> usize {
    let last = len.saturating_sub(1);
    match i.checked_add_signed(n) {
        _ if n > 0 && i >= last => 0,
        _ if n < 0 && i == 0 => last,
        Some(j) => j.min(last),
        None => 0,
    }
}

/// Readline-style editing of a prompt with the cursor at byte `cur`: ← → ^b ^f move by a
/// character, alt-b alt-f ^← ^→ by a word, home end ^a ^e to the ends; backspace, delete and ^d
/// drop a character, ^w, alt-backspace and alt-d a word, ^u and ^k the line before / after the
/// cursor. `accept` says which characters are typed. True when the key was one of these.
pub fn edit(
    text: &mut String,
    cur: &mut usize,
    code: KeyCode,
    mods: KeyModifiers,
    accept: impl Fn(char) -> bool,
) -> bool {
    edit_by(text, cur, code, mods, accept, char::is_whitespace)
}

/// `edit` with words ending where `sep` says, not at a blank alone: a path's at `/`.
fn edit_by(
    text: &mut String,
    cur: &mut usize,
    code: KeyCode,
    mods: KeyModifiers,
    accept: impl Fn(char) -> bool,
    sep: impl Fn(char) -> bool + Copy,
) -> bool {
    let (ctrl, alt) = (mods.contains(KeyModifiers::CONTROL), mods.contains(KeyModifiers::ALT));
    let prev = text[..*cur].chars().next_back().map_or(0, |c| *cur - c.len_utf8());
    let next = text[*cur..].chars().next().map_or(*cur, |c| *cur + c.len_utf8());
    // Start of the word before the cursor, and end of the word after it.
    let word_start = {
        let end = text[..*cur].trim_end_matches(sep).len();
        text[..end].char_indices().rfind(|(_, c)| sep(*c)).map_or(0, |(i, c)| i + c.len_utf8())
    };
    let word_end = {
        let rest = &text[*cur..];
        let start = rest.len() - rest.trim_start_matches(sep).len();
        *cur + start + rest[start..].find(sep).unwrap_or(rest.len() - start)
    };
    let to = match code {
        KeyCode::Left if ctrl || alt => word_start,
        KeyCode::Right if ctrl || alt => word_end,
        KeyCode::Left => prev,
        KeyCode::Right => next,
        KeyCode::Home => 0,
        KeyCode::End => text.len(),
        KeyCode::Char(c) if ctrl || alt => {
            // Where the cursor goes, and what is cut.
            let (to, cut) = match (c, ctrl) {
                ('b', true) => (prev, None),
                ('f', true) => (next, None),
                ('a', true) => (0, None),
                ('e', true) => (text.len(), None),
                ('b', false) => (word_start, None),
                ('f', false) => (word_end, None),
                ('u', true) => (0, Some(0..*cur)),
                ('k', true) => (*cur, Some(*cur..text.len())),
                ('w', true) => (word_start, Some(word_start..*cur)),
                ('d', false) => (*cur, Some(*cur..word_end)),
                ('d', true) => (*cur, Some(*cur..next)),
                _ => return false,
            };
            if let Some(range) = cut {
                text.replace_range(range, "");
            }
            to
        }
        KeyCode::Backspace if alt => {
            text.replace_range(word_start..*cur, "");
            word_start
        }
        KeyCode::Backspace => {
            text.replace_range(prev..*cur, "");
            prev
        }
        KeyCode::Delete => {
            text.replace_range(*cur..next, "");
            *cur
        }
        KeyCode::Char(c) if accept(c) => {
            text.insert(*cur, c);
            *cur + c.len_utf8()
        }
        _ => return false,
    };
    *cur = to;
    true
}

/// What the shell must do after a key.
#[derive(PartialEq, Debug)]
pub enum Effect {
    Quit,
    /// Leave the TUI, upgrade modelcmp to the newer release and start that one.
    Upgrade,
    Save,
    Open(String),
    /// Several pages, a tab each: the range `v` highlighted in `o`'s list.
    OpenAll(Vec<String>),
    Copy(String),
    Refresh,
    /// Run this command in a new terminal window.
    Launch(Vec<String>),
    /// Run it in this folder, the one written on the harness picked with `x`.
    LaunchIn(String, Vec<String>),
    /// Ask Hugging Face the size of the download of the model `key`, whose repo there is the
    /// second; `App::sized` takes the answer.
    Size(String, String),
    /// A row of `f`'s grid: the model and a task, built in or your own, whose boxes favorite the
    /// model for the task or one tier of it; applied by `App` itself.
    Fav(String, String),
    /// Run the model on this harness, or on none in particular; the items of `H`'s list,
    /// applied by `App` itself. With the slot of `f`'s grid it was opened from, which a pick or
    /// esc goes back to.
    Via(String, Option<String>, Option<String>),
    /// Ask the name of a new task of your own for the model; the last of the `f` chooser's
    /// items, applied by `App` itself.
    NewTask(String),
    /// A `view::THEMES` name; the `t` chooser's items, applied by `App` itself.
    Theme(&'static str),
    /// Your preferred harness, or none; the `P` chooser's items, applied by `App` itself.
    Harness(Option<&'static str>),
    /// The column at this cursor index; the `|` chooser's items, applied by `App` itself.
    Col(usize),
    /// The benchmark of the task column at cursor index `.0`, or none for its task's score; the
    /// `B` chooser's items, applied by `App` itself.
    Bench(usize, Option<&'static str>),
    /// The benchmark that ranks the task of your own, or none for the models you give it alone;
    /// the items of `d` on its name in recommend, applied by `App` itself.
    TaskBench(String, Option<&'static str>),
    /// The slot's favorite, or none for the model recommended there; the `d` list's items,
    /// applied by `App` itself.
    Pick(String, Option<String>),
    /// A key of the status bar, pressed where `K` was, none for a hint of several keys. The
    /// items of `K`'s list, applied by `App` itself.
    Press(Option<KeyCode>),
    /// `K`: list the status bar's keys, which the shell knows (`tui::open_keys`, `App::list_keys`).
    Keys,
}

/// A mouse action, already mapped to the table by the shell.
#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Mouse {
    /// Wheel: rows to move, negative is up.
    Scroll(isize),
    /// Click on row `n` of the table (an index into `rows`), on its number: highlight it. On a task's name in
    /// `f`'s grid: the cursor to its row, ticking nothing.
    Row(usize),
    /// A press on a cell of row `.0`: the cursor goes to the row and to column `.1`, as a press
    /// on a header takes it to the column.
    At(usize, usize),
    /// Click on box `col` of row `n` of `f`'s grid: tick it, as space there does.
    Tick(usize, usize),
    /// Double click on the cell of row `n` in the column at cursor index `col`: the name or the
    /// developer opens the details, a number its page in the browser.
    Cell(usize, usize),
    /// Right click on row `n`: mark it, as space does, without moving; a selection becomes marks.
    Mark(usize),
    /// A click on row `n`'s checkbox: toggle its mark, as space does.
    Box(usize),
    /// A click on row `n`'s ☆: pick the tasks it is the favorite for, as `f` does.
    Star(usize),
    /// A click on row `n`'s ✗ box: exclude it or take the exclusion off, that row alone. On entry
    /// `n` of the open dropdown's: leave it out or take it back, as `e` does.
    Exclude(usize),
    /// Double click on harness `j` of row `n`'s Via: open it on the model, as `x` and picking it does.
    Harness(usize, usize),
    /// Ctrl click on row `n`: toggle it in the selection on its own, keeping the rest.
    Pick(usize),
    /// Shift click or left drag to row `n`: extend the selection to it as a visual range.
    Extend(usize),
    /// Horizontal wheel: columns to move the cursor, negative is left.
    Cols(isize),
    /// Click on a scroll bar's `▲` `▼`, rows to move, a page each way, as `PgUp` `PgDn`, or on its
    /// track, as many as take the cursor there. Under a prompt it is a click, which leaves it,
    /// where the wheel is still.
    Page(isize),
    /// Click on a `◀` `▶` in compare or recommend: compare's columns to move, a screen of them
    /// each way, or one of recommend's models. Or on the track of a columns' bar, the table's
    /// too: as many columns as take the cursor there.
    Across(isize),
    /// Click on the table's `◀` `▶`: the `hscroll` and cursor column to page to, as `layout` worked
    /// them out.
    ToCol(usize, usize),
    /// Click on the # header: the first row, as `gg` goes.
    Top,
    /// Click on tab `i`: mine or all alone, and ✓ ★ ✗ on or off, as `S` `F` `E`.
    Tab(usize),
    /// Click on a column header.
    Header(usize),
    /// Click on a header's ▾: open its dropdown.
    Menu(usize),
    /// Click on entry `n` of the open dropdown or choice list.
    Item(usize),
    /// Click outside the open dropdown or choice list: close it. In compare and recommend, a
    /// click on no model, which only clears the status as any click does.
    Outside,
    /// Click outside the open panel (keys, details, compare, recommend): close it, as `esc` does.
    Close,
    /// Click on a status bar hint: press its key.
    Key(KeyCode),
    /// Click on a stop in compare or recommend: move the cursor to it.
    Model(Stop),
    /// Double click on it: do what `enter` does, open the model's details in compare, and in
    /// recommend a tier's dropdown or rank the table by the task.
    Open(Stop),
    /// Right click on it: move the cursor to it and do what `space` does where it does anything.
    MarkModel(Stop),
    /// Click on a filter's × on the line after the tab that is on: drop that filter alone. With
    /// the column clicked, which tells the second press of a double click there from a click on
    /// another ×, whatever × the line has moved under it.
    Unfilter(Filter, u16),
}

/// A filter the line after the tab that is on says, which a click on its × drops.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Filter {
    /// The `/` search.
    Query,
    /// The task picked in recommend.
    Task,
    /// A pick or what is left out in a dropdown.
    Pick(crate::view::Pick),
    /// Entry `.1` of a pick or what is left out in a dropdown, a list of more than one.
    Entry(crate::view::Pick, usize),
    /// The bound on column `.0`, its minimum or its maximum: one of each a column has.
    Bound(usize, bool),
}

/// Where the sideways cursor of compare or recommend can be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stop {
    /// Model `i` in compare.
    Compare(usize),
    /// The label of column `i` in compare: a click sorts by it.
    CompareCol(usize),
    /// Stop `i` of task `t` in recommend: 0 its name and the rest of its row, else its tier `i - 1`.
    Recommend(usize, usize),
    /// Tab `i` on recommend's `from` line.
    Among(usize),
    /// Your preferred harness under it, or its ▾: a click opens its dropdown.
    Preferred,
    /// The label of tier `i` on task `t`'s line in recommend, `low` or `mid`: a click writes its
    /// price cap there.
    Cap(usize, usize),
    /// The ▾ on stop `i` of task `t` in recommend, as `Recommend`: a click opens its dropdown.
    Menu(usize, usize),
    /// The ▾ after the harness in tier box `i` of task `t` in recommend: a click opens `H`'s list.
    Harness(usize, usize),
    /// What task `t` of your own is about, on its line in recommend: a click writes it there.
    About(usize),
    /// Row `i` of `HELP` in `?`.
    Help(usize),
    /// A filter's × on recommend's `from` line: a click drops the filter, as on the table's.
    Unfilter(Filter),
}

/// `provider/model` as opencode takes it, else pi, else omp, when one has the model (`launch_cmd`):
/// the offer you'd pay may be one only another harness reaches. With neither, that offer's, or
/// the bare tag `ollama run` takes, or the repo or file `llama-cli` does.
pub fn model_id(m: &Model, listed: &BTreeMap<String, Vec<String>>) -> String {
    let harness = ["opencode", "pi", "omp"].iter().find_map(|h| launch_cmd(m, h, listed)?.pop());
    let own = |o: &crate::data::Offer| if o.local { o.id.clone() } else { format!("{}/{}", o.provider, o.id) };
    harness.unwrap_or_else(|| m.price().map_or_else(|| m.key.clone(), own))
}

/// The command that starts `harness` on `m`, if the harness has it: opencode, pi and omp take
/// `provider/model` as they listed it (`listed`, pi's `openai-codex/...` for models.dev's `openai/...`),
/// the others (claude, codex, gemini, copilot) the bare model id. ollama runs its tag, llama-cli the
/// repo it downloaded or the file you did.
pub fn launch_cmd(m: &Model, harness: &str, listed: &BTreeMap<String, Vec<String>>) -> Option<Vec<String>> {
    let o = m.offer_via(harness)?;
    if o.local && harness == o.provider {
        let file = o.id.ends_with(".gguf");
        let how = if harness == crate::data::OLLAMA {
            "run"
        } else if file {
            "-m"
        } else {
            "-hf"
        };
        // Asked only for llama.cpp: it is a search of `PATH` (`tools`).
        let bin = (harness == crate::data::LLAMA).then(crate::data::llama_cmd).flatten();
        let bin = bin.map_or_else(|| vec![harness.into()], |c| c.iter().map(|s| s.to_string()).collect());
        return Some([bin, vec![how.into(), o.id.clone()]].concat());
    }
    let id = if matches!(harness, "opencode" | "pi" | "omp") {
        let id = format!("{}/{}", o.provider, o.id);
        let own = listed.get(harness).and_then(|ids| ids.iter().find(|i| crate::data::canonical(harness, i) == id));
        own.cloned().unwrap_or(id)
    } else {
        o.id.clone()
    };
    Some(vec![harness.into(), "--model".into(), id])
}

/// The harness you run `m` on (`H`), while it can start the model (`launch_cmd`).
pub fn runs_on<'a>(store: &'a Store, m: &Model) -> Option<&'a str> {
    store.runs_on(&m.key).filter(|h| m.offer_via(h).is_some())
}

/// The command `x` and `--cmd` start on `m`, among `only` when it names any: the harness you run
/// it on (`H`), else your preferred one, but not ollama or llama.cpp for a model another harness
/// runs in full, then as `command` goes on.
pub fn harness_cmd(
    store: &Store,
    m: &Model,
    only: &[String],
    listed: &BTreeMap<String, Vec<String>>,
) -> Option<Vec<String>> {
    start_cmd(store, m, runs_on(store, m), only, listed)
}

/// `harness_cmd` with `own` the harness the model runs on: with none, what `H`'s `any harness` starts.
fn start_cmd(
    store: &Store,
    m: &Model,
    own: Option<&str>,
    only: &[String],
    listed: &BTreeMap<String, Vec<String>>,
) -> Option<Vec<String>> {
    let default = Some(store.harness.as_str()).filter(|h| !h.is_empty() && (!crate::data::runs_here(h) || m.local()));
    let not = if only.is_empty() { store.via_not.as_slice() } else { &[] };
    command(m, &[own, default], only, not, crate::data::orchestrator(), listed)
}

/// The id `Y` and `--id` give: the one the harness `harness_cmd` starts takes, else `model_id`.
pub fn harness_id(store: &Store, m: &Model, only: &[String], listed: &BTreeMap<String, Vec<String>>) -> String {
    harness_cmd(store, m, only, listed).and_then(|mut c| c.pop()).unwrap_or_else(|| model_id(m, listed))
}

/// The command that starts a harness on `m`: the first of `first` to have the model (the
/// model's harness, then your preferred one), else its developer's own, else `ours` (the harness
/// running modelcmp), else the first that does, in Via's order and among `only` when it names
/// any. Those three skip the harnesses in `not` (left out in Via) while another has the model.
pub fn command(
    m: &Model,
    first: &[Option<&str>],
    only: &[String],
    not: &[String],
    ours: Option<&'static str>,
    listed: &BTreeMap<String, Vec<String>>,
) -> Option<Vec<String>> {
    let asked = |h: &&str| only.is_empty() || only.iter().any(|x| x.eq_ignore_ascii_case(h));
    let has = |h: &str| launch_cmd(m, h, listed);
    // Then its developer's own harness, claude for a Claude model, then the one running modelcmp,
    // before one of anyone's models.
    let rest = |skip: bool| {
        let kept = |h: &&str| !skip || !not.iter().any(|x| x == h);
        crate::data::first_party().chain(ours).chain(crate::data::vias()).filter(asked).filter(kept).find_map(has)
    };
    first
        .iter()
        .flatten()
        .filter(|h| asked(h))
        .find_map(|h| has(h))
        .or_else(|| rest(true))
        .or_else(|| (!not.is_empty()).then(|| rest(false)).flatten())
}

/// The ways to get a model no runner on this machine has yet, each as its label and the
/// `modelcmp get` that does it in a new terminal: one per runner installed here that lacks the
/// model, then one per runner that can be installed, when no runner here has the model. None for a model with no repo on Hugging Face.
/// `size` is the download's, ` (4.7 GB)`, once known.
fn get_items(m: &Model, size: &str, tools: &Tools) -> Vec<(String, Effect)> {
    // Linux says `… (deleted)` of a binary replaced under a running TUI: the new one is at the path.
    let exe = std::env::current_exe().map_or_else(|_| "modelcmp".into(), |p| p.to_string_lossy().into_owned());
    let exe = exe.trim_end_matches(" (deleted)").to_string();
    let item = |(h, how): (&str, &str)| {
        let cmd = [&exe, "get", &m.key, "--via", h, "--pause"].map(String::from).to_vec();
        (format!("{h} {how}{size}"), Effect::Launch(cmd))
    };
    getters(m, tools).map(item).collect()
}

/// The runners `get_items` gets the model by, each with how it is said.
fn getters<'a>(m: &'a Model, (have, install): &'a Tools) -> impl Iterator<Item = (&'static str, &'static str)> + 'a {
    let lacking = have.iter().filter(|h| !m.via.iter().any(|v| v == *h));
    let got = lacking.map(|h| (*h, "download and run"));
    // Not for one a runner here has: nothing is installed for a model that already runs.
    let new = install.iter().filter(|_| !m.here()).map(|h| (*h, "install, download and run"));
    // Looked for once, not for each runner, as the frame asks it of every row.
    let repo = m.hf_repo().is_some();
    got.chain(new).filter(move |_| repo)
}

/// The runners installed here, ollama then llama.cpp, and the ones that are not and can be
/// installed.
pub type Tools = (Vec<&'static str>, Vec<&'static str>);

/// `Tools` as this machine has them now: a search of `PATH`, slow where it holds Windows's
/// folders under WSL, so made at start and by a refresh's thread, not for each model.
pub fn tools() -> Tools {
    use crate::data::{LLAMA, OLLAMA, has, install_cmd};
    let have: Vec<_> = [OLLAMA, LLAMA].into_iter().filter(|h| has(h)).collect();
    let install = [LLAMA, OLLAMA].into_iter().filter(|h| !have.contains(h) && install_cmd(h).is_some()).collect();
    (have, install)
}

/// What Hugging Face said of a model's download, which `x` offers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Download {
    /// Asked, and no answer yet.
    Awaited,
    /// No answer came: `x` asks again.
    NoAnswer,
    /// There is no GGUF copy to download: `x` offers none. Kept from one run to the next, for a
    /// week (`data::load_gone`) or until a refresh you ask for.
    Gone,
    /// Its size in bytes, which `x` says: kept from one run to the next.
    Size(u64),
}

/// Said of a model with no GGUF copy on Hugging Face.
fn no_copy(name: &str) -> String {
    format!("Hugging Face has no GGUF copy of {name} to download")
}

/// The key of the model a `modelcmp get` of `get_items` downloads.
pub fn got(e: &Effect) -> Option<&str> {
    match e {
        Effect::Launch(c) if c.len() > 2 && c[1] == "get" => Some(&c[2]),
        _ => None,
    }
}

/// A task's line as (index into `Data::models`, score), and the models on it only for being
/// favorites (`view::line`).
type Front = (Vec<(usize, f64)>, Vec<usize>);

pub struct App {
    pub data: Data,
    /// `vals[i][c]` is `COLS[c]` of `data.models[i]`, computed once per data load: a price is a
    /// search through the offers, too slow to repeat for every model on every key.
    pub vals: Vec<[Option<f64>; COLS.len()]>,
    /// The benchmark each task's column shows, picked in its dropdown; none for the task's
    /// score. `fill_col` puts the benchmark's scores in `vals`.
    bench: [Option<&'static str>; COLS.len()],
    /// `Model::listed` of each model, cached as `vals`.
    pub listed: Vec<bool>,
    /// Widest shown value of each column over every model, so the layout holds when filtering.
    pub widths: [usize; COLS.len()],
    /// Best and worst value of each column among `rows`; none when they all agree, or it is not ranked.
    pub ext: [Option<(f64, f64)>; COLS.len()],
    pub store: Store,
    pub all: bool,
    /// Whether the user has access to any model, set with the data: with none, every model is in reach.
    any_available: bool,
    /// Key of the model details show, held apart from the rows, which may drop it meanwhile.
    detail: String,
    /// Column under the cursor: 0 is the name, 1 the developer, then `COLS`.
    pub col: usize,
    pub sort_col: usize,
    pub descending: bool,
    /// (column, min, max) filters set with `>` and `<`.
    pub bounds: Vec<(usize, f64, f64)>,
    /// Whether `keep_bounds` changed the store's bounds or benchmark picks since `take_bounds_changed`.
    bounds_changed: bool,
    /// What is known of each model's download, by key (`Download`).
    downloads: std::collections::HashMap<String, Download>,
    /// The models you have access to, name by key, as `mine_news` last told them: the shell's to
    /// load, and to keep while `mine_changed`.
    pub mine: std::collections::HashMap<String, String>,
    pub mine_changed: bool,
    tools: Tools,
    /// The folder modelcmp runs in, where `x` offers to open a harness; the shell's to fill.
    pub dir: String,
    /// Task whose price frontier the table shows, picked in the recommend overlay.
    pub task: Option<&'static Task>,
    /// Cursor in the recommend overlay: the task, and among its lines 0 for its name, else the
    /// tier `task_sel - 1` of `TIERS`.
    pub task_cur: usize,
    pub task_sel: usize,
    /// The column `h` `l` put recommend's cursor in along its line, kept as it moves to a line
    /// without that cell, which has the cursor on its nearest (`rec_cell`).
    pub rec_col: usize,
    /// The cursor on recommend's `from` line instead, the models it ranks: on the tab `among`,
    /// one of mine, all, selected and favorites. `PREFERRED` is the line under it, your
    /// preferred harness, whose dropdown is `P`'s list.
    pub among: Option<usize>,
    pub query: String,
    /// The query matched nothing as typed, so it is matched allowing a typo per word.
    pub typos: bool,
    /// Indices into `data.models`, in display order.
    pub rows: Vec<usize>,
    /// Per task, the built-in ones and then your own with a benchmark, by name. Set by `rebuild`,
    /// as each is a pass over every model and recommend draws them all.
    fronts: Vec<(String, Front)>,
    /// Per task of `fronts`, the best model your machine runs, on `all` one it can download too
    /// (`view::local_best`), as (index into `data.models`, score). Set by `rebuild`, which a
    /// size that comes on `all` runs again (`sized`).
    locals: Vec<Option<(usize, f64)>>,
    pub table: TableState,
    /// How many marks are of models the data has: the ones `S`, `C` and `u` act on, as a
    /// refresh or a source switch can drop a selected model while its mark stays. Set by
    /// `rebuild`, so a frame does not scan every model for it.
    pub marked_shown: usize,
    /// How many of them are out of reach whatever `a`, which mine shows too: its tab's `+N`.
    pub marked_out: usize,
    /// Whether `F` and `E` have a model to show, set by `rebuild` as the marks' count is: one
    /// the data no longer has is none, one out of reach still is.
    fav_shown: bool,
    excluded_shown: bool,
    /// The one of `S` `F` `E` that is on, as its tab in `TABS`: its models only.
    pub only: Option<usize>,
    /// Row where `v` started a visual range; the range runs to the cursor.
    pub visual: Option<usize>,
    /// Rows picked one by one with ctrl click; selected along with the visual range.
    pub picked: Vec<usize>,
    pub view: View,
    pub input: Input,
    /// A task being written that an agent renamed or deleted meanwhile, ended on the reload
    /// before a key: that key was typed for it, and is no command.
    ended: bool,
    /// Scroll offset of the detail, compare and help views. The renderer clamps it.
    pub scroll: u16,
    /// The row of `HELP` under the cursor in `?`.
    pub help_sel: usize,
    /// The model under the cursor in the compare view, a row, moved with `j k`.
    pub compare_sel: usize,
    /// The column under the cursor in the compare view, moved with `h l`.
    pub compare_col: usize,
    /// The label of the column compare is sorted by, and whether highest first, as `descending`.
    /// None keeps the order the models were selected in.
    pub compare_sort: Option<(String, bool)>,
    /// First column the compare view shows, set by the renderer so the cursor's stays in view.
    pub compare_x: usize,
    /// How many columns the compare view shows, a screen for a click on `◀` `▶`.
    pub compare_shown: usize,
    /// Where the renderer drew each model of the compare or recommend overlay, and the click on it.
    pub spots: Vec<(ratatui::layout::Rect, Stop)>,
    /// Where the last draw put each `◀` `▶` `▲` `▼`, and the scroll a click on it does.
    pub more: Vec<(u16, u16, Mouse)>,
    /// What `K` listed the keys over, which picking a key or esc goes back to.
    keys_from: Input,
    /// Where the status bar has the key that confirms the question asked, as last drawn: where
    /// the hint that asked it was, so a second click there confirms.
    pub asked_at: Option<u16>,
    /// The box of the open panel as last drawn, for a click outside it to close it.
    pub panel: Option<ratatui::layout::Rect>,
    /// The columns of the frame's `⚠ issues` as last drawn, which a click opens.
    pub issues_at: Option<std::ops::Range<u16>>,
    /// Where the last frame drew the text being written in its place, so the status bar does not
    /// and a click there leaves it be: a note in its cell or on its line, the table's search or
    /// a bound on the line after the tab that is on.
    pub written_at: Option<ratatui::layout::Rect>,
    /// The cells the last frame drew each filter in on the line after the tab that is on or a
    /// line under it, its × and the space either side of it the last three.
    pub unfilter_at: Vec<(ratatui::layout::Rect, Filter)>,
    /// The lines the last frame gave the filters under the line after the tab that is on, which
    /// push the table's header and rows down.
    pub filter_lines: u16,
    /// Search of the open panel, compare, help, details or recommend, typed with `/` in any.
    pub overlay_query: String,
    /// The search of the panel details were opened from and the match it was on, for esc to
    /// bring back.
    back_query: (String, isize),
    /// What help was opened over, its scroll, search and match, for closing help to go back to.
    help_back: Option<(View, u16, String, isize)>,
    /// What the issues were opened over, as `help_back` is for help.
    issues_back: Option<(View, u16, String, isize)>,
    /// Which match of a panel's search `n` `N` are on, and whether the renderer has yet to
    /// scroll to it, as it alone knows which lines match. Recommend moves its own cursor.
    pub hit: (isize, bool),
    /// Where a panel was when `/` started its search, its match, scroll and recommend's
    /// cursor, for esc to go back to.
    search_from: SearchFrom,
    /// Rows visible in the body, set by the renderer; drives page movement.
    pub page: u16,
    /// First of the columns right of Model shown, 0 being Dev, when they do not all fit; the renderer keeps
    /// the selected one in view.
    pub hscroll: usize,
    pub count: usize,
    /// The count before a first `g`, waiting for the second one of `gg`.
    g_pending: Option<usize>,
    pub status: String,
    /// The status is an error, shown in red.
    pub failed: bool,
    /// The status says why a key or a click did nothing (`refuse`): red, but no error to keep.
    refused: bool,
    pub refreshing: bool,
    /// How far the refresh under way is (`data::progress`), for the frame.
    pub progress: String,
    /// The last refresh failed; stays in the frame until one succeeds.
    pub refresh_failed: bool,
    /// The share `%` turns back on: `--cache`, or an agent's when that was 0.
    pub cache_on: f64,
    /// The `%` hint while no input is cached, naming `cache_on`.
    pub cache_hint: &'static str,
    /// What `q` asked to quit from, which any key but a second `q` goes back to: an open list.
    asked_from: Input,
    /// The terminal's background colour, when it told at start (`tui::terminal_bg`): with the
    /// terminal's own colours, what a marked row's faint fill is mixed from.
    pub term_bg: Option<u32>,
    /// And its 16 colours (OSC 4): what a pill's faded fill behind a box is mixed from.
    pub term_ansi: Option<[u32; 16]>,
}

impl App {
    pub fn new(data: Data, store: Store) -> Self {
        let mut app = App {
            data: Data::default(),
            vals: vec![],
            bench: [None; COLS.len()],
            listed: vec![],
            widths: [0; COLS.len()],
            ext: [None; COLS.len()],
            store,
            all: false,
            any_available: false,
            detail: String::new(),
            col: default_sort().0,
            sort_col: default_sort().0,
            descending: default_sort().1,
            bounds: vec![],
            bounds_changed: false,
            downloads: Default::default(),
            mine: Default::default(),
            mine_changed: false,
            tools: tools(),
            dir: String::new(),
            task: None,
            task_cur: 0,
            task_sel: 0,
            rec_col: MODEL_CELL,
            among: None,
            query: String::new(),
            typos: false,
            rows: vec![],
            fronts: vec![],
            locals: vec![],
            table: TableState::default().with_selected(0),
            marked_shown: 0,
            marked_out: 0,
            fav_shown: false,
            excluded_shown: false,
            only: None,
            visual: None,
            picked: vec![],
            view: View::Table,
            input: Input::None,
            ended: false,
            scroll: 0,
            help_sel: 0,
            compare_sel: 0,
            compare_col: 0,
            compare_sort: None,
            compare_x: 0,
            compare_shown: 0,
            spots: vec![],
            more: vec![],
            panel: None,
            issues_at: None,
            written_at: None,
            unfilter_at: vec![],
            filter_lines: 0,
            overlay_query: String::new(),
            back_query: (String::new(), 0),
            help_back: None,
            issues_back: None,
            hit: (0, false),
            search_from: SearchFrom::default(),
            page: 20,
            hscroll: 0,
            count: 0,
            g_pending: None,
            status: String::new(),
            failed: false,
            refused: false,
            refreshing: false,
            progress: String::new(),
            refresh_failed: false,
            cache_on: 0.0,
            cache_hint: "",
            asked_from: Input::None,
            keys_from: Input::None,
            asked_at: None,
            term_bg: None,
            term_ansi: None,
        };
        let start = crate::data::cached();
        app.cache_on = if start > 0.0 { start } else { crate::data::AGENT_CACHED };
        // ponytail: leaked once per App, which the TUI makes once; hints are &'static str.
        app.cache_hint = Box::leak(format!("% {:.0}% cached", app.cache_on * 100.0).into_boxed_str());
        app.load_bounds();
        app.set_cols();
        app.set_data(data);
        app
    }

    /// Replace the data and recompute everything derived from it.
    pub fn set_data(&mut self, mut data: Data) {
        // The price is the one paid on the harnesses Via keeps, as `--via` has it.
        data.models.iter_mut().for_each(|m| view::reach_kept(m, &self.store));
        self.listed = data.models.iter().map(Model::listed).collect();
        self.any_available = data.any_available();
        // The rows index the old data: point them at the same models in the new, so `rebuild`
        // keeps the cursor and the highlight on them; a model gone points nowhere. Data taken out
        // to change in place (`reprice`) comes back in its order.
        if !self.data.models.is_empty() {
            let at: std::collections::HashMap<&str, usize> =
                data.models.iter().enumerate().map(|(i, m)| (m.key.as_str(), i)).collect();
            let old = &self.data.models;
            for r in &mut self.rows {
                *r = old.get(*r).and_then(|m| at.get(m.key.as_str())).copied().unwrap_or(usize::MAX);
            }
        }
        self.data = data;
        self.off_hidden();
        self.fill();
        // A refresh that could not ask for the newest release leaves nothing to upgrade to.
        if self.input == Input::Upgrade && self.data.update().is_none() {
            self.input = Input::None;
        }
        self.compare_sel = self.compare_sel.min(self.marked_models().len().saturating_sub(1));
        self.rebuild();
    }

    /// The column values and their widths, from the data and the benchmarks picked.
    fn fill(&mut self) {
        self.vals = vec![[None; COLS.len()]; self.data.models.len()];
        (0..COLS.len()).for_each(|c| self.fill_col(c));
    }

    /// `fill` for `COLS[c]` alone: a pick changes one column, and the prices are slow to search.
    fn fill_col(&mut self, c: usize) {
        let pick = self.bench[c];
        for (v, m) in self.vals.iter_mut().zip(&self.data.models) {
            v[c] = match pick {
                Some(b) => m.picked(b),
                None => (COLS[c].get)(m),
            };
        }
        let shown = self.vals.iter().zip(&self.listed).filter_map(|(v, &l)| Some(shown(c, v[c]?, l, pick)));
        self.widths[c] = shown.map(|s| s.chars().count()).max().unwrap_or(0);
    }

    /// Entry `i` of a task column's dropdown is what the column shows, the first or the picked
    /// one again the task's score. Bounds on it go, typed for what it showed; not when the
    /// entry is what it shows already.
    fn pick_bench(&mut self, col: usize, i: usize) {
        let Some((c, (_, benches))) = col.checked_sub(TEXT).zip(col_benches(col)) else { return };
        self.bounds_changed |= self.store.bench.remove(COLS[c].id).is_some();
        let pick = i.checked_sub(1).and_then(|i| benches.get(i).copied()).filter(|b| self.bench[c] != Some(b));
        if pick == self.bench[c] {
            return;
        }
        self.bench[c] = pick;
        self.bounds.retain(|b| b.0 != col);
        self.fill_col(c);
    }

    /// Every task column back to its task's score, and the bounds typed for a picked benchmark
    /// gone. Without `refill` the values wait for the `set_data` that follows.
    fn drop_benches(&mut self, refill: bool) {
        self.bounds_changed |= !self.store.bench.is_empty();
        self.store.bench.clear();
        for c in 0..COLS.len() {
            if self.bench[c].take().is_some() {
                self.bounds.retain(|b| b.0 != c + TEXT);
                if refill {
                    self.fill_col(c);
                }
            }
        }
    }

    /// The benchmark picked for the task column at cursor index `col`, shown in place of its score.
    pub fn col_bench(&self, col: usize) -> Option<&'static str> {
        *self.bench.get(col.checked_sub(TEXT)?)?
    }

    /// The benchmark picked in the column of task `t`, which ranks its line.
    pub fn task_bench(&self, t: &Task) -> Option<&'static str> {
        self.col_bench(TEXT + task_col(t)?)
    }

    /// What the sort, the bounds and the top border call the column at cursor index `col`: a
    /// picked benchmark, else its header, `base_col_name`.
    pub fn col_name(&self, col: usize) -> &'static str {
        self.col_bench(col).unwrap_or_else(|| base_col_name(col))
    }

    /// What a bound on the column at cursor index `col` is on, as the status bar and the errors
    /// say it: `size` on Via, whose bound is the download's size, else `col_name`.
    pub fn bound_name(&self, col: usize) -> &'static str {
        if col == VIA { "size" } else { self.col_name(col) }
    }

    /// What the column at cursor index `col` means.
    pub fn col_about(&self, col: usize) -> String {
        match self.col_bench(col) {
            Some(b) if arena_board(b) => {
                format!("{} rating from people's votes, higher is better, measured by arena.ai", b.to_lowercase())
            }
            Some(b) if arena_bench(b) => {
                "net improvement on this signal alone in real agent sessions, %, measured by arena.ai".into()
            }
            Some(_) => "Epoch AI, score on this benchmark alone, 0-100".into(),
            None => base_col_about(col),
        }
    }

    /// Recompute everything that depends on `data::cached()`: the column values.
    pub fn reprice(&mut self) {
        let data = std::mem::take(&mut self.data);
        self.set_data(data);
    }

    /// Value of the column at cursor index `col` for `data.models[i]`.
    fn val(&self, i: usize, col: usize) -> Option<f64> {
        *self.vals[i].get(col.checked_sub(TEXT)?)?
    }

    fn selected(&self) -> usize {
        self.table.selected().unwrap_or(0).min(self.rows.len().saturating_sub(1))
    }

    fn select(&mut self, i: usize) {
        self.table.select(Some(i.min(self.rows.len().saturating_sub(1))));
    }

    /// Moves the cursor to the `n`th row below it whose model `hit` holds for, up for a negative
    /// `n`: as `step` does, a move stops at the last such row, and one that starts there wraps
    /// around to the first. When the cursor stays, says no other `what` model is shown.
    fn jump(&mut self, n: isize, what: &str, hit: impl Fn(&Self, &Model) -> bool) {
        let cur = self.selected();
        match nth_hit(cur, self.rows.len(), n, |r| hit(self, &self.data.models[self.rows[*r]])) {
            Some(r) => self.select(r),
            None => {
                let other = if self.current().is_some_and(|m| hit(self, m)) { "other " } else { "" };
                self.refuse(format!("no {other}{what} model is shown"));
            }
        }
    }

    /// `]` `[` in `f`'s grid, the `|` and `B` lists and the dropdowns: the cursor to the `n`th ticked entry
    /// below it, up for a negative `n`, as `jump` moves it in the table.
    fn jump_ticked(&mut self, n: isize) {
        let (ticked, what): (Vec<bool>, _) = match &self.input {
            Input::Choose { items, .. } => {
                let what = match items.first().map(|i| &i.1) {
                    Some(Effect::Fav(..)) => "task",
                    Some(Effect::Bench(..) | Effect::TaskBench(..)) => "benchmark",
                    _ => "column",
                };
                (items.iter().map(|(_, e)| self.ticked(e)).collect(), what)
            }
            Input::Menu { col, items, .. } => {
                // The ticks the dropdown draws: "all" has one while nothing is picked.
                let bench: Vec<String> = self.col_bench(*col).into_iter().map(bench_label).collect();
                let picked = match *col {
                    1 => &self.store.dev_pick,
                    VIA => &self.store.via_pick,
                    _ => &bench,
                };
                let on = |i: usize| match i {
                    0 if !self.left_out(*col).is_empty() => false,
                    _ if *col == PRICE => self.price_level() == i.checked_sub(1),
                    0 => picked.is_empty(),
                    _ => picked.contains(&items[i].0),
                };
                ((0..items.len()).map(on).collect(), "entry")
            }
            _ => return,
        };
        let Some((sel, _)) = self.list() else { return };
        let cur = *sel;
        match nth_hit(cur, ticked.len(), n, |r| ticked[*r]) {
            Some(r) => *sel = r,
            None => {
                let other = if ticked.get(cur) == Some(&true) { "other " } else { "" };
                self.refuse(format!("no {other}ticked {what} is shown"));
            }
        }
    }

    /// Whether the entry of a list with `effect` has its box ticked: a task with a favorite in
    /// `f`'s grid, a column that shows, a benchmark its column shows.
    pub fn ticked(&self, effect: &Effect) -> bool {
        match effect {
            Effect::Fav(k, t) => (0..BOXES).any(|c| self.store.favorite(&box_slot(t, c)) == Some(k)),
            Effect::Col(c) => !hidden(*c),
            Effect::Bench(c, b) => self.col_bench(*c) == *b,
            Effect::TaskBench(t, b) => self.store.task_bench(t) == *b,
            _ => false,
        }
    }

    /// What `/` edits: an open panel's own search, which underlines, else the table's, which filters.
    pub fn search_target(&mut self) -> &mut String {
        if self.overlay_search() { &mut self.overlay_query } else { &mut self.query }
    }

    /// Whether `/` searches the open panel instead of filtering the table's models.
    pub fn overlay_search(&self) -> bool {
        matches!(self.view, View::Compare | View::Help | View::Detail(_) | View::Recommend | View::Issues)
    }

    /// The model under the cursor: the row in the table and details, the column in compare,
    /// the one a tier of the task picks in recommend, where a task's name has none.
    pub fn current(&self) -> Option<&Model> {
        if self.view == View::Compare {
            let shown = self.compare_models();
            return shown.get(self.compare_sel.min(shown.len().saturating_sub(1))).copied();
        }
        if self.view == View::Recommend {
            if self.among.is_some() {
                return None;
            }
            let tier = self.task_sel.checked_sub(1)?;
            return (*self.tier_picks(self.task_cur).get(tier)?).map(|e| e.0);
        }
        if matches!(self.view, View::Detail(_)) {
            return self.data.models.iter().find(|m| m.key == self.detail);
        }
        self.rows.get(self.selected()).map(|&i| &self.data.models[i])
    }

    /// What each tier of recommend's task `i` picks, as `--tier` does, with its score: your
    /// favorite for the tier, else on a built-in task the tier's pick of its
    /// frontier. None where the task has no model for the tier.
    pub fn tier_picks(&self, i: usize) -> view::Picks<'_> {
        self.tier_picks_took(i).0
    }

    /// `tier_picks`, and the tiers the best model your machine runs took (`view::with_local`).
    pub fn tier_picks_took(&self, i: usize) -> (view::Picks<'_>, [bool; TIERS.len()]) {
        let Some(name) = TASKS.get(i).map(|t| t.name).or_else(|| self.custom_task(i)) else {
            return ([None; TIERS.len()], [false; TIERS.len()]);
        };
        let (front, off) = self.line(name);
        let picks = view::tier_picks(&front, &off, &self.store, name);
        view::with_local(picks, self.local_best(name), &self.store, name)
    }

    /// The best model for the task named `name` your machine runs, on `all` one it can download
    /// too (`view::local_best`), excluded ones aside. As of the last `rebuild`: none for a task
    /// of your own with no benchmark, which has nothing to rank it by.
    pub fn local_best(&self, name: &str) -> Option<(&Model, f64)> {
        let at = self.fronts.iter().position(|(t, _)| t == name)?;
        let (i, s) = (*self.locals.get(at)?)?;
        Some((&self.data.models[i], s))
    }

    /// Among `pool`, the models every task's line is drawn from (`rebuild`), excluded ones aside.
    /// A download counts on `all` and among the `✓ selected`, not on `mine`: there a model not on
    /// your machine is not one you have.
    fn set_locals(&mut self, pool: &[usize]) {
        let pool: Vec<usize> =
            pool.iter().copied().filter(|&i| !self.excluded(&self.data.models[i], self.downloads_count())).collect();
        let room = view::room(&self.store).filter(|_| self.downloads_count());
        self.locals = self
            .fronts
            .iter()
            .map(|(name, _)| {
                let ms = pool.iter().map(|&i| &self.data.models[i]);
                let (m, s) =
                    view::local_best(ms, view::ranking(&self.store, name), &self.store, |m| self.size(m), room)?;
                Some((pool.iter().copied().find(|&i| std::ptr::eq(&self.data.models[i], m))?, s))
            })
            .collect();
    }

    /// Whether recommend's tiers weigh a download that fits (`set_locals`): on `all` and among the
    /// `✓ selected`, where you put it, not on `mine`.
    fn downloads_count(&self) -> bool {
        self.all || self.only == Some(MARKED)
    }

    /// The built-in task under recommend's cursor, which runs over `TASKS` and then your own.
    fn cur_task(&self) -> Option<&'static Task> {
        TASKS.get(self.task_cur)
    }

    /// The task of your own under recommend's cursor.
    pub fn custom_at(&self) -> Option<&str> {
        self.custom_task(self.task_cur)
    }

    /// The task of your own on recommend's row `i`, after the built-in tasks.
    fn custom_task(&self, i: usize) -> Option<&str> {
        self.store.custom_tasks().get(i.checked_sub(TASKS.len())?).copied()
    }

    /// How many tasks recommend lists: the built-in ones and your own.
    pub fn task_count(&self) -> usize {
        TASKS.len() + self.store.custom_tasks().len()
    }

    /// Whether recommend's cursor is on `+ new task`, the row after the last task.
    pub fn on_new_task(&self) -> bool {
        self.task_cur == self.task_count()
    }

    /// The cells along recommend's line under the cursor: a task's name, and what one of your
    /// own is about, or a tier's cap where it has one, its model and the harness its line shows.
    pub fn rec_cells(&self) -> Vec<usize> {
        match self.task_sel.checked_sub(1) {
            _ if self.among.is_some() || self.on_new_task() => vec![NAME_CELL],
            None if self.custom_at().is_some() => vec![NAME_CELL, MODEL_CELL],
            None => vec![NAME_CELL],
            Some(c) => {
                let cap = view::capped(TIERS[c].0).then_some(NAME_CELL);
                let harness = self.current().and_then(|m| self.starts_on(m, c)).map(|_| HARNESS_CELL);
                cap.into_iter().chain([MODEL_CELL]).chain(harness).collect()
            }
        }
    }

    /// The cell recommend's cursor is on: `rec_col`, or the nearest its line has.
    pub fn rec_cell(&self) -> usize {
        let cells = self.rec_cells();
        cells.into_iter().min_by_key(|c| c.abs_diff(self.rec_col)).unwrap_or(NAME_CELL)
    }

    /// `H`'s list for the model of recommend's tier under the cursor, as a click on its harness opens it.
    fn ask_tier_via(&mut self) {
        if let Some(key) = self.current().map(|m| m.key.clone()) {
            self.ask_via(&key, None);
        }
    }

    /// The line of the task named `name` in recommend (`view::line`), with the keys on it only
    /// for being favorites: as of the last `rebuild` for a built-in task or one of your own with
    /// a benchmark, else the models you gave the task that are ones to use, cheapest first, found
    /// on the spot as they are few.
    pub fn line(&self, name: &str) -> (Vec<(&Model, f64)>, Vec<&str>) {
        if let Some(f) = self.cached(name) {
            let line = f.0.iter().map(|&(i, s)| (&self.data.models[i], s)).collect();
            return (line, f.1.iter().map(|&i| self.data.models[i].key.as_str()).collect());
        }
        // Its few favorites first: `usable` prices each model it is asked of.
        let (mut line, mut off) = view::line(std::iter::empty(), self.data.models.iter(), &self.store, name);
        line.retain(|(m, _)| self.usable(m));
        off.retain(|k| line.iter().any(|(m, _)| m.key == *k));
        (line, off)
    }

    /// Rows of the visual range, in order.
    pub fn visual_range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let (a, b) = (self.visual?, self.selected());
        Some(a.min(b)..=a.max(b))
    }

    /// Whether rows are selected: a visual range, picked rows, or both.
    pub fn selecting(&self) -> bool {
        self.visual.is_some() || !self.picked.is_empty()
    }

    /// Whether row `k` is in the selection.
    pub fn is_selected(&self, k: usize) -> bool {
        self.visual_range().is_some_and(|r| r.contains(&k)) || self.picked.contains(&k)
    }

    fn deselect(&mut self) {
        self.visual = None;
        self.picked.clear();
    }

    /// Keys of the models a command acts on: in the table the highlighted rows, else the current
    /// one alone, marked or not (`V` highlights the marked ones, to act on them all).
    fn targets(&self) -> Vec<String> {
        if self.view == View::Table && self.selecting() {
            let key = |k: usize| self.data.models[self.rows[k]].key.clone();
            return (0..self.rows.len()).filter(|&k| self.is_selected(k)).map(key).collect();
        }
        self.current().map(|m| vec![m.key.clone()]).unwrap_or_default()
    }

    /// Sets a flag on every target, or clears it when all of them have it. Ends the table's
    /// highlight when it acted on it, and says what happened when it was more than one model.
    fn flag(
        &mut self,
        has: fn(&Store, &str) -> bool,
        toggle: fn(&mut Store, &str),
        [done, undone]: [&str; 2],
    ) -> Option<Effect> {
        let keys = self.targets();
        let on = !keys.iter().all(|k| has(&self.store, k));
        for k in &keys {
            if has(&self.store, k) != on {
                toggle(&mut self.store, k);
            }
        }
        if keys.len() > 1 {
            self.status = format!("{} {} models", if on { done } else { undone }, keys.len());
        }
        // A panel's model is not the highlight, which stays as `space` there leaves it.
        if self.view == View::Table {
            self.deselect();
        }
        self.rebuild_in_place();
        (!keys.is_empty()).then_some(Effect::Save)
    }

    pub fn marked_models(&self) -> Vec<&Model> {
        self.store.marked.iter().filter_map(|k| self.data.models.iter().find(|m| m.key == *k)).collect()
    }

    /// The models compare shows, sorted by its column.
    pub fn compare_models(&self) -> Vec<&Model> {
        let marked = self.marked_models();
        let Some((label, desc)) = &self.compare_sort else { return marked };
        let cols = view::compare_cols(&marked, self.any_available(), &|m| self.download(m), &self.store).1;
        view::compare_order(marked.len(), &cols, (label, *desc)).into_iter().map(|i| marked[i]).collect()
    }

    /// How many columns compare has, which depends on the data its models have.
    pub fn compare_cols(&self) -> usize {
        view::compare_cols(&self.marked_models(), self.any_available(), &|m| self.download(m), &self.store).1.len()
    }

    /// `s` in compare: sort by the cursor's column, best first, and again to reverse, the
    /// cursor staying on its model.
    fn sort_compare(&mut self) {
        let marked = self.marked_models();
        let cols = view::compare_cols(&marked, self.any_available(), &|m| self.download(m), &self.store).1;
        let Some(c) = cols.get(self.compare_col.min(cols.len().saturating_sub(1))) else { return };
        // Best first: numbers by which is better, text A-Z.
        let desc = match &self.compare_sort {
            Some((l, d)) if *l == c.label => !d,
            _ => c.higher,
        };
        let sort = Some((c.label.clone(), desc));
        let key = self.current().map(|m| m.key.clone());
        self.compare_sort = sort;
        self.compare_sel = self.compare_models().iter().position(|m| Some(&m.key) == key.as_ref()).unwrap_or(0);
    }

    /// Whether any model is marked, so `S` has something to show: a kept mark of a model the
    /// data no longer has is none.
    pub fn any_marked(&self) -> bool {
        self.marked_shown > 0
    }

    /// Whether the table row shows a ★, so `F` keeps it: `starred` without recommend's cursor,
    /// which the table ignores.
    fn is_fav(&self, key: &str) -> bool {
        self.store.is_favorite(self.task, key)
    }

    /// Whether tab `i` has anything to show.
    pub fn tab_has(&self, i: usize) -> bool {
        match i {
            MINE => !self.no_access(),
            MARKED => self.any_marked(),
            FAV => self.fav_shown,
            EXCLUDED => self.excluded_shown,
            // It takes two models.
            COMPARE => self.marked_shown >= 2,
            _ => true,
        }
    }

    /// Whether tab `i` is on: a panel's alone while it is open, else mine or all while none of
    /// `S` `F` `E` is, and the one of those that is.
    pub fn tab_on(&self, i: usize) -> bool {
        let panel = match (&self.input, &self.view) {
            (Input::Choose { kind: Kind::Theme, .. }, _) => Some(THEME),
            (_, View::Recommend) => Some(RECOMMEND),
            (_, View::Compare) => Some(COMPARE),
            _ => None,
        };
        match i {
            _ if panel.is_some() || i >= RECOMMEND => panel == Some(i),
            _ => i == self.table_tab(),
        }
    }

    /// The table's tab: mine, all, or the one of `S` `F` `E` that is on, under a panel's tab too.
    pub fn table_tab(&self) -> usize {
        self.only.unwrap_or(if self.all || self.no_access() { ALL } else { MINE })
    }

    /// The next tab with something to show, past the last back to the first; `back` the one
    /// before. It leaves the theme list, a tab as the panels are. Recommend steps past mine, all
    /// and ✓ selected, which only pick its `from` line there.
    fn step_tab(&mut self, back: bool) -> Option<Effect> {
        let len = TABS.len();
        let cur = (0..len).rev().find(|&i| self.tab_on(i)).unwrap_or(0);
        let step = if back { len - 1 } else { 1 };
        let from = self.view == View::Recommend;
        let i = (1..len).map(|k| (cur + k * step) % len).find(|&i| self.tab_has(i) && !(from && i < FAV))?;
        self.input = Input::None;
        self.set_tab(i)
    }

    /// Show tab `i` alone, leaving a panel or the details for the table; one with nothing to
    /// show says so, as its key does.
    fn set_tab(&mut self, i: usize) -> Option<Effect> {
        if self.tab_on(i) && i >= RECOMMEND {
            return None;
        }
        // With access to none mine has nothing, and all shows every model already.
        if i < MARKED && self.no_access() && (i == MINE || self.only.is_none()) {
            self.refuse(NO_ACCESS);
            return None;
        }
        // Mine, all and ✓ selected are recommend's `from` line too, so there they pick it and
        // the panel stays open.
        if self.view == View::Recommend && i < FAV {
            return self.pick_among(i);
        }
        let view = std::mem::replace(&mut self.view, View::Table);
        let key = KeyCode::Char(TABS[i].1);
        // A panel's key opens it from the table; compare with fewer than 2 selected says how to
        // select them, as `C` does.
        if i >= RECOMMEND {
            // From a panel the highlight is set aside: it is not what gets compared there, as
            // `C` from the panel leaves the selected models alone.
            let held = (view != View::Table).then(|| (self.visual.take(), std::mem::take(&mut self.picked)));
            let effect = self.table_key(key, 1);
            if let Some(held) = held {
                (self.visual, self.picked) = held;
            }
            return effect;
        }
        // An empty one's key says why as it does in the table, and the panel stays open.
        if !self.tab_has(i) {
            let effect = self.table_key(key, 1);
            self.view = view;
            return effect;
        }
        // Only a real move between mine and all can show that the other has the same models.
        let moved = i < MARKED && self.only.is_none() && self.all != (i == ALL);
        let was = moved.then(|| self.rows.clone());
        // With access to none `a` stays off, as its key leaves it: all is every model already.
        if i < MARKED {
            self.all = i == ALL && !self.no_access();
        }
        self.only = (i >= MARKED).then_some(i);
        self.rebuild();
        // A harness picked in Via keeps its models alone, all of them yours: say why nothing moved.
        if was.is_some_and(|w| w == self.rows) && !self.store.via_pick.is_empty() {
            let picked = self.store.via_pick.join(", ");
            self.status = format!("mine and all show the same models while Via picks {picked}, c clears it");
        }
        None
    }

    /// Whether the open choice list is `f`'s tasks, where space or enter ticks one and the list
    /// stays open.
    pub fn choosing_favs(&self) -> bool {
        matches!(self.input, Input::Choose { kind: Kind::Fav, .. })
    }

    /// Whether the open choice list is `|`'s columns, ticked as `f`'s tasks are.
    pub fn choosing_cols(&self) -> bool {
        matches!(self.input, Input::Choose { kind: Kind::Cols, .. })
    }

    /// The theme under the cursor of the open `t` list, which the screen previews.
    pub fn theme_preview(&self) -> Option<&'static str> {
        // Under `K`'s list, the theme list it is open over.
        match if self.listing_keys() { &self.keys_from } else { &self.input } {
            Input::Choose { items, list, .. } => match items.get(list.sel) {
                Some((_, Effect::Theme(name))) => Some(name),
                _ => None,
            },
            _ => None,
        }
    }

    /// `f`'s grid for the model `key`: a row per task, built in then your own, and the entry
    /// that names a new one. The key, not the current model, since a tick can move the rows
    /// under the grid. The boxes are drawn from the store, so they follow any change to it.
    fn fav_items(&self, key: &str) -> Vec<(String, Effect)> {
        let tasks = TASKS.iter().map(|t| t.name).chain(self.store.custom_tasks());
        tasks
            .map(|t| (t.to_string(), Effect::Fav(key.to_string(), t.to_string())))
            .chain([(NEW_TASK.to_string(), Effect::NewTask(key.to_string()))])
            .collect()
    }

    /// Models passing every filter but the frontier, ignoring the ones on column `skip` except
    /// Price's minimum and Via's size (its dropdown only replaces Price's maximum, its picks no
    /// size, and a task's drops both bounds), so
    /// a dropdown can count what each of its entries would show.
    fn filtered(&self, skip: usize) -> impl Iterator<Item = (usize, &Model)> {
        self.filtered_as(skip, self.only, true)
    }

    /// `filtered` with `only` in place of the tab's, and with `reach` false the models out of
    /// reach too, as a download is.
    fn filtered_as(&self, skip: usize, only: Option<usize>, reach: bool) -> impl Iterator<Item = (usize, &Model)> {
        // A selected model shows even out of reach, so it can be compared, and `S` `F` `E` show
        // theirs whatever `a`: the same models from mine as from all.
        // `E` shows the ones the filters exclude, so there they are not hidden.
        let e = only == Some(EXCLUDED);
        // No search matches every model, with no fields to make for each.
        let blank = self.query.trim().is_empty();
        self.data.models.iter().enumerate().filter(move |&(i, m)| {
            (!reach || only.is_some() || self.in_reach(m) || self.store.is_marked(&m.key))
                && (blank
                    || hits(
                        &self.query,
                        [&m.name, &m.developer, &crate::view::via_text(m), self.store.note(&m.key).unwrap_or("")],
                        self.typos,
                    )
                    .is_some())
                && match only {
                    Some(MARKED) => self.store.is_marked(&m.key),
                    Some(FAV) => self.is_fav(&m.key),
                    Some(EXCLUDED) => self.in_excluded(i, m),
                    _ => true,
                }
                && (e || self.failing(i, m, skip).is_none())
                && (skip == 1 || e || !view::dev_out(m, &self.store))
                && (skip == PRICE || e || !view::price_out(self.val(i, PRICE), &self.store))
                && (skip == VIA || e || !self.via_out(m, self.downloads_keep(only)))
        })
    }

    /// `view::via_out`, as only the TUI knows what `x` can download. `keep` is `downloads_keep`.
    fn via_out(&self, m: &Model, keep: bool) -> bool {
        view::via_out(m, &self.store, self.any_available, self.left_downloads(m, keep))
    }

    /// Whether a download keeps a model whose harnesses are all left out in Via, on tab `only`:
    /// on `all` and `✓ selected`, where it counts as a model you have, not on `mine`, `★` or `✗`,
    /// whatever `a`, so `E` lists every model `mine` hides.
    fn downloads_keep(&self, only: Option<usize>) -> bool {
        only == Some(MARKED) || only.is_none() && (self.all || self.no_access())
    }

    /// Whether `x` can download `m` and that, not its harnesses, decides what Via's entries left
    /// out do to it (`view::via_out`): with `↓ downloadable` left out, or with `keep`
    /// (`downloads_keep`). Asked only then, as it is slow to find for every model.
    fn left_downloads(&self, m: &Model, keep: bool) -> bool {
        !self.store.via_not.is_empty() && (keep || view::left_out(&self.store, DOWNLOAD)) && self.download(m).is_some()
    }

    /// `view::excluded`, knowing what `x` can download as `via_out` does.
    fn excluded(&self, m: &Model, keep: bool) -> bool {
        self.store.is_excluded(&m.key) || self.left_out_by(m, keep).is_some()
    }

    /// `view::left_out_by`, knowing what `x` can download as `via_out` does.
    fn left_out_by(&self, m: &Model, keep: bool) -> Option<String> {
        view::left_out_by(m, &self.store, self.any_available, self.left_downloads(m, keep))
    }

    /// Whether "↓ downloadable" is left out and `x` can download `m`.
    fn download_out(&self, m: &Model) -> bool {
        view::left_out(&self.store, DOWNLOAD) && self.download(m).is_some()
    }

    /// What of the picks of the Dev, Price and Via dropdowns and the bounds model `i` fails, the
    /// ones on column `skip` aside but Price's minimum and Via's size, as `filtered` has them. The picks are
    /// the CLI's (`view::picked`), the Price level by the price shown.
    fn failing(&self, i: usize, m: &Model, skip: usize) -> Option<Fail> {
        let any = self.any_available;
        // Asked only when Via has a pick, as it may be `DOWNLOAD`.
        let download = !self.store.via_pick.is_empty() && self.download(m).is_some();
        let hide = &self.store.hide;
        if skip != 1 && !view::picked(m, any, &self.store.dev_pick, &[], None, None) {
            return Some(Fail::Pick(1));
        }
        if skip != PRICE
            && bound_applies(PRICE, hide)
            && self.store.price_pick.is_some_and(|l| !self.val(i, PRICE).is_some_and(|v| v <= LEVELS[l]))
        {
            return Some(Fail::Pick(PRICE));
        }
        if skip != VIA && !view::picked(m, any, &[], &self.store.via_pick, None, Some(download)) {
            return Some(Fail::Pick(VIA));
        }
        self.bounds
            .iter()
            .position(|&(c, lo, hi)| {
                (c != skip || skip == PRICE && lo.is_finite() || skip == VIA)
                    && bound_applies(c, hide)
                    && !self.bound_val(i, m, c).is_some_and(|v| meets(c - TEXT, self.col_bench(c), v, lo, hi))
            })
            .map(Fail::Bound)
    }

    /// What a bound on the column at cursor index `col` reads of model `i`: on Via the size of
    /// its GGUF copy, in GB.
    fn bound_val(&self, i: usize, m: &Model, col: usize) -> Option<f64> {
        if col == VIA { self.size(m).map(|b| b as f64 / 1e9) } else { self.val(i, col) }
    }

    /// Whether Via sorts by the size of the download alone: `↓ downloadable` is its only pick,
    /// so every row is one `x` can download, unless `E` shows the ones it hides.
    pub fn by_size(&self) -> bool {
        self.sort_col == VIA
            && self.only != Some(EXCLUDED)
            && matches!(self.store.via_pick.as_slice(), [v] if v == DOWNLOAD)
    }

    /// Whether a bound on Via's size is on, which asks the size of every model with a GGUF copy.
    fn size_bound(&self) -> bool {
        self.bounds.iter().any(|b| b.0 == VIA)
    }

    /// The bounds and the benchmarks picked into the store, which keeps them for the CLI as the
    /// dropdowns' picks, before anything reads them there: `rebuild`. `take_bounds_changed` says
    /// when to save them.
    fn keep_bounds(&mut self) {
        let bench: BTreeMap<String, String> =
            (0..COLS.len()).filter_map(|c| Some((COLS[c].id.to_string(), self.bench[c]?.to_string()))).collect();
        self.bounds_changed |= bench != self.store.bench;
        let bounds: Vec<Bound> = self
            .bounds
            .iter()
            .filter_map(|&(c, lo, hi)| {
                let col = numeric(c)?.id.to_string();
                Some(Bound { col, min: lo.is_finite().then_some(lo), max: hi.is_finite().then_some(hi) })
            })
            .collect();
        self.store.bench = bench;
        self.bounds_changed |= bounds != self.store.bounds;
        self.store.bounds = bounds;
    }

    /// Whether the bounds the store keeps changed since asked last, to be saved.
    pub fn take_bounds_changed(&mut self) -> bool {
        std::mem::take(&mut self.bounds_changed)
    }

    /// The bounds and the benchmarks picked the store has, at a start or after it is reloaded.
    pub fn load_bounds(&mut self) {
        for c in 0..COLS.len() {
            let pick = stored_bench(&self.store, c + TEXT);
            if pick != self.bench[c] {
                self.bench[c] = pick;
                self.fill_col(c);
            }
        }
        // A size on Via is the session's own, which the store does not keep (`keep_bounds`).
        self.bounds.retain(|b| b.0 == VIA);
        let at =
            |b: &Bound| Some(TEXT + COLS.iter().position(|c| c.id == b.col)?).filter(|&c| !pick_gone(&self.store, c));
        let saved = self.store.bounds.iter().filter_map(|b| Some(loaded(at(b)?, b)));
        self.bounds.extend(saved.collect::<Vec<_>>());
    }

    /// Recompute the visible rows after any filter or data change, in the sort's order, keeping
    /// the selection.
    pub fn rebuild(&mut self) {
        self.keep_bounds();
        let marked = || self.data.models.iter().filter(|m| self.store.is_marked(&m.key));
        (self.marked_shown, self.marked_out) = (marked().count(), marked().filter(|m| !self.accessible(m)).count());
        // Unmarking the last marked model, or a refresh dropping it, leaves S (and unfavoriting
        // the last, F) for every model rather than an empty table.
        // One out of reach shows in them too, as `filtered` keeps it.
        let fav = self.data.models.iter().any(|m| self.is_fav(&m.key));
        let excluded = self.data.models.iter().enumerate().any(|(i, m)| self.in_excluded(i, m));
        (self.fav_shown, self.excluded_shown) = (fav, excluded);
        self.only = self.only.filter(|&i| [self.any_marked(), fav, excluded][i - MARKED]);
        let matching = |app: &Self| -> Vec<usize> { app.filtered(usize::MAX).map(|(i, _)| i).collect() };
        self.typos = false;
        let mut rows = matching(self);
        // Typos only when nothing matches exactly, so "codex" does not also show Codestral.
        if rows.is_empty() && !self.query.trim().is_empty() {
            self.typos = true;
            rows = matching(self);
        }
        // A task of your own is gone with its model, from under recommend's cursor too, which
        // is then on `+ new task`.
        self.task_cur = self.task_cur.min(self.task_count());
        if self.on_new_task() {
            self.task_sel = 0;
        }
        // A task an agent added while one is being written leaves the cursor on the text, and
        // one it renamed or deleted ends the writing.
        match self.edit_row() {
            Some(at) => self.task_cur = at,
            None if matches!(self.input, Input::Task(_)) => {
                (self.input, self.ended) = (Input::None, true);
                self.report(Err("the task was renamed or deleted meanwhile".into()));
            }
            None => {}
        }
        // Before a task keeps only its line: the models every task's line is drawn from. `F` and
        // `E` narrow none, as a favorite already takes its own tier and an excluded model is never
        // recommended, and their exact matches come before the typos the table's rows took.
        let mut unnarrowed;
        let pool = if let Some(only @ (FAV | EXCLUDED)) = self.only {
            let typos = std::mem::take(&mut self.typos);
            self.only = None;
            unnarrowed = matching(self);
            if unnarrowed.is_empty() && typos {
                self.typos = true;
                unnarrowed = matching(self);
            }
            (self.only, self.typos) = (Some(only), typos);
            &unnarrowed
        } else {
            &rows
        };
        // Once for every task, as it is slow to find.
        let usable: Vec<bool> = self.data.models.iter().map(|m| self.usable(m)).collect();
        // The built-in tasks, then your own with a benchmark: one without has no line to find,
        // only its few favorites (`line`).
        let ranked = self.store.custom_tasks().into_iter().filter(|t| self.store.task_bench(t).is_some());
        let names: Vec<String> = TASKS.iter().map(|t| t.name).chain(ranked).map(String::from).collect();
        self.fronts = names.into_iter().map(|t| (self.front(&t, pool, &usable), t)).map(|(f, t)| (t, f)).collect();
        self.set_locals(pool);
        // `F` and `E` keep theirs off the line too: one out of reach or excluded is on none.
        if let Some(t) = self.task.filter(|_| !matches!(self.only, Some(FAV | EXCLUDED))) {
            // The same line the recommend panel and `list --task` show.
            let front = self.cached(t.name).map_or(&[][..], |f| &f.0[..]);
            rows.retain(|i| front.iter().any(|(k, _)| k == i));
        }
        self.sort_rows(rows);
        let ms = &self.data.models;
        // Among the models to use: a muted row is grey throughout, so it holds no extreme, nor
        // does a list price.
        self.ext = std::array::from_fn(|c| {
            if !COLS[c].ranked {
                return None;
            }
            let paid = |r: usize| !(self.listed[r] && on_price(c));
            let mut it = self.rows.iter().filter(|&&r| !self.muted(&ms[r]) && paid(r)).filter_map(|&r| self.vals[r][c]);
            let first = it.next()?;
            let (lo, hi) = it.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v)));
            (lo != hi).then_some(if COLS[c].lower_better { (lo, hi) } else { (hi, lo) })
        });
    }

    /// Puts `rows` in the sort's order as the table's, keeping the selection: all a sort changes,
    /// as its rows are the same models.
    fn sort_rows(&mut self, mut rows: Vec<usize>) {
        // The rows move, so the selection follows its models by key and drops the ones filtered out.
        let key_of = |k: usize| self.rows.get(k).and_then(|&i| self.data.models.get(i)).map(|m| m.key.clone());
        let anchor = self.visual.and_then(key_of);
        let range: Vec<String> = self.visual_range().into_iter().flatten().filter_map(key_of).collect();
        let picked: Vec<String> = self.picked.iter().filter_map(|&k| key_of(k)).collect();
        let keep = key_of(self.selected());
        let ms = &self.data.models;
        if numeric(self.sort_col).is_some() {
            // ECI then names breaking ties, so the models with no score keep the index's order. On
            // a task's line its score, so the rows keep the line's order: each cheaper scores lower.
            let line: std::collections::HashMap<usize, f64> =
                self.task.and_then(|t| self.cached(t.name)).map(|f| f.0.iter().copied().collect()).unwrap_or_default();
            let tie = |r: usize| if self.task.is_some() { line.get(&r).copied() } else { ms[r].eci };
            let key = |r: usize| (self.val(r, self.sort_col), tie(r), ms[r].name.as_str());
            rows.sort_by(|&a, &b| ranked(key(a), key(b), self.descending));
        } else {
            // By name, or by developer or access with names breaking ties.
            let by_size = self.by_size();
            let text = |m: &Model| match self.sort_col {
                1 => m.developer.to_lowercase(),
                VIA if by_size => String::new(),
                VIA => self.shown_via(m).into_iter().map(crate::view::short).collect::<Vec<_>>().join(" "),
                NOTES => self.store.note(&m.key).unwrap_or("").to_lowercase(),
                _ => String::new(),
            };
            // Under Via, the ones that read alike go by the size their `↓` says, all of them with
            // `↓ downloadable` the only pick.
            let marked = |m: &Model| self.sort_col == VIA && getters(m, &self.tools).next().is_some();
            let size = |m: &Model| self.size(m).filter(|_| marked(m));
            // Blanks last either way, as with numbers.
            rows.sort_by_cached_key(|&i| {
                let (t, size) = (text(&ms[i]), size(&ms[i]));
                (t.is_empty() != self.descending, t, size.is_none() != self.descending, size, ms[i].name.to_lowercase())
            });
            if self.descending {
                rows.reverse();
            }
        }
        self.rows = rows;
        let pos = |k: &str| self.rows.iter().position(|&i| self.data.models[i].key == k);
        let sel = keep.and_then(|k| pos(&k)).unwrap_or(0);
        self.visual = anchor.and_then(|k| pos(&k));
        self.picked = picked.iter().filter_map(|k| pos(k)).collect();
        // A sort or a refresh can part the range's models: then they are picked one by one, as a
        // range between its two ends would take in models that were never highlighted.
        let at: Vec<usize> = range.iter().filter_map(|k| pos(k)).collect();
        let run = self.visual.is_some_and(|a| {
            let span = a.min(sel)..=a.max(sel);
            at.len() == span.clone().count() && at.iter().all(|p| span.contains(p))
        });
        if !run {
            self.visual = None;
            for k in at {
                if !self.picked.contains(&k) {
                    self.picked.push(k);
                }
            }
        }
        self.select(sel);
    }

    /// Rebuild after a selection or flag changes: a row that drops out, under `S` or for being
    /// out of reach, leaves the cursor where it was, as selecting never moves it.
    pub fn rebuild_in_place(&mut self) {
        let (at, row) = (self.selected(), self.rows.get(self.selected()).copied());
        self.rebuild();
        if self.rows.get(self.selected()).copied() != row {
            self.select(at);
        }
    }

    /// A background refresh finished.
    /// True when the key did not work and the source is now Epoch AI, for the shell to load.
    pub fn refreshed(&mut self, res: Result<Data, String>, tools: Tools) {
        // A runner may be installed since, and the sizes that did not come are asked for again.
        self.tools = tools;
        self.downloads.retain(|_, d| *d != Download::NoAnswer);
        self.refreshing = false;
        self.refresh_failed = res.is_err();
        match res {
            Ok(d) => {
                // An error still standing, as the start's of an unreadable user.json, is not
                // replaced by the news that the refresh went well. Why a key did nothing is.
                // The news replaces no other message either: what a switch of source said
                // stays when its download ends. Its warnings are the frame's `⚠` and `!`'s.
                // What changed in `mine` is said in its place, and left for the next refresh
                // to say when another message stands.
                // Asked after `set_data`, so what its rebuild reports stands too.
                self.set_data(d);
                if self.status.is_empty() || (self.failed && self.refused) {
                    let news = self.mine_news();
                    self.report(Ok(news.unwrap_or_else(|| "data refreshed".into())));
                }
            }
            Err(e) => self.report(Err(format!("refresh failed: {e}"))),
        }
    }

    /// The models you have access to that are new or gone since `mine`, which then has the data's,
    /// as `mine: 2 new, 1 gone (+GPT-5.5, +Opus 5, −Gemini 3 Pro)`, three named at most. None when
    /// none is, or with none known before, as at the first start.
    pub fn mine_news(&mut self) -> Option<String> {
        // A refresh with no models, or with no harness that answered, is no news that every one
        // is gone, and is not kept: `mine` empty is the first start.
        if !self.data.any_available() {
            return None;
        }
        let now: std::collections::HashMap<_, _> =
            self.data.models.iter().filter(|m| m.available).map(|m| (m.key.clone(), m.name.clone())).collect();
        if now == self.mine {
            return None;
        }
        let before = std::mem::replace(&mut self.mine, now);
        self.mine_changed = true;
        let only = |a: &std::collections::HashMap<String, String>, b: &std::collections::HashMap<String, String>| {
            let mut names: Vec<String> =
                a.iter().filter(|(k, _)| !b.contains_key(*k)).map(|(_, n)| n.clone()).collect();
            names.sort();
            names
        };
        let (mut new, mut gone) = (only(&self.mine, &before), only(&before, &self.mine));
        // A model whose key changed and name did not is neither, one of each name at a time.
        gone.retain(|g| new.iter().position(|n| n == g).map(|i| new.remove(i)).is_none());
        if before.is_empty() || new.len() + gone.len() == 0 {
            return None;
        }
        let counts = [(new.len(), "new"), (gone.len(), "gone")].into_iter().filter(|c| c.0 > 0);
        let counts: Vec<String> = counts.map(|(n, w)| format!("{n} {w}")).collect();
        let signed: Vec<String> =
            new.iter().map(|n| format!("+{n}")).chain(gone.iter().map(|n| format!("−{n}"))).collect();
        let more = match signed.len().saturating_sub(3) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        Some(format!("mine: {} ({}{more})", counts.join(", "), signed[..signed.len().min(3)].join(", ")))
    }

    /// The outcome of an action in the status bar, an error in red.
    pub fn report(&mut self, res: Result<String, String>) {
        (self.failed, self.refused) = (res.is_err(), false);
        self.status = res.unwrap_or_else(|e| e);
    }

    /// Why a key or a click did nothing, in red as an error is. Unlike one, the outcome of a
    /// refresh replaces it.
    fn refuse(&mut self, why: impl Into<String>) {
        self.report(Err(why.into()));
        self.refused = true;
    }

    /// The `|` chooser: every column right of Model that has something to show, ticked while shown,
    /// on the one under the cursor.
    fn ask_cols(&mut self) {
        let items: Vec<_> =
            (1..NCOLS).map(|c| (format!("{:<8} {}", base_col_name(c), base_col_about(c)), Effect::Col(c))).collect();
        let sel = items.iter().position(|(_, e)| *e == Effect::Col(self.col)).unwrap_or(0);
        self.input = Input::choose("columns?", Kind::Cols, items, sel);
    }

    /// The `B` chooser: the entries of every shown task column's dropdown, each named with its
    /// column, so a benchmark is found without knowing which task it is for. On the one the
    /// column under the cursor shows. With `only`, that column's alone, as `d` on a task's name
    /// in recommend lists them.
    fn ask_benches(&mut self, only: Option<usize>) {
        // A task's line is drawn from its score, so its columns show that.
        if self.task.is_some() {
            let c = self.key_of('c');
            return self
                .refuse(format!("a task is in use, so the task columns show its score, {c} in the table clears it"));
        }
        let cols = TASK_COLS.into_iter().filter(|&c| !hidden(c) && only.is_none_or(|o| o == c));
        let entries = self.bench_entries(cols, Effect::Bench);
        if entries.is_empty() {
            return self.refuse(match only {
                Some(c) => format!("{} is hidden, | shows it", base_col_name(c)),
                None => "no task column is shown, | shows them".into(),
            });
        }
        let items = counted(entries);
        let col = only.unwrap_or(self.col);
        let shown = Effect::Bench(col, self.col_bench(col));
        let sel = items.iter().position(|(_, e)| *e == shown).unwrap_or(0);
        self.input = Input::choose("benchmark?", Kind::Bench, items, sel);
    }

    /// Show the column at cursor index `col`, or leave it out, from now on.
    fn toggle_col(&mut self, col: usize) -> Option<Effect> {
        let id = col_id(col);
        if !self.store.hide.remove(id) {
            self.store.hide.insert(id.to_string());
        }
        self.set_cols();
        self.rebuild();
        Some(Effect::Save)
    }

    /// Leave out the columns `Store::hide` names, as saved or as another modelcmp changed them.
    pub fn set_cols(&mut self) {
        set_off((1..NCOLS).filter(|&c| self.store.hide.contains(col_id(c))).fold(0, |m, c| m | 1 << c));
        self.off_hidden();
    }

    /// Off a column that is left out: the cursor and the sort. A bound on it stays, and applies
    /// again when it is back (`bound_applies`).
    fn off_hidden(&mut self) {
        if hidden(self.col) {
            self.col = shown_sort(&self.store.hide).0;
        }
        if hidden(self.sort_col) {
            (self.sort_col, self.descending) = shown_sort(&self.store.hide);
        }
    }

    /// The frame's `⟳ refreshing` says it is under way, so the message is cleared.
    pub fn refresh(&mut self) -> Option<Effect> {
        self.status.clear();
        self.failed = false;
        if self.refreshing {
            return None;
        }
        self.refreshing = true;
        // One may be uploaded since, or found by a newer modelcmp: the shell forgets them too.
        self.downloads.retain(|_, d| *d != Download::Gone);
        Some(Effect::Refresh)
    }

    /// The task's price frontier among the models the filters let through, plus the task's
    /// favorite whatever the filters, excluded ones left out: cheapest first, the best model last.
    /// As of the last `rebuild`.
    pub fn task_frontier(&self, t: &Task) -> Vec<(&Model, f64)> {
        self.line(t.name).0
    }

    /// The line of the task named `name` as `rebuild` found it: a built-in task's, or one of
    /// your own with a benchmark.
    fn cached(&self, name: &str) -> Option<&Front> {
        self.fronts.iter().find(|(t, _)| t == name).map(|(_, f)| f)
    }

    /// `task_frontier` of the task named `t`, built in or your own, and the favorites on it only
    /// for being favorites, computed from `shown`, the models the filters let through, and
    /// `usable`, of each model whether it is `usable`.
    fn front(&self, t: &str, shown: &[usize], usable: &[bool]) -> Front {
        // Ranked only when the filters show them, so a hidden favorite drops no shown model.
        let shown = shown.iter().filter(|&&i| usable[i]).map(|&i| &self.data.models[i]);
        let pool = self.data.models.iter().zip(usable).filter(|p| *p.1).map(|p| p.0);
        let (line, off) = view::line(shown, pool, &self.store, t);
        let at = |m: &Model| self.data.models.iter().position(|x| std::ptr::eq(x, m)).unwrap_or(0);
        let off = line.iter().filter(|(m, _)| off.contains(&m.key.as_str())).map(|&(m, _)| at(m)).collect();
        (line.into_iter().map(|(m, s)| (at(m), s)).collect(), off)
    }

    /// Whether the user has access to `m` whatever `a`, as its Via shows.
    pub fn accessible(&self, m: &Model) -> bool {
        in_reach(m, false, self.any_available)
    }

    /// Whether `m` is local: one your machine runs, and with `a` one it can, as ollama or
    /// llama.cpp can download it from its Hugging Face repo (`x`, `modelcmp get`).
    fn local(&self, m: &Model) -> bool {
        m.here() || self.all && m.hf_repo().is_some()
    }

    /// The models whose download's size is still to ask for: the one under the cursor, and the
    /// local ones and the ones Via marks `↓` among the table's rows on screen, so Via shows it
    /// and `x` has it by the time it is pressed.
    fn unsized_models(&self) -> impl Iterator<Item = &Model> {
        let (top, page) = (self.table.offset(), self.page as usize);
        let rows = self.rows.iter().skip(top).take(page).map(|&i| &self.data.models[i]);
        let seen = rows.filter(|m| self.local(m) || getters(m, &self.tools).next().is_some());
        let new = |m: &&Model| m.hf_repo().is_some() && !self.downloads.contains_key(&m.key);
        // A bound on Via's size hides a model whose size is not known: every one is asked for,
        // a screenful at a time.
        let ask = self.size_bound() && !self.awaited();
        let all = self.data.models.iter().filter(move |_| ask);
        // So does a sort by size, of the rows.
        let sorting = self.by_size() && !self.awaited();
        let shown = self.rows.iter().filter(move |_| sorting).map(|&i| &self.data.models[i]);
        // Recommend's tiers weigh the best model your machine can download (`local_best`).
        let local = self.view == View::Recommend && self.downloads_count() && view::room(&self.store).is_some();
        let local = local && !self.awaited();
        let local = self.data.models.iter().filter(move |m| local && view::wants_size(m, &self.store));
        self.current().into_iter().chain(seen).chain(all).chain(shown).chain(local).filter(new)
    }

    /// Whether a size asked for has not come yet.
    fn awaited(&self) -> bool {
        self.downloads.values().any(|d| *d == Download::Awaited)
    }

    /// Whether a size is still to ask for. Asked ahead of `x`, once the cursor rests, and once
    /// until a refresh.
    pub fn size_wanted(&self) -> bool {
        self.unsized_models().next().is_some()
    }

    /// The questions of those sizes, each a model's key and repo: of one a runner here has
    /// too, as its details say the size.
    // ponytail: a screenful asked at once, two requests each, to queue if Hugging Face
    // starts refusing (429).
    pub fn size_ask(&mut self) -> Vec<(String, String)> {
        let models: Vec<_> =
            self.unsized_models().map(|m| (m.key.clone(), m.hf_repo().unwrap_or("").to_string())).collect();
        // Once each: the model under the cursor is a row on screen too.
        let new = |(key, _): &(String, String)| self.downloads.insert(key.clone(), Download::Awaited).is_none();
        models.into_iter().filter(new).take(self.page.max(1) as usize + 1).collect()
    }

    /// Hugging Face's answers on the downloads of models, by key, which `x` goes by from now
    /// on. Its open list says them too, on the entries, which stay where they are under the cursor.
    pub fn sized<'a>(&mut self, answers: impl IntoIterator<Item = (&'a str, Download)>) {
        let mut again = false;
        for (key, answer) in answers {
            self.downloads.insert(key.into(), answer);
            // Via sorts by it, a model with no copy leaves the ones picked by `DOWNLOAD`, and
            // recommend's tiers weigh the download where it counts (`set_locals`).
            let picked = answer == Download::Gone && self.store.via_pick.iter().any(|v| v == DOWNLOAD);
            let sized = matches!(answer, Download::Size(_));
            again |= picked || (self.sort_col == VIA || self.size_bound() || self.downloads_count()) && sized;
            let said = match answer {
                Download::Size(b) => format!(" ({})", crate::data::gb(b)),
                Download::Gone => " (no GGUF copy)".into(),
                _ => continue,
            };
            // The list `K` or `q` is open over takes it too.
            for input in [&mut self.input, &mut self.keys_from, &mut self.asked_from] {
                if let Input::Choose { kind: Kind::Launch, items, .. } = input {
                    for (label, _) in items.iter_mut().filter(|i| got(&i.1) == Some(key)) {
                        label.push_str(&said);
                    }
                }
            }
        }
        // Once for the answers that came together, not once each.
        if again {
            self.rebuild();
        }
    }

    /// The sizes known, bytes by model key, for the shell to keep (`data::save_sizes`).
    pub fn sizes(&self) -> std::collections::HashMap<String, u64> {
        let size = |(k, d): (&String, &Download)| match d {
            Download::Size(b) => Some((k.clone(), *b)),
            _ => None,
        };
        self.downloads.iter().filter_map(size).collect()
    }

    /// The sizes kept by a run before.
    pub fn set_sizes(&mut self, sizes: std::collections::HashMap<String, u64>) {
        self.downloads.extend(sizes.into_iter().map(|(k, b)| (k, Download::Size(b))));
    }

    /// The size of the model's GGUF copy on Hugging Face, once known, which its details say.
    pub fn size(&self, m: &Model) -> Option<u64> {
        match self.downloads.get(&m.key) {
            Some(Download::Size(b)) => Some(*b),
            _ => None,
        }
    }

    /// Whether the model's download fits in the memory local models run in (`view::room`), as
    /// its size's colour says: None while its size or the memory is not known.
    pub fn fits_here(&self, m: &Model) -> Option<bool> {
        Some(self.size(m)? <= view::room(&self.store)?)
    }

    /// What Via says of a model `x` can download: `↓`, and the download's size once known. None
    /// for one it offers no download of, as Hugging Face has no GGUF copy of it or a runner
    /// here has it already.
    pub fn download(&self, m: &Model) -> Option<String> {
        getters(m, &self.tools).next()?;
        match self.downloads.get(&m.key) {
            Some(Download::Gone) => None,
            _ => Some(self.size(m).map_or("↓".into(), |b| format!("↓ {}", crate::data::gb(b)))),
        }
    }

    /// The models a run before found no GGUF copy of.
    pub fn set_gone(&mut self, keys: impl Iterator<Item = String>) {
        self.downloads.extend(keys.map(|k| (k, Download::Gone)));
    }

    /// Whether you have access to a model, as the data last set had it.
    pub fn any_available(&self) -> bool {
        self.any_available
    }

    /// What the Via dropdown picks `m` by: its harnesses, then `DOWNLOAD` for one `x` can download
    /// (`download`). `OUT_OF_REACH` is no entry, as `m` and `a` already split by access. Where a
    /// download does not keep one whose harnesses are all left out (`downloads_keep`), no `DOWNLOAD`.
    fn via_labels<'a>(&self, m: &'a Model) -> Vec<&'a str> {
        let mut v: Vec<&str> = self.shown_via(m).into_iter().filter(|&v| v != OUT_OF_REACH).collect();
        let kept = self.downloads_keep(self.only) || !view::via_out(m, &self.store, self.any_available, false);
        if kept && self.download(m).is_some() {
            v.push(DOWNLOAD);
        }
        v
    }

    /// The entries of `col`'s dropdown left out with `e`, as it names them.
    pub fn left_out(&self, col: usize) -> Vec<String> {
        match col {
            1 => self.store.dev_not.clone(),
            VIA => self.store.via_not.clone(),
            PRICE => self.store.price_not.map(level_label).into_iter().collect(),
            _ => vec![],
        }
    }

    /// Whether an entry of the Dev, Price or Via dropdown is left out.
    pub fn any_left_out(&self) -> bool {
        [1, PRICE, VIA].iter().any(|&c| !self.left_out(c).is_empty())
    }

    /// Whether the filters exclude models but `e`: an entry of the Dev, Price or Via dropdown left
    /// out or picked, or a bound.
    pub fn filters_exclude(&self) -> bool {
        self.any_left_out()
            || !self.store.dev_pick.is_empty()
            || !self.store.via_pick.is_empty()
            || self.store.price_pick.is_some()
            || !self.bounds.is_empty()
    }

    /// Takes back every entry of the Dev, Price and Via dropdowns left out or picked, and the
    /// bounds: what excludes models but `e`.
    fn clear_left_out(&mut self) {
        let via = !self.store.via_pick.is_empty() || !self.store.via_not.is_empty();
        (self.store.dev_not, self.store.via_not, self.store.price_not) = (vec![], vec![], None);
        (self.store.dev_pick, self.store.via_pick, self.store.price_pick) = (vec![], vec![], None);
        self.bounds.clear();
        // The ones a pick waiting for the other source's data keeps in the store too.
        self.bounds_changed |= !self.store.bounds.is_empty();
        self.store.bounds.clear();
        // The price was the one on Via's harnesses.
        if via {
            self.reprice();
        }
    }

    /// Whether `E` shows model `i`: excluded with `e`, or one you have access to or selected that
    /// the filters exclude, a pick or a bound as an entry left out of a dropdown. Not `in_reach`, so
    /// `E` is the same from `mine` as from `all`.
    fn in_excluded(&self, i: usize, m: &Model) -> bool {
        self.store.is_excluded(&m.key) || (self.accessible(m) || self.store.is_marked(&m.key)) && self.hidden(i, m)
    }

    /// Whether model `i` is excluded, with `e` or by a filter, a pick or a bound too, in reach or not.
    fn hidden(&self, i: usize, m: &Model) -> bool {
        self.excluded(m, false) || self.failing(i, m, usize::MAX).is_some()
    }

    /// Why `E` shows the model under the cursor with a grey `✗`: the filter that hides it, as
    /// `view::left_out_by` says it, or a pick or bound of the TUI's own, as `↓ downloadable picked in
    /// Via` or `FrontierSWE≥60`. None off `E`, and for a model excluded with `e`, its red `✗` saying so.
    pub fn hidden_by(&self) -> Option<String> {
        if self.view != View::Table || self.only != Some(EXCLUDED) {
            return None;
        }
        let &i = self.rows.get(self.selected())?;
        let m = &self.data.models[i];
        if self.store.is_excluded(&m.key) {
            return None;
        }
        let picks = |l: &[String]| l.join(", ");
        self.left_out_by(m, false).or_else(|| match self.failing(i, m, usize::MAX)? {
            Fail::Pick(PRICE) => Some(format!("{} picked in Price", level_label(self.store.price_pick?))),
            Fail::Pick(VIA) => Some(format!("{} picked in Via", picks(&self.store.via_pick))),
            Fail::Pick(_) => Some(format!("{} picked in Dev", picks(&self.store.dev_pick))),
            Fail::Bound(b) => {
                let (c, lo, hi) = self.bounds[b];
                Some(view::bound_said(self.col_name(c), c, lo, hi, self.col_bench(c)))
            }
        })
    }

    /// Via as the table shows it: the harnesses, or `OUT_OF_REACH` for one you have no access to.
    fn shown_via<'a>(&self, m: &'a Model) -> Vec<&'a str> {
        shown_via(m, self.any_available)
    }

    /// Whether `m` is one to use: accessible, or any with `a` or none available. Only these are
    /// recommended: a selected model out of reach shows, as `F` and `E` show theirs, but is never a pick.
    pub fn in_reach(&self, m: &Model) -> bool {
        in_reach(m, self.all, self.any_available)
    }

    /// Whether access to no model was found, so every model shows; not so before the data is
    /// in, nor while a harness with no listing yet is still asked for its models.
    pub fn no_access(&self) -> bool {
        !self.data.models.is_empty() && !self.any_available && !self.data.listing
    }

    /// Whether `m` is drawn muted: excluded, or one you have no access to.
    pub fn muted(&self, m: &Model) -> bool {
        self.store.is_excluded(&m.key) || !self.accessible(m)
    }

    /// The tab of the models recommend ranks, the one on in its `from` line: `F` and `E` aside,
    /// as they narrow none.
    pub fn among_on(&self) -> usize {
        match self.only {
            Some(i) if i < FAV => i,
            _ if self.all || self.no_access() => ALL,
            _ => MINE,
        }
    }

    /// Whether a search, a dropdown or a bound narrows the models too.
    pub fn filtered_too(&self) -> bool {
        !self.query.trim().is_empty() || self.filters_exclude()
    }

    /// Recommend ranks the models of tab `i`, picked on its `from` line: the table's tab too,
    /// and an empty one says why, as its key does there, the cursor staying off it as `h` `l` do.
    /// The cursor follows only along the from line, staying on a task or your preferred harness.
    fn pick_among(&mut self, i: usize) -> Option<Effect> {
        if self.tab_has(i) && self.among.is_some_and(|a| a < FAV) {
            self.among = Some(i);
        }
        self.view = View::Table;
        let effect = self.set_tab(i);
        self.view = View::Recommend;
        effect
    }

    /// The `from` line's cursor `n` tabs along, round its ends, past the ones with nothing to show.
    fn among_by(&mut self, mut i: usize, n: isize) {
        for _ in 0..n.unsigned_abs() {
            loop {
                i = step(i, n.signum(), FAV);
                if self.tab_has(i) {
                    break;
                }
            }
        }
        self.among = Some(i);
    }

    /// Whether `m` can be recommended: in reach and not excluded.
    fn usable(&self, m: &Model) -> bool {
        self.in_reach(m) && !view::excluded(m, &self.store, self.any_available) && !self.download_out(m)
    }

    /// Whether `key`, a favorite of the task, is on its line only for being a favorite.
    pub fn favorite_unrecommended(&self, t: &Task, key: &str) -> bool {
        self.cached(t.name).is_some_and(|f| f.1.iter().any(|&i| self.data.models[i].key == key))
    }

    /// The task `f` and the ★ mark refer to: the one under the cursor in recommend, else the
    /// picked one. None on a task of your own, whose ★ is that of any task.
    pub fn task_at_hand(&self) -> Option<&'static Task> {
        if self.view == View::Recommend { self.cur_task() } else { self.task }
    }

    /// Whether the model's row shows a ★: it is the favorite for the task at hand, or with no
    /// task for any. One ★ either way; the status bar and the detail name the tasks.
    pub fn starred(&self, key: &str) -> bool {
        self.store.is_favorite(self.task_at_hand(), key)
    }

    /// `f`'s grid of tasks for the model `key`, starting on the task at hand, so f enter toggles
    /// it: on the cursor's tier in recommend, else on the box the model has there, else on the
    /// first it fits. With no task at hand, on the first box it has.
    fn ask_fav(&mut self, key: &str) {
        let own = if self.view == View::Recommend { self.custom_at() } else { None };
        let at = self.task_at_hand().map(|t| t.name).or(own);
        let favs = self.store.favorite_for(key);
        let fav = favs.iter().find(|s| at.is_none_or(|t| slot_box(s).0 == t));
        // On a tier in recommend, that tier's box, so f enter is for it alone.
        let on_tier = (self.view == View::Recommend && self.task_sel > 0).then(|| self.task_sel - 1);
        let tier = at.zip(on_tier).map(|(t, c)| box_slot(t, c));
        let on_box = tier.is_some();
        let slot = tier.unwrap_or_else(|| fav.map(String::as_str).or(at).unwrap_or(TASKS[0].name).to_string());
        self.fav_at(key, &slot);
        // A tier the model is dearer than cannot take it: said, as the cursor moves to a box that can.
        let m = self.data.models.iter().find(|m| m.key == key).filter(|_| on_box);
        if let Some(Err(why)) = m.map(|m| crate::view::can_fav(&self.store, &slot, m)) {
            self.refuse(why);
        }
    }

    /// Which boxes of the row under `f`'s cursor can be ticked, so `h` `l` skip the others: a tier
    /// the model is dearer than cannot (`view::over_cap`), unless it is its favorite there, which
    /// `space` clears.
    fn fav_open(&self) -> [bool; BOXES] {
        let Input::Choose { kind: Kind::Fav, items, list, .. } = &self.input else { return [true; BOXES] };
        let Some((_, Effect::Fav(key, task))) = items.get(list.sel) else { return [true; BOXES] };
        let m = self.data.models.iter().find(|m| m.key == *key);
        std::array::from_fn(|c| {
            let slot = box_slot(task, c);
            m.is_none_or(|m| crate::view::can_fav(&self.store, &slot, m).is_ok())
        })
    }

    /// `f`: favorite the model `key` for the slot, a task, one tier of it or a task of your own,
    /// or unfavorite it when it already is.
    fn fav(&mut self, key: &str, task: &str) -> Option<Effect> {
        let m = self.data.models.iter().find(|m| m.key == key);
        // A favorite whose model has left the data is still cleared, named by its key.
        if m.is_none() && self.store.favorite(task) != Some(key) {
            return None;
        }
        let name = m.map_or(key, |m| &m.name).to_string();
        // A tier is a budget: a model dearer than it is no favorite for it.
        if let Some(Err(why)) = m.map(|m| crate::view::can_fav(&self.store, task, m)) {
            self.refuse(why);
            return None;
        }
        let on = self.custom_at().map(String::from);
        self.store.toggle_favorite(task, key);
        self.back_on(on);
        self.report(Ok(match self.store.favorite(task) == Some(key) {
            true => format!("★ {name} is the favorite for {task}"),
            false => format!("{name} is no longer the favorite for {task}"),
        }));
        self.rebuild_in_place();
        Some(Effect::Save)
    }

    /// The harnesses you have a model on and did not leave out in Via, and your preferred one, in Via's order.
    fn harnesses(&self) -> Vec<&'static str> {
        let mine = |h: &&str| {
            *h == self.store.harness
                || !self.store.via_not.iter().any(|x| x == h)
                    && self.data.models.iter().any(|m| m.via.iter().any(|v| v == h))
        };
        crate::data::vias().filter(mine).collect()
    }

    /// `P`: your preferred harness, after "any", with the cursor on it. It is the one `x`, `Y`,
    /// `--cmd` and `--id` go by for a model with no harness of its own (`harness_cmd`).
    fn ask_harness(&mut self) {
        let items: Vec<_> = std::iter::once((NO_PREFERENCE.to_string(), Effect::Harness(None)))
            .chain(self.harnesses().into_iter().map(|h| (h.to_string(), Effect::Harness(Some(h)))))
            .collect();
        let has = |e: &Effect| matches!(e, Effect::Harness(Some(h)) if *h == self.store.harness);
        let sel = items.iter().position(|(_, e)| has(e)).unwrap_or(0);
        self.input = Input::choose("preferred harness?", Kind::Harness, items, sel);
    }

    /// `H` on a model, or in `f`'s grid (`back`, its box): the harnesses that have the model
    /// `key`, to run it on one, as `x` lists them, after "any", with the cursor on the one it has.
    fn ask_via(&mut self, key: &str, back: Option<&str>) {
        let Some(m) = self.data.models.iter().find(|m| m.key == key) else { return };
        match self.via_list(key, back, Kind::Via) {
            Some(list) => self.input = list,
            None => self.refuse(format!("no harness has {}, Via shows where you have access", m.name)),
        }
    }

    /// `ask_via`'s list, of `kind`, none when no harness has the model.
    fn via_list(&self, key: &str, back: Option<&str>, kind: Kind) -> Option<Input> {
        let m = self.data.models.iter().find(|m| m.key == key)?;
        // With its harness: llama.cpp's command starts with the binary this machine has, which is not its name.
        let cmds: Vec<_> =
            crate::data::vias().filter_map(|h| Some((h, launch_cmd(m, h, &self.data.harness)?))).collect();
        if cmds.is_empty() {
            return None;
        }
        let via = |h: Option<String>| Effect::Via(key.to_string(), h, back.map(String::from));
        // The harness `any` starts it on, in recommend one whose price fits the tier, as `x` there
        // does, found by its command's first word as `x` finds it.
        let capped = back.is_none().then(|| self.capped(m)).flatten();
        let any = start_cmd(&self.store, capped.as_ref().unwrap_or(m), None, &[], &self.data.harness);
        let any = match cmds.iter().find(|(_, c)| any.as_ref().is_some_and(|a| a[0] == c[0])) {
            Some((h, _)) => format!("any harness (default: {h})"),
            None => ANY_HARNESS.to_string(),
        };
        let items: Vec<_> = std::iter::once((any, via(None)))
            .chain(cmds.into_iter().map(|(h, _)| (h.to_string(), via(Some(h.to_string())))))
            .collect();
        let has = |e: &Effect| matches!(e, Effect::Via(_, h, _) if h.as_deref() == self.store.runs_on(key));
        let sel = items.iter().position(|(_, e)| has(e)).unwrap_or(0);
        Some(Input::choose(format!("harness for {}?", m.name), kind, items, sel))
    }

    /// `f`'s grid for the model `key`, opened on the box of `slot`: where `f` starts, and where
    /// `H`'s list came from.
    fn fav_at(&mut self, key: &str, slot: &str) {
        // Named after the model, as every list of one model's is.
        let name = self.data.models.iter().find(|m| m.key == key).map_or("", |m| &m.name);
        self.input = Input::choose(format!("{name}: favorite for which tasks?"), Kind::Fav, vec![], 0);
        self.relist(key, slot, None);
    }

    /// Enter on a task written in recommend, on its line (`task_enter`).
    fn new_task(&mut self) -> Option<Effect> {
        let Input::Task(e) = std::mem::replace(&mut self.input, Input::None) else { return None };
        let (effect, back) = self.task_enter(e, None);
        if let Some(e) = back {
            self.input = Input::Task(e);
        }
        effect
    }

    /// Enter on a task written in `f`'s grid for the model `key` (`task_enter`), the list staying
    /// open on it.
    fn edited(&mut self, key: &str, e: Edit) -> Option<Effect> {
        let (effect, back) = self.task_enter(e, Some(key));
        if let (Some(e), Input::Choose { list, .. }) = (back, &mut self.input) {
            list.edit = Some(e);
        }
        effect
    }

    /// Enter on a task written in recommend, or in `f`'s grid for the model `key`: its name and
    /// what it is about, together. In the name it goes on to what the task is about once the name
    /// can be, and there saves both or neither. A new task named as one there is, with nothing
    /// written about it, goes to that one. The edit comes back when writing goes on, with why
    /// enter did not take it.
    fn task_enter(&mut self, mut e: Edit, key: Option<&str>) -> (Option<Effect>, Option<Edit>) {
        let (Some((name, about)), What::Task { was, about: on_about, .. }) = (e.fields(), &e.what) else {
            return (None, Some(e));
        };
        let (name, about, was, on_about) = (name.to_string(), about.to_string(), was.clone(), *on_about);
        let done = match self.named(&e) {
            Named::Nothing => Ok(None),
            Named::Taken(name) => Ok(self.go_to_named(key, &name)),
            Named::Wrong(err) => Err((false, err)),
            Named::Next if !on_about => {
                e.switch();
                return (None, Some(e));
            }
            Named::Next => match (was, key) {
                (Some(was), _) => self.save_task(&was, &name, &about).map(|saved| {
                    let name = saved?;
                    // `f`'s grid on it, on the box the cursor was on.
                    if let Some(key) = key {
                        let col = self.open_list().map_or(0, |l| l.col);
                        self.relist(key, &box_slot(&name, col), None);
                    }
                    Some(Effect::Save)
                }),
                (None, Some(key)) => Ok(self.fav_task(key, &name, &about)),
                (None, None) => self.add_task(&name, &about),
            },
        };
        match done {
            Ok(effect) => (effect, None),
            Err((on_about, err)) => {
                e.fail(on_about, err);
                (None, Some(e))
            }
        }
    }

    /// A task of your own added in recommend, named `name` and about `about`, which it needs, as
    /// agents choose it by that and it has no model yet: `d` on its tiers gives it some.
    fn add_task(&mut self, name: &str, about: &str) -> Result<Option<Effect>, (bool, String)> {
        let name = crate::store::task_name(name).map_err(|e| (false, e))?;
        if about.trim().is_empty() {
            return Err((true, "write what the task is about to add it".into()));
        }
        self.store.set_about(&name, about);
        self.back_on(Some(name.clone()));
        self.task_sel = 0;
        self.report(Ok(format!("added {name}, press d on a tier to choose its model")));
        Ok(Some(Effect::Save))
    }

    /// What enter in a task's name comes to. A task of your own that an agent renamed or deleted
    /// meanwhile is no task to save.
    fn named(&self, e: &Edit) -> Named {
        let (Some((name, about)), What::Task { was, .. }) = (e.fields(), &e.what) else { return Named::Next };
        if let Some(was) = was.as_deref().filter(|w| !self.store.custom_tasks().contains(w)) {
            return Named::Wrong(format!("{was} was renamed or deleted meanwhile"));
        }
        if was.is_none() && name.trim().is_empty() && about.trim().is_empty() {
            return Named::Nothing;
        }
        match crate::store::task_name(name) {
            Err(err) => Named::Wrong(err),
            Ok(n) if was.as_ref() == Some(&n) || !self.store.has_task(&n) => Named::Next,
            // A new task named as one there is, with nothing written about it, is that one.
            Ok(n) if was.is_none() && about.trim().is_empty() => Named::Taken(n),
            Ok(n) => Named::Wrong(format!("a task named {n} already exists")),
        }
    }

    /// The task named `name`, there already, gone to: in `f`'s grid for the model `key` its row,
    /// on the box the model has there, its tiers keeping their favorites, else in recommend.
    fn go_to_named(&mut self, key: Option<&str>, name: &str) -> Option<Effect> {
        match key {
            Some(key) => {
                let mut slots = crate::store::task_slots(name);
                let slot = slots.find(|s| self.store.favorite(s) == Some(key)).unwrap_or(name.to_string());
                self.relist(key, &slot, None);
            }
            None => _ = self.go_to_task(name),
        }
        None
    }

    /// Recommend's cursor to the task named `name` when there is one, saying it is there already.
    fn go_to_task(&mut self, name: &str) -> bool {
        let mut names = TASKS.iter().map(|t| t.name).chain(self.store.custom_tasks());
        let Some(at) = names.position(|t| t == name) else { return false };
        self.task_to(at);
        self.task_sel = 0;
        self.report(Err(format!("a task named {name} already exists")));
        true
    }

    /// The row of recommend whose task is written under the grid: a task of your own's, none once
    /// that task is gone, and `+ new task`'s, the last, for a new one.
    pub fn edit_row(&self) -> Option<usize> {
        let Input::Task(Edit { what: What::Task { was, .. }, .. }) = &self.input else { return None };
        let own = self.store.custom_tasks();
        match was {
            Some(t) => own.iter().position(|x| x == t).map(|at| TASKS.len() + at),
            None => Some(TASKS.len() + own.len()),
        }
    }

    /// Why `T` does not edit the built-in `task`.
    fn built_in(&self, task: &str) -> String {
        format!("{task} is built in, {} only works on a task you added", self.key_of('T'))
    }

    /// The task of your own whose name recommend's cursor is on.
    fn own_name(&self) -> Option<&str> {
        self.custom_at().filter(|_| self.among.is_none() && self.task_sel == 0)
    }

    /// Recommend's cursor back on the task of your own it was `on`, after a change to them: they
    /// are in order of name, so one added, renamed or gone moves the others.
    fn back_on(&mut self, on: Option<String>) {
        if let Some(at) = on.and_then(|t| self.store.custom_tasks().iter().position(|x| *x == t)) {
            self.task_cur = TASKS.len() + at;
        }
    }

    /// `f`'s open grid made again for the model `key`, with the cursor on the box of `slot`,
    /// where `edit` goes on writing.
    fn relist(&mut self, key: &str, slot: &str, edit: Option<Edit>) {
        let fresh = self.fav_items(key);
        let (task, col) = slot_box(slot);
        let at = fresh.iter().position(|(_, e)| matches!(e, Effect::Fav(_, t) if t == task)).unwrap_or(0);
        if let Input::Choose { kind: Kind::Fav, items, list, .. } = &mut self.input {
            *items = fresh;
            *list = List { sel: at, top: list.top, col, edit, ..Default::default() };
        }
        self.snap_fav_col();
    }

    /// Whether an entry of a list is being written, when every key is its text's.
    fn editing(&self) -> bool {
        self.open_list().is_some_and(|l| l.edit.is_some())
    }

    /// Keys while an entry of `f`'s grid, or the folder on a harness of `x`'s list, is written in place.
    fn edit_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Effect> {
        let Input::Choose { items, list, .. } = &mut self.input else { return None };
        match code {
            KeyCode::Esc => list.edit = None,
            KeyCode::Enter if matches!(list.edit, Some(Edit { what: What::Dir(..), .. })) => {
                let e = list.edit.as_mut()?;
                // On a folder tab is on, enter takes it, as in a shell: the next one opens.
                if let What::Dir(_, more, on @ Some(_)) = &mut e.what {
                    (*on, _) = (None, more.clear());
                    return None;
                }
                let What::Dir(cmd, ..) = &e.what else { return None };
                // No path is this folder, the one the entry started from.
                let text = if e.text.trim().is_empty() { self.dir.as_str() } else { e.text.as_str() };
                let dir = std::fs::canonicalize(crate::data::expand(text)).ok().filter(|p| p.is_dir());
                let Some(dir) = dir.map(|d| d.to_string_lossy().into_owned()) else {
                    e.err = Some(format!("{text} is not a folder"));
                    return None;
                };
                // Said here, the path still there to change, and not once the list is gone.
                if crate::data::splits(&dir) {
                    e.err = Some("Windows Terminal cannot open a folder with ; in its name".into());
                    return None;
                }
                let launch = Effect::LaunchIn(dir, cmd.clone());
                self.input = Input::None;
                return Some(launch);
            }
            // As a shell: the folder's name as far as it goes, and the ones it could be.
            // Tab is on the first of them at once and then goes through them, back tab the other
            // way, past the last to the first.
            KeyCode::Tab | KeyCode::BackTab => {
                let e = list.edit.as_mut()?;
                e.switch();
                if let What::Dir(_, more, on) = &mut e.what {
                    if more.is_empty() {
                        (e.text, *more) = crate::data::complete(&e.text);
                    }
                    if !more.is_empty() {
                        // What the folder's name stands after: the one tab was on goes, else the
                        // part they all start with.
                        let base = match *on {
                            Some(i) => e.text.len() - more[i].len() - 1,
                            None => e.text.rfind('/').map_or(0, |i| i + 1),
                        };
                        let (n, back) = (more.len(), code == KeyCode::BackTab);
                        let next = match *on {
                            Some(i) => (i + if back { n - 1 } else { 1 }) % n,
                            None => {
                                if back {
                                    n - 1
                                } else {
                                    0
                                }
                            }
                        };
                        e.text.truncate(base);
                        e.text.push_str(&more[next]);
                        e.text.push('/');
                        *on = Some(next);
                    }
                    (e.cur, e.err) = (e.text.len(), None);
                }
            }
            KeyCode::Enter => {
                // The model the list is for, which its last entry holds.
                let Some((_, Effect::NewTask(key))) = items.last() else { return None };
                let (key, e) = (key.clone(), list.edit.take()?);
                return self.edited(&key, e);
            }
            _ => {
                let e = list.edit.as_mut()?;
                e.err = None;
                // A path's words end at `/`, so ^w cuts one folder and not the path, and what
                // tab found was for the text as it was.
                if let What::Dir(_, more, on) = &mut e.what {
                    (*on, _) = (None, more.clear());
                    edit_by(&mut e.text, &mut e.cur, code, mods, |_| true, |c| c == '/' || c.is_whitespace());
                    return None;
                }
                e.key(code, mods);
            }
        }
        None
    }

    /// A new task named in `f`'s grid for the model `key`, which has it at high, as that takes
    /// any price, so agents can use it at once.
    fn fav_task(&mut self, key: &str, name: &str, about: &str) -> Option<Effect> {
        let name = crate::store::task_name(name).ok()?;
        let slot = box_slot(&name, BOXES - 1);
        // Recommend's cursor stays on the task it was on, which a new one before it would move.
        let on = self.custom_at().map(String::from);
        self.store.set_about(&name, about);
        let saved = self.fav(key, &slot);
        self.back_on(on);
        self.relist(key, &slot, None);
        saved.or((!about.trim().is_empty()).then_some(Effect::Save))
    }

    /// The task of your own `was` named `name` and about `about`, both saved or neither: the name
    /// the task has then when either changed. An error says why, and whether about what it is
    /// about. A task with no model has only that, so it is not emptied: `D` deletes the task,
    /// asking first. Recommend's cursor stays on the task it was on.
    fn save_task(&mut self, was: &str, name: &str, about: &str) -> Result<Option<String>, (bool, String)> {
        let name = crate::store::task_name(name).map_err(|e| (false, e))?;
        if about.trim().is_empty() && !self.store.tasks_for_agents().contains(&was) {
            let d = self.key_of('D');
            return Err((
                true,
                format!("a task with no model keeps its description, {d} in recommend deletes the task"),
            ));
        }
        let renamed = name != was;
        if renamed {
            let on = self.custom_at().map(|t| if t == was { name.clone() } else { t.to_string() });
            self.store.rename_task(was, &name).map_err(|e| (false, e))?;
            self.back_on(on);
            // Its line is kept by name.
            self.rebuild_in_place();
        }
        let before = self.store.about(&name).map(String::from);
        self.store.set_about(&name, about);
        let now = self.store.about(&name);
        let mut said = if renamed { format!("{was} renamed to {name}") } else { name.clone() };
        match now {
            _ if now == before.as_deref() && !renamed => return Ok(None),
            _ if now == before.as_deref() => {}
            Some(now) => said += &format!(": {now}"),
            None if renamed => said += ", with no description now",
            None => said += " has no description now",
        }
        self.report(Ok(said));
        Ok(Some(name))
    }

    /// The open dropdown's or choice list's cursor and search.
    pub fn open_list(&self) -> Option<&List> {
        match &self.input {
            Input::Menu { list, .. } | Input::Choose { list, .. } => Some(list),
            _ => None,
        }
    }

    /// The cursor and length of the open dropdown or choice list (`o`, `x`), whose moves take the
    /// table's vim motions.
    fn list(&mut self) -> Option<(&mut usize, usize)> {
        match &mut self.input {
            Input::Menu { items, list, .. } => Some((&mut list.sel, items.len())),
            Input::Choose { items, list, .. } => Some((&mut list.sel, items.len())),
            _ => None,
        }
    }

    /// `wrap`: a step from an end goes round to the other, as `j k` do; the wheel and a page
    /// stop there.
    fn move_by(&mut self, n: isize, wrap: bool) {
        let go = |i: usize, len: usize| {
            if wrap { step(i, n, len) } else { i.saturating_add_signed(n).min(len.saturating_sub(1)) }
        };
        if let Some((sel, len)) = self.list() {
            *sel = go(*sel, len);
        } else if self.view == View::Table {
            self.select(go(self.selected(), self.rows.len()));
        } else if self.view == View::Help {
            self.help_sel = go(self.help_sel, help_rows().count());
        } else if self.view == View::Compare {
            self.compare_sel = go(self.compare_sel, self.marked_shown);
        } else if self.view == View::Recommend {
            // The `from` line comes before your preferred harness, that before the first task's
            // name, then its tiers, each a line, and so on to `+ new task` after the last.
            let lines = 1 + TIERS.len();
            let at = match self.among {
                Some(PREFERRED) => 1,
                Some(_) => 0,
                None => 2 + self.task_cur * lines + self.task_sel,
            };
            match go(at, 3 + self.task_count() * lines) {
                0 => self.among = Some(self.among_on()),
                1 => self.among = Some(PREFERRED),
                t => {
                    self.task_to((t - 2) / lines);
                    self.task_sel = (t - 2) % lines;
                }
            }
        } else {
            self.scroll = self.scroll.saturating_add_signed(n.clamp(i16::MIN as isize, i16::MAX as isize) as i16);
        }
    }

    /// `n` `N`: the cursor to the `n`th next match of the panel's search, the `n`th previous
    /// for a negative `n`, round again past either end, and 0 to the first.
    fn next_hit(&mut self, n: isize) {
        if !self.overlay_search() {
            return self.refuse("n and N move between matches in a panel, the table's / filter shows only matches");
        }
        if self.overlay_query.is_empty() {
            return self.refuse("no search yet, / searches first");
        }
        // `?`'s are its rows, as drawn, which are what is underlined.
        if self.view == View::Help {
            let (lines, rows) = crate::tui::help(self);
            let has = |&l: &usize| !found(&lines[l].to_string(), &self.overlay_query).is_empty();
            let stops: Vec<usize> = (0..rows.len()).filter(|&i| has(&rows[i])).collect();
            let Some(last) = stops.len().checked_sub(1) else {
                return self.refuse(format!("no key matches {}", self.overlay_query));
            };
            let cur = self.help_sel;
            let at = match n {
                0 => 0,
                1.. => stops.iter().position(|&s| s > cur).unwrap_or(0),
                _ => stops.iter().rposition(|&s| s < cur).unwrap_or(last),
            };
            let at = round(at, n, stops.len());
            self.help_sel = stops[at];
            self.status = format!("match {} of {}", at + 1, stops.len());
            return;
        }
        if self.view != View::Recommend {
            self.hit = (if n == 0 { 0 } else { self.hit.0 + n }, true);
            return;
        }
        // Recommend's are its tasks' names and the models on their tiers' lines, in order.
        let has = |s: &str| !found(s, &self.overlay_query).is_empty();
        let mut stops = vec![];
        let names: Vec<&str> = TASKS.iter().map(|t| t.name).chain(self.store.custom_tasks()).collect();
        for (t, name) in names.into_iter().enumerate() {
            stops.extend(has(name).then_some((t, 0)));
            let picks = self.tier_picks(t);
            let boxes = (1..).zip(picks);
            stops.extend(boxes.filter(|(_, p)| p.is_some_and(|(m, _)| has(&m.name))).map(|(b, _)| (t, b)));
        }
        let Some(last) = stops.len().checked_sub(1) else {
            return self.refuse(format!("no task or model matches {}", self.overlay_query));
        };
        // On the `from` line, before the first task, `n` goes to the first and `N` the last.
        let cur = self.among.is_none().then_some((self.task_cur, self.task_sel));
        let at = match (n, cur) {
            (0, _) | (1.., None) => 0,
            (..0, None) => last,
            (1.., Some(c)) => stops.iter().position(|&s| s > c).unwrap_or(0),
            (_, Some(c)) => stops.iter().rposition(|&s| s < c).unwrap_or(last),
        };
        let at = round(at, n, stops.len());
        let (t, b) = stops[at];
        self.task_to(t);
        self.task_sel = b;
        self.rec_col = if b == 0 { NAME_CELL } else { MODEL_CELL };
        self.status = format!("match {} of {}", at + 1, stops.len());
    }

    /// `n` `N` in a list: the cursor to the `n`th next match of its search, as in a panel.
    fn list_hit(&mut self, n: isize) {
        let (list, names, any) = match &mut self.input {
            Input::Menu { items, list, .. } => (list, names(items), true),
            Input::Choose { items, list, .. } => (list, names(items), false),
            _ => return,
        };
        if list.query.is_empty() {
            return self.refuse("no search yet, / searches first");
        }
        if list.no_match(names.iter().copied(), any) {
            let why = format!("nothing matches {}", list.query);
            return self.refuse(why);
        }
        list.hit(&names, any, n);
    }

    /// A click is on its entry: a list's search being typed is kept, as enter keeps it, and one
    /// that matches nothing, under which enter picks nothing, goes, so the click picks.
    fn drop_dead_search(&mut self) {
        let (list, names, any) = match &mut self.input {
            Input::Menu { items, list, .. } => (list, names(items), true),
            Input::Choose { items, list, .. } => (list, names(items), false),
            _ => return,
        };
        (list.typing, list.cur) = (false, 0);
        if list.no_match(names, any) {
            list.query.clear();
        }
    }

    /// Recommend's cursor to task `t`, on the name or the tier it was on, and on `+ new task`
    /// on that, which has no tiers.
    fn task_to(&mut self, t: usize) {
        (self.among, self.task_cur) = (None, t);
        if self.on_new_task() {
            self.task_sel = 0;
        }
    }

    fn go_to(&mut self, row: usize) {
        if let Some((sel, len)) = self.list() {
            *sel = row.min(len.saturating_sub(1));
        } else if self.view == View::Table {
            self.select(row);
        } else if self.view == View::Help {
            self.help_sel = row.min(help_rows().count() - 1);
        } else if self.view == View::Compare {
            self.compare_sel = row.min(self.marked_shown.saturating_sub(1));
        } else if self.view == View::Recommend {
            self.task_to(row.min(self.task_count()));
        } else {
            self.scroll = row.min(u16::MAX as usize) as u16;
        }
    }

    /// Whether `col`'s header offers its dropdown now: a task's columns do not while a task is
    /// picked, when `open_menu` refuses them.
    pub fn menu(&self, col: usize) -> bool {
        has_menu(col) && !(self.task.is_some() && TASK_COLS.contains(&col))
    }

    /// Open the dropdown of the column under the cursor, on the entry in effect.
    fn open_menu(&mut self) {
        // A task's line is drawn from its score, so its columns show that.
        if self.task.is_some() && TASK_COLS.contains(&self.col) {
            let c = self.key_of('c');
            return self.refuse(format!("a task is in use, so this column shows its score, {c} clears the task"));
        }
        let (items, picked) = self.menu_items(self.col);
        self.input = Input::Menu { col: self.col, items, list: List::at(picked.map_or(0, |i| i + 1)) };
    }

    /// `c`: the search, bounds, task, `S` `F` `E` and the dropdowns' entries picked and left out
    /// gone, which the store keeps for the CLI, so it saves when there were any.
    fn clear_filters(&mut self) -> Option<Effect> {
        let save = self.filters_exclude();
        self.query.clear();
        self.clear_left_out();
        self.drop_benches(true);
        self.drop_task();
        self.only = None;
        self.rebuild();
        save.then_some(Effect::Save)
    }

    /// The open list closed with its search, as a click outside it closes it.
    fn close_list(&mut self) -> Option<Effect> {
        if let Input::Menu { list, .. } | Input::Choose { list, .. } = &mut self.input {
            (list.typing, list.cur) = (false, 0);
            list.query.clear();
        }
        self.input_key(KeyCode::Esc, KeyModifiers::NONE)
    }

    /// The task gone, and the sort it set back to the default: whether there was one.
    fn drop_task(&mut self) -> bool {
        let had = self.task.take().is_some();
        if had {
            (self.sort_col, self.descending) = shown_sort(&self.store.hide);
        }
        had
    }

    /// A click on a filter's ×: that filter gone, as `c` takes them all. A dropdown's is saved
    /// here, and a bound as `rebuild` keeps it (`take_bounds_changed`).
    fn drop_filter(&mut self, f: Filter) -> Option<Effect> {
        use crate::view::Pick;
        let s = &mut self.store;
        match f {
            Filter::Query => self.query.clear(),
            Filter::Task => drop(self.drop_task()),
            Filter::Pick(Pick::Dev) => s.dev_pick.clear(),
            Filter::Pick(Pick::Price) => s.price_pick = None,
            Filter::Pick(Pick::Via) => s.via_pick.clear(),
            Filter::Pick(Pick::DevNot) => s.dev_not.clear(),
            Filter::Pick(Pick::PriceNot) => s.price_not = None,
            Filter::Pick(Pick::ViaNot) => s.via_not.clear(),
            // That entry alone, as the dropdown's space or `e` on it takes it back.
            Filter::Entry(p, i) => {
                let l = match p {
                    Pick::Dev => &mut s.dev_pick,
                    Pick::Via => &mut s.via_pick,
                    Pick::DevNot => &mut s.dev_not,
                    _ => &mut s.via_not,
                };
                if i < l.len() {
                    l.remove(i);
                }
            }
            Filter::Bound(col, min) => self.bounds.retain(|&(c, lo, _)| c != col || lo.is_finite() != min),
        }
        // The price was the one on Via's harnesses, which `reprice` rebuilds with.
        if matches!(f, Filter::Pick(Pick::Via | Pick::ViaNot) | Filter::Entry(Pick::Via | Pick::ViaNot, _)) {
            self.reprice();
        } else {
            self.rebuild();
        }
        matches!(f, Filter::Pick(_) | Filter::Entry(..)).then_some(Effect::Save)
    }

    /// The entries of `col`'s dropdown, each with how many models it would show, and the one
    /// in effect, counted from the first entry after "all".
    fn menu_items(&self, col: usize) -> (Vec<(String, usize)>, Option<usize>) {
        let ms: Vec<(usize, &Model)> = self.filtered(col).collect();
        let benches = col_benches(col);
        // The first entry of a task's dropdown counts the models with the task's score.
        let scored = numeric(col).filter(|_| benches.is_some());
        let first = scored.map_or(ms.len(), |c| ms.iter().filter(|(_, m)| (c.get)(m).is_some()).count());
        let (mut items, picked) = if let Some((_, benches)) = &benches {
            // How many models each benchmark scored.
            let count = |b: &str| ms.iter().filter(|(_, m)| m.picked(b).is_some()).count();
            let picked = self.col_bench(col).and_then(|b| benches.iter().position(|x| *x == b));
            (benches.iter().map(|&b| (bench_label(b), count(b))).collect(), picked)
        } else if col == 1 || col == VIA {
            let by_dev = col == 1;
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            // The harnesses, then `DOWNLOAD`.
            let labels = ms.iter().flat_map(|&(_, m)| if by_dev { m.devs().collect() } else { self.via_labels(m) });
            for l in labels.filter(|l| !l.is_empty()) {
                *counts.entry(l).or_default() += 1;
            }
            // Countries, then developers, each A-Z whatever their case, so xAI comes before Z.ai;
            // harnesses with the most models first, where the stable sort keeps ties A-Z.
            let mut names: Vec<(String, usize)> = counts.into_iter().map(|(d, n)| (d.to_string(), n)).collect();
            if by_dev {
                let countries: std::collections::HashSet<&str> = ms.iter().map(|(_, m)| m.country.as_str()).collect();
                names.sort_by_key(|(d, _)| (!countries.contains(d.as_str()), d.to_lowercase()));
            } else {
                names.sort_by_key(|(h, n)| (h == DOWNLOAD, Reverse(*n)));
            }
            let current = if col == 1 { &self.store.dev_pick } else { &self.store.via_pick };
            let picked = current.first().and_then(|d| names.iter().position(|(x, _)| x == d));
            (names, picked)
        } else {
            let items = LEVELS
                .iter()
                .enumerate()
                .map(|(l, &e)| {
                    (level_label(l), ms.iter().filter(|&&(i, _)| self.val(i, PRICE).is_some_and(|c| c <= e)).count())
                })
                .collect();
            (items, self.price_level())
        };
        items.insert(0, (benches.as_ref().map_or("all".into(), |b| bench_label(b.0)), first));
        // The entry a task column shows already keeps the bounds on it: it counts what the table shows.
        if benches.is_some() {
            items[picked.map_or(0, |i| i + 1)].1 =
                self.filtered(usize::MAX).filter(|&(i, _)| self.val(i, col).is_some()).count();
        }
        (items, picked)
    }

    fn toggle_mark(&mut self) {
        let Some(key) = self.current().map(|m| m.key.clone()) else { return };
        self.store.toggle_marked(&key);
        self.rebuild_in_place();
    }

    pub fn key(&mut self, mut k: KeyEvent) -> Option<Effect> {
        if std::mem::take(&mut self.ended) {
            return None;
        }
        // Where letters run as keys, the one pressed is the default key of the action you put on
        // it, and one whose action you moved is no key.
        if let KeyCode::Char(c) = k.code
            && !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && self.keys_run()
        {
            k.code = self.unbound(c).map_or(KeyCode::Null, KeyCode::Char);
        }
        let effect = self.on_key(k);
        self.snap_fav_col();
        self.follow();
        effect
    }

    /// `f`'s cursor off a box it cannot tick, where `j` `k` `]` `[` or a cleared favorite leave
    /// it: to the nearest open one before it, else after it, `high`'s at worst, which is always open.
    fn snap_fav_col(&mut self) {
        let open = self.fav_open();
        if let Input::Choose { kind: Kind::Fav, list, .. } = &mut self.input {
            let col = list.col.min(BOXES - 1);
            list.col = (0..=col).rev().chain(col..BOXES).find(|&c| open[c]).unwrap_or(BOXES - 1);
        }
    }

    /// Whether letters run as keys, and are not typed into a search, a note, a bound or an entry.
    fn keys_run(&self) -> bool {
        matches!(
            self.input,
            Input::None
                | Input::Quit
                | Input::Upgrade
                | Input::Unfavorite
                | Input::Unexclude
                | Input::Reset
                | Input::DeleteTask(_)
        ) || self.open_list().is_some_and(List::idle)
    }

    /// What `!` lists: what the last refresh warned of.
    pub fn issues(&self) -> Option<String> {
        self.data.warning.clone()
    }

    /// Whether the last refresh warned of an issue that `z` has not silenced: the frame's `⚠`.
    pub fn loud(&self) -> bool {
        self.data.warning.as_ref().is_some_and(|w| w.split(crate::data::SEP).any(|i| !self.store.silenced.contains(i)))
    }

    /// The key the action with the default key `d` is on.
    pub fn key_of(&self, d: char) -> char {
        self.store.keys.get(&d).copied().unwrap_or(d)
    }

    /// The default key of the action on `c`: none when its own went to another key.
    fn unbound(&self, c: char) -> Option<char> {
        let keys = &self.store.keys;
        keys.iter().find(|&(_, &k)| k == c).map(|(&d, _)| d).or((!keys.contains_key(&c)).then_some(c))
    }

    /// What help, or the issues when they are open, were opened over.
    fn back(&mut self) -> &mut Option<(View, u16, String, isize)> {
        if self.view == View::Issues { &mut self.issues_back } else { &mut self.help_back }
    }

    /// Close help or the issues for what they were opened over, at its scroll and search.
    fn close_help(&mut self) {
        let (view, scroll, query, hit) = self.back().take().unwrap_or((View::Table, 0, String::new(), 0));
        (self.view, self.scroll, self.overlay_query, self.hit.0) = (view, scroll, query, hit);
    }

    /// `f` on what help or the issues were opened over, as it was, for drawing it behind them,
    /// which stay open.
    pub fn under_help(&mut self, f: impl FnOnce(&mut Self)) {
        let Some(mut back) = self.back().take() else { return };
        // A match help's search jumps to is help's to scroll to.
        let jump = std::mem::replace(&mut self.hit.1, false);
        let swap = |a: &mut Self, b: &mut (View, u16, String, isize)| {
            std::mem::swap(&mut a.view, &mut b.0);
            std::mem::swap(&mut a.scroll, &mut b.1);
            std::mem::swap(&mut a.overlay_query, &mut b.2);
            std::mem::swap(&mut a.hit.0, &mut b.3);
        };
        swap(self, &mut back);
        f(self);
        swap(self, &mut back);
        (self.hit.1, *self.back()) = (jump, Some(back));
    }

    /// Enter on the row of `?` under the cursor: a key waits for its new one, and one that keeps
    /// its key says so.
    fn help_enter(&mut self) -> Option<Effect> {
        let &(keys, _) = help_rows().nth(self.help_sel)?;
        if let Some(d) = bindable(keys) {
            self.input = Input::Bind { key: d, wrong: false };
        } else if keys.chars().count() == 1 {
            self.refuse(format!("{keys} is a symbol the table shows, not a key"));
        } else if keys.split(' ').any(|w| bindable(w.trim_end_matches(':')).is_some()) {
            self.refuse(format!("to change {keys}, change each key on its own row"));
        } else {
            self.refuse(format!("{keys} cannot be changed, only a letter or symbol key can"));
        }
        None
    }

    /// Key `code` pressed for the action with the default key `d`: the action takes it, and the
    /// one that was on it takes the key `d`'s had, as in a game's menu.
    fn bind(&mut self, d: char, code: KeyCode, mods: KeyModifiers) -> Option<Effect> {
        let k = match code {
            KeyCode::Esc => {
                self.input = Input::None;
                return None;
            }
            KeyCode::Char(c) if bindable_char(c) && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => c,
            _ => {
                self.input = Input::Bind { key: d, wrong: true };
                return None;
            }
        };
        self.input = Input::None;
        let old = self.key_of(d);
        let other = actions().filter(|&o| o != d).find(|&o| self.key_of(o) == k);
        for (a, key) in other.map(|o| (o, old)).into_iter().chain([(d, k)]) {
            if a == key {
                self.store.keys.remove(&a);
            } else {
                self.store.keys.insert(a, key);
            }
        }
        self.status = match other {
            Some(o) => format!("{k}: {}, and {old}: {}", action(d), action(o)),
            _ => format!("{k}: {}", action(d)),
        };
        Some(Effect::Save)
    }

    /// Whether `K` lists the status bar's keys: where nothing is typed or asked, as a question
    /// takes any key for its answer, and not in that list itself.
    pub fn lists_keys(&self) -> bool {
        self.input == Input::None || (self.open_list().is_some_and(List::idle) && !self.listing_keys())
    }

    /// Whether `K`'s list is open.
    fn listing_keys(&self) -> bool {
        matches!(self.input, Input::Choose { kind: Kind::Keys, .. })
    }

    /// Open `K`'s list of the status bar's `keys`, each as the bar has it and the key it presses,
    /// in place of what is open, which picking one or esc goes back to.
    pub fn list_keys(&mut self, keys: Vec<(String, Option<KeyCode>)>) {
        let items = keys.into_iter().map(|(hint, k)| (hint, Effect::Press(k))).collect();
        self.keys_from = std::mem::replace(&mut self.input, Input::choose("all keys", Kind::Keys, items, 0));
    }

    /// `f` on the app as it was when the question open was asked: `q` from what it keeps to go
    /// back to, the others from no input.
    pub fn as_asked<R>(&mut self, f: impl FnOnce(&App) -> R) -> R {
        let quit = self.input == Input::Quit;
        let from = if quit { std::mem::replace(&mut self.asked_from, Input::None) } else { Input::None };
        let asked = std::mem::replace(&mut self.input, from);
        let r = f(self);
        let from = std::mem::replace(&mut self.input, asked);
        if quit {
            self.asked_from = from;
        }
        r
    }

    /// Ask whether to quit, keeping what was open to go back to.
    fn ask_quit(&mut self) {
        self.asked_from = std::mem::replace(&mut self.input, Input::Quit);
    }

    /// Text pasted in the terminal: typed into the search, note or bound being written, and
    /// nothing anywhere else, where its letters would run as keys.
    pub fn paste(&mut self, text: &str) {
        if self.keys_run() || matches!(self.input, Input::Bind { .. }) {
            self.refuse("nothing to paste into: / searches, i writes a note");
            return;
        }
        // No line breaks, which would be enter.
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        // A search takes it in one go, so the table is filtered once and not at every letter.
        if let Input::Search { cur, .. } = &mut self.input {
            let at = std::mem::replace(cur, *cur + text.len());
            self.search_target().insert_str(at, &text);
            // As typed: a panel to its first match.
            if !self.overlay_search() {
                self.rebuild();
            } else if !text.is_empty() {
                self.next_hit(0);
            }
            return;
        }
        for c in text.chars() {
            self.input_key(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    /// The table's cursor follows the model picked in compare and recommend, so after esc you are
    /// on it. A selection in progress keeps the cursor, which is its end.
    fn follow(&mut self) {
        if !matches!(self.view, View::Compare | View::Recommend) || self.selecting() {
            return;
        }
        let Some(key) = self.current().map(|m| m.key.clone()) else { return };
        if let Some(n) = self.rows.iter().position(|&i| self.data.models[i].key == key) {
            self.select(n);
        }
    }

    fn on_key(&mut self, k: KeyEvent) -> Option<Effect> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return Some(Effect::Quit);
        }
        // A dropdown not being searched and a choice list take counts and motions too.
        let list = self.open_list().is_some_and(List::idle);
        if self.input != Input::None && !list {
            return self.input_key(k.code, k.modifiers);
        }
        // Alt with a letter is no key: it would run the action the letter had before you moved it.
        if k.modifiers.contains(KeyModifiers::ALT) && matches!(k.code, KeyCode::Char(_)) {
            return None;
        }
        self.status.clear();
        self.failed = false;
        let mut count = std::mem::take(&mut self.count);
        let g_pending = self.g_pending.take();
        // Digits are a count, except a leading 0, as in vim.
        if let KeyCode::Char(c) = k.code
            && !ctrl
            && let Some(d) = c.to_digit(10).filter(|&d| d > 0 || count > 0)
        {
            self.count = (count * 10 + d as usize).min(99_999);
            return None;
        }
        // `g` waits for a second one: `gg` goes to the top, `3gg` to row 3.
        if k.code == KeyCode::Char('g') && !ctrl {
            match g_pending {
                Some(pending) => count = pending,
                None => {
                    self.g_pending = Some(count);
                    return None;
                }
            }
        }
        let n = count.max(1) as isize;
        let half = (self.page / 2).max(1) as isize;
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => self.move_by(n, true),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-n, true),
            KeyCode::PageDown => self.move_by(n * half * 2, false),
            KeyCode::PageUp => self.move_by(-n * half * 2, false),
            KeyCode::Char(')') => self.move_by(n * half, false),
            KeyCode::Char('(') => self.move_by(-n * half, false),
            KeyCode::Char('d') if ctrl => self.move_by(n * half, false),
            KeyCode::Char('u') if ctrl => self.move_by(-n * half, false),
            KeyCode::Char('g') if count > 0 => self.go_to(count - 1),
            // Recommend's top is its `from` line, as `k` from the first task; `1gg` is that task.
            KeyCode::Home | KeyCode::Char('g') if self.view == View::Recommend && !list => {
                self.among = Some(self.among_on());
            }
            KeyCode::Home | KeyCode::Char('g') => self.go_to(0),
            KeyCode::End | KeyCode::Char('G') => self.go_to(usize::MAX),
            // ^e is not `e`: only the keys above take ctrl.
            KeyCode::Char(_) if ctrl => {}
            // `0 _ $` go to the first and the last box of a row of f's grid that can be ticked.
            KeyCode::Char(c @ ('0' | '_' | '$')) if self.choosing_favs() => {
                let open = self.fav_open();
                let to = if c == '$' { open.iter().rposition(|&o| o) } else { open.iter().position(|&o| o) };
                if let (Some(to), Input::Choose { list, .. }) = (to, &mut self.input) {
                    list.col = to;
                }
            }
            // `h l` move along the boxes of a row of f's grid that can be ticked, and round from
            // its ends, as along recommend's line.
            KeyCode::Char('h' | 'l') | KeyCode::Left | KeyCode::Right if self.choosing_favs() => {
                let back = matches!(k.code, KeyCode::Char('h') | KeyCode::Left);
                let open = self.fav_open();
                if let Input::Choose { list, .. } = &mut self.input {
                    let col = list.col;
                    let ahead: Vec<usize> = if back {
                        (0..col).rev().chain((col + 1..BOXES).rev()).collect()
                    } else {
                        (col + 1..BOXES).chain(0..col).collect()
                    };
                    if let Some(&c) = ahead.iter().filter(|&&c| open[c]).take(n.unsigned_abs()).last() {
                        list.col = c;
                    }
                }
            }
            KeyCode::Char(c @ (']' | '['))
                if self.choosing_favs()
                    || self.choosing_cols()
                    || matches!(self.input, Input::Choose { kind: Kind::Bench, .. } | Input::Menu { .. }) =>
            {
                self.jump_ticked(if c == ']' { n } else { -n })
            }
            KeyCode::Char(c @ ('n' | 'N')) if list => self.list_hit(if c == 'n' { n } else { -n }),
            KeyCode::Char('K') if self.lists_keys() => return Some(Effect::Keys),
            _ if list => return self.input_key(k.code, k.modifiers),
            _ => return self.table_key(k.code, n),
        }
        None
    }

    /// The wheel scrolls whatever `j k` move and sideways moves the column cursor; a click
    /// selects a row, and a double click opens what its cell shows: the details from the name or
    /// the developer, a harness in Via, as `x` does, from a number the page it comes from, and
    /// the note to write, as `i` does;
    /// a click on a header sorts by it, as `s` does, and on its ▾ opens the dropdown. A click on
    /// an entry does what enter does: in a dropdown and `f`'s tasks it toggles the entry and the
    /// list stays open until a click outside; in the other choice lists it picks the entry. In
    /// compare and recommend a click moves the cursor to the model or task, and a double click
    /// does what enter does.
    pub fn mouse(&mut self, m: Mouse) -> Option<Effect> {
        // A click is no key typed for the task that was ended.
        self.ended = false;
        let effect = self.on_mouse(m);
        self.snap_fav_col();
        self.follow();
        effect
    }

    fn on_mouse(&mut self, m: Mouse) -> Option<Effect> {
        if let Mouse::Key(code) = m {
            return self.on_key(code.into());
        }
        // A filter's × first leaves what is open or typed, as a click anywhere else does: a list
        // closes, a search is kept as enter keeps it, anything else goes as esc takes it. Then
        // the filter goes, where the table is all that is left.
        if let Mouse::Unfilter(f, _) = m {
            if self.open_list().is_some() {
                self.close_list();
            } else if self.input != Input::None {
                let search = matches!(self.input, Input::Search { .. });
                self.input_key(if search { KeyCode::Enter } else { KeyCode::Esc }, KeyModifiers::NONE);
            }
            // Where it is drawn: the table, and recommend, whose `from` line says them too.
            let shown = matches!(self.view, View::Table | View::Recommend) && self.input == Input::None;
            return if shown { self.drop_filter(f) } else { None };
        }
        // A prompt over the panel and the panel's filter take an esc of their own first. The
        // details' search is their own, the compare they were opened from getting its back as
        // esc leaves them. An entry or a note being written is only left, its panel staying open.
        let writing = self.editing() || matches!(self.input, Input::Note { .. } | Input::Task(_) | Input::Cap { .. });
        if m == Mouse::Close && !writing {
            if self.input != Input::None {
                self.on_key(KeyCode::Esc.into());
            }
            if self.overlay_search() {
                self.overlay_query.clear();
            }
            return self.on_key(KeyCode::Esc.into());
        }
        // A prompt keeps the wheel still, and a click anywhere else leaves it as esc does: an
        // entry or a note being written, a bound, and what `q`, `U`, `D` and `X` ask. One on the
        // note being written or on the status bar's prompt is no click here (`tui::hit`). A search
        // is kept as enter keeps it, and the click is then on what it found.
        if self.editing() || (self.input != Input::None && self.open_list().is_none()) {
            let search = matches!(self.input, Input::Search { .. });
            match m {
                Mouse::Scroll(_) | Mouse::Cols(_) => return None,
                _ if search => drop(self.input_key(KeyCode::Enter, KeyModifiers::NONE)),
                _ => return self.input_key(KeyCode::Esc, KeyModifiers::NONE),
            }
        }
        let m = match m {
            // The cell of a scroll bar the cursor is at already: nowhere to go, where a count of
            // none would be one step.
            Mouse::Page(0) | Mouse::Across(0) => return None,
            Mouse::Page(n) => Mouse::Scroll(n),
            Mouse::Across(n) => Mouse::Cols(n),
            m => m,
        };
        let typing = self.open_list().is_some_and(|l| l.typing);
        let list = self.open_list().is_some();
        // As a key does, and not under a prompt either.
        if self.input == Input::None || (list && !typing) {
            self.status.clear();
            self.failed = false;
            (self.count, self.g_pending) = (0, None);
        }
        if let Mouse::Scroll(n) = m {
            if list || self.input == Input::None {
                self.move_by(n, false);
            }
            return None;
        }
        if list {
            // A click is for its entry alone, as a plain click in the table drops the range, and
            // one outside then closes the list with its esc. The sideways wheel keeps it.
            if !matches!(m, Mouse::Cols(_) | Mouse::ToCol(..))
                && let Input::Menu { list, .. } | Input::Choose { list, .. } = &mut self.input
            {
                list.visual = None;
            }
            return match m {
                Mouse::Item(n) | Mouse::Tick(n, _) => {
                    let (sel, len) = self.list()?;
                    if n >= len {
                        return None;
                    }
                    *sel = n;
                    if let (Mouse::Tick(_, col), Input::Choose { list, .. }) = (m, &mut self.input) {
                        list.col = col.min(BOXES - 1);
                    }
                    self.drop_dead_search();
                    self.input_key(KeyCode::Enter, KeyModifiers::NONE)
                }
                Mouse::Row(n) if self.choosing_favs() => {
                    let (sel, len) = self.list()?;
                    *sel = n.min(len.saturating_sub(1));
                    self.snap_fav_col();
                    None
                }
                Mouse::Exclude(n) => {
                    let Input::Menu { items, list, .. } = &mut self.input else { return None };
                    if n >= items.len() {
                        return None;
                    }
                    list.sel = n;
                    self.drop_dead_search();
                    self.input_key(KeyCode::Char('e'), KeyModifiers::NONE)
                }
                Mouse::Cols(_) | Mouse::ToCol(..) => None,
                // A click on another tab leaves the theme list for it, as `tab` does.
                Mouse::Tab(i) if self.tab_on(i) => None,
                Mouse::Tab(_) => {
                    self.input = Input::None;
                    self.on_mouse(m)
                }
                // Outside, or anything else that is not an entry: close it, with its search.
                _ => self.close_list(),
            };
        }
        // The sideways wheel does what h and l do: compare's columns, recommend's cells.
        if let (View::Compare | View::Recommend, Input::None, Mouse::Cols(n)) = (&self.view, &self.input, &m) {
            return self.table_key(KeyCode::Char(if *n < 0 { 'h' } else { 'l' }), n.abs());
        }
        if let (Input::None, Mouse::Model(s) | Mouse::Open(s) | Mouse::MarkModel(s)) = (&self.input, m) {
            match (s, &self.view) {
                (Stop::Compare(i), View::Compare) => self.compare_sel = i,
                // A click on a column's label sorts by it, as on the table's header.
                (Stop::CompareCol(c), View::Compare) => {
                    self.compare_col = c;
                    self.sort_compare();
                    return None;
                }
                (Stop::Recommend(t, i), View::Recommend) => {
                    (self.task_cur, self.task_sel, self.among) = (t, i, None);
                    // On a task's name, past what one of your own is about, else on the tier's
                    // model, so a double click there opens it.
                    self.rec_col = if i == 0 { NAME_CELL } else { MODEL_CELL };
                }
                (Stop::Among(i), View::Recommend) => {
                    self.among = Some(self.among_on());
                    return self.pick_among(i);
                }
                (Stop::Preferred, View::Recommend) => {
                    self.among = Some(PREFERRED);
                    self.ask_harness();
                    return None;
                }
                (Stop::Cap(t, c), View::Recommend) => {
                    (self.task_cur, self.task_sel, self.among) = (t, c + 1, None);
                    self.edit_cap(c);
                    return None;
                }
                (Stop::Menu(t, i), View::Recommend) => {
                    (self.task_cur, self.task_sel, self.among) = (t, i, None);
                    self.rec_col = if i == 0 { NAME_CELL } else { MODEL_CELL };
                    self.recommend_menu();
                    return None;
                }
                (Stop::About(t), View::Recommend) => {
                    (self.task_cur, self.task_sel, self.among, self.rec_col) = (t, 0, None, MODEL_CELL);
                    self.edit_task();
                    return None;
                }
                (Stop::Harness(t, i), View::Recommend) => {
                    (self.task_cur, self.task_sel, self.among, self.rec_col) = (t, i, None, HARNESS_CELL);
                    self.ask_tier_via();
                    return None;
                }
                (Stop::Help(i), View::Help) => self.help_sel = i,
                _ => return None,
            }
            // Compare leaves out `space`: it would drop the model from the view.
            return match m {
                Mouse::Open(_) => self.on_key(KeyCode::Enter.into()),
                Mouse::MarkModel(_) if self.view == View::Recommend => self.on_key(KeyCode::Char(' ').into()),
                _ => None,
            };
        }
        // A tab shows alone from a panel or the details too; in the table ✓ ★ ✗ go on or off, as
        // `S` `F` `E`.
        if let (Input::None, Mouse::Tab(i)) = (&self.input, m)
            && (self.view != View::Table || !(MARKED..RECOMMEND).contains(&i))
            && i < TABS.len()
        {
            return self.set_tab(i);
        }
        if self.view != View::Table || self.input != Input::None {
            return None;
        }
        match m {
            Mouse::Cols(n) => return self.table_key(KeyCode::Char(if n < 0 { 'h' } else { 'l' }), n.abs()),
            Mouse::ToCol(h, c) => (self.hscroll, self.col) = (h, c),
            // A plain click replaces the selection, as in a file manager.
            Mouse::Row(n) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
            }
            Mouse::At(n, col) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
                self.col = col;
            }
            Mouse::Mark(n) if n < self.rows.len() => {
                let inside = self.is_selected(n);
                if self.selecting() {
                    for k in self.targets() {
                        if !self.store.is_marked(&k) {
                            self.store.marked.push(k);
                        }
                    }
                    self.deselect();
                }
                self.select(n);
                // Marking the range only adds marks, so no row drops out.
                if inside {
                    self.rebuild_in_place();
                } else {
                    self.toggle_mark();
                }
                return Some(Effect::Save);
            }
            Mouse::Box(n) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
                self.toggle_mark();
                return Some(Effect::Save);
            }
            Mouse::Star(n) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
                // Only the clicked row, even in a highlight, where `f` refuses several.
                let key = self.current()?.key.clone();
                self.ask_fav(&key);
                return None;
            }
            // Only the clicked row, even in a highlight, where `e` takes all of it.
            Mouse::Exclude(n) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
                let key = self.current()?.key.clone();
                self.store.toggle_excluded(&key);
                self.rebuild_in_place();
                return Some(Effect::Save);
            }
            Mouse::Harness(n, j) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
                let m = self.current()?;
                let cmd = Effect::Launch(launch_cmd(m, m.via.get(j)?, &self.data.harness)?);
                // As `x` and a pick of the harness, which asks the folder on its entry.
                let size = self.table_key(KeyCode::Char('x'), 1);
                if let Input::Choose { items, list, .. } = &mut self.input {
                    list.sel = items.iter().position(|(_, e)| *e == cmd)?;
                }
                return self.input_key(KeyCode::Enter, KeyModifiers::NONE).or(size);
            }
            Mouse::Cell(n, col) if n < self.rows.len() => {
                self.deselect();
                self.select(n);
                match col {
                    ..TEXT => return self.table_key(KeyCode::Enter, 1),
                    NOTES => return self.table_key(KeyCode::Char('i'), 1),
                    _ => {}
                }
                // An empty cell has nothing to open.
                self.val(self.rows[n], col)?;
                let m = self.current()?;
                // Where each comes from: the release, prices and context from models.dev, the
                // rest from the source that measures it, Arena for its own score and OpenRouter
                // for the speed.
                let (site, page) = if col < ECI {
                    ("models.dev", m.price_page())
                } else if self.col_bench(col).map_or(col == AGENTIC, arena_bench) {
                    // A rating opens its own leaderboard, the rest the agent one.
                    let board = crate::data::ARENA_BOARDS.iter().find(|b| self.col_bench(col) == Some(b.0));
                    ("arena.ai", board.map(|b| b.1.to_string()).or_else(|| m.arena_page()))
                } else if col == MEASURED {
                    ("openrouter.ai", m.openrouter_page())
                } else {
                    ("epoch.ai", m.epoch_page())
                };
                if page.is_none() {
                    self.refuse(format!("{} has no page on {site}", m.name));
                }
                return page.map(Effect::Open);
            }
            Mouse::Pick(n) if n < self.rows.len() => {
                // The range, if any, becomes picked rows, then the clicked row toggles.
                let range = self.visual_range();
                self.visual = None;
                if let Some(r) = range {
                    for k in r {
                        if !self.picked.contains(&k) {
                            self.picked.push(k);
                        }
                    }
                }
                match self.picked.iter().position(|&k| k == n) {
                    Some(i) => {
                        self.picked.remove(i);
                    }
                    None => self.picked.push(n),
                }
                self.select(n);
            }
            Mouse::Extend(n) if !self.rows.is_empty() => {
                if self.visual.is_none() {
                    self.visual = Some(self.selected());
                }
                self.select(n);
            }
            Mouse::Top => self.go_to(0),

            Mouse::Tab(i @ MARKED..RECOMMEND) => return self.table_key(KeyCode::Char(TABS[i].1), 1),
            Mouse::Header(c) if c < NCOLS => {
                self.col = c;
                return self.table_key(KeyCode::Char('s'), 1);
            }
            Mouse::Menu(c) if has_menu(c) => {
                self.col = c;
                return self.table_key(KeyCode::Char('d'), 1);
            }
            _ => {}
        }
        None
    }

    /// `T` in recommend: the name of the task of your own under the cursor and what it is about
    /// written together on its name's line, the cursor in its name when on it, else in what it is
    /// about.
    fn edit_task(&mut self) {
        let on = self.among.is_none();
        match (self.custom_at().filter(|_| on), self.cur_task().filter(|_| on)) {
            (Some(task), _) => {
                let about = self.task_sel > 0 || self.rec_cell() != NAME_CELL;
                self.input = Input::Task(Edit::task(task.to_string(), &self.store, about));
            }
            (_, Some(t)) => self.refuse(self.built_in(t.name)),
            _ => self.refuse(format!("{} edits a task you added, put the cursor on it", self.key_of('T'))),
        }
    }

    /// `<` in recommend: the price cap of the cursor's tier, `low` or `mid`, written on its
    /// line, from the one it has.
    fn ask_cap(&mut self) {
        let tier = self.task_sel.checked_sub(1).filter(|_| self.among.is_none() && !self.on_new_task());
        match tier.filter(|&c| view::capped(TIERS[c].0)) {
            Some(c) => self.edit_cap(c),
            None => self.refuse("< sets a price cap, put the cursor on a low or mid tier first"),
        }
    }

    /// The harness `x` starts tier `c`'s model `m` on in recommend, as its line shows it.
    pub fn starts_on(&self, m: &Model, c: usize) -> Option<&'static str> {
        let cmd = harness_cmd(&self.store, &within(&self.store, TIERS[c].0, m), &[], &self.data.harness)?;
        crate::data::vias().find(|h| launch_cmd(m, h, &self.data.harness).is_some_and(|l| l[0] == cmd[0]))
    }

    /// `m`, recommend's pick under the cursor, on the harnesses alone where its price fits the
    /// tier (`within`), for `x` and `Y` to start it where `--cmd` does. None elsewhere.
    fn capped(&self, m: &Model) -> Option<Model> {
        let c = self.tier_at().filter(|_| self.view == View::Recommend)?.1;
        Some(within(&self.store, TIERS[c].0, m))
    }

    /// The task and the tier under recommend's cursor.
    fn tier_at(&self) -> Option<(&str, usize)> {
        let c = self.task_sel.checked_sub(1).filter(|_| self.among.is_none())?;
        let task = self.cur_task().map(|t| t.name).or(self.custom_at())?;
        Some((task, c))
    }

    /// The column of task `i` in recommend, whose benchmarks `d` on its name lists: overall's,
    /// coding's and agentic's.
    pub fn name_col(&self, i: usize) -> Option<usize> {
        Some(TEXT + task_col(TASKS.get(i)?)?)
    }

    /// `name_col` when `d` opens its list, as its header's ▾ shows: not while a task is in use
    /// or the column is hidden, where `d` says so.
    pub fn name_menu(&self, i: usize) -> Option<usize> {
        self.name_col(i).filter(|&c| self.menu(c) && !hidden(c))
    }

    /// Whether task `i`'s name has a ▾, `d` listing the benchmarks that can rank it, and whether
    /// one is picked there: its column's (`name_menu`) for a built-in task, its own for a task of
    /// your own.
    pub fn name_marked(&self, i: usize) -> Option<bool> {
        match self.custom_task(i) {
            Some(t) => Some(self.store.task_bench(t).is_some()),
            None => self.name_menu(i).map(|c| self.col_bench(c).is_some()),
        }
    }

    /// `d` in recommend, or a click on a ▾ there: on a task's name the benchmarks of its column,
    /// which rank it, or those a task of your own can be ranked by, on a tier's harness `H`'s
    /// list, else the models of the tier under the cursor.
    fn recommend_menu(&mut self) {
        let on_name = self.task_sel == 0 && self.among.is_none();
        if let Some(t) = self.own_name().map(String::from) {
            return self.ask_task_benches(&t);
        }
        match self.name_col(self.task_cur).filter(|_| on_name) {
            Some(c) => self.ask_benches(Some(c)),
            None if !on_name && self.rec_cell() == HARNESS_CELL => self.ask_tier_via(),
            None => self.ask_pick(),
        }
    }

    /// The entries of a benchmark list, `B`'s or a task of your own's: for each column of `cols`
    /// its own score, then its dropdown's benchmarks, each named with its source and column and
    /// counted as the dropdown has them, with the effect `pick` makes of the column and the
    /// benchmark, none for the column's own score.
    fn bench_entries(
        &self,
        cols: impl Iterator<Item = usize>,
        pick: impl Fn(usize, Option<&'static str>) -> Effect,
    ) -> Vec<(String, usize, Effect)> {
        let mut entries = vec![];
        for c in cols {
            let Some((_, more)) = col_benches(c) else { continue };
            let names = std::iter::once(None).chain(more.into_iter().map(Some));
            for ((label, n), b) in self.menu_items(c).0.into_iter().zip(names) {
                entries.push((format!("{label} · {}", base_col_name(c)), n, pick(c, b)));
            }
        }
        entries
    }

    /// `d` on the name of the task of your own `task` in recommend: the benchmarks that can
    /// rank it, as `B` lists them, after `none`, the models you give it alone, with how many of
    /// them are shown. The cursor on the one it has.
    fn ask_task_benches(&mut self, task: &str) {
        let yours = |m: &Model| crate::store::task_slots(task).any(|s| self.store.favorite(&s) == Some(m.key.as_str()));
        let given = self.filtered(usize::MAX).filter(|(_, m)| yours(m)).count();
        let none = ("none · the models you give it".to_string(), given, Effect::TaskBench(task.into(), None));
        // A column's own score is a benchmark to the task, which has no score of its own.
        let pick = |c, b: Option<&'static str>| Effect::TaskBench(task.into(), b.or_else(|| Some(col_benches(c)?.0)));
        let entries = std::iter::once(none).chain(self.bench_entries(TASK_COLS.into_iter(), pick)).collect();
        let items = counted(entries);
        let has = self.store.task_bench(task);
        let sel = items.iter().position(|(_, e)| matches!(e, Effect::TaskBench(_, b) if *b == has)).unwrap_or(0);
        self.input = Input::choose("ranked by?", Kind::Bench, items, sel);
    }

    /// `d` on a tier in recommend, its ▾: the models it can take, to make one its favorite, best first
    /// and the pick with none ahead of them, the cursor on the one it has. They are the ones
    /// recommend ranks at the tier's price or under, scored or not, as a new model may not be yet,
    /// and the favorite it has whatever the filters and the cap, as the grid keeps it.
    fn ask_pick(&mut self) {
        let Some((task, c)) = self.tier_at() else {
            return self.refuse(format!(
                "{} lists a tier's models to choose from, put the cursor on a tier first",
                self.key_of('d')
            ));
        };
        let (slot, x) = (box_slot(task, c), TIERS[c].0);
        let fav = self.store.favorite(&slot);
        // What ranks the task: a task of your own with no benchmark has no score.
        let r = view::ranking(&self.store, task);
        let only = self.only.filter(|&o| o < FAV);
        let shown = self.filtered_as(usize::MAX, only, false).map(|e| e.1);
        let has = self.data.models.iter().filter(|m| fav == Some(m.key.as_str()));
        let mut ms: Vec<_> = shown
            .filter(|m| self.usable(m) && view::fits(&self.store, x, m) && fav != Some(m.key.as_str()))
            .chain(has)
            .map(|m| (m, view::line_score(m, r)))
            .collect();
        ms.sort_by(|a, b| {
            view::by_value(a.1, b.1, true)
                .then_with(|| view::by_value(a.0.cost(), b.0.cost(), false))
                .then_with(|| a.0.name.cmp(&b.0.name))
        });
        // A line's name, then its price and score, apart to line them up as recommend's boxes do.
        let score = |s| if r.ranks() { view::line_shown(r, s) } else { String::new() };
        let parts = |m: &Model, s: f64| (view::price(m), score(s));
        // What the tier picks with no favorite, as the grid does; a task of your own with no
        // benchmark has nothing to pick.
        let rec = r.ranks().then(|| self.recommended(task, x).0);
        let first = match rec {
            Some(Some((m, s))) => (format!("recommended: {}", m.name), Some(parts(m, s))),
            Some(None) => ("recommended: none".to_string(), None),
            None => ("none".to_string(), None),
        };
        let lines: Vec<_> = std::iter::once((first, None))
            .chain(ms.iter().map(|&(m, s)| {
                let star = if fav == Some(m.key.as_str()) { "★ " } else { "" };
                ((format!("{star}{}", m.name), Some(parts(m, s.unwrap_or(f64::NAN)))), Some(m.key.clone()))
            }))
            .collect();
        // ponytail: padded by chars, as names are ASCII but for the ★, a wide char would shift its line.
        let most = |f: fn(&str, &(String, String)) -> usize| {
            lines.iter().filter_map(|((n, p), _)| Some(f(n, p.as_ref()?))).max().unwrap_or(0)
        };
        let (named, price, score) =
            (most(|n, _| n.chars().count()), most(|_, p| p.0.chars().count()), most(|_, p| p.1.chars().count()));
        let items: Vec<_> = (lines.into_iter())
            .map(|((name, p), key)| {
                let label = match p {
                    // The dots lined up, the numbers after them right-aligned.
                    Some((c, s)) if s.is_empty() => format!("{name:<named$} · {c:>price$}"),
                    Some((c, s)) => format!("{name:<named$} · {c:>price$} · {s:>score$}"),
                    None => name,
                };
                (label, Effect::Pick(slot.clone(), key))
            })
            .collect();
        let sel = ms.iter().position(|e| fav == Some(e.0.key.as_str())).map_or(0, |i| i + 1);
        self.input = Input::choose("which model for this tier?", Kind::Pick, items, sel);
    }

    /// What `tier` of `t` picks with no favorite, as the grid would, and whether the best model
    /// your machine runs took it.
    pub fn recommended(&self, task: &str, tier: &str) -> (Option<(&Model, f64)>, bool) {
        let (front, off) = self.line(task);
        view::recommended(&front, &off, self.store.tier_cap(tier), self.local_best(task))
    }

    /// Tier `c`'s cap written on its line, from the one it has, the cursor on it.
    fn edit_cap(&mut self, c: usize) {
        let text = self.store.tier_cap(TIERS[c].0).to_string();
        self.input = Input::Cap { tier: c, cur: text.len(), text, fresh: true };
        self.rec_col = NAME_CELL;
    }

    /// Index in `LEVELS` of the Price maximum picked in its dropdown, if any.
    pub fn price_level(&self) -> Option<usize> {
        self.store.price_pick
    }

    /// A price level, entry `i` of the Price dropdown, replaces the Price maximum typed with `<`;
    /// "all" drops it. The store keeps it for the CLI, as Dev's and Via's picks.
    fn set_price_level(&mut self, i: usize) {
        self.bounds.retain(|&(c, lo, _)| c != PRICE || lo.is_finite());
        self.store.price_pick = i.checked_sub(1);
    }

    /// Keys other than motions when no prompt or list is open.
    fn table_key(&mut self, code: KeyCode, n: isize) -> Option<Effect> {
        // In recommend space does what enter does where no model is under the cursor: the `from`
        // line, a task's name, a tier with no model and `+ new task`.
        let code = match code {
            KeyCode::Char(' ') if self.view == View::Recommend && self.current().is_none() => KeyCode::Enter,
            _ => code,
        };
        let table = self.view == View::Table;
        // Keys that act on the current model, which only help hides.
        // Compare shows none with fewer than 2 selected, and then has no current model to act on.
        // Recommend has one on a tier with a model, not on a task's name.
        let row = table
            || matches!(self.view, View::Detail(_))
            || (self.view == View::Recommend && self.current().is_some())
            || (self.view == View::Compare && self.marked_shown >= 2);
        // Compare moves its column cursor sideways, and recommend its cursor along the line.
        let compare = self.view == View::Compare;
        let across = self.view == View::Recommend;
        // On recommend's `from` line the cursor runs over the tabs, and enter picks one.
        let among = self.among.filter(|_| self.view == View::Recommend);
        // Recommend, compare and a model's details: a tab's key leaves each for the tab.
        let panel = matches!(self.view, View::Recommend | View::Compare | View::Detail(_));
        match (code, among) {
            // A tab's key leaves a panel for it, as a click on it does, theme's too, but for
            // recommend's `from` line (`set_tab`).
            (KeyCode::Char(c), _) if panel && TABS[..RECOMMEND].iter().chain([&TABS[THEME]]).any(|t| t.1 == c) => {
                return self.set_tab(TABS.iter().position(|t| t.1 == c).unwrap_or(MINE));
            }
            (KeyCode::Char('<'), _) if self.view == View::Recommend => {
                self.ask_cap();
                return None;
            }
            // On your preferred harness enter, space and `d` open its dropdown, and `h` `l` have
            // nothing to move over.
            (KeyCode::Char('d') | KeyCode::Enter, Some(PREFERRED)) => {
                self.ask_harness();
                return None;
            }
            (KeyCode::Char('h' | 'l' | '0' | '_' | '$') | KeyCode::Left | KeyCode::Right, Some(PREFERRED)) => {
                return None;
            }
            (KeyCode::Char('e' | 'f' | 'i' | 'o' | 'x' | 'y' | 'Y' | 'H'), Some(PREFERRED)) => {
                self.refuse("the cursor is on your preferred harness, not a model, j moves down to a task");
                return None;
            }
            (KeyCode::Char('d'), _) if self.view == View::Recommend => {
                self.recommend_menu();
                return None;
            }
            // Along a tier's line enter writes its cap or opens its model's dropdown or its harness's
            // list, and on what a task of your own is about it writes that, as a click there does.
            (KeyCode::Enter, None) if self.view == View::Recommend && !self.on_new_task() => {
                let act: Option<fn(&mut Self)> = match (self.task_sel, self.rec_cell()) {
                    (1.., NAME_CELL) => Some(Self::ask_cap),
                    (1.., MODEL_CELL) => Some(Self::ask_pick),
                    (1.., HARNESS_CELL) => Some(Self::ask_tier_via),
                    (0, MODEL_CELL) => Some(Self::edit_task),
                    _ => None,
                };
                if let Some(act) = act {
                    act(self);
                    return None;
                }
            }
            (KeyCode::Enter, Some(i)) => return self.pick_among(i),
            (KeyCode::Char('h') | KeyCode::Left, Some(i)) => {
                self.among_by(i, -n);
                return None;
            }
            (KeyCode::Char('l') | KeyCode::Right, Some(i)) => {
                self.among_by(i, n);
                return None;
            }
            (KeyCode::Char('0' | '_'), Some(_)) => {
                self.among_by(FAV - 1, 1);
                return None;
            }
            (KeyCode::Char('$'), Some(_)) => {
                self.among_by(0, -1);
                return None;
            }
            (KeyCode::Char('e' | 'f' | 'i' | 'o' | 'x' | 'y' | 'Y' | 'H'), Some(_)) => {
                self.refuse("the cursor is on the from line, not a model, j moves down to a task");
                return None;
            }
            _ => {}
        }
        match code {
            KeyCode::Char('h') | KeyCode::Left if table => self.col = step_col(self.col, -n),
            KeyCode::Char('l') | KeyCode::Right if table => self.col = step_col(self.col, n),
            KeyCode::Char('h' | 'l') | KeyCode::Left | KeyCode::Right if compare => {
                let n = if matches!(code, KeyCode::Char('h') | KeyCode::Left) { -n } else { n };
                let len = self.compare_cols();
                self.compare_col = step(self.compare_col.min(len.saturating_sub(1)), n, len);
            }
            KeyCode::Char('h' | 'l') | KeyCode::Left | KeyCode::Right if across => {
                let n = if matches!(code, KeyCode::Char('h') | KeyCode::Left) { -n } else { n };
                let cells = self.rec_cells();
                let at = cells.iter().position(|&c| c == self.rec_cell()).unwrap_or(0);
                // A line of one cell keeps the column for the next.
                if cells.len() > 1 {
                    self.rec_col = cells[step(at, n, cells.len())];
                }
            }
            KeyCode::Char('0' | '_') if across => self.rec_col = NAME_CELL,
            KeyCode::Char('$') if across => self.rec_col = HARNESS_CELL,
            KeyCode::Char('0' | '_') if compare => self.compare_col = 0,
            KeyCode::Char('$') if compare => self.compare_col = self.compare_cols().saturating_sub(1),
            KeyCode::Char('s') if compare && self.marked_shown >= 2 => self.sort_compare(),
            KeyCode::Char('0' | '_') if table => self.col = 0,
            KeyCode::Char('$') if table => self.col = step_col(0, -1),
            KeyCode::Char('w') if table => {
                let (starts, last) = (group_starts(), step_col(0, -1));
                for _ in 0..n {
                    let end = if self.col == last { 0 } else { last };
                    self.col = starts.iter().copied().find(|&g| g > self.col).unwrap_or(end);
                }
            }
            KeyCode::Char('b') if table => {
                let starts = group_starts();
                for _ in 0..n {
                    self.col = starts.iter().rev().copied().find(|&g| g < self.col).unwrap_or(starts[starts.len() - 1]);
                }
            }
            KeyCode::Char('s') if table => {
                if self.sort_col == self.col {
                    self.descending = !self.descending;
                } else {
                    // Best first: text A-Z, prices cheapest first, other numbers highest first.
                    self.sort_col = self.col;
                    self.descending = numeric(self.col).is_some_and(|c| !c.lower_better);
                }
                self.sort_rows(self.rows.clone());
            }
            KeyCode::Char(c @ ('>' | '<')) if table && (numeric(self.col).is_some() || self.col == VIA) => {
                self.input = Input::Bound { col: self.col, min: c == '>', text: String::new(), cur: 0 };
            }
            KeyCode::Char('>' | '<') if table => {
                self.refuse("> and < work on a column of numbers, and on Via by download size")
            }
            KeyCode::Char('d') if table && has_menu(self.col) => self.open_menu(),
            KeyCode::Char('d') if table => self.refuse("d opens a dropdown on the columns marked ▾"),
            // The next tab with something to show, past the last back to the first.
            KeyCode::Tab | KeyCode::BackTab => return self.step_tab(code == KeyCode::BackTab),
            KeyCode::Char('S') if table && self.only != Some(MARKED) && !self.any_marked() => self.refuse(NO_SELECTED),
            KeyCode::Char('S') if table => {
                self.only = (self.only != Some(MARKED)).then_some(MARKED);
                self.rebuild();
            }
            KeyCode::Char('F') if table && self.only != Some(FAV) && !self.fav_shown => {
                self.refuse("no favorites: f favorites the one under the cursor");
            }
            KeyCode::Char('F') if table => {
                self.only = (self.only != Some(FAV)).then_some(FAV);
                self.rebuild();
            }
            KeyCode::Char('E') if table && self.only != Some(EXCLUDED) && !self.excluded_shown => {
                self.refuse("no excluded models: e excludes the one under the cursor");
            }
            KeyCode::Char('E') if table => {
                self.only = (self.only != Some(EXCLUDED)).then_some(EXCLUDED);
                self.rebuild();
            }
            KeyCode::Char(']' | '[') if table && !self.any_marked() => self.refuse(NO_SELECTED),
            KeyCode::Char(c @ (']' | '[')) if table => {
                self.jump(if c == ']' { n } else { -n }, "selected", |a, m| a.store.is_marked(&m.key));
            }
            KeyCode::Char('}' | '{') if table && self.no_access() => self.refuse(NO_ACCESS),
            KeyCode::Char(c @ ('}' | '{')) if table => {
                self.jump(if c == '}' { n } else { -n }, "available", |a, m| a.accessible(m));
            }
            KeyCode::Char('u') if table && !self.any_marked() => self.refuse(NO_SELECTED),
            // A mark of a model the data no longer has goes too, else nothing in the TUI clears it.
            KeyCode::Char('u') if table => {
                let n = self.marked_shown;
                let gone = std::mem::take(&mut self.store.marked).len() - n;
                self.rebuild_in_place();
                self.status = match gone {
                    0 => format!("deselected {n}"),
                    _ => format!("deselected {n}, and {gone} no longer listed"),
                };
                return Some(Effect::Save);
            }
            KeyCode::Char('D') if table && self.store.favorite.is_empty() => {
                self.refuse("no favorites: f favorites the one under the cursor");
            }
            KeyCode::Char('D') if table => self.input = Input::Unfavorite,
            // `E`'s models, the ones a filter hides out of reach too, and keys excluded no longer listed.
            KeyCode::Char('X')
                if table
                    && self.store.excluded.is_empty()
                    && !self.data.models.iter().enumerate().any(|(i, m)| self.hidden(i, m)) =>
            {
                self.refuse("no excluded models: e excludes the one under the cursor");
            }
            KeyCode::Char('X') if table => self.input = Input::Unexclude,
            KeyCode::Char('c') if table => return self.clear_filters(),
            KeyCode::Char('Z') if self.view == View::Help && self.store.keys.is_empty() => {
                self.refuse("every key is its default: enter on one sets a new key for it");
            }
            KeyCode::Char('Z') if self.view == View::Help => self.input = Input::Reset,
            KeyCode::Char('q') => self.ask_quit(),
            KeyCode::Char('U') if self.data.update().is_some() => self.input = Input::Upgrade,
            KeyCode::Char('U') if self.data.latest.is_empty() => {
                self.refuse("could not check for a newer version, r refreshes and checks again");
            }
            KeyCode::Char('U') => {
                self.status = concat!("no newer version: this is modelcmp v", env!("CARGO_PKG_VERSION")).into();
            }
            KeyCode::Char('O') => return Some(Effect::Open(REPO.into())),
            KeyCode::Esc => {
                if self.overlay_search() && !self.overlay_query.is_empty() {
                    self.overlay_query.clear();
                } else if let View::Detail(Back::Compare(scroll)) = self.view {
                    (self.view, self.scroll) = (View::Compare, scroll);
                    (self.overlay_query, self.hit.0) = std::mem::take(&mut self.back_query);
                } else if matches!(self.view, View::Help | View::Issues) {
                    self.close_help();
                } else if !table {
                    self.view = View::Table;
                } else if self.selecting() {
                    self.deselect();
                } else if !self.query.is_empty() {
                    self.query.clear();
                    self.rebuild();
                } else if self.only.take().is_some() {
                    // Back out of S, F or E to every model.
                    self.rebuild();
                } else if self.drop_task() {
                    // Back to recommend, where enter picked the task.
                    self.rebuild();
                    self.view = View::Recommend;
                }
            }
            KeyCode::Char('!') if self.view != View::Issues && self.issues().is_none() => {
                self.refuse("no issues to list");
            }
            KeyCode::Char('!') if self.view == View::Issues => self.close_help(),
            // Help opened over the issues goes back to them, and so the other way round, as each
            // keeps one panel under it.
            KeyCode::Char('!') if self.view == View::Help && self.issues_back.is_some() => self.close_help(),
            KeyCode::Char('!') => {
                let view = std::mem::replace(&mut self.view, View::Issues);
                let query = std::mem::take(&mut self.overlay_query);
                self.issues_back = Some((view, self.scroll, query, self.hit.0));
                self.scroll = 0;
            }
            // Every issue listed, by its text, so a new one still shows. Again brings them back.
            KeyCode::Char('z') => {
                let Some(issues) = self.issues() else {
                    self.refuse("no issues to silence");
                    return None;
                };
                let loud = self.loud();
                if loud {
                    self.store.silenced.extend(issues.split(crate::data::SEP).map(String::from));
                } else {
                    self.store.silenced.clear();
                }
                self.report(Ok(
                    if loud { "issues silenced until a new one" } else { "issues no longer silenced" }.into()
                ));
                return Some(Effect::Save);
            }
            KeyCode::Char('?') if self.view == View::Help => self.close_help(),
            KeyCode::Char('?') if self.view == View::Issues && self.help_back.is_some() => self.close_help(),
            KeyCode::Char('?') => {
                let view = std::mem::replace(&mut self.view, View::Help);
                let query = std::mem::take(&mut self.overlay_query);
                self.help_back = Some((view, self.scroll, query, self.hit.0));
                self.scroll = 0;
            }
            KeyCode::Char('R') => {
                self.view = if self.view == View::Recommend { View::Table } else { View::Recommend };
                // It opens on its `from` line, the models it ranks, and then on the models' column.
                (self.task_sel, self.among, self.rec_col) = (0, Some(self.among_on()), MODEL_CELL);
                self.scroll = 0;
                self.overlay_query.clear();
            }
            // Enter on `+ new task` writes the name there, and then what the task is about.
            KeyCode::Enter if self.view == View::Recommend && self.among.is_none() && self.on_new_task() => {
                self.input = Input::Task(Edit::new_task());
            }
            KeyCode::Char('T') if self.view == View::Recommend => self.edit_task(),
            // Elsewhere it says where it works.
            KeyCode::Char('T') => {
                let (t, r, f) = (self.key_of('T'), self.key_of('R'), self.key_of('f'));
                self.refuse(format!("{t} edits a task you added, in recommend ({r}) or the favorites grid ({f})"));
            }
            KeyCode::Char('D') if self.view == View::Recommend => match self.own_name() {
                Some(task) => self.input = Input::DeleteTask(task.to_string()),
                None => self.refuse("D deletes a task you added, put the cursor on its name"),
            },
            KeyCode::Char('e' | 'f' | 'i' | 'o' | 'x' | 'y' | 'Y' | 'H') if self.view == View::Recommend && !row => {
                self.refuse(match (self.among, self.task_sel) {
                    (Some(_), _) => "no model under the cursor, j moves down to a task",
                    _ if self.on_new_task() => "no model under the cursor, enter or space adds a task",
                    (_, 0) => "no model under the cursor, j moves to a tier",
                    _ => "this tier has no model",
                });
            }
            KeyCode::Char('e') if row => {
                return self.flag(Store::is_excluded, Store::toggle_excluded, ["excluded", "unexcluded"]);
            }
            KeyCode::Char('f') if row => {
                // A task has one favorite, so f says so rather than quietly take the cursor's model.
                let keys = self.targets();
                if let [key] = &keys[..] {
                    self.ask_fav(key);
                } else if let n @ 2.. = keys.len() {
                    self.refuse(format!("a tier has one favorite, so f takes one model, not the {n} highlighted"));
                }
            }
            KeyCode::Char('V') if table && !self.any_marked() => self.refuse(NO_SELECTED),
            // The marked rows shown, for `e` or `space` to act on them all.
            KeyCode::Char('V') if table => {
                self.visual = None;
                self.picked = (0..self.rows.len())
                    .filter(|&k| self.store.is_marked(&self.data.models[self.rows[k]].key))
                    .collect();
                // A search or a dropdown hides them all.
                if self.picked.is_empty() {
                    self.refuse("no selected model is shown");
                }
            }
            // Not on an empty table: a range of no rows would have `C` keep none of the selected.
            KeyCode::Char('v') if table && (self.selecting() || !self.rows.is_empty()) => {
                if self.selecting() {
                    self.deselect();
                } else {
                    self.visual = Some(self.selected());
                }
            }
            // The next / previous match of a panel's search, as in vim, `3n` the third.
            KeyCode::Char(c @ ('n' | 'N')) => self.next_hit(if c == 'n' { n } else { -n }),
            KeyCode::Char('i') if row => {
                let m = self.current()?;
                let text = self.store.note(&m.key).unwrap_or("").to_string();
                let back = (self.col, self.hscroll);
                self.input = Input::Note { key: m.key.clone(), cur: text.len(), text, back };
                // Written in its cell, which the cursor goes to.
                if table && !hidden(NOTES) {
                    self.col = NOTES;
                }
            }
            KeyCode::Char('o') if row => {
                let m = self.current()?;
                let items: Vec<_> = m.links().into_iter().map(|(site, url)| (site.into(), Effect::Open(url))).collect();
                if items.is_empty() {
                    // Worded by `url`, as for the CLI.
                    let none = m.url().err().unwrap_or_default();
                    self.refuse(none);
                } else {
                    let title = format!("open {} on which site?", m.name);
                    self.input = Input::choose(title, Kind::Open, items, 0);
                }
            }
            // A list even of one, as `o`'s.
            KeyCode::Char('x') if row => {
                let m = self.current()?;
                let known = self.downloads.get(&m.key).copied();
                let size = match known {
                    Some(Download::Size(b)) => format!(" ({})", crate::data::gb(b)),
                    _ => String::new(),
                };
                let gone = known == Some(Download::Gone);
                let items: Vec<_> = m
                    .via
                    .iter()
                    .filter_map(|h| launch_cmd(m, h, &self.data.harness))
                    .map(|c| (c.join(" "), Effect::Launch(c)))
                    .chain(get_items(m, &size, &self.tools).into_iter().filter(|_| !gone))
                    .collect();
                // Asked already where the cursor rested on the model, and again here when no
                // answer came.
                let ask = (matches!(known, None | Some(Download::NoAnswer))
                    && items.iter().any(|i| got(&i.1).is_some()))
                .then(|| (m.key.clone(), m.hf_repo().unwrap_or("").to_string()));
                if items.is_empty() {
                    let none = format!("no harness has {}, Via shows where you have access", m.name);
                    // A download was all there was to offer.
                    let why = if gone && !get_items(m, "", &self.tools).is_empty() { no_copy(&m.name) } else { none };
                    self.refuse(why);
                } else {
                    // On the harness `--cmd` starts.
                    let capped = self.capped(m);
                    let runs = harness_cmd(&self.store, capped.as_ref().unwrap_or(m), &[], &self.data.harness);
                    let on = |e: &Effect| matches!((e, &runs), (Effect::Launch(c), Some(r)) if c[0] == r[0]);
                    let sel = items.iter().position(|(_, e)| on(e)).unwrap_or(0);
                    let title = format!("open {} in which harness?", m.name);
                    self.input = Input::choose(title, Kind::Launch, items, sel);
                    let (key, repo) = ask?;
                    self.downloads.insert(key.clone(), Download::Awaited);
                    return Some(Effect::Size(key, repo));
                }
            }
            // The id the harness `x` starts on takes, as `--id`.
            KeyCode::Char('Y') if row => {
                let m = self.current()?;
                let capped = self.capped(m);
                return Some(Effect::Copy(harness_id(
                    &self.store,
                    capped.as_ref().unwrap_or(m),
                    &[],
                    &self.data.harness,
                )));
            }
            KeyCode::Char('y') if row => return Some(Effect::Copy(self.current()?.name.clone())),
            KeyCode::Char(' ') if table && self.selecting() => {
                return self.flag(Store::is_marked, Store::toggle_marked, ["selected", "deselected"]);
            }
            KeyCode::Char(' ') if row && self.view != View::Compare => {
                self.toggle_mark();
                return Some(Effect::Save);
            }
            KeyCode::Char('C') if self.view == View::Compare => self.view = View::Table,
            // One row is nothing to compare, and would replace the selection, which is saved.
            KeyCode::Char('C') if table && self.selecting() && self.targets().len() < 2 => {
                self.refuse("compare takes 2 models, 1 is highlighted")
            }
            KeyCode::Char('C') => {
                // A selection is what gets compared.
                let save = table && self.selecting();
                if save {
                    self.store.marked = self.targets();
                    self.deselect();
                    self.rebuild_in_place();
                }
                // With fewer than 2 marked, the overlay says how to mark them.
                self.view = View::Compare;
                self.overlay_query.clear();
                self.scroll = 0;
                (self.compare_sel, self.compare_col, self.compare_x) = (0, 0, 0);
                return save.then_some(Effect::Save);
            }
            KeyCode::Char('r') => return self.refresh(),
            KeyCode::Char('t') => {
                let items = THEMES.iter().map(|t| (t.0.to_string(), Effect::Theme(t.0))).collect();
                self.input = Input::choose("theme?", Kind::Theme, items, crate::view::theme(&self.store.theme));
            }
            KeyCode::Char('|') => self.ask_cols(),
            KeyCode::Char('B') => self.ask_benches(None),
            KeyCode::Char('H') if row => {
                let key = self.current()?.key.clone();
                self.ask_via(&key, None);
            }
            KeyCode::Char('P') => self.ask_harness(),
            KeyCode::Enter if self.view == View::Recommend && !row => {
                let Some(t) = self.cur_task() else {
                    // A task of your own keeps no line in the table: it goes to the cheapest model
                    // of its line, with a benchmark one it recommends, not a cheap favorite on the
                    // line only for being one.
                    let first = self.custom_at().and_then(|t| {
                        let (line, off) = self.line(t);
                        let ranked = view::ranking(&self.store, t).ranks();
                        let (m, _) = line.into_iter().find(|(m, _)| !ranked || !off.contains(&m.key.as_str()))?;
                        Some((m.key.clone(), m.name.clone()))
                    });
                    let key = first.as_ref().map(|(k, _)| k.clone());
                    // With no model to go to, recommend stays on the task, where d on a tier gives it
                    // one. A built-in task picked before would keep the table to its line, as esc undoes.
                    if first.is_some() && self.drop_task() {
                        self.rebuild();
                    }
                    let row = key.and_then(|k| self.rows.iter().position(|&i| self.data.models[i].key == k));
                    let said = self.custom_at().map(|task| {
                        let yours =
                            if self.store.task_bench(task).is_some() { "the cheapest pick" } else { "your model" };
                        match (&first, row) {
                            (Some((_, m)), Some(_)) => Ok(format!("{m}, {yours} for {task}")),
                            (Some((_, m)), None) => {
                                Err(format!("{m}, {yours} for {task}, is hidden by a filter, c clears the filters"))
                            }
                            _ if crate::store::task_slots(task).all(|s| self.store.favorite(&s).is_none()) => {
                                Err(format!("{task} has no model yet, press d on a tier to choose one"))
                            }
                            (None, _) => Err(format!("{task} has no model you can use")),
                        }
                    });
                    if first.is_some() {
                        self.view = View::Table;
                    }
                    if let Some(n) = row {
                        self.deselect();
                        self.select(n);
                    }
                    if let Some(said) = said {
                        self.report(said);
                    }
                    return None;
                };
                self.task = Some(t);
                // On the frontier the priciest is the best: each row down is cheaper and scores lower.
                (self.sort_col, self.descending) = (PRICE, true);
                self.view = View::Table;
                self.rebuild();
                self.select(0);
                // A favorite on the line only for being one is neither best nor cheapest,
                // though one on the frontier may cost more than the best.
                let front = self.task_frontier(t).into_iter().filter(|(m, _)| !self.favorite_unrecommended(t, &m.key));
                let front: Vec<_> = front.collect();
                let best = front.iter().max_by(|a, b| a.1.total_cmp(&b.1));
                match (best, front.first()) {
                    (Some(a), Some(b)) => self.status = format!("{} best, {} cheapest", a.0.name, b.0.name),
                    _ => match self.task_bench(t) {
                        Some(b) => {
                            let c = self.key_of('c');
                            self.refuse(format!(
                                "no model has data for {} on {b}, the benchmark picked in its column, {c} clears it",
                                t.name
                            ))
                        }
                        // The models are there, the search, a dropdown, a bound or `S` hides them.
                        None if self.filtered_too() || self.only == Some(MARKED) => {
                            let c = self.key_of('c');
                            self.refuse(format!("no model shown has data for {}, {c} clears the filters", t.name))
                        }
                        None => self.refuse(format!("no model has data for {}", t.name)),
                    },
                }
            }
            KeyCode::Enter if self.view == View::Help => return self.help_enter(),
            // Recommend's enter on a task's name is above.
            KeyCode::Enter if row && !matches!(self.view, View::Detail(_)) => {
                self.detail = self.current()?.key.clone();
                self.view = View::Detail(match self.view {
                    View::Compare => Back::Compare(self.scroll),
                    _ => Back::Table,
                });
                self.back_query = (std::mem::take(&mut self.overlay_query), self.hit.0);
                self.scroll = 0;
            }
            // A new search starts empty; esc brings the previous one back.
            KeyCode::Char('/') => {
                let was = std::mem::take(self.search_target());
                // An empty search hides no row, so taking it changes none.
                let cleared = !was.is_empty();
                self.input = Input::Search { cur: 0, was };
                let (hit, scroll, among, task_cur, task_sel) =
                    (self.hit.0, self.scroll, self.among, self.task_cur, self.task_sel);
                let (help_sel, rec_col) = (self.help_sel, self.rec_col);
                self.search_from = SearchFrom { hit, scroll, among, task_cur, task_sel, rec_col, help_sel };
                if table && cleared {
                    self.rebuild();
                }
            }
            // To the all tab, and `m` to mine, out of `S` `F` `E` too.
            KeyCode::Char('a') if table => return self.set_tab(ALL),
            KeyCode::Char('m') if table => return self.set_tab(MINE),
            KeyCode::Char('%') if table => {
                let off = crate::data::cached() > 0.0;
                crate::data::set_cached(if off { 0.0 } else { self.cache_on });
                self.reprice();
                self.status = if off {
                    "Price now has no input cached, as for a one-off prompt".into()
                } else {
                    format!("Price now has {:.0}% of the input cached", self.cache_on * 100.0)
                };
            }
            _ => {}
        }
        None
    }

    /// Keys while typing a search, a note or a bound.
    fn input_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Option<Effect> {
        if self.editing() {
            return self.edit_key(code, mods);
        }
        let overlay = self.overlay_search();
        match &mut self.input {
            Input::Search { cur, was } => {
                let query = if overlay { &mut self.overlay_query } else { &mut self.query };
                let before = query.clone();
                match code {
                    KeyCode::Enter => self.input = Input::None,
                    KeyCode::Esc => {
                        *query = std::mem::take(was);
                        self.input = Input::None;
                        // A panel goes back to where the search started, as in vim, with no match
                        // count left in the status bar.
                        if overlay {
                            let SearchFrom { hit, scroll, among, task_cur, task_sel, rec_col, help_sel } =
                                self.search_from;
                            (self.hit, self.scroll, self.among, self.rec_col) = ((hit, false), scroll, among, rec_col);
                            (self.task_cur, self.task_sel, self.help_sel) = (task_cur, task_sel, help_sel);
                            self.status.clear();
                            return None;
                        }
                    }
                    // In a panel to the next / previous match, as `n` `N`, and with nothing typed
                    // yet a move as ever. The table's search leaves only matches, so a move there is to one.
                    KeyCode::Down | KeyCode::Up => {
                        let n = if code == KeyCode::Down { 1 } else { -1 };
                        if overlay && !self.overlay_query.is_empty() {
                            self.next_hit(n)
                        } else {
                            self.move_by(n, true)
                        }
                        return None;
                    }
                    _ if edit(query, cur, code, mods, |_| true) => {}
                    _ => return None,
                }
                // Not on a key that only moves in the text.
                if !overlay && self.query != before {
                    self.rebuild();
                }
                // A panel keeps every line, so a new search goes to its first match.
                if overlay && !self.overlay_query.is_empty() && self.overlay_query != before {
                    self.next_hit(0);
                }
            }
            Input::Note { key, text, cur, back } => match code {
                KeyCode::Enter => {
                    let (key, text) = (std::mem::take(key), std::mem::take(text));
                    (self.col, self.hscroll) = *back;
                    self.input = Input::None;
                    self.store.set_note(&key, &text);
                    // Search and the Notes sort read notes.
                    self.rebuild_in_place();
                    return Some(Effect::Save);
                }
                KeyCode::Esc => {
                    (self.col, self.hscroll) = *back;
                    self.input = Input::None;
                }
                _ => drop(edit(text, cur, code, mods, |_| true)),
            },
            Input::Task(e) => match code {
                KeyCode::Esc => self.input = Input::None,
                KeyCode::Enter => return self.new_task(),
                // The other field: the name, or what the task is about.
                KeyCode::Tab | KeyCode::BackTab => e.switch(),
                _ => e.key(code, mods),
            },
            Input::Cap { tier, text, cur, fresh } => match code {
                KeyCode::Esc => self.input = Input::None,
                _ if std::mem::take(fresh)
                    && matches!(code, KeyCode::Char('0'..='9' | '.') | KeyCode::Backspace | KeyCode::Delete) =>
                {
                    // The cap it had goes, for the one typed.
                    (*text, *cur) = (String::new(), 0);
                    if let KeyCode::Char(c) = code {
                        (*text, *cur) = (c.to_string(), 1);
                    }
                    self.status.clear();
                }
                _ if edit(text, cur, code, mods, |c| matches!(c, '0'..='9' | '.')) => self.status.clear(),
                KeyCode::Enter => {
                    // Nothing typed is back to the default.
                    let cap = match text.parse::<f64>() {
                        _ if text.is_empty() => Ok(None),
                        Ok(c) => Ok(Some(c)),
                        Err(_) => Err(format!("{text} is not a valid price")),
                    };
                    match cap.and_then(|c| self.store.set_tier_cap(TIERS[*tier].0, c)) {
                        Ok(()) => {
                            self.input = Input::None;
                            // The lines split at the caps (`task_frontier`).
                            self.rebuild_in_place();
                            return Some(Effect::Save);
                        }
                        Err(e) => self.report(Err(e)),
                    }
                }
                _ => {}
            },
            Input::Bound { col, min, text, cur } => match code {
                KeyCode::Esc => self.input = Input::None,
                // `-` for a date typed as Released shows it.
                _ if edit(text, cur, code, mods, |c| matches!(c, '0'..='9' | '.' | '-')) => {}
                KeyCode::Enter => {
                    let (col, min, text) = (*col, *min, std::mem::take(text));
                    self.input = Input::None;
                    // Via's in GB, as its `↓` says the size.
                    let gb = || text.parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0);
                    match numeric(col).map_or_else(gb, |c| (c.read)(&text, !min)) {
                        Some(v) => {
                            let (lo, hi) = if min { (v, f64::INFINITY) } else { (f64::NEG_INFINITY, v) };
                            // A new bound on a column replaces the old one of the same kind, and a
                            // maximum on Price the level picked in its dropdown.
                            self.bounds.retain(|&(c, l, _)| c != col || l.is_finite() != lo.is_finite());
                            self.bounds.push((col, lo, hi));
                            // The sizes that did not come are asked for again, as after a refresh.
                            if col == VIA {
                                self.downloads.retain(|_, d| *d != Download::NoAnswer);
                            }
                            if col == PRICE && !min && self.store.price_pick.take().is_some() {
                                self.rebuild();
                                return Some(Effect::Save);
                            }
                        }
                        None if text.is_empty() => {}
                        None => self.report(Err(format!("{text} is not a valid value for {}", self.bound_name(col)))),
                    }
                    self.rebuild();
                }
                _ => {}
            },
            Input::Menu { col, items, list } => {
                let names = names(items);
                let at = list.picked(&names, true);
                match code {
                    // `q` asks to quit from an open list as from the table; while typing it is typed.
                    KeyCode::Char('q') if list.idle() => self.ask_quit(),
                    // The key that opens the dropdown also closes it, as every list's does.
                    KeyCode::Char('d') if list.idle() => self.input = Input::None,
                    // `v` starts a range on Dev and Via, as in the table, and again cancels it.
                    KeyCode::Char('v') if list.idle() => {
                        if !matches!(*col, 1 | VIA) {
                            self.refuse("v highlights a range only in the Dev and Via dropdowns");
                            return None;
                        }
                        list.visual = match list.visual {
                            Some(_) => None,
                            None => Some(list.sel),
                        };
                    }
                    // On Dev and Via, space or enter picks the entry under the cursor, or every
                    // entry of the range `v` started, and `e` leaves them out, as space and `e`
                    // act on models: all of them, or none when all already are, which takes them
                    // back. A picked entry is no longer left out, and the other way round. "all"
                    // drops the picks when it is alone, and the range ends. While a search is typed,
                    // enter keeps it and space is typed. The dropdown stays open.
                    KeyCode::Enter | KeyCode::Char(' ' | 'e') if matches!(*col, 1 | VIA) && list.idle() => {
                        let (col, leave) = (*col, code == KeyCode::Char('e'));
                        let range = list.range().or(at.map(|i| i..=i))?;
                        list.visual = None;
                        let entries: Vec<usize> = range.filter(|&i| i < items.len()).collect();
                        let entries = entries.as_slice();
                        let names: Vec<String> =
                            entries.iter().filter(|&&i| i != 0).map(|&i| items[i].0.clone()).collect();
                        let why = match entries {
                            _ if !names.is_empty() => None,
                            [0, ..] if !leave => None,
                            [i] => Some(format!("{} cannot be left out", items[*i].0)),
                            _ => Some("nothing in the range can be left out".to_string()),
                        };
                        if let Some(why) = why {
                            self.refuse(why);
                            return None;
                        }
                        let (picked, not) = match col {
                            1 => (&mut self.store.dev_pick, &mut self.store.dev_not),
                            _ => (&mut self.store.via_pick, &mut self.store.via_not),
                        };
                        if names.is_empty() {
                            picked.clear();
                        }
                        let (on, off) = if leave { (not, picked) } else { (picked, not) };
                        off.retain(|h| !names.contains(h));
                        let all = !names.is_empty() && names.iter().all(|h| on.contains(h));
                        if all {
                            on.retain(|h| !names.contains(h));
                        } else {
                            on.extend(names.iter().filter(|h| !on.contains(h)).cloned().collect::<Vec<_>>());
                        }
                        if names.len() > 1 {
                            let did = match (leave, all) {
                                (false, false) => "picked",
                                (false, true) => "dropped",
                                (true, false) => "left out",
                                (true, true) => "took back",
                            };
                            self.status = format!("{did} {} entries", names.len());
                        }
                        // Via's harnesses set the price, Dev's entries do not, and it is slow to search.
                        if col == VIA {
                            self.reprice()
                        } else {
                            self.rebuild()
                        }
                        // The picks and the entries left out, which the store keeps for the CLI.
                        return Some(Effect::Save);
                    }
                    KeyCode::Esc if list.visual.is_some() && !list.typing => list.visual = None,
                    // `c` clears every filter as in the table, the dropdown staying open on "all".
                    KeyCode::Char('c') if list.idle() => {
                        let col = *col;
                        let save = self.clear_filters();
                        self.input = Input::Menu { col, items: self.menu_items(col).0, list: List::at(0) };
                        return save;
                    }
                    // Enter does what space does, once a search is no longer typed. On Price it
                    // picks the level, or drops it when it is the picked one, and on a task's
                    // column its benchmark. The dropdown stays open.
                    KeyCode::Enter | KeyCode::Char(' ') if !list.typing => {
                        let (i, price) = (at?, *col == PRICE);
                        if price {
                            // A level picked at or under the one left out would show nothing.
                            if self.store.price_not.is_some_and(|n| i > 0 && i - 1 <= n) {
                                self.store.price_not = None;
                            }
                            self.set_price_level(if self.price_level() == i.checked_sub(1) { 0 } else { i });
                        } else if col_benches(*col).is_some() {
                            let col = *col;
                            self.pick_bench(col, i);
                            // The pick drops the column's bounds, which the counts were under.
                            let fresh = self.menu_items(col).0;
                            if let Input::Menu { items, .. } = &mut self.input {
                                *items = fresh;
                            }
                        }
                        self.rebuild();
                        // It may take back the level left out, which the store keeps for `recommend`.
                        if price {
                            return Some(Effect::Save);
                        }
                    }
                    // `e` leaves a price level out, as it excludes a model in the table, and again takes it back.
                    KeyCode::Char('e') if *col == PRICE && list.idle() => {
                        let i = at?;
                        if i == 0 {
                            let why = format!("{} cannot be left out", items[0].0);
                            self.refuse(why);
                            return None;
                        }
                        self.store.price_not = Some(i - 1).filter(|l| self.store.price_not != Some(*l));
                        // The level picked, when at or under it, would show nothing.
                        if self.price_level().is_some_and(|p| self.store.price_not.is_some_and(|n| p <= n)) {
                            self.set_price_level(0);
                        }
                        self.rebuild();
                        return Some(Effect::Save);
                    }
                    _ if list.key(code, mods, &names, true) => {}
                    KeyCode::Esc => self.input = Input::None,
                    _ => {}
                }
            }
            Input::Choose { kind, items, list, .. } => {
                let names = names(items);
                let at = list.picked(&names, false);
                match code {
                    // `q` asks to quit from an open list as from the table; while typing it is typed.
                    KeyCode::Char('q') if list.idle() => self.ask_quit(),
                    // `y` copies the name of the model a list is about and `Y` its id, as on a row:
                    // the entry's in `f`'s grid and a tier's dropdown, else the row's. In `x`'s
                    // list `y` copies the command under the cursor, a download's without the
                    // TUI's `--pause`, and `Y` the id its harness takes.
                    KeyCode::Char(c @ ('y' | 'Y'))
                        if list.idle()
                            && matches!(
                                kind,
                                Kind::Fav | Kind::Open | Kind::Launch | Kind::Via | Kind::PickedVia | Kind::Pick
                            ) =>
                    {
                        let (_, e) = items.get(at?)?;
                        let key = match e {
                            Effect::Launch(cmd) if c == 'y' => {
                                let shown: Vec<_> = cmd.iter().filter(|a| *a != "--pause").cloned().collect();
                                return Some(Effect::Copy(shown.join(" ")));
                            }
                            Effect::Launch(cmd) => match got(e) {
                                Some(k) => k.to_string(),
                                None => return Some(Effect::Copy(cmd.last()?.clone())),
                            },
                            Effect::Pick(_, Some(key)) | Effect::Fav(key, _) => key.clone(),
                            // `recommended:` names the tier's pick with no favorite.
                            Effect::Pick(..) => {
                                let (task, tier) = self.tier_at()?;
                                let picked = self.recommended(task, TIERS[tier].0).0;
                                let Some((m, _)) = picked else {
                                    self.refuse("this tier recommends no model");
                                    return None;
                                };
                                m.key.clone()
                            }
                            _ => self.current()?.key.clone(),
                        };
                        let m = self.data.models.iter().find(|m| m.key == key)?;
                        return Some(Effect::Copy(if c == 'y' {
                            m.name.clone()
                        } else {
                            let capped = self.capped(m);
                            harness_id(&self.store, capped.as_ref().unwrap_or(m), &[], &self.data.harness)
                        }));
                    }
                    // Space ticks a column and keeps the list open, as in f's grid, and so does enter.
                    KeyCode::Char(' ') | KeyCode::Enter if *kind == Kind::Cols && !list.typing => {
                        let Some((_, Effect::Col(c))) = items.get(at?) else { return None };
                        let c = *c;
                        return self.toggle_col(c);
                    }
                    // Space ticks a task in f's grid and keeps it open, as in the Dev and Via
                    // dropdowns, and so does enter, once a search is no longer typed.
                    KeyCode::Char(' ') | KeyCode::Enter if *kind == Kind::Fav && !list.typing => {
                        match items.get(at?) {
                            Some((_, Effect::Fav(key, task))) => {
                                let (key, slot) = (key.clone(), box_slot(task, list.col));
                                let saved = self.fav(&key, &slot);
                                // A box ticked goes on to the model's harnesses, as a tier's
                                // dropdown does, and they back to the box.
                                if self.store.favorite(&slot) == Some(key.as_str())
                                    && saved.is_some()
                                    && let Some(list) = self.via_list(&key, Some(&slot), Kind::PickedVia)
                                {
                                    self.input = list;
                                }
                                return saved;
                            }
                            // The name of a new task is written right there, the list open.
                            Some((_, Effect::NewTask(_))) => list.write(at?, Edit::new_task()),
                            _ => {}
                        }
                    }
                    // `H` lists the model's harnesses, as on a row, and goes back to the box.
                    KeyCode::Char('H') if *kind == Kind::Fav && !list.typing => {
                        if let Some((_, Effect::Fav(key, task))) = items.get(at?) {
                            let (key, slot) = (key.clone(), box_slot(task, list.col));
                            self.ask_via(&key, Some(&slot));
                        }
                    }
                    // `T` writes the name of the task of your own under the cursor and what it is
                    // about together, on its row. A built-in one keeps both, and one with nothing
                    // ticked is no task yet.
                    KeyCode::Char('T') if *kind == Kind::Fav && !list.typing => {
                        // `+ new task`, or no entry the search matches, is no task to edit.
                        let Some((_, Effect::Fav(_, task))) = at.and_then(|at| items.get(at)) else {
                            self.refuse(format!("{} edits a task you added, put the cursor on it", self.key_of('T')));
                            return None;
                        };
                        let task = task.clone();
                        if crate::fit::task(&task).is_some() {
                            self.refuse(self.built_in(&task));
                        } else if !self.store.custom_tasks().contains(&task.as_str()) {
                            self.refuse(format!("{task} has no favorite left, tick one of its tiers first"));
                        } else {
                            list.write(at?, Edit::task(task, &self.store, true));
                        }
                    }
                    // `v` starts a range in `o`'s list, as in the table, and again cancels it.
                    KeyCode::Char('v') if *kind == Kind::Open && list.idle() => {
                        list.visual = if list.visual.is_some() { None } else { Some(list.sel) };
                    }
                    // Enter on a range opens every site in it, a tab each.
                    KeyCode::Enter | KeyCode::Char(' ') if !list.typing && list.visual.is_some() => {
                        let urls = (list.range()?)
                            .filter_map(|i| match items.get(i) {
                                Some((_, Effect::Open(url))) => Some(url.clone()),
                                _ => None,
                            })
                            .collect();
                        self.input = Input::None;
                        return Some(Effect::OpenAll(urls));
                    }
                    KeyCode::Esc if list.visual.is_some() && !list.typing => list.visual = None,
                    // Space picks as enter does, in every list, once a search is no longer typed.
                    KeyCode::Enter | KeyCode::Char(' ') if !list.typing => {
                        // A harness asks the folder to open it in, on its entry, starting
                        // from this one; a download is no harness.
                        if let Some((_, e @ Effect::Launch(cmd))) = items.get(at?)
                            && !self.dir.is_empty()
                            && got(e).is_none()
                        {
                            list.write(at?, Edit::new(What::Dir(cmd.clone(), vec![], None), self.dir.clone()));
                            return None;
                        }
                        let (_, effect) = items.swap_remove(at?);
                        self.input = Input::None;
                        match effect {
                            // Back to where `K` was, to press it there.
                            Effect::Press(k) => {
                                self.input = std::mem::replace(&mut self.keys_from, Input::None);
                                let Some(k) = k else {
                                    self.refuse("those are several keys, press one of them");
                                    return None;
                                };
                                return self.on_key(k.into());
                            }
                            Effect::Theme(name) => {
                                self.store.theme = if name == THEMES[0].0 { String::new() } else { name.to_string() };
                                self.report(Ok(format!("theme {name}")));
                                return Some(Effect::Save);
                            }
                            Effect::Pick(slot, key) => {
                                let had = self.store.favorite(&slot).map(String::from);
                                // The model the tier has once picked: this one, or with none the recommended one.
                                let top = self.tier_at().and_then(|(task, c)| self.recommended(task, TIERS[c].0).0);
                                let to = key.clone().or(top.map(|(m, _)| m.key.clone()));
                                let saved = match (key, had) {
                                    (Some(k), had) if had.as_ref() != Some(&k) => self.fav(&k, &slot),
                                    (None, Some(h)) => self.fav(&h, &slot),
                                    _ => None,
                                };
                                // On to the harness it runs on, as `H` there, unless the pick was
                                // refused or no harness has it.
                                if let Some(list) =
                                    to.filter(|_| !self.failed).and_then(|k| self.via_list(&k, None, Kind::PickedVia))
                                {
                                    self.input = list;
                                }
                                return saved;
                            }
                            // The cursor goes to the column, which shows the benchmark. Looked up by
                            // name, as a refresh may have changed the column's list meanwhile.
                            Effect::Bench(c, b) => {
                                let at = |(_, more): (_, Vec<&str>)| match b {
                                    Some(b) => more.iter().position(|&x| x == b).map(|i| i + 1),
                                    None => Some(0),
                                };
                                let Some(i) = col_benches(c).filter(|_| !hidden(c)).and_then(at) else {
                                    self.refuse(format!(
                                        "{} no longer lists it, B lists what it does",
                                        base_col_name(c)
                                    ));
                                    return None;
                                };
                                // Recommend's `d` leaves the table's cursor where it was.
                                if self.view == View::Table {
                                    self.col = c;
                                }
                                self.pick_bench(c, i);
                                self.rebuild();
                                let shows = self.col_bench(c).map_or("its task's score".into(), bench_label);
                                self.report(Ok(format!("{} shows {shows}", base_col_name(c))));
                            }
                            // Picked again, the benchmark is cleared, as a column's dropdown does.
                            Effect::TaskBench(task, b) => {
                                let b = b.filter(|_| self.store.task_bench(&task) != b);
                                self.store.set_task_bench(&task, b);
                                self.rebuild();
                                let by = b.map_or("the models you give it alone".into(), |b| {
                                    format!("ranked by {}", bench_label(b))
                                });
                                self.report(Ok(format!("{task}: {by}")));
                                return Some(Effect::Save);
                            }
                            Effect::Harness(h) => {
                                self.store.harness = h.unwrap_or("").to_string();
                                self.report(Ok(
                                    h.map_or("no preferred harness".into(), |h| format!("preferred harness: {h}"))
                                ));
                                return Some(Effect::Save);
                            }
                            Effect::Via(key, h, back) => {
                                self.store.set_runs_on(&key, h.as_deref());
                                let name = self.data.models.iter().find(|m| m.key == key).map_or(&key, |m| &m.name);
                                self.report(Ok(format!("{name} runs on {}", h.as_deref().unwrap_or("any harness"))));
                                if let Some(slot) = back {
                                    self.fav_at(&key, &slot);
                                }
                                return Some(Effect::Save);
                            }
                            effect => return Some(effect),
                        }
                    }
                    _ if list.key(code, mods, &names, false) => {}
                    // Esc leaves the harnesses for f's grid they were opened from, on the same task.
                    // `H`, which opens them, and `d`, which does on a harness in recommend, do as esc.
                    KeyCode::Esc | KeyCode::Char('H' | 'd') if matches!(kind, Kind::Via | Kind::PickedVia) => {
                        match items.first() {
                            Some((_, Effect::Via(key, _, Some(slot)))) => {
                                let (key, slot) = (key.clone(), slot.clone());
                                self.fav_at(&key, &slot);
                            }
                            _ => self.input = Input::None,
                        }
                    }
                    KeyCode::Esc | KeyCode::Char('K') if *kind == Kind::Keys => {
                        self.input = std::mem::replace(&mut self.keys_from, Input::None);
                    }
                    // The key that opens the theme list also closes it, and so the columns' and the benchmarks'.
                    KeyCode::Char('t') if *kind == Kind::Theme => self.input = Input::None,
                    KeyCode::Char('|') if *kind == Kind::Cols => self.input = Input::None,
                    KeyCode::Char('B') if *kind == Kind::Bench => self.input = Input::None,
                    KeyCode::Char('P') if *kind == Kind::Harness => self.input = Input::None,
                    KeyCode::Char('f') if *kind == Kind::Fav => self.input = Input::None,
                    KeyCode::Char('o') if *kind == Kind::Open => self.input = Input::None,
                    KeyCode::Char('x') if *kind == Kind::Launch => self.input = Input::None,
                    // `d` opens a tier's models, a task's benchmarks and your preferred harness in recommend.
                    KeyCode::Char('d') if matches!(kind, Kind::Pick | Kind::Bench | Kind::Harness) => {
                        self.input = Input::None;
                    }
                    // And it is a tab, which tab leaves for the next.
                    KeyCode::Tab | KeyCode::BackTab if *kind == Kind::Theme => {
                        return self.step_tab(code == KeyCode::BackTab);
                    }
                    KeyCode::Esc => self.input = Input::None,
                    _ => {}
                }
            }
            Input::Bind { key, .. } => {
                let d = *key;
                return self.bind(d, code, mods);
            }
            Input::Quit => {
                if code == KeyCode::Char('q') {
                    return Some(Effect::Quit);
                }
                self.input = std::mem::replace(&mut self.asked_from, Input::None);
            }
            Input::Upgrade => {
                self.input = Input::None;
                if code == KeyCode::Char('U') {
                    return Some(Effect::Upgrade);
                }
            }
            Input::Unfavorite => {
                self.input = Input::None;
                if code == KeyCode::Char('D') {
                    self.store.favorite.clear();
                    self.rebuild_in_place();
                    self.status = "unfavorited every model".into();
                    return Some(Effect::Save);
                }
            }
            Input::Reset => {
                self.input = Input::None;
                if code == KeyCode::Char('Z') {
                    self.store.keys.clear();
                    self.status = "every key is back to its default".into();
                    return Some(Effect::Save);
                }
            }
            Input::DeleteTask(task) => {
                let task = task.clone();
                self.input = Input::None;
                if code == KeyCode::Char('D') {
                    self.store.delete_task(&task);
                    self.rebuild_in_place();
                    self.task_sel = 0;
                    self.status = format!("deleted {task}");
                    return Some(Effect::Save);
                }
            }
            Input::Unexclude => {
                self.input = Input::None;
                if code == KeyCode::Char('X') {
                    // What the filters exclude too, as `E` shows their models.
                    self.store.excluded.clear();
                    self.clear_left_out();
                    self.rebuild_in_place();
                    self.status = "unexcluded every model".into();
                    return Some(Effect::Save);
                }
            }
            Input::None => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_that_is_now_the_column_s_own_is_not_gone() {
        let coding = TEXT + COLS.iter().position(|c| c.id == "coding").unwrap();
        let mut store = Store::default();
        // Picked from the dropdown before, now Coding's own score.
        store.bench.insert("coding".into(), "FrontierCode".into());
        assert!(!pick_gone(&store, coding), "its bounds stay, on the column's own value");
        store.bench.insert("coding".into(), "nope".into());
        assert!(pick_gone(&store, coding), "one no list has any more is gone");
    }

    /// On `all`, and among the `✓ selected` when it is one, recommend's free tier takes a model
    /// your machine can download once its size is known, kept from a run before or come since. On
    /// `mine` it never does: a model not on your machine is not one you have.
    #[test]
    fn a_download_that_fits_takes_the_free_tier_on_all_and_selected() {
        let mut a = app();
        a.data.models[2].hf = Some("meta/llama4".into());
        a.store.memory = Some(10.0);
        let coding = TASKS.iter().position(|t| t.name == "coding").unwrap();
        let free = |a: &App| a.tier_picks(coding)[0].map(|p| p.0.key.clone());
        a.set_sizes([("llama4".into(), 4_000_000_000)].into());
        a.rebuild();
        assert_eq!(free(&a), None, "4 GB fits in 8 of 10, but on mine it is not downloaded");
        assert_eq!(a.tier_picks_took(coding).1, [false; 4]);
        assert_eq!(a.fits_here(&a.data.models[2]), Some(true), "its size in the text's colour");
        assert_eq!(a.fits_here(&a.data.models[0]), None, "no size known");
        press(&mut a, "a");
        assert_eq!(free(&a).as_deref(), Some("llama4"), "on all it takes the tier");
        assert_eq!(a.tier_picks_took(coding).1, [true, false, false, false], "marked free, to download");
        assert_eq!(a.tier_picks(coding)[3].unwrap().0.key, "gpt55", "high's own pick scores higher");
        a.sized([("llama4", Download::Size(9_000_000_000))]);
        assert_eq!((free(&a), a.fits_here(&a.data.models[2])), (None, Some(false)), "9 GB does not, grey");
        a.sized([("llama4", Download::Size(4_000_000_000))]);
        assert_eq!(free(&a).as_deref(), Some("llama4"), "a size that came weighs at once");
        // Among the models recommend ranks only: the selected ones when it is one of them.
        a.store.toggle_marked("gpt55");
        a.only = Some(MARKED);
        a.rebuild();
        assert_eq!(free(&a), None, "among ✓ selected, it is not one");
        a.store.toggle_marked("llama4");
        a.rebuild();
        assert_eq!(free(&a).as_deref(), Some("llama4"), "selected, it is");
        a.only = None;
        a.set_tab(MINE);
        assert_eq!(free(&a), None, "back on mine");
    }

    /// `>` `<` on Via bound the size of a model's GGUF copy, in GB, and the bound asks the size
    /// of every model with a copy, as one of unknown size is hidden.
    #[test]
    fn via_bounds_the_download_size() {
        let mut a = app();
        for m in &mut a.data.models {
            m.hf = Some(format!("org/{}", m.key));
        }
        a.set_sizes([("gpt55".into(), 40_000_000_000), ("mini".into(), 4_000_000_000)].into());
        a.rebuild();
        a.col = VIA;
        press(&mut a, "<8");
        code(&mut a, KeyCode::Enter);
        assert_eq!(keys(&a), vec!["mini"], "the one over 8 GB and the one of unknown size hidden");
        assert_eq!(
            view::bound_said("Via", VIA, f64::NEG_INFINITY, 8.0, None),
            "size≤8.0 GB",
            "named size wherever said"
        );
        press(&mut a, "E");
        let gpt = a.rows.iter().position(|&i| a.data.models[i].key == "gpt55").unwrap();
        a.select(gpt);
        assert_eq!(a.hidden_by().as_deref(), Some("size≤8.0 GB"), "E says why with the same words");
        press(&mut a, "E");
        let asked: Vec<_> = a.size_ask().into_iter().map(|q| q.0).collect();
        assert_eq!(asked, ["opus5", "llama4"], "asked, hidden ones too");
        a.sized([("opus5", Download::Size(2_000_000_000))]);
        assert_eq!(keys(&a), ["mini", "opus5"], "shown once its size comes");
        let coding: Vec<_> =
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.as_str()).collect();
        assert_eq!(coding, ["mini"], "recommend leaves out the hidden ones too");
        // One that did not answer is asked again when the bound is typed again.
        a.sized([("llama4", Download::NoAnswer)]);
        assert!(!a.size_wanted());
        press(&mut a, "<8");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.size_ask(), [("llama4".to_string(), "org/llama4".to_string())]);
        // Its dropdown counts under it: a pick there leaves the size bound as it is.
        press(&mut a, "d");
        assert!(menu(&a).iter().all(|&(_, n)| n <= 2), "{:?}", menu(&a));
        code(&mut a, KeyCode::Esc);
        press(&mut a, ">1-2");
        code(&mut a, KeyCode::Enter);
        assert!(a.failed, "not a size");
        press(&mut a, &format!("<{}", "9".repeat(310)));
        code(&mut a, KeyCode::Enter);
        assert!(a.failed && a.status.ends_with("not a valid value for size"), "nor one past f64: {}", a.status);
    }

    /// `--min ctx=600` and `--min ctx=600000` are the same 600,000 tokens.
    #[test]
    fn a_context_bound_reads_tokens_or_thousands() {
        let read = COLS.iter().find(|c| c.id == "ctx").unwrap().read;
        assert_eq!((read("600", false), read("600000", false)), (Some(600.0), Some(600.0)));
    }
    use crate::data::Offer;
    use crate::fit;
    use crate::view::frontier;

    /// `|` ticks the columns the table shows, saved.
    #[test]
    fn columns_are_picked() {
        let col = |id: &str| TEXT + COLS.iter().position(|c| c.id == id).unwrap();
        let price = col("price");
        let mut a = app();
        // The list opens on the cursor's column, and a tick leaves it out, the cursor off it.
        a.col = price;
        a.bounds = vec![(price, 0.0, 1.0)];
        press(&mut a, "|");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert!(hidden(price) && a.store.hide.contains("price") && a.choosing_cols(), "and the list stays open");
        assert_eq!((a.col, a.bounds.len()), (AGENTIC, 1), "a bound on it stays, for when it is back");
        press(&mut a, "]");
        assert!(matches!(&a.input, Input::Choose { list, .. } if list.sel == 3), "] to the next ticked one");
        code(&mut a, KeyCode::Esc);
        a.col = PRICE - 1;
        press(&mut a, "l");
        assert_eq!(a.col, PRICE + 1, "l steps over it");
        a.col = 0;
        press(&mut a, "w");
        assert_eq!(a.col, PRICE + 1, "and its group starts at the next one");
        // Via and Notes too: `$` is the last column shown.
        a.store.hide.extend(["via".to_string(), "notes".to_string()]);
        a.set_cols();
        press(&mut a, "$");
        assert_eq!(a.col, col("tps"));
        // Ticked again, it is back.
        a.col = PRICE + 1;
        press(&mut a, "|k");
        code(&mut a, KeyCode::Enter);
        assert!(!hidden(price) && !a.store.hide.contains("price"));
    }

    fn model(key: &str, available: bool, coding: Option<f64>, price: f64) -> Model {
        let mut m = Model {
            key: key.into(),
            name: key.into(),
            available,
            openrouter: Some(format!("x/{key}")),
            eci: coding.map(|c| c + 100.0),
            epoch: coding.map(|_| key.into()),
            offers: vec![Offer {
                provider: "p".into(),
                id: key.into(),
                input: price,
                output: price,
                ..Default::default()
            }],
            ..Default::default()
        };
        if let Some(c) = coding {
            m.scores.insert("FrontierCode".into(), c / 100.0);
        }
        m
    }

    fn app() -> App {
        let models = vec![
            model("gpt55", true, Some(80.0), 10.0),
            model("opus5", true, None, 5.0),
            model("llama4", false, Some(40.0), 1.0),
            model("mini", true, Some(60.0), 1.0),
        ];
        let mut models = models;
        for (m, dev) in models.iter_mut().zip(["openai", "anthropic", "meta", "openai"]) {
            m.developer = dev.into();
            m.via = match dev {
                "openai" => vec!["codex".into(), "opencode".into()],
                "anthropic" => vec!["claude".into()],
                _ => vec![],
            };
        }
        let mut a = App::new(Data { fetched: 0, models, ..Default::default() }, Store::default());
        // No Arena scores here, so by ECI.
        (a.col, a.sort_col) = (ECI, ECI);
        a.rebuild();
        a.table.select(Some(0));
        a
    }

    #[test]
    fn help_and_the_issues_over_each_other_keep_the_panel_under_them() {
        let mut a = app();
        a.data.warning = Some("claude is not logged in".into());
        press(&mut a, "R?!?");
        assert_eq!(a.view, View::Help, "? on the issues goes back to the help under them");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Recommend);
        press(&mut a, "!?!");
        assert_eq!(a.view, View::Issues);
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Recommend);
    }

    #[test]
    fn d_closes_the_dropdown_it_opened() {
        let mut a = app();
        press(&mut a, "ld");
        assert!(matches!(a.input, Input::Menu { .. }), "{:?}", a.input);
        press(&mut a, "d");
        assert_eq!(a.input, Input::None);
    }

    #[test]
    fn alt_with_a_letter_is_no_key() {
        let mut a = app();
        let alt = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::ALT);
        assert_eq!((a.key(alt), a.store.excluded.len()), (None, 0));
    }

    #[test]
    fn a_renamed_task_keeps_its_line() {
        let mut a = app();
        a.store.set_about("debugging", "finding and fixing a bug");
        a.store.set_task_bench("debugging", Some("FrontierCode"));
        a.rebuild();
        let picks = |a: &App| a.tier_picks(TASKS.len()).map(|p| p.map(|(m, _)| m.key.clone()));
        let before = picks(&a);
        assert!(before.iter().any(Option::is_some));
        assert_eq!(a.save_task("debugging", "bug-hunt", "finding and fixing a bug"), Ok(Some("bug-hunt".into())));
        assert_eq!(picks(&a), before);
    }

    #[test]
    fn closing_help_goes_back_to_the_panel_it_was_opened_over() {
        let mut a = app();
        press(&mut a, "R");
        a.scroll = 3;
        press(&mut a, "?");
        assert_eq!((&a.view, a.scroll), (&View::Help, 0));
        press(&mut a, "?");
        assert_eq!((&a.view, a.scroll), (&View::Recommend, 3), "? closes it for recommend");
        press(&mut a, "?");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Recommend, "and so does esc");
        press(&mut a, "?");
        a.mouse(Mouse::Close);
        assert_eq!(a.view, View::Recommend, "and a click outside");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "?");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Table, "from the table, back to it");
    }

    #[test]
    fn closing_the_issues_goes_back_to_the_panel_they_were_opened_over() {
        let mut a = app();
        a.data.warning = Some("claude is not logged in".into());
        press(&mut a, "R");
        a.scroll = 3;
        press(&mut a, "!");
        assert_eq!((&a.view, a.scroll), (&View::Issues, 0));
        press(&mut a, "!");
        assert_eq!((&a.view, a.scroll), (&View::Recommend, 3), "! closes them for recommend");
        press(&mut a, "!");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Recommend, "and so does esc");
        press(&mut a, "!");
        a.mouse(Mouse::Close);
        assert_eq!(a.view, View::Recommend, "and a click outside");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "!");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Table, "from the table, back to it");
    }

    #[test]
    fn tabs_show_one_set_of_models() {
        let mut a = app();
        let on = |a: &App| (0..TABS.len()).filter(|&i| a.tab_on(i)).collect::<Vec<_>>();
        assert_eq!((on(&a), a.rows.len()), (vec![0], 3), "mine at start");
        code(&mut a, KeyCode::Tab);
        assert_eq!((on(&a), a.rows.len()), (vec![1], 4), "tab: all");
        code(&mut a, KeyCode::Tab);
        assert_eq!((on(&a), &a.view), (vec![5], &View::Recommend), "the tabs with nothing to show are skipped");
        code(&mut a, KeyCode::Tab);
        assert!(matches!(a.input, Input::Choose { kind: Kind::Theme, .. }) && on(&a) == [7], "then the theme list");
        code(&mut a, KeyCode::Tab);
        assert_eq!((on(&a), &a.view, &a.input), (vec![0], &View::Table, &Input::None), "the last, back to mine");
        press(&mut a, "?");
        assert_eq!((on(&a), &a.view), (vec![0], &View::Help), "the help is no tab, the table's stays on");
        a.mouse(Mouse::Tab(5));
        assert_eq!((on(&a), &a.view), (vec![5], &View::Recommend), "a click on a tab leaves help for it");
        code(&mut a, KeyCode::Esc);
        a.mouse(Mouse::Tab(5));
        a.mouse(Mouse::Tab(5));
        assert_eq!(a.view, View::Recommend, "a click on recommend opens it, and again leaves it open");
        a.mouse(Mouse::Tab(1));
        assert_eq!(
            (on(&a), &a.view, a.all),
            (vec![5], &View::Recommend, true),
            "a click on all picks recommend's from"
        );
        code(&mut a, KeyCode::Esc);
        press(&mut a, "A ");
        a.mouse(Mouse::Tab(6));
        assert_eq!((on(&a), &a.view), (vec![6], &View::Compare), "compare's tab opens it, as C does");
        a.mouse(Mouse::Tab(0));
        code(&mut a, KeyCode::BackTab);
        assert_eq!(on(&a), [7], "shift+tab goes back from mine to the theme list");
        code(&mut a, KeyCode::BackTab);
        assert_eq!(on(&a), [5], "with one model selected, shift+tab goes past compare");
        code(&mut a, KeyCode::BackTab);
        assert_eq!(on(&a), [7], "and from recommend past the empty ones and its from line's, back round to theme");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "S");
        a.mouse(Mouse::Tab(3));
        assert_eq!((on(&a), a.status.contains("no favorites")), (vec![2], true), "an empty tab says why");
        press(&mut a, "R");
        a.status.clear();
        a.mouse(Mouse::Tab(3));
        assert_eq!((&a.view, a.status.contains("no favorites")), (&View::Recommend, true), "and leaves a panel open");
        press(&mut a, "Rt");
        a.mouse(Mouse::Tab(7));
        assert!(matches!(a.input, Input::Choose { kind: Kind::Theme, .. }), "a click on theme's tab keeps its list");
        a.mouse(Mouse::Tab(5));
        assert_eq!((&a.input, &a.view), (&Input::None, &View::Recommend), "one on another tab leaves it for that tab");
        press(&mut a, "R");
        a.store.toggle_favorite("coding:high", "opus5");
        a.rebuild();
        a.mouse(Mouse::Tab(3));
        assert_eq!((on(&a), a.rows.len()), (vec![3], 1), "a click on ★ leaves ✓ for the favorites, as F does");
        a.mouse(Mouse::Tab(3));
        assert_eq!(on(&a), [0], "and one on a tab that is on takes it off");
        a.store.toggle_excluded("gpt55");
        a.rebuild();
        for i in [FAV, EXCLUDED] {
            press(&mut a, "R");
            a.mouse(Mouse::Tab(i));
            assert_eq!((on(&a), &a.view), (vec![i], &View::Table), "a click on ★ or ✗ with models leaves recommend");
            a.mouse(Mouse::Tab(i));
        }
        a.store.toggle_excluded("gpt55");
        a.rebuild();
        press(&mut a, "Fa");
        assert_eq!((on(&a), a.rows.len()), (vec![1], 4), "a goes to all, out of ★");
        press(&mut a, "a");
        assert_eq!(on(&a), [1], "a again stays on all");
        press(&mut a, "Fm");
        assert_eq!((on(&a), a.rows.len()), (vec![0], 3), "m goes to mine");
        a.mouse(Mouse::Tab(1));
        assert_eq!((on(&a), a.all, a.rows.len()), (vec![1], true, 4), "a click on all shows it alone");
        for m in &mut a.data.models {
            m.available = false;
        }
        let mut a = App::new(std::mem::take(&mut a.data), Store::default());
        a.mouse(Mouse::Tab(0));
        assert_eq!((on(&a), a.status.as_str()), (vec![1], NO_ACCESS), "with access to none, all is the tab on");
        a.mouse(Mouse::Tab(1));
        assert!(!a.all, "and a stays off");
    }

    #[test]
    fn tabs_work_from_the_details_and_skip_what_would_show_nothing() {
        let mut a = app();
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Tab);
        assert_eq!((&a.view, a.all), (&View::Table, true), "tab leaves the details for the next tab");
        code(&mut a, KeyCode::Enter);
        a.mouse(Mouse::Tab(RECOMMEND));
        assert_eq!(a.view, View::Recommend, "and so does a click on one");
        press(&mut a, "RA");
        let out = a.data.models.iter().find(|m| !m.available).unwrap().key.clone();
        a.store.toggle_excluded(&out);
        a.rebuild();
        press(&mut a, "E");
        assert_eq!(
            (a.only == Some(EXCLUDED), a.rows.len()),
            (true, 1),
            "E shows an excluded model out of reach from mine"
        );
        press(&mut a, "aE");
        assert_eq!((a.only == Some(EXCLUDED), a.rows.len()), (true, 1), "and the same from all");
        a.store.toggle_excluded(&out);
        a.store.toggle_favorite("coding:high", &out);
        a.task = TASKS.iter().find(|t| t.name == "coding");
        press(&mut a, "AF");
        assert_eq!(keys(&a), [out.as_str()], "F shows a picked task's favorite out of reach, off its line");
        a.task = None;
        a.data.models.retain(|m| m.key != out);
        a.rebuild();
        assert!(!a.tab_has(EXCLUDED) && a.only != Some(EXCLUDED), "and gone from the data it is none again");
    }

    #[test]
    fn percent_toggles_the_cached_input_in_price() {
        let mut a = app();
        let gpt = a.data.models.iter().position(|m| m.key == "gpt55").unwrap();
        a.data.models[gpt].offers[0].cache_read = Some(0.5);
        a.reprice();
        let sel = |a: &App| a.current().unwrap().key.clone();
        press(&mut a, "gg");
        let was = sel(&a);
        // 3 × (0.9 × 0.5 + 0.1 × 10) + 10, over 4.
        assert_eq!(a.val(gpt, PRICE), Some(3.5875));
        press(&mut a, "%");
        assert_eq!((a.val(gpt, PRICE), sel(&a)), (Some(10.0), was), "full input price, the cursor stays");
        assert!(base_col_about(PRICE).contains(" 0% cached") && a.status.contains("one-off"));
        press(&mut a, "%");
        assert_eq!(a.val(gpt, PRICE), Some(3.5875), "again: back to an agent's 90%");
        // Started with --cache 50, % goes back to 50, not 90.
        crate::data::set_cached(0.5);
        let mut a = app();
        press(&mut a, "%%");
        assert_eq!((crate::data::cached(), a.status.as_str()), (0.5, "Price now has 50% of the input cached"));
        press(&mut a, "%");
        assert_eq!(a.cache_hint, "% 50% cached", "the hint names it");
    }

    /// One check per defect a review found, each of which did the wrong thing before.
    #[test]
    fn review_fixes_hold() {
        let mut a = app();
        press(&mut a, "G");
        let last = a.selected();
        a.mouse(Mouse::Scroll(1));
        assert_eq!(a.selected(), last, "the wheel stops at the last row");
        press(&mut a, "j");
        assert_eq!(a.selected(), 0, "j goes round");
        assert_eq!(a.key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL)), None);
        assert!(a.store.excluded.is_empty(), "^e is not e");
        let key = a.current().unwrap().key.clone();
        press(&mut a, "ifast");
        a.select(1);
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.note(&key), Some("fast"), "a note stays with the model it was opened on");
        a.col = NOTES;
        for order in ["A-Z", "Z-A"] {
            press(&mut a, "s");
            assert_eq!(a.data.models[a.rows[0]].key, key, "models without a note sort last, {order}");
        }
        press(&mut a, "t/nor");
        let nord = a.open_list().unwrap().sel;
        assert_eq!(a.mouse(Mouse::Item(nord)), Some(Effect::Save), "a click picks in a list being searched");
        press(&mut a, "t/qqq");
        assert_eq!(a.mouse(Mouse::Item(nord)), Some(Effect::Save), "and in one where nothing matches");
        assert_eq!(a.store.theme, "nord");
        press(&mut a, "t/nor");
        a.mouse(Mouse::Outside);
        assert_eq!(a.input, Input::None, "and a click outside closes it");
        a.store.toggle_marked("gpt55");
        a.store.toggle_marked("mini");
        press(&mut a, "Cl");
        a.store.toggle_marked("mini");
        assert_eq!(a.current().map(|m| m.key.as_str()), Some("gpt55"), "compare's cursor stays on a model");
    }

    #[test]
    fn t_picks_a_theme_from_a_panel() {
        let mut a = app();
        assert_eq!(press(&mut a, "tj"), None);
        assert_eq!((a.theme_preview(), a.store.theme.as_str()), (Some("gruvbox"), ""), "previewed, not saved");
        press(&mut a, "t");
        assert_eq!((a.theme_preview(), &a.input), (None, &Input::None), "t closes it unchanged");
        press(&mut a, "tjj");
        assert_eq!(a.key(KeyEvent::from(KeyCode::Enter)), Some(Effect::Save));
        assert_eq!((a.store.theme.as_str(), a.status.as_str()), ("nord", "theme nord"));
        press(&mut a, "t");
        assert_eq!(a.theme_preview(), Some("nord"), "opens on the saved theme");
        press(&mut a, "gg");
        a.key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(a.store.theme, "", "the terminal's colours are saved as nothing");
    }

    #[test]
    fn a_list_search_that_matches_nothing() {
        let mut a = app();
        a.col = 1;
        press(&mut a, "d/zzz");
        a.mouse(Mouse::Item(1));
        let query = |a: &App| a.open_list().map(|l| (l.query.clone(), l.typing));
        assert_eq!(query(&a), Some((String::new(), false)), "a click drops the search and picks");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "t/");
        let first = a.theme_preview();
        code(&mut a, KeyCode::Down);
        assert!(a.theme_preview() != first, "with nothing typed yet ↓ moves");
    }

    #[test]
    fn slash_searches_a_choice_list_and_the_help() {
        let mut a = app();
        press(&mut a, "t/nor");
        assert_eq!(a.theme_preview(), Some("nord"), "/ puts the cursor on the first match");
        press(&mut a, "n");
        assert_eq!(a.theme_preview(), Some("nord"), "n is typed, and with no match the cursor stays");
        for _ in 0..3 {
            code(&mut a, KeyCode::Backspace);
        }
        let first = a.theme_preview();
        code(&mut a, KeyCode::Down);
        let next = a.theme_preview();
        assert!(next != first && next.is_some_and(|t| t.contains('n')), "↓ to the next match, {next:?}");
        code(&mut a, KeyCode::Up);
        assert_eq!(a.theme_preview(), first, "↑ back");
        let all = |a: &App| matches!(&a.input, Input::Choose { items, .. } if items.len() == THEMES.len());
        assert!(all(&a), "every theme stays listed");
        press(&mut a, "or");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.theme_preview(), Some(THEMES[0].0), "esc goes back to where the search started");
        press(&mut a, "/light");
        code(&mut a, KeyCode::Enter);
        let first = a.theme_preview();
        press(&mut a, "n");
        assert!(a.theme_preview() != first, "n to the next match");
        press(&mut a, "N");
        assert_eq!(a.theme_preview(), first, "N back");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "/nor");
        assert_eq!(code(&mut a, KeyCode::Enter), None, "enter keeps the search");
        assert_eq!(a.open_list().map(|l| (l.query.as_str(), l.typing)), Some(("nor", false)));
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save), "and enter again picks");
        assert_eq!(a.store.theme, "nord");
        press(&mut a, "t/qqq");
        assert_eq!(a.theme_preview(), Some("nord"), "nothing matches, so the cursor stays");
        code(&mut a, KeyCode::Enter);
        assert_eq!(code(&mut a, KeyCode::Enter), None, "and enter picks nothing");
        assert!(matches!(a.input, Input::Choose { .. }), "the list stays open");
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        // f's tasks are searched by name, and a tick keeps the row under the cursor.
        press(&mut a, "f/now");
        let none =
            |items: &[(String, Effect)], q: &str| list_hits(items.iter().map(|e| e.0.as_str()), q, false).is_empty();
        assert!(matches!(&a.input, Input::Choose { items, list, .. } if none(items, &list.query)));
        code(&mut a, KeyCode::Esc);
        press(&mut a, "/codi");
        code(&mut a, KeyCode::Enter);
        let ticked = |a: &App| match &a.input {
            Input::Choose { items, list, .. } => {
                (items[list.sel].0.clone(), crate::store::task_slots("coding").any(|s| a.store.favorite(&s).is_some()))
            }
            _ => (String::new(), false),
        };
        assert_eq!(ticked(&a), ("coding".into(), false));
        code(&mut a, KeyCode::Char(' '));
        assert_eq!(ticked(&a), ("coding".into(), true), "ticked, and still under the cursor");
        code(&mut a, KeyCode::Enter);
        assert_eq!(ticked(&a), ("coding".into(), false), "enter unticks it");
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        press(&mut a, "?/sort");
        assert_eq!((&a.view, a.overlay_query.as_str(), a.query.as_str()), (&View::Help, "sort", ""));
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.overlay_query.as_str()), (&View::Help, ""), "esc clears the search first");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Table);
    }

    #[test]
    fn esc_on_a_panel_search_being_typed_leaves_no_match_count() {
        let mut a = app();
        // In the help and in recommend, the count of a search esc took back goes with it.
        for keys in ["?/sort", "R/vis"] {
            press(&mut a, keys);
            assert!(a.status.starts_with("match 1 of "), "{keys}: {}", a.status);
            code(&mut a, KeyCode::Esc);
            assert_eq!((a.overlay_query.as_str(), a.status.as_str()), ("", ""), "{keys}");
            code(&mut a, KeyCode::Esc);
        }
    }

    #[test]
    fn h_picks_the_model_harness() {
        let mut a = app();
        for m in &mut a.data.models {
            m.via = vec!["opencode".into(), "codex".into()];
            m.offers[0].via = m.via.clone();
        }
        let at = |a: &App| match &a.input {
            Input::Choose { kind, items, list, .. } => Some((*kind, items.len(), list.sel)),
            _ => None,
        };
        let (key, name) = a.current().map(|m| (m.key.clone(), m.name.clone())).unwrap();
        // Your preferred harness, set on the command line, is where x starts with none of its own.
        a.store.harness = "codex".into();
        press(&mut a, "x");
        assert_eq!(at(&a), Some((Kind::Launch, 2, 1)), "x starts on the default");
        code(&mut a, KeyCode::Esc);
        a.store.harness.clear();
        press(&mut a, "H");
        assert_eq!(at(&a), Some((Kind::Via, 3, 0)), "any, opencode and codex: on any, it has none yet");
        press(&mut a, "jj");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.runs_on(&key), a.status.clone()), (Some("codex"), format!("{name} runs on codex")));
        assert_eq!(a.input, Input::None, "back on the table");
        assert_eq!(press(&mut a, "Y"), Some(Effect::Copy(key.clone())), "the id codex takes, not opencode's p/id");
        press(&mut a, "x");
        assert_eq!(at(&a), Some((Kind::Launch, 2, 1)), "x starts on it");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "H");
        assert_eq!(at(&a), Some((Kind::Via, 3, 2)), "on its own");
        press(&mut a, "gg");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.runs_on(&key), None, "any harness: none");
    }

    #[test]
    fn p_picks_the_preferred_harness() {
        let mut a = app();
        let at = |a: &App| match &a.input {
            Input::Choose { kind, items, list, .. } => Some((*kind, items.len(), list.sel)),
            _ => None,
        };
        for m in &mut a.data.models {
            m.via = vec!["opencode".into(), "codex".into()];
            m.offers[0].via = m.via.clone();
        }
        press(&mut a, "H");
        let first = |a: &App| match &a.input {
            Input::Choose { items, .. } => items[0].0.clone(),
            _ => String::new(),
        };
        // With none of yours, the harness it starts on all the same, as x does.
        assert_eq!(first(&a), "any harness (default: codex)", "no default yet: its developer's own");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "P");
        assert_eq!(at(&a), Some((Kind::Harness, 3, 0)), "none, opencode and codex: on none, it has none yet");
        assert_eq!(first(&a), "none (each model on its developer's default harness)");
        code(&mut a, KeyCode::Esc);
        // A harness left out in Via is not offered, and P closes its list.
        a.store.via_not = vec!["opencode".into()];
        press(&mut a, "P");
        assert_eq!(at(&a), Some((Kind::Harness, 2, 0)), "any and codex");
        press(&mut a, "P");
        assert_eq!(a.input, Input::None, "P closes it");
        a.store.via_not.clear();
        press(&mut a, "P");
        press(&mut a, "jj");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.harness.as_str(), a.status.as_str()), ("codex", "preferred harness: codex"));
        press(&mut a, "x");
        assert_eq!(at(&a), Some((Kind::Launch, 2, 1)), "x starts on it");
        code(&mut a, KeyCode::Esc);
        // H's list says what a model with no harness of its own runs on.
        press(&mut a, "H");
        assert_eq!(first(&a), "any harness (default: codex)");
        code(&mut a, KeyCode::Esc);
        // A default the model is not on is not the one it starts on.
        a.store.harness = "pi".into();
        press(&mut a, "H");
        assert_eq!(first(&a), "any harness (default: codex)", "no pi for it");
        code(&mut a, KeyCode::Esc);
        a.store.harness = "codex".into();
        press(&mut a, "P");
        assert_eq!(at(&a), Some((Kind::Harness, 3, 2)), "on yours");
        press(&mut a, "gg");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.harness, "", "any harness: none");
    }

    #[test]
    fn enter_on_a_key_in_help_moves_it_to_another() {
        let mut a = app();
        press(&mut a, "?/sort by");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.input, Input::Bind { key: 's', wrong: false }, "enter waits for the key");
        press(&mut a, "3");
        assert_eq!(a.input, Input::Bind { key: 's', wrong: true }, "a digit is a count, and not taken");
        assert_eq!(press(&mut a, "o"), Some(Effect::Save));
        assert_eq!(a.store.keys, BTreeMap::from([('o', 's'), ('s', 'o')]), "open's page takes s, as in a game");
        assert_eq!(
            a.status,
            "o: sort by the column, press again to reverse, and s: open the model's page on a site, or several"
        );
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        let was = a.descending;
        press(&mut a, "o");
        assert_eq!(a.descending, !was, "o sorts");
        assert_eq!(bound_keys("s o 3ss ^s f: enter", &a.store.keys), "o s 3oo ^s f: enter", "drawn as bound");
        // On esc, a key that cannot change and the one that puts them all back.
        press(&mut a, "?gg");
        press(&mut a, "jj");
        code(&mut a, KeyCode::Enter);
        assert!(a.status.starts_with("esc cannot be changed"), "{}", a.status);
        press(&mut a, "/✓");
        code(&mut a, KeyCode::Enter);
        let mark = a.help_sel;
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.status, "✓ is a symbol the table shows, not a key");
        press(&mut a, "/selected");
        code(&mut a, KeyCode::Enter);
        assert!(a.help_sel < mark, "a new search starts from the top, as in recommend, ✓'s row matching too");
        press(&mut a, "/R: D");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.status, "to change R: D, change each key on its own row");
        code(&mut a, KeyCode::Esc);
        // Z puts every key back from any row of the list, once a second Z confirms it.
        assert_eq!((code(&mut a, KeyCode::Char('Z')), &a.input), (None, &Input::Reset), "Z asks first");
        code(&mut a, KeyCode::Esc);
        assert!(!a.store.keys.is_empty(), "and esc keeps them");
        code(&mut a, KeyCode::Char('Z'));
        assert_eq!(code(&mut a, KeyCode::Char('Z')), Some(Effect::Save));
        assert!(a.store.keys.is_empty(), "Z puts every key back");
        code(&mut a, KeyCode::Char('Z'));
        assert_eq!((&a.input, a.failed), (&Input::None, true), "with none changed it says so and asks nothing");
        // A key that is no action's frees the action's own.
        press(&mut a, "/sort by");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        press(&mut a, "p");
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.store.keys.clone(), &a.view), (BTreeMap::from([('s', 'p')]), &View::Table));
        press(&mut a, "s");
        assert_eq!(a.descending, !was, "s is no key now");
        press(&mut a, "p");
        assert_eq!(a.descending, was, "p sorts");
    }

    #[test]
    fn the_key_picks_the_benchmark_source() {
        let mut a = app();
        assert!(press(&mut a, "B").is_none(), "no key picks it");
        assert!(matches!(a.input, Input::Choose { kind: Kind::Bench, .. }), "B finds a benchmark");
        press(&mut a, "B");
        assert_eq!(a.input, Input::None, "and closes the list");
    }

    #[test]
    fn the_selected_outlive_an_empty_table_and_a_model_gone() {
        let mut a = app();
        a.store.marked = vec!["gpt55".into(), "mini".into(), "gone".into()];
        a.rebuild();
        press(&mut a, "V");
        assert_eq!(a.targets(), ["gpt55", "mini"], "a kept mark of a model the data lost is no target");
        press(&mut a, "V");
        a.rows.clear();
        press(&mut a, "V");
        assert!(a.failed && !a.selecting() && a.status == "no selected model is shown");
        press(&mut a, "vC");
        assert_eq!(a.store.marked.len(), 3, "a range of no rows does not replace the selected");
    }

    #[test]
    fn recommend_names_a_task_with_no_model() {
        let mut a = app();
        let fields = |a: &App| match &a.input {
            Input::Task(e) => e.fields().map(|(n, x)| (n.to_string(), x.to_string())),
            _ => None,
        };
        let err = |a: &App| match &a.input {
            Input::Task(e) => e.err.clone(),
            _ => None,
        };
        let on_about = |a: &App| matches!(&a.input, Input::Task(Edit { what: What::Task { about: true, .. }, .. }));
        press(&mut a, "RG");
        assert!(a.on_new_task(), "G goes to + new task, after the last task");
        assert_eq!(press(&mut a, " "), None, "nothing saved yet");
        assert_eq!(a.input, Input::Task(Edit::new_task()), "space writes it, as enter does");
        code(&mut a, KeyCode::Esc);
        a.mouse(Mouse::MarkModel(Stop::Recommend(a.task_count(), 0)));
        assert_eq!(a.input, Input::Task(Edit::new_task()), "and a right click, as space");
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.input, Input::Task(Edit::new_task()));
        // A task an agent adds meanwhile leaves the cursor on the task being written.
        a.store.toggle_favorite("api:high", "mini");
        a.rebuild();
        assert!(a.on_new_task());
        a.store.clear_favorite("api:high");
        a.rebuild();
        a.paste("Bug Hunt:");
        // Enter goes from the name to what it is about. With no model, that is the task: enter
        // there asks for it.
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert!(err(&a).is_none() && on_about(&a));
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert!(err(&a).is_some() && on_about(&a) && a.store.custom_tasks().is_empty());
        a.paste("finding bugs");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(
            (a.input == Input::None, a.custom_at(), a.store.about("bug-hunt")),
            (true, Some("bug-hunt"), Some("finding bugs"))
        );
        // Tab goes from one field to the other, keeping both, and esc adds nothing.
        press(&mut a, "G");
        code(&mut a, KeyCode::Enter);
        a.paste("x");
        code(&mut a, KeyCode::Tab);
        a.paste("y");
        code(&mut a, KeyCode::BackTab);
        assert_eq!((fields(&a), on_about(&a)), (Some(("x".into(), "y".into())), false));
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.input == Input::None, a.store.custom_tasks()), (true, vec!["bug-hunt"]));
        // A name there is already, with nothing written about it, goes to its task. With a
        // description it is said, in the name's field, and so is one an agent adds meanwhile.
        press(&mut a, "G");
        code(&mut a, KeyCode::Enter);
        a.paste("coding");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.input == Input::None, a.cur_task().map(|t| t.name)), (true, Some("coding")));
        press(&mut a, "G");
        code(&mut a, KeyCode::Enter);
        a.paste("api");
        code(&mut a, KeyCode::Tab);
        a.paste("mine");
        a.store.set_about("api", "the agent's");
        a.rebuild();
        assert!(a.on_new_task(), "the writing stays on + new task");
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!((err(&a).as_deref(), on_about(&a)), (Some("a task named api already exists"), false));
        assert_eq!(a.store.about("api"), Some("the agent's"));
        code(&mut a, KeyCode::Esc);
        a.store.delete_task("api");
        // `T` on any of its lines writes its name and what it is about together, on its line, the
        // cursor at the end of what it is about, and enter saves both.
        a.store.set_about("bug-hunt-a", "other");
        a.rebuild();
        press(&mut a, "G9kT");
        assert_eq!((fields(&a), on_about(&a)), (Some(("bug-hunt".into(), "finding bugs".into())), true));
        assert_eq!(a.edit_row(), Some(a.task_cur), "for its own row");
        a.paste(" fast");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.input == Input::None, a.store.about("bug-hunt")), (true, Some("finding bugs fast")));
        assert_eq!(a.status, "bug-hunt: finding bugs fast");
        // With no model it is its description, so that is not emptied: D deletes it.
        press(&mut a, "T");
        ctrl(&mut a, 'u');
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert!(err(&a).is_some() && on_about(&a) && a.store.about("bug-hunt").is_some());
        code(&mut a, KeyCode::Esc);
        // A name another task has is said, in the name's field, and neither is saved.
        press(&mut a, "T");
        code(&mut a, KeyCode::Tab);
        a.paste("-a");
        code(&mut a, KeyCode::Tab);
        a.paste(" now");
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!((err(&a).as_deref(), on_about(&a)), (Some("a task named bug-hunt-a already exists"), false));
        assert_eq!(a.store.about("bug-hunt"), Some("finding bugs fast"));
        // Put right, both are, and the cursor goes along to the task.
        code(&mut a, KeyCode::Backspace);
        code(&mut a, KeyCode::Backspace);
        a.paste("s");
        assert_eq!(code(&mut a, KeyCode::Enter), None, "on to what it is about");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.custom_at(), a.store.about("bug-hunts")), (Some("bug-hunts"), Some("finding bugs fast now")));
        assert_eq!(
            (a.input == Input::None, a.status.as_str()),
            (true, "bug-hunt renamed to bug-hunts: finding bugs fast now")
        );
        // No name is said too.
        press(&mut a, "T");
        code(&mut a, KeyCode::Tab);
        ctrl(&mut a, 'u');
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!(err(&a).as_deref(), Some("a task needs a name"));
        code(&mut a, KeyCode::Esc);
        // One an agent renames or deletes meanwhile ends the writing.
        // Ended by a refresh's rebuild, the refresh's news does not replace why.
        press(&mut a, "T");
        a.store.rename_task("bug-hunts", "elsewhere").unwrap();
        a.refreshed(Ok(a.data.clone()), tools());
        assert_eq!((a.input == Input::None, a.status.as_str()), (true, "the task was renamed or deleted meanwhile"));
        // The key typed for it, after the reload that ended it, is no command and keeps that said.
        assert_eq!(
            (press(&mut a, "D"), &a.input, a.status.as_str()),
            (None, &Input::None, "the task was renamed or deleted meanwhile")
        );
        a.store.rename_task("elsewhere", "bug-hunts").unwrap();
        a.store.delete_task("bug-hunt-a");
        a.rebuild();
        // On a built-in task, or off the tasks, T says it can't.
        press(&mut a, "ggjjT");
        assert!(a.failed && a.input == Input::None && a.status.contains("is built in"), "{}", a.status);
        press(&mut a, "ggT");
        assert!(a.failed && a.input == Input::None);
        // D on it asks, then deletes it. On a built-in task it says it can't.
        press(&mut a, "GkD");
        assert!(a.failed && a.input == Input::None, "D on a tier deletes nothing");
        press(&mut a, "4kD");
        assert_eq!(a.input, Input::DeleteTask("bug-hunts".into()));
        assert_eq!(press(&mut a, "D"), Some(Effect::Save));
        assert!(a.store.custom_tasks().is_empty() && a.store.about("bug-hunts").is_none());
        press(&mut a, "ggjjjD");
        assert!(a.failed && a.input == Input::None);
    }

    fn press(app: &mut App, keys: &str) -> Option<Effect> {
        keys.chars().map(|c| app.key(KeyEvent::from(KeyCode::Char(c)))).last().flatten()
    }

    fn code(app: &mut App, code: KeyCode) -> Option<Effect> {
        app.key(KeyEvent::from(code))
    }

    fn ctrl(app: &mut App, c: char) -> Option<Effect> {
        app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    fn keys(app: &App) -> Vec<&str> {
        app.rows.iter().map(|&i| app.data.models[i].key.as_str()).collect()
    }

    fn menu(app: &App) -> Vec<(&str, usize)> {
        match &app.input {
            Input::Menu { items, .. } => items.iter().map(|(s, n)| (s.as_str(), *n)).collect(),
            _ => vec![],
        }
    }

    #[test]
    fn a_task_column_shows_the_benchmark_picked_in_its_dropdown() {
        let mut a = app();
        for (key, s) in [("gpt55", 0.4), ("mini", 0.7)] {
            let m = a.data.models.iter_mut().find(|m| m.key == key).unwrap();
            m.scores.insert("CursorBench".into(), s);
        }
        a.col = ECI + 1;
        press(&mut a, "d");
        assert_eq!(
            menu(&a)[..3],
            [("FrontierCode · Epoch AI", 2), ("CursorBench · Epoch AI", 2), ("DeepSWE · Epoch AI", 0)],
            "the task's score first, then each benchmark with the models it scored"
        );
        // The entry already shown changes nothing: a bound typed for the column stays.
        a.bounds.push((a.col, 1.0, f64::MAX));
        press(&mut a, " ");
        assert_eq!(a.bounds.len(), 1);
        a.bounds.clear();
        press(&mut a, "j ");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "s");
        assert_eq!((a.col_name(a.col), keys(&a)), ("CursorBench", vec!["mini", "gpt55", "opus5"]), "unscored last");
        assert_eq!(a.val(a.rows[0], a.col), Some(70.0));
        press(&mut a, "c");
        assert_eq!((a.col_name(a.col), keys(&a)[0]), ("Coding", "gpt55"), "c is back to the task's score");
        // A bound on the column goes with a pick, so the counts leave it out; the entry shown
        // already keeps it, and counts what the table shows.
        a.bounds.push((a.col, 1e9, f64::MAX));
        press(&mut a, "d");
        let entries =
            |shown| [("FrontierCode · Epoch AI", shown), ("CursorBench · Epoch AI", 2), ("DeepSWE · Epoch AI", 0)];
        assert_eq!(menu(&a)[..3], entries(0));
        // Choosing one shows it again, and no other is picked.
        press(&mut a, "j ");
        assert_eq!(menu(&a)[..3], entries(2), "the open list counts again, the bound gone");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        // A task's line is ranked by the pick, so choosing the task keeps it.
        assert_eq!((a.task.is_some(), a.col_name(ECI + 1)), (true, "CursorBench"));
        a.col = ECI + 1;
        press(&mut a, "d");
        assert_eq!((&a.input, a.col_name(a.col)), (&Input::None, "CursorBench"));
        assert!((0..NCOLS).all(|c| TASK_COLS.contains(&c) == col_benches(c).is_some()));
        // Leaving the task took its sort along.
        press(&mut a, "cs");
    }

    /// Arena's agent score is Agentic's, whose dropdown lists the signals it is made of first, in
    /// percent as the score. Its chat rating is in ECI's dropdown, rated, not in percent.
    #[test]
    fn arena_s_signals_and_ratings_are_in_the_task_columns_dropdowns() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        let m = data.models.iter_mut().find(|m| m.key == "mini").unwrap();
        (m.arena, m.tool_call) = (Some(8.7), true);
        m.arena_more = [("Steerability".into(), -1.2), ("Chat".into(), 1532.0)].into();
        a.set_data(data);
        a.col = AGENTIC;
        press(&mut a, "d");
        let signals = [("Task outcome · Arena", 0), ("Tool hallucination · Arena", 0), ("Steerability · Arena", 1)];
        assert_eq!(menu(&a)[..4], [[("Agent · Arena", 1)].as_slice(), &signals].concat());
        assert_eq!(menu(&a)[6], ("APEX-Agents · Epoch AI", 0), "Epoch's agentic benchmarks after them");
        let mini = a.data.models.iter().position(|m| m.key == "mini").unwrap();
        press(&mut a, "3j ");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.col_name(a.col), a.val(mini, a.col)), ("Steerability", Some(-1.2)));
        assert_eq!(shown(a.col - TEXT, -1.2, true, a.col_bench(a.col)), "-1.2");
        press(&mut a, "d ");
        assert_eq!((a.col_name(a.col), a.val(mini, a.col)), ("Agentic", Some(8.7)), "the picked one again drops it");
        code(&mut a, KeyCode::Esc);
        a.col = ECI;
        press(&mut a, "d");
        let chat = menu(&a).iter().position(|e| e.0 == "Chat · Arena").unwrap();
        press(&mut a, &format!("{chat}j "));
        assert_eq!((a.col_name(a.col), a.val(mini, a.col)), ("Chat", Some(1532.0)));
        assert_eq!(shown(a.col - TEXT, 1532.0, false, a.col_bench(a.col)), "1532", "a rating, not a percent");
        assert_eq!(view::bound_said("Chat", a.col, 1500.0, f64::INFINITY, a.col_bench(a.col)), "Chat≥1500");
        assert!(a.col_about(a.col).starts_with("chat rating"), "{}", a.col_about(a.col));
    }

    #[test]
    fn the_dev_dropdown_lists_countries_before_developers() {
        let mut a = app();
        for m in a.data.models.iter_mut().filter(|m| m.developer != "meta") {
            m.country = "USA".into();
        }
        a.rebuild();
        a.col = 0;
        press(&mut a, "ld");
        assert_eq!(menu(&a), [("all", 3), ("USA", 3), ("anthropic", 1), ("openai", 2)]);
        press(&mut a, "j ");
        assert_eq!(keys(&a).len(), 3, "every model of a developer from there");
        // With a developer picked too, either one shows a model.
        press(&mut a, "j ");
        assert_eq!((a.store.dev_pick.len(), keys(&a).len()), (2, 3));
    }

    #[test]
    fn dropdowns_pick_a_developer_and_a_price_level() {
        let mut a = app();
        a.col = PRICE + 1;
        press(&mut a, "d");
        assert_eq!((&a.input, a.status.as_str()), (&Input::None, "d opens a dropdown on the columns marked ▾"));
        a.col = 0;
        press(&mut a, "ld");
        assert_eq!(menu(&a), [("all", 3), ("anthropic", 1), ("openai", 2)], "developers A-Z, not by count");
        press(&mut a, "G");
        assert!(matches!(a.input, Input::Menu { list: List { sel: 2, .. }, .. }), "G to the last entry");
        press(&mut a, "gg");
        assert!(matches!(a.input, Input::Menu { list: List { sel: 0, .. }, .. }), "gg to the first");
        press(&mut a, "3gg");
        assert!(matches!(a.input, Input::Menu { list: List { sel: 2, .. }, .. }), "a count picks the entry");
        code(&mut a, KeyCode::Enter);
        assert!(
            matches!(a.input, Input::Menu { list: List { sel: 2, .. }, .. }),
            "enter toggles as space does: the dropdown stays open"
        );
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.store.dev_pick.as_slice(), keys(&a)), (&["openai".to_string()][..], vec!["gpt55", "mini"]));
        // Counts follow the developer picked; the price levels are maxima.
        press(&mut a, "lld");
        assert_eq!(menu(&a), [("all", 2), ("free", 0), ("≤$0.5", 0), ("≤$2", 1), ("≤$5", 1), ("≤$15", 2)]);
        press(&mut a, "jjj");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Esc);
        assert_eq!(keys(&a), ["mini"]);
        // Reopening starts on the level in effect; esc leaves it alone, "all" drops it.
        press(&mut a, "d");
        assert!(matches!(a.input, Input::Menu { list: List { sel: 3, .. }, .. }));
        code(&mut a, KeyCode::Esc);
        assert_eq!(keys(&a), ["mini"]);
        press(&mut a, "dkkk");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.bounds.len(), keys(&a).len()), (0, 2));
        // Space picks a level and keeps the dropdown open; again on it drops it.
        press(&mut a, "djjj ");
        assert_eq!((a.price_level(), keys(&a)), (Some(2), vec!["mini"]));
        // Kept for the CLI and the next start.
        let mut store = Store::default();
        store.price_pick = a.store.price_pick;
        let again = App::new(a.data.clone(), store);
        assert_eq!(again.price_level(), Some(2));
        assert!(matches!(a.input, Input::Menu { list: List { sel: 3, .. }, .. }));
        press(&mut a, "j ");
        assert_eq!((a.price_level(), keys(&a).len()), (Some(3), 1), "another level replaces it");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.price_level(), keys(&a).len()), (None, 2), "enter on the picked level drops it");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "c");
        assert_eq!((a.store.dev_pick.len(), keys(&a).len()), (0, 3));
        // A maximum typed with `<` replaces the level, and is no pick kept for the CLI.
        a.store.price_pick = Some(2);
        a.input = Input::Bound { col: PRICE, min: false, text: "2".into(), cur: 1 };
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.price_pick, a.bounds.len()), (None, 1));
    }

    /// The models a pick or a bound hides are excluded too: `E` shows them, the store keeps the
    /// bound for the CLI as it keeps the pick, and `XX` takes both back.
    #[test]
    fn a_pick_or_a_bound_excludes_what_it_hides() {
        let mut a = app();
        let sorted = |a: &App| {
            let mut k: Vec<String> = keys(a).into_iter().map(String::from).collect();
            k.sort();
            k
        };
        a.store.dev_pick = vec!["anthropic".into()];
        a.rebuild();
        press(&mut a, "E");
        assert_eq!(sorted(&a), ["gpt55", "mini"], "the models of the developers not picked");
        let on = |a: &mut App, key: &str| {
            let row = a.rows.iter().position(|&i| a.data.models[i].key == key).unwrap();
            a.select(row);
            a.hidden_by()
        };
        assert_eq!(on(&mut a, "mini").as_deref(), Some("anthropic picked in Dev"), "the status bar says why");
        press(&mut a, "aE");
        assert_eq!(sorted(&a), ["gpt55", "mini"], "the same from all, llama4 out of reach");
        press(&mut a, "m");
        a.store.dev_pick.clear();
        // A pick of `↓ downloadable`, which only the TUI knows, says so too.
        a.store.via_pick = vec![DOWNLOAD.into()];
        a.rebuild();
        press(&mut a, "E");
        let said = format!("{DOWNLOAD} picked in Via");
        assert_eq!(on(&mut a, "mini"), Some(said), "none here can be downloaded");
        press(&mut a, "E");
        a.store.via_pick.clear();
        let coding = TEXT + COLS.iter().position(|c| c.id == "coding").unwrap();
        a.input = Input::Bound { col: coding, min: true, text: "70".into(), cur: 2 };
        code(&mut a, KeyCode::Enter);
        assert!(a.take_bounds_changed() && !a.take_bounds_changed(), "kept once, to be saved");
        assert_eq!(a.store.bounds, [Bound { col: "coding".into(), min: Some(70.0), max: None }]);
        press(&mut a, "E");
        assert!(a.only == Some(EXCLUDED) && keys(&a).contains(&"mini"), "mini scores 60");
        assert_eq!(on(&mut a, "mini").as_deref(), Some("Coding≥70"));
        a.store.toggle_excluded("mini");
        assert_eq!(on(&mut a, "mini"), None, "excluded with e, its ✗ red says so");
        a.store.toggle_excluded("mini");
        assert_eq!(press(&mut a, "XX"), Some(Effect::Save));
        assert!(a.bounds.is_empty() && a.take_bounds_changed() && a.store.bounds.is_empty(), "XX takes it back");
        assert_eq!((a.only, keys(&a).len()), (None, 3), "and E, with nothing left to show");
        // A reload of the store brings the bounds it has, as another TUI saved them, and keeps
        // a size on Via, which only the session has.
        a.store.bounds = vec![Bound { col: "price".into(), min: None, max: Some(2.0) }];
        a.bounds.push((VIA, f64::NEG_INFINITY, 8.0));
        a.load_bounds();
        assert!(a.bounds.contains(&(VIA, f64::NEG_INFINITY, 8.0)), "{:?}", a.bounds);
        a.bounds.retain(|b| b.0 != VIA);
        a.rebuild();
        assert_eq!((a.bounds.as_slice(), keys(&a).len()), (&[(PRICE, f64::NEG_INFINITY, 2.0)][..], 1));
        // Price hidden with `|`: the bound stays for when it is back, applying to none meanwhile.
        a.store.hide.insert("price".into());
        a.set_cols();
        a.rebuild();
        assert_eq!((a.store.bounds.len(), keys(&a).len(), a.take_bounds_changed()), (1, 3, false));
    }

    #[test]
    fn e_leaves_out_a_developer_and_a_price_level() {
        let mut a = app();
        a.col = 1;
        press(&mut a, "dje");
        assert_eq!((a.store.dev_not.as_slice(), keys(&a)), (&["anthropic".to_string()][..], vec!["gpt55", "mini"]));
        press(&mut a, " ");
        assert_eq!(
            (a.store.dev_not.len(), a.store.dev_pick.len(), keys(&a)),
            (0, 1, vec!["opus5"]),
            "picked, it is not left out"
        );
        code(&mut a, KeyCode::Char('e'));
        code(&mut a, KeyCode::Esc);
        press(&mut a, "E");
        assert_eq!((a.only, keys(&a)), (Some(EXCLUDED), vec!["opus5"]), "E shows the ones a dropdown leaves out");
        assert_eq!(press(&mut a, "Ec"), Some(Effect::Save), "c takes them back, and the store with it");
        press(&mut a, "E");
        assert_eq!((a.store.dev_not.len(), a.only), (0, None), "so E has none to show");
        a.col = PRICE;
        let all = keys(&a).len();
        // Entry 3 is the level up to $2: what it shows and what leaving it out shows are all there is.
        press(&mut a, "djjj ");
        let under: Vec<String> = keys(&a).iter().map(|k| k.to_string()).collect();
        press(&mut a, "e");
        assert_eq!((a.store.price_not, a.price_level()), (Some(2), None), "the level picked would show nothing");
        assert!(!under.is_empty() && keys(&a).len() == all - under.len() && !keys(&a).contains(&under[0].as_str()));
        press(&mut a, "j ");
        assert_eq!((a.store.price_not, a.price_level(), keys(&a).len() < all - under.len()), (Some(2), Some(3), true));
        press(&mut a, "k ");
        assert_eq!((a.store.price_not, a.price_level()), (None, Some(2)), "picked, it is not left out");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "de");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.store.price_not, keys(&a).len()), (Some(2), all - under.len()));
        press(&mut a, "c");
        assert_eq!((a.store.price_not, keys(&a).len()), (None, all), "c clears it");
    }

    /// The price is the cheapest on the harnesses Via keeps, as `--via` has it.
    #[test]
    fn a_via_pick_sets_the_price() {
        let mut a = app();
        let offer = |h: &str, price: f64| Offer {
            provider: h.into(),
            input: price,
            output: price,
            available: true,
            via: vec![h.into()],
            ..Default::default()
        };
        a.data.models[0].offers = vec![offer("opencode", 0.0), offer("codex", 10.0)];
        a.reprice();
        let cost = |a: &App| (a.data.models[0].cost(), a.val(0, PRICE));
        assert_eq!(cost(&a), (Some(0.0), Some(0.0)), "no pick: the cheapest of all");
        a.col = VIA;
        // The entries: all, codex, opencode, claude.
        press(&mut a, "dj ");
        assert_eq!(cost(&a), (Some(10.0), Some(10.0)), "codex picked: what it charges");
        press(&mut a, " ");
        assert_eq!(cost(&a), (Some(0.0), Some(0.0)), "the pick dropped");
        press(&mut a, "je");
        assert_eq!(cost(&a), (Some(10.0), Some(10.0)), "opencode left out");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "c");
        assert_eq!(cost(&a), (Some(0.0), Some(0.0)), "c takes it back");
    }

    #[test]
    fn via_dropdown_picks_a_harness() {
        let mut a = app();
        a.col = VIA;
        assert_eq!(base_col_name(a.col), "Via");
        press(&mut a, "d");
        assert_eq!(menu(&a), [("all", 3), ("codex", 2), ("opencode", 2), ("claude", 1)]);
        press(&mut a, "/cla");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.store.via_pick.as_slice(), keys(&a)), (&["claude".to_string()][..], vec!["opus5"]));
        press(&mut a, "a");
        assert!(a.status.contains("same models while Via picks claude"), "all says why it shows no more: {}", a.status);
        a.status.clear();
        press(&mut a, "a");
        assert!(a.status.is_empty(), "a on all moved nowhere, so it says nothing: {}", a.status);
        press(&mut a, "m");
        press(&mut a, "c");
        assert_eq!((a.store.via_pick.len(), keys(&a).len()), (0, 3));
        // `e` leaves a harness out: only the models no other harness has go.
        press(&mut a, "dje");
        assert_eq!(
            (a.store.via_not.as_slice(), keys(&a).len()),
            (&["codex".to_string()][..], 3),
            "opencode has them too"
        );
        press(&mut a, "jje");
        assert_eq!(
            (a.store.via_not.len(), a.store.via_pick.len(), keys(&a)),
            (2, 0, vec!["gpt55", "mini"]),
            "claude alone had opus5"
        );
        press(&mut a, "e");
        assert_eq!((a.store.via_not.len(), keys(&a).len()), (1, 3), "again takes it back");
        press(&mut a, "e ");
        assert_eq!(
            (a.store.via_not.as_slice(), a.store.via_pick.as_slice()),
            (&["codex".to_string()][..], &["claude".to_string()][..])
        );
        press(&mut a, "gge");
        assert_eq!((a.store.via_not.len(), a.status.as_str()), (1, "all cannot be left out"));
        press(&mut a, "gg ");
        assert_eq!(
            (a.store.via_not.as_slice(), a.store.via_pick.len()),
            (&["codex".to_string()][..], 0),
            "all drops the picks, not what is left out"
        );
        code(&mut a, KeyCode::Esc);
        // A selected model you have no access to shows, but `not available` is no entry.
        a.store.toggle_marked("llama4");
        a.rebuild();
        press(&mut a, "d");
        let entries: Vec<&str> = menu(&a).into_iter().map(|(e, _)| e).collect();
        assert!(entries.contains(&"claude") && !entries.contains(&"not available"), "{entries:?}");
    }

    #[test]
    fn via_dropdown_picks_or_leaves_out_the_models_to_download() {
        let mut a = app();
        a.col = VIA;
        a.data.models[3].via.push(crate::data::OLLAMA.into());
        a.data.models[2].hf = Some("meta/llama4".into());
        a.tools = (vec![crate::data::OLLAMA], vec![]);
        let pick = |a: &mut App, entry: &str| {
            press(a, "d");
            press(a, &format!("/{entry}"));
            code(a, KeyCode::Enter);
            code(a, KeyCode::Enter);
            code(a, KeyCode::Esc);
            code(a, KeyCode::Esc);
        };
        press(&mut a, "d");
        assert!(menu(&a).iter().any(|e| e.0 == "ollama"), "ollama is the one that runs it here");
        assert!(!menu(&a).iter().any(|e| e.0 == "installed"), "nothing ollama and llama.cpp do not say");
        code(&mut a, KeyCode::Esc);
        pick(&mut a, "ollama");
        assert_eq!((a.store.via_pick.as_slice(), keys(&a)), (&["ollama".to_string()][..], vec!["mini"]));
        assert!(a.filtered_too(), "recommend says so");
        press(&mut a, "c");
        assert_eq!((keys(&a).len(), a.store.via_pick.len()), (3, 0), "c clears it");
        // With all, the ones ollama or llama.cpp can download have an entry of their own.
        press(&mut a, "a");
        pick(&mut a, "download");
        assert_eq!(keys(&a), ["llama4"], "it has a repo to download");
        press(&mut a, "c");
        a.store.via_not = vec![DOWNLOAD.into()];
        a.rebuild();
        assert!(!keys(&a).contains(&"llama4"), "left out, it is not shown");
        (a.data.models[2].via, a.data.models[2].available) = (vec!["codex".into()], true);
        a.rebuild();
        assert!(!keys(&a).contains(&"llama4"), "nor when a harness has it too");
        a.store.via_not = vec!["codex".into()];
        a.rebuild();
        assert!(keys(&a).contains(&"llama4"), "its harness left out, x still downloads it");
        let downloads = |a: &mut App| {
            press(a, "d");
            assert!(!menu(a).is_empty(), "the dropdown is open");
            let n = menu(a).iter().find(|e| e.0 == DOWNLOAD).map_or(0, |e| e.1);
            code(a, KeyCode::Esc);
            n
        };
        assert_eq!(downloads(&mut a), 1);
        // On mine a download is not one you have, so it does not keep the model.
        press(&mut a, "m");
        assert!(!keys(&a).contains(&"llama4"), "on mine its harness left out hides it");
        assert_eq!(downloads(&mut a), 0, "and picking ↓ downloadable would not show it");
        // ✓ selected keeps it as all does, and E lists what mine hides, from all too.
        a.store.toggle_marked("llama4");
        a.rebuild();
        press(&mut a, "S");
        assert!(keys(&a).contains(&"llama4"), "selected, a download keeps it");
        press(&mut a, "a");
        press(&mut a, "E");
        assert_eq!((a.only, keys(&a).contains(&"llama4")), (Some(EXCLUDED), true), "E from all");
        assert_eq!(a.hidden_by().as_deref(), Some("codex left out in Via"));
        a.store.toggle_marked("llama4");
        press(&mut a, "a");
        (a.data.models[2].via, a.data.models[2].available) = (vec![], false);
        a.store.via_not.clear();
        a.rebuild();
        pick(&mut a, "download");
        a.sized([("llama4", Download::Gone)]);
        assert!(keys(&a).is_empty(), "Hugging Face has no GGUF copy of it after all");
    }

    #[test]
    fn x_says_the_size_of_a_download_once_known() {
        let mut a = app();
        let get = |k: &str| Effect::Launch(["modelcmp", "get", k, "--via", "ollama"].map(String::from).to_vec());
        let run = Effect::Launch(vec!["codex".into(), "--model".into(), "mini".into()]);
        let items = vec![("codex".to_string(), run), ("get".into(), get("mini")), ("other".into(), get("llama4"))];
        a.input = Input::choose("open in which harness?", Kind::Launch, items, 1);
        let got = Some(Effect::Copy("modelcmp get mini --via ollama".into()));
        assert_eq!(press(&mut a, "y"), got, "y on a download copies its command, without the TUI's --pause");
        assert_eq!(press(&mut a, "Y"), Some(Effect::Copy("p/mini".into())), "Y the model's id");
        a.sized([("mini", Download::Size(2_500_000_000))]);
        a.sized([("llama4", Download::Gone)]);
        let Input::Choose { items, .. } = &a.input else { panic!("the list stays open") };
        let labels: Vec<&str> = items.iter().map(|i| i.0.as_str()).collect();
        assert_eq!(labels, ["codex", "get (2.5 GB)", "other (no GGUF copy)"], "each on its model's download");
        assert_eq!(a.sizes(), [("mini".to_string(), 2_500_000_000)].into(), "the size is kept, not the lack of one");
        // Hugging Face is asked once for the model under the cursor, and again after a refresh
        // when it did not answer.
        a.input = Input::None;
        let key = a.current().unwrap().key.clone();
        assert!(key != "mini" && key != "llama4", "{key}");
        a.data.models.iter_mut().for_each(|m| m.hf = Some(format!("o/{}", m.key)));
        // With no runner here or to install, no row marks `↓`: the cursor's is asked alone.
        a.tools = (vec![], vec![]);
        assert!(a.size_wanted());
        a.sized([(key.as_str(), Download::NoAnswer)]);
        assert!(!a.size_wanted(), "not while the cursor stays");
        a.refreshed(Err("offline".to_string()), (vec![], vec![]));
        assert!(a.size_wanted() && a.sizes().len() == 1, "a refresh asks again, the sizes staying");
        assert_eq!(a.downloads["llama4"], Download::Gone, "and the lack of a copy");
        // The local rows on screen are asked with it, each once.
        let other = a.rows.iter().map(|&i| a.data.models[i].key.clone()).find(|k| *k != key && k != "mini").unwrap();
        // And the ones Via marks `↓`, local or not.
        a.tools = (vec![crate::data::LLAMA], vec![]);
        assert!(a.unsized_models().any(|m| m.key == other && !a.local(m)), "a ↓ on screen gets its size");
        a.data.models.iter_mut().for_each(|m| m.via.push(crate::data::OLLAMA.into()));
        // Of one ollama has too, with no download to offer: its details say the size.
        a.tools = (vec![crate::data::OLLAMA], vec![]);
        let asked: Vec<String> = a.size_ask().into_iter().map(|q| q.0).collect();
        a.tools = (vec![crate::data::LLAMA], vec![]);
        assert!(asked.contains(&key) && asked.contains(&other), "{asked:?}");
        assert_eq!(asked.iter().filter(|k| **k == key).count(), 1, "the cursor's row is asked once");
        assert!(!asked.contains(&"mini".to_string()) && !a.size_wanted(), "not the ones known");
        // Via marks the ones `x` can download, with the size once known.
        let marks = ["mini", "llama4", &key].map(|k| a.download(a.data.models.iter().find(|m| m.key == k).unwrap()));
        assert_eq!(marks, [Some("↓ 2.5 GB".into()), None, Some("↓".into())], "none where there is no copy");
        a.tools = (vec![crate::data::OLLAMA], vec![]);
        assert_eq!(a.download(a.current().unwrap()), None, "nor where ollama has it and is all there is");
        a.tools.1 = vec![crate::data::LLAMA];
        assert_eq!(a.download(a.current().unwrap()), None, "nor to install another runner for it");
        let mut none = a.current().unwrap().clone();
        none.via.clear();
        let how: Vec<_> = getters(&none, &a.tools).collect();
        assert_eq!(how, [("ollama", "download and run"), ("llama-cli", "install, download and run")]);
        assert_eq!(press(&mut a, "r"), Some(Effect::Refresh));
        assert!(!a.downloads.contains_key("llama4") && a.sizes().len() == 1, "r asks again of a lack of a copy");
    }

    #[test]
    fn pi_launches_with_the_provider_it_listed() {
        let o = crate::data::Offer {
            provider: "openai".into(),
            id: "gpt55".into(),
            via: vec!["pi".into()],
            ..Default::default()
        };
        let m = Model { offers: vec![o], ..Default::default() };
        let listed = BTreeMap::from([("pi".to_string(), vec!["openai-codex/gpt55".to_string()])]);
        assert_eq!(launch_cmd(&m, "pi", &listed).unwrap(), ["pi", "--model", "openai-codex/gpt55"]);
        assert_eq!(launch_cmd(&m, "pi", &BTreeMap::new()).unwrap()[2], "openai/gpt55", "unlisted: models.dev's own");
    }

    #[test]
    fn the_id_is_the_one_opencode_takes() {
        let offer = |provider: &str, id: &str, via: &str| crate::data::Offer {
            provider: provider.into(),
            id: id.into(),
            via: vec![via.into()],
            available: true,
            input: 3.0,
            output: 15.0,
            ..Default::default()
        };
        let offers = vec![
            offer("anthropic", "claude-sonnet-5-5", "claude"),
            offer("openrouter", "anthropic/claude-sonnet-5.5", "opencode"),
        ];
        let mut m = Model { key: "sonnet".into(), offers, ..Default::default() };
        let listed = BTreeMap::new();
        assert_eq!(m.price().unwrap().provider, "anthropic", "at the same price, the first is the one you'd pay");
        assert_eq!(model_id(&m, &listed), "openrouter/anthropic/claude-sonnet-5.5", "opencode has OpenRouter's");
        // Of two that opencode reaches, the one you'd pay, not the first.
        let mut bedrock = offer("amazon-bedrock", "anthropic.claude-sonnet-5-5", "opencode");
        bedrock.input = 6.0;
        m.offers.insert(0, bedrock);
        assert_eq!(model_id(&m, &listed), "openrouter/anthropic/claude-sonnet-5.5");
        assert_eq!(launch_cmd(&m, "opencode", &listed).unwrap()[2], "openrouter/anthropic/claude-sonnet-5.5");
        m.offers.truncate(2);
        m.offers.remove(0);
        assert_eq!(model_id(&m, &listed), "anthropic/claude-sonnet-5-5", "with neither, the one you'd pay");
    }

    #[test]
    fn x_lists_the_harnesses_even_one() {
        let mut a = app();
        for m in &mut a.data.models {
            let via = m.via.clone();
            m.offers[0].via = via;
        }
        let cmd = |h: &str, id: &str| Some(Effect::Launch(vec![h.into(), "--model".into(), id.into()]));
        assert_eq!(press(&mut a, "x"), None, "gpt55 has codex and opencode");
        assert!(matches!(&a.input, Input::Choose { items, list: List { sel: 0, .. }, .. } if items.len() == 2));
        assert_eq!(press(&mut a, "jj"), None, "j stops at the last");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.input, Input::None, "esc cancels");
        press(&mut a, "j");
        assert_eq!(a.mouse(Mouse::Harness(0, 1)), cmd("opencode", "p/gpt55"), "a double click on it in Via opens it");
        assert_eq!((a.selected(), &a.input), (0, &Input::None), "its row highlighted");
        press(&mut a, "xj");
        assert_eq!(code(&mut a, KeyCode::Enter), cmd("opencode", "p/gpt55"), "opencode takes provider/model");
        assert_eq!(a.input, Input::None);
        press(&mut a, "G");
        assert_eq!(press(&mut a, "x"), None, "one harness: still listed, as o's one site");
        assert_eq!(code(&mut a, KeyCode::Enter), cmd("claude", "opus5"));
        a.dir = std::env::temp_dir().to_string_lossy().into_owned();
        press(&mut a, "x");
        assert_eq!(code(&mut a, KeyCode::Enter), None, "the folder is asked on the harness, the list open");
        let text = |a: &App| a.open_list().and_then(|l| l.edit.as_ref().map(|e| (e.text.clone(), e.err.is_some())));
        assert_eq!(text(&a), Some((a.dir.clone(), false)), "starting from this one");
        press(&mut a, "/no/such/");
        a.key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(text(&a).map(|t| t.0), Some(format!("{}/no/", a.dir)), "ctrl-w cuts one folder");
        // The word keys stop at `/` too, and ^d and alt-backspace cut as in a shell.
        let keys = |a: &mut App, keys: &[(KeyCode, KeyModifiers)]| {
            for &(k, m) in keys {
                a.key(KeyEvent::new(k, m));
            }
            a.open_list().and_then(|l| l.edit.as_ref().map(|e| e.text[a.dir.len()..].to_string()))
        };
        let (alt, ctrl) = (KeyModifiers::ALT, KeyModifiers::CONTROL);
        assert_eq!(keys(&mut a, &[(KeyCode::Char('b'), alt), (KeyCode::Char('d'), ctrl)]).as_deref(), Some("/o/"));
        assert_eq!(keys(&mut a, &[(KeyCode::Char('f'), alt), (KeyCode::Backspace, alt)]).as_deref(), Some("//"));
        press(&mut a, "x");
        assert_eq!(keys(&mut a, &[(KeyCode::Left, ctrl), (KeyCode::Char('d'), alt)]).as_deref(), Some("//"), "x cut");
        press(&mut a, "no-such");
        a.key(KeyEvent::new(KeyCode::Char('u'), ctrl));
        a.key(KeyEvent::new(KeyCode::Char('k'), ctrl));
        let here = std::fs::canonicalize(&a.dir).unwrap().to_string_lossy().into_owned();
        assert!(
            matches!(code(&mut a, KeyCode::Enter), Some(Effect::LaunchIn(d, _)) if d == here),
            "no path is this folder"
        );
        press(&mut a, "x");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "/no-such");
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!(text(&a).map(|t| t.1), Some(true), "no folder: said, the text still there");
        code(&mut a, KeyCode::Esc);
        assert!(text(&a).is_none() && a.input != Input::None, "esc leaves the entry alone");
        code(&mut a, KeyCode::Enter);
        let there = std::fs::canonicalize(&a.dir).unwrap().to_string_lossy().into_owned();
        let run = vec!["claude".into(), "--model".into(), "opus5".into()];
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::LaunchIn(there, run)));
        // Tab goes as far as the folders agree, then through them, and back tab the other way.
        let dir = std::env::temp_dir().join(format!("modelcmp-tab-{}", std::process::id()));
        for d in ["aa", "ab"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        a.dir = dir.to_string_lossy().into_owned();
        press(&mut a, "x");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "/");
        let mut tab = |k| {
            code(&mut a, k);
            a.open_list().and_then(|l| Some(l.edit.as_ref()?.text.rsplit_once("/a")?.1.to_string()))
        };
        let got: Vec<_> = [KeyCode::Tab, KeyCode::Tab, KeyCode::Tab, KeyCode::Tab, KeyCode::BackTab]
            .into_iter()
            .map(|k| tab(k).unwrap_or_default())
            .collect();
        assert_eq!(got, ["a/", "b/", "a/", "b/", "a/"], "on the first at once");
        assert_eq!(code(&mut a, KeyCode::Enter), None, "enter takes the folder tab is on");
        assert!(a.open_list().is_some_and(|l| l.edit.is_some()), "and the next one opens");
        assert!(matches!(code(&mut a, KeyCode::Enter), Some(Effect::LaunchIn(d, _)) if d.ends_with("/aa")));
        std::fs::remove_dir_all(dir).unwrap();
        a.dir.clear();
        press(&mut a, "a");
        let llama = a.rows.iter().position(|&r| a.data.models[r].key == "llama4").unwrap();
        a.select(llama);
        assert_eq!(press(&mut a, "x"), None);
        assert!(a.status.starts_with("no harness has"), "{}", a.status);
    }

    /// A double click on a harness in Via is `x` and a pick of it, so it asks the folder too.
    #[test]
    fn a_double_click_on_a_harness_asks_the_folder_as_x_does() {
        let mut a = app();
        for m in &mut a.data.models {
            let via = m.via.clone();
            m.offers[0].via = via;
        }
        a.dir = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(a.mouse(Mouse::Harness(0, 1)), None, "nothing opens yet");
        let edit = a.open_list().and_then(|l| Some((l.sel, l.edit.as_ref()?.text.clone())));
        assert_eq!(edit, Some((1, a.dir.clone())), "the folder is written on opencode's entry");
        let here = std::fs::canonicalize(&a.dir).unwrap().to_string_lossy().into_owned();
        let run = vec!["opencode".into(), "--model".into(), "p/gpt55".into()];
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::LaunchIn(here, run)), "enter opens it there");
    }

    /// `B` finds a benchmark of any task column, from any column, and shows it in its own.
    #[test]
    fn b_finds_a_benchmark_of_any_task_column() {
        let mut a = app();
        a.col = 0;
        press(&mut a, "B/remote");
        let on = |a: &App| match &a.input {
            // The label, without the count after it.
            Input::Choose { kind: Kind::Bench, items, list, .. } => {
                items[list.sel].0.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end().to_string()
            }
            _ => panic!("{:?}", a.input),
        };
        assert_eq!(on(&a), "Remote Labor Index · Epoch AI · Agentic");
        let remote = Effect::Bench(ECI + 2, Some("Remote Labor Index"));
        assert!(!a.ticked(&remote) && a.ticked(&Effect::Bench(ECI + 2, None)), "the task's score is ticked");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.col, a.col_bench(ECI + 2)), (ECI + 2, Some("Remote Labor Index")));
        assert_eq!(a.input, Input::None);
        assert_eq!(a.status, "Agentic shows Remote Labor Index · Epoch AI");
        press(&mut a, "B");
        assert_eq!(on(&a), "Remote Labor Index · Epoch AI · Agentic", "on the one the column shows");
        assert!(a.ticked(&remote), "ticked, as in the dropdown");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.col_bench(ECI + 2), None, "picked again, the task's score is back");
        // A column hidden while the list is open is not picked in, nor is the cursor put on it.
        a.col = 0;
        press(&mut a, "B/remote");
        code(&mut a, KeyCode::Enter);
        a.toggle_col(ECI + 2);
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.col, a.col_bench(ECI + 2)), (0, None), "{}", a.status);
        assert!(a.status.starts_with("Agentic no longer lists it"), "{}", a.status);
        a.toggle_col(ECI + 2);
        a.task = crate::fit::task("coding");
        press(&mut a, "B");
        assert!(a.input == Input::None && a.status.starts_with("a task is in use"), "{}", a.status);
    }

    /// `]` `[` in the `B` list go round the benchmarks the columns show, as in `|`'s list.
    #[test]
    fn brackets_go_round_the_ticked_benchmarks() {
        let mut a = app();
        a.col = 0;
        press(&mut a, "B");
        let sel = |a: &App| match &a.input {
            Input::Choose { kind: Kind::Bench, list, .. } => list.sel,
            _ => panic!("{:?}", a.input),
        };
        // A column's entries: its task's score first, then its benchmarks.
        let entries = |id| benched(id).unwrap().1.len() + 1;
        press(&mut a, "]");
        assert_eq!(sel(&a), entries("eci"), "] to the next ticked one");
        press(&mut a, "]]");
        assert_eq!(sel(&a), 0, "wrapping from the last to the first");
        press(&mut a, "[");
        assert_eq!(sel(&a), entries("eci") + entries("coding"), "[ the other way round");
    }

    #[test]
    fn dropdown_search() {
        let mut a = app();
        a.col = 0;
        press(&mut a, "ld/OPEN");
        // The entry under the cursor, the search and whether it is being typed.
        let on = |a: &App| match &a.input {
            Input::Menu { items, list, .. } => (items[list.sel].0.clone(), list.query.clone(), list.typing),
            _ => panic!("{:?}", a.input),
        };
        assert_eq!(on(&a), ("openai".into(), "OPEN".into(), true), "the cursor on the first match");
        code(&mut a, KeyCode::Enter);
        assert_eq!(on(&a), ("openai".into(), "OPEN".into(), false), "enter keeps the search");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.store.dev_pick.as_slice(), on(&a).1.as_str()), (&["openai".to_string()][..], "OPEN"));
        code(&mut a, KeyCode::Esc);
        assert_eq!(on(&a), ("openai".into(), String::new(), false), "esc clears the search kept");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "dj");
        let from = on(&a).0;
        press(&mut a, "/anth");
        code(&mut a, KeyCode::Backspace);
        code(&mut a, KeyCode::Esc);
        assert_eq!(on(&a), (from.clone(), String::new(), false), "esc goes back to where the search started");
        press(&mut a, "/zzz");
        assert_eq!(on(&a).0, from, "no match leaves the cursor");
        press(&mut a, "gg");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "gg");
        assert_eq!(on(&a).0, "all");
        code(&mut a, KeyCode::Enter);
        assert!(a.store.dev_pick.is_empty(), "enter on all drops them all");
    }

    #[test]
    fn search_forgives_a_typo_only_when_nothing_matches() {
        let mut a = app();
        press(&mut a, "/opsu");
        assert_eq!((keys(&a), a.typos), (vec!["opus5"], true));
        ctrl(&mut a, 'u');
        press(&mut a, "mini");
        assert_eq!((keys(&a), a.typos), (vec!["mini"], false));
    }

    #[test]
    fn ctrl_w_deletes_a_word_in_every_prompt() {
        let mut a = app();
        let back = (a.col, a.hscroll);
        press(&mut a, "ifast enough  ");
        ctrl(&mut a, 'w');
        assert_eq!(
            a.input,
            Input::Note { key: "gpt55".into(), text: "fast ".into(), cur: 5, back },
            "trailing spaces go with the word"
        );
        ctrl(&mut a, 'w');
        ctrl(&mut a, 'w');
        assert_eq!(a.input, Input::Note { key: "gpt55".into(), text: String::new(), cur: 0, back });
        code(&mut a, KeyCode::Esc);
        press(&mut a, "/gpt 5");
        ctrl(&mut a, 'w');
        assert_eq!((a.query.as_str(), keys(&a).len()), ("gpt ", 1));
        ctrl(&mut a, 'u');
        assert_eq!((a.query.as_str(), keys(&a).len()), ("", 3));
        code(&mut a, KeyCode::Esc);
        a.col = 1;
        press(&mut a, "d/anth");
        ctrl(&mut a, 'w');
        assert!(matches!(&a.input, Input::Menu { list: List { query, sel: 1, .. }, .. } if query.is_empty()));
    }

    #[test]
    fn prompts_edit_around_a_cursor() {
        let mut a = App::new(Data::default(), Store::default());
        let note = |a: &App| match &a.input {
            Input::Note { text, cur, .. } => (text.clone(), *cur),
            _ => unreachable!(),
        };
        a.input = Input::Note { key: "gpt55".into(), text: "über fast".into(), cur: 9, back: (0, 0) };
        let alt = |a: &mut App, c: char| a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT));
        alt(&mut a, 'b');
        assert_eq!(note(&a), ("über fast".into(), 6), "alt-b to the word start");
        code(&mut a, KeyCode::Left);
        code(&mut a, KeyCode::Backspace);
        assert_eq!(note(&a), ("übe fast".into(), 4), "backspace drops the multibyte char before");
        code(&mut a, KeyCode::Delete);
        press(&mut a, "r");
        assert_eq!(note(&a), ("überfast".into(), 5));
        ctrl(&mut a, 'a');
        alt(&mut a, 'd');
        assert_eq!(note(&a), (String::new(), 0), "alt-d drops the word after");
        press(&mut a, "one two");
        let ctrl_arrow = |a: &mut App, c| a.key(KeyEvent::new(c, KeyModifiers::CONTROL));
        ctrl_arrow(&mut a, KeyCode::Left);
        assert_eq!(note(&a), ("one two".into(), 4), "ctrl-left to the word start");
        ctrl_arrow(&mut a, KeyCode::Right);
        assert_eq!(note(&a), ("one two".into(), 7), "ctrl-right to the word end");
        ctrl(&mut a, 'b');
        ctrl(&mut a, 'b');
        ctrl(&mut a, 'u');
        assert_eq!(note(&a), ("wo".into(), 0), "ctrl-u drops what is before the cursor");
        ctrl(&mut a, 'f');
        ctrl(&mut a, 'k');
        code(&mut a, KeyCode::Home);
        code(&mut a, KeyCode::End);
        code(&mut a, KeyCode::Right);
        assert_eq!(note(&a), ("w".into(), 1), "ctrl-k drops the rest; end stays put");
        alt(&mut a, 'f');
        assert_eq!(note(&a), ("w".into(), 1));
        // A bound only takes digits, wherever the cursor is.
        a.input = Input::Bound { col: PRICE, min: true, text: "15".into(), cur: 1 };
        press(&mut a, "x.");
        assert!(matches!(&a.input, Input::Bound { text, cur: 2, .. } if text == "1.5"));
    }

    #[test]
    fn c_clears_the_filters_from_an_open_dropdown() {
        let mut a = app();
        a.col = 1;
        press(&mut a, "djj ke");
        assert!(!a.store.dev_pick.is_empty() && !a.store.dev_not.is_empty());
        assert_eq!(press(&mut a, "c"), Some(Effect::Save), "the store keeps the picks for the CLI");
        assert!(a.store.dev_pick.is_empty() && a.store.dev_not.is_empty() && keys(&a).len() == 3, "{:?}", keys(&a));
        assert!(matches!(a.input, Input::Menu { col: 1, list: List { sel: 0, .. }, .. }), "open on all");
        // While searching, c is typed.
        press(&mut a, "/c");
        assert!(matches!(&a.input, Input::Menu { list: List { query, .. }, .. } if query == "c"));
    }

    #[test]
    fn m_toggles_several_dropdown_entries() {
        let mut a = app();
        a.col = 1;
        press(&mut a, "djjm");
        assert!(a.store.dev_pick.is_empty() && matches!(a.input, Input::Menu { .. }), "m does nothing");
        press(&mut a, " ");
        assert!(matches!(a.input, Input::Menu { .. }), "the dropdown stays open");
        assert_eq!((a.store.dev_pick.as_slice(), keys(&a)), (&["openai".to_string()][..], vec!["gpt55", "mini"]));
        press(&mut a, "k ");
        assert_eq!(keys(&a), ["gpt55", "mini", "opus5"], "both developers show");
        // ] [ go round the ticked entries, as in f's grid: anthropic at 1, openai at 2.
        for sel in [2, 1] {
            press(&mut a, "]");
            assert!(matches!(a.input, Input::Menu { list: List { sel: s, .. }, .. } if s == sel), "] to {sel}");
        }
        press(&mut a, "j ");
        assert_eq!((a.store.dev_pick.as_slice(), keys(&a)), (&["anthropic".to_string()][..], vec!["opus5"]));
        press(&mut a, "/open ");
        assert_eq!(a.store.dev_pick, ["anthropic"], "while searching, space is typed");
        code(&mut a, KeyCode::Backspace);
        code(&mut a, KeyCode::Esc);
        press(&mut a, " ");
        assert_eq!(a.store.dev_pick, ["anthropic", "openai"], "esc ends the search on the match, space toggles it");
        press(&mut a, "kk ");
        assert!(a.store.dev_pick.is_empty(), "space on all drops them all");
        press(&mut a, "]");
        assert_eq!(a.status, "no other ticked entry is shown", "all is the ticked one with nothing picked");
        press(&mut a, "j");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.store.dev_pick, ["anthropic"], "enter toggles one");
        code(&mut a, KeyCode::Enter);
        assert!(
            a.store.dev_pick.is_empty() && matches!(a.input, Input::Menu { .. }),
            "again drops it, the dropdown open"
        );
    }

    #[test]
    fn v_ranges_over_dropdown_entries() {
        let mut a = app();
        let range = |a: &App| if let Input::Menu { list, .. } = &a.input { list.range() } else { None };
        let (anthropic, openai) = ("anthropic".to_string(), "openai".to_string());
        a.col = 1;
        // The entries are any, anthropic and openai.
        press(&mut a, "djvj");
        assert_eq!(range(&a), Some(1..=2));
        press(&mut a, " ");
        assert_eq!(
            (&a.store.dev_pick, a.status.as_str(), range(&a)),
            (&vec![anthropic.clone(), openai.clone()], "picked 2 entries", None)
        );
        press(&mut a, "vk ");
        assert_eq!(
            (a.store.dev_pick.len(), a.status.as_str()),
            (0, "dropped 2 entries"),
            "again on all picked drops them"
        );
        press(&mut a, "kvGe");
        assert_eq!(a.store.dev_not, [anthropic.clone(), openai], "all in a range is skipped");
        press(&mut a, "vgge");
        assert_eq!((a.store.dev_not.len(), a.status.as_str()), (0, "took back 2 entries"));
        // Space on any alone still drops the picks, and e on it alone still refuses.
        press(&mut a, "j ");
        assert_eq!(a.store.dev_pick, ["anthropic"]);
        press(&mut a, "gg ");
        assert!(a.store.dev_pick.is_empty());
        press(&mut a, "e");
        assert_eq!(a.status, "all cannot be left out");
        press(&mut a, "v");
        code(&mut a, KeyCode::Esc);
        assert!(matches!(&a.input, Input::Menu { list, .. } if list.visual.is_none()), "esc cancels the range only");
        // A click on an entry's ✗ is for that entry alone, and one outside closes the dropdown.
        press(&mut a, "vG");
        a.mouse(Mouse::Exclude(1));
        assert_eq!(a.store.dev_not, [anthropic]);
        press(&mut a, "v");
        a.mouse(Mouse::Outside);
        assert_eq!(a.input, Input::None, "a click outside closes it with a range too");
        press(&mut a, "lld");
        press(&mut a, "v");
        assert_eq!(a.status, "v highlights a range only in the Dev and Via dropdowns");
    }

    #[test]
    fn n_goes_from_match_to_match_in_recommend() {
        let mut a = app();
        press(&mut a, "n");
        assert!(a.status.contains("the table's / filter shows only matches"), "{}", a.status);
        press(&mut a, "R");
        press(&mut a, "n");
        assert!(a.status.contains("/ searches first"), "{}", a.status);
        // A task's name, typed: the cursor leaves the `from` line for it.
        let vision = TASKS.iter().position(|t| t.name == "vision").unwrap();
        press(&mut a, "/vis");
        assert_eq!((a.among, a.task_cur, a.task_sel), (None, vision, 0), "on the first match as it is typed");
        code(&mut a, KeyCode::Enter);
        // A model in a box: every stop `n` makes has it, and `N` goes back the way it came.
        let name = (0..a.task_count()).find_map(|t| a.tier_picks(t).iter().flatten().next().map(|p| p.0.name.clone()));
        let name = name.unwrap();
        code(&mut a, KeyCode::Esc);
        press(&mut a, &format!("/{name}"));
        code(&mut a, KeyCode::Enter);
        let mut seen = vec![(a.task_cur, a.task_sel)];
        let count: usize = a.status.rsplit(' ').next().unwrap().parse().unwrap();
        assert!(a.status.starts_with("match 1 of ") && count > 1, "{}", a.status);
        for _ in 1..count {
            press(&mut a, "n");
            assert_eq!(a.current().map(|m| m.name.clone()), Some(name.clone()));
            seen.push((a.task_cur, a.task_sel));
        }
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "row by row: {seen:?}");
        press(&mut a, "n");
        assert_eq!((a.task_cur, a.task_sel), seen[0], "round again after the last");
        press(&mut a, "N");
        assert_eq!((a.task_cur, a.task_sel), *seen.last().unwrap(), "N the previous, round to the last");
        press(&mut a, "/qqq");
        assert!(a.status.contains("no task or model matches qqq"), "{}", a.status);
        // `i` is the note, on the model of the box.
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        press(&mut a, "i");
        assert!(matches!(a.input, Input::Note { .. }));
    }

    #[test]
    fn a_count_before_n_goes_round_the_matches_in_one_move() {
        // Help and recommend build their matches for each move, so `99999n`, the biggest count,
        // made one move at a time would freeze the TUI for a minute.
        for open in ["?", "R"] {
            let mut a = app();
            press(&mut a, &format!("{open}/a"));
            code(&mut a, KeyCode::Enter);
            let at = |a: &App| -> (usize, usize) {
                let (k, of) = a.status.strip_prefix("match ").unwrap().split_once(" of ").unwrap();
                (k.parse().unwrap(), of.parse().unwrap())
            };
            let (k, of) = at(&a);
            assert!(of > 1, "{open}: {}", a.status);
            let start = std::time::Instant::now();
            press(&mut a, "99999n");
            assert!(start.elapsed().as_secs() < 1, "{open}: took {:?}", start.elapsed());
            assert_eq!(at(&a), ((k - 1 + 99_999) % of + 1, of), "{open}: round again as often as it takes");
            press(&mut a, "99999N");
            assert_eq!(at(&a), (k, of), "{open}: and N as far back");
        }
    }

    #[test]
    fn row_keys_do_nothing_behind_help_and_compare() {
        let mut a = app();
        press(&mut a, "?");
        assert_eq!(press(&mut a, "y"), None);
        press(&mut a, "i f ");
        assert_eq!((&a.input, a.store.marked.len()), (&Input::None, 0));
    }

    #[test]
    fn shows_available_unless_all() {
        let mut a = app();
        assert_eq!(a.rows.len(), 3);
        press(&mut a, "a");
        assert_eq!(a.rows.len(), 4);
    }

    #[test]
    fn starts_by_the_agent_score_best_first_and_blanks_sink_either_way() {
        let mut a = app();
        let mut fresh = App::new(a.data.clone(), Store::default());
        assert_eq!((fresh.col, fresh.sort_col, fresh.descending), (AGENTIC, AGENTIC, true));
        press(&mut fresh, "a");
        assert_eq!(keys(&fresh), ["gpt55", "mini", "llama4", "opus5"], "no Arena scores: by the index, not by name");
        fresh.store.hide.insert("agentic".into());
        fresh.set_cols();
        assert_eq!((fresh.col, fresh.sort_col), (ECI, ECI), "Agentic left out: by the index");
        // The fixture has no Arena scores, so it is by the index.
        assert_eq!(keys(&a), ["gpt55", "mini", "opus5"]);
        press(&mut a, "s");
        assert!(!a.descending, "the cursor is on the sort's column, so s reverses");
        assert_eq!(keys(&a), ["mini", "gpt55", "opus5"]);
        a.col = PRICE;
        press(&mut a, "s");
        assert_eq!(keys(&a), ["mini", "opus5", "gpt55"]);
        press(&mut a, "s");
        assert_eq!(keys(&a), ["gpt55", "opus5", "mini"]);
    }

    #[test]
    fn column_cursor_and_sort_by_price() {
        let mut a = app();
        a.col = 0;
        press(&mut a, "s");
        assert!(!a.descending, "names read A-Z");
        assert_eq!(keys(&a), ["gpt55", "mini", "opus5"]);
        press(&mut a, "ls");
        assert_eq!(a.col, 1);
        assert_eq!(keys(&a), ["opus5", "gpt55", "mini"], "by developer, names breaking ties");
        press(&mut a, "s");
        assert_eq!(keys(&a), ["mini", "gpt55", "opus5"]);
        press(&mut a, "lls");
        assert_eq!(numeric(a.col).unwrap().name, "Price");
        assert!(!a.descending, "prices cheapest first");
        assert_eq!(keys(&a), ["mini", "opus5", "gpt55"]);
        a.col = NCOLS - 1;
        press(&mut a, "l");
        assert_eq!(a.col, 0, "wraps");
        press(&mut a, "h");
        assert_eq!(a.col, NCOLS - 1);
    }

    #[test]
    fn every_column_says_what_it_means() {
        assert!(base_col_about(0).contains("Via"));
        assert!(base_col_about(1).contains("trained"));
        assert!(COLS.iter().all(|c| !c.about().is_empty()));
        let about = |id| base_col_about(TEXT + COLS.iter().position(|c| c.id == id).unwrap());
        // No word on a blank cell.
        assert_eq!(about("coding"), "FrontierCode, % of coding tasks solved");
        assert_eq!(about("eci"), "Epoch AI's overall index");
    }

    #[test]
    fn a_release_date_sorts_and_bounds_as_it_reads() {
        let on = |d: &str| released(&Model { release: d.into(), ..Default::default() });
        assert_eq!(on("").or(on("soon")), None, "no date, no value");
        assert_eq!(on("2026-06"), Some(2026.06), "a bound typed 2026.06 keeps June's models");
        assert!(on("2026-10-02") > on("2026-09-18") && on("2026-09-18") > on("2026-09"));
        assert_eq!(on("2026-09-18").map(month).as_deref(), Some("2026-09"));
        assert_eq!((month(2026.06), month(2026.0)), ("2026-06".to_string(), "2026".to_string()));
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        (data.models[0].release, data.models[1].release) = ("2026-09".into(), "2025-01".into());
        a.set_data(data);
        let col = COLS.iter().position(|c| c.id == "release").unwrap();
        assert!(a.vals[0][col] > a.vals[1][col] && a.ext[col].is_none(), "dated, but no best or worst to colour");
        // A maximum keeps the month or the year it names; a date is typed as the column shows it.
        let read = COLS[col].read;
        assert!(on("2026-06-15") <= read("2026-06", true) && on("2026-07-01") > read("2026.06", true));
        assert!(on("2025-12-31") <= read("2025", true) && on("2026-01") > read("2025", true));
        assert_eq!((read("2026-6", false), read("2026.06.15", true)), (on("2026-06"), on("2026-06-15")));
        assert_eq!(read("2026-60", false).or(read("202606", false)).or(read("2026-06-15-1", false)), None);
        (a.col, a.sort_col) = (col + TEXT, 0);
        press(&mut a, "<2026-09");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.rows.len(), month(a.bounds[0].2)), (2, "2026-09".to_string()), "September's stays");
        press(&mut a, ">2026.60");
        code(&mut a, KeyCode::Enter);
        assert!(a.failed && a.bounds.len() == 1, "{}", a.status);
        assert_eq!(a.status, "2026.60 is not a valid value for Released");
    }

    #[test]
    fn counts_and_gg() {
        let mut a = app();
        press(&mut a, "a");
        press(&mut a, "2j");
        assert_eq!(a.current().unwrap().key, "llama4");
        press(&mut a, "gg");
        assert_eq!(a.current().unwrap().key, "gpt55");
        press(&mut a, "G");
        assert_eq!(a.current().unwrap().key, "opus5");
        press(&mut a, "3gg");
        assert_eq!(a.current().unwrap().key, "llama4");
        press(&mut a, "99j");
        assert_eq!(a.current().unwrap().key, "opus5", "a move stops at the end");
        press(&mut a, "j");
        assert_eq!(a.current().unwrap().key, "gpt55", "and wraps from there");
        press(&mut a, "k");
        assert_eq!(a.current().unwrap().key, "opus5");
        ctrl(&mut a, 'u');
        assert_eq!(a.current().unwrap().key, "gpt55");
        a.col = 0;
        press(&mut a, &format!("{NCOLS}l"));
        assert_eq!(a.col, NCOLS - 1, "a counted column move stops at the last column");
        press(&mut a, "l");
        assert_eq!(a.col, 0, "and wraps from there");
        // Two columns left out with `|`: the moves go over the shown ones.
        a.store.hide.extend(["ctx".to_string(), "tps".to_string()]);
        a.set_cols();
        let shown: Vec<usize> = (0..NCOLS).filter(|&c| !hidden(c)).collect();
        assert_eq!(shown.len(), NCOLS - 2);
        a.col = 0;
        press(&mut a, &format!("{}l", shown.len() - 2));
        assert_eq!(a.col, shown[shown.len() - 2], "over the shown ones");
        press(&mut a, "9l");
        assert_eq!(a.col, shown[shown.len() - 1], "stopping at the last of them");
        // From a column left out, as before `off_hidden`: the next shown.
        let off = (0..NCOLS).find(|c| !shown.contains(c)).unwrap();
        let next = shown.iter().copied().find(|&c| c > off).unwrap();
        a.col = off;
        press(&mut a, "l");
        assert_eq!(a.col, next, "from a hidden column, the next shown one");
    }

    #[test]
    fn column_jumps() {
        let mut a = app();
        a.col = 0;
        let mut cols = vec![];
        for _ in 0..5 {
            press(&mut a, "w");
            cols.push(a.col);
        }
        press(&mut a, "w");
        assert_eq!((cols, a.col), (vec![PRICE, ECI, MEASURED, VIA, NOTES], 0), "w wraps from the last column");
        press(&mut a, "b");
        assert_eq!(a.col, VIA, "b wraps from the first");
        a.col = ECI + 1;
        press(&mut a, "b");
        assert_eq!(a.col, ECI, "b to the start of the group first");
        press(&mut a, "b");
        assert_eq!(a.col, PRICE);
        press(&mut a, "0");
        assert_eq!(a.col, 0);
        press(&mut a, "2w");
        assert_eq!(a.col, ECI);
        press(&mut a, "$");
        assert_eq!(a.col, NOTES);
        press(&mut a, "_");
        assert_eq!(a.col, 0);
        press(&mut a, "$");
        assert_eq!(a.col, NOTES);
        press(&mut a, "a10j");
        assert_eq!((a.col, a.current().unwrap().key.as_str()), (NOTES, "opus5"), "0 inside a count");
    }

    #[test]
    fn bounds_filter_and_replace() {
        let mut a = app();
        a.col = ECI;
        press(&mut a, "al");
        assert_eq!(numeric(a.col).unwrap().name, "Coding");
        press(&mut a, ">50");
        assert!(matches!(a.input, Input::Bound { min: true, .. }));
        code(&mut a, KeyCode::Enter);
        assert_eq!(keys(&a), ["gpt55", "mini"]);
        press(&mut a, ">70");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.bounds.len(), 1, "a new minimum replaces the old one");
        assert_eq!(keys(&a), ["gpt55"]);
        press(&mut a, "c");
        assert_eq!(a.rows.len(), 4);
    }

    #[test]
    fn frontier_keeps_cheapest_per_quality() {
        let models = [model("fable", true, Some(95.4), 20.0), model("opus", true, Some(95.2), 10.0)];
        let coding = |m: &Model| task_score(m, "coding").map(f64::round_ties_even);
        let front = |ms: &[Model]| frontier(&(0..ms.len()).collect::<Vec<_>>(), |i| &ms[i], coding);
        assert_eq!(front(&models), [1], "95.4 shows as 95: not worth twice the price");
        let models = [model("opus", true, Some(95.0), 10.0), model("free", true, Some(60.0), 0.0)];
        assert_eq!(front(&models), [0, 1], "a free model is the cheapest there is");
    }

    #[test]
    fn search_filters_and_esc_clears() {
        let mut a = app();
        // A paste is text for what is being typed; in the table its letters are not keys.
        a.paste("f\nq");
        assert_eq!((&a.input, a.status.as_str()), (&Input::None, "nothing to paste into: / searches, i writes a note"));
        // Nor at the quit prompt, where the first letter would cancel and the rest run.
        press(&mut a, "q");
        a.paste("xe");
        assert_eq!((&a.input, a.store.excluded.len()), (&Input::Quit, 0));
        press(&mut a, "x");
        press(&mut a, "/");
        a.paste("op\nus");
        assert_eq!(a.input, Input::Search { cur: 4, was: String::new() });
        assert_eq!(a.rows.len(), 1);
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.input, Input::None);
        assert_eq!(a.query, "opus");
        press(&mut a, "/");
        assert_eq!((a.query.as_str(), a.rows.len()), ("", 3), "/ again starts a new search");
        press(&mut a, "gpt");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.query.as_str(), a.rows.len()), ("opus", 1), "esc drops the edit, not the filter");
        assert_eq!(code(&mut a, KeyCode::Esc), None, "esc clears the filter first");
        assert_eq!(a.rows.len(), 3);
        assert_eq!(code(&mut a, KeyCode::Esc), None, "only q quits");
        assert_eq!(press(&mut a, "qq"), Some(Effect::Quit));
    }

    #[test]
    fn picking_a_task_shows_its_frontier() {
        let mut a = app();
        // j goes through each task's name and tiers.
        press(&mut a, "R12j");
        assert_eq!((a.task_cur, a.task_sel), (2, 0));
        press(&mut a, "G");
        assert_eq!(a.task_cur, TASKS.len(), "on + new task");
        press(&mut a, "1gg");
        assert_eq!(a.task_cur, 0, "the cursor stays inside the list");
        assert_eq!(TASKS[0].name, "overall", "the general pick comes first");
        press(&mut a, "2gg");
        let front: Vec<&str> =
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.as_str()).collect();
        assert_eq!(front, ["mini", "gpt55"], "cheapest first, the best last; llama4 has no access");
        // Space on a task's name does what enter does.
        press(&mut a, " ");
        assert_eq!(a.view, View::Table);
        assert_eq!(a.task.map(|t| t.name), Some("coding"));
        assert_eq!(keys(&a), ["gpt55", "mini"], "best first, each row down cheaper");
        assert_eq!((a.sort_col, a.descending), (PRICE, true));
        assert_eq!(a.selected(), 0);
        assert!(a.status.starts_with("gpt55 best, mini cheapest"), "{}", a.status);
        press(&mut a, "c");
        assert!(a.task.is_none());
        assert_eq!(a.rows.len(), 3);
        assert_eq!((a.sort_col, a.descending), default_sort(), "c restores the default sort");
    }

    #[test]
    fn enter_on_a_task_the_filters_leave_no_model_says_so() {
        // opus5 alone shows and has no coding score, while gpt55 and mini have one.
        let mut a = app();
        press(&mut a, "/opus");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.status, "no model shown has data for coding, c clears the filters");
        // And so with the selected ones only.
        let mut a = app();
        a.store.toggle_marked("opus5");
        a.rebuild();
        press(&mut a, "SR2gg");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.status, "no model shown has data for coding, c clears the filters");
    }

    /// A favorite whose developer the Dev dropdown leaves out is off its task's line, as `recommend` has it.
    #[test]
    fn a_favorite_a_dropdown_leaves_out_is_not_recommended() {
        let mut a = app();
        a.store.set_favorite("coding:high", "mini");
        a.store.dev_not = vec!["openai".into()];
        a.rebuild();
        assert!(a.task_frontier(fit::task("coding").unwrap()).is_empty());
    }

    /// A benchmark picked in a task's column ranks its line in recommend, as the column shows it.
    #[test]
    fn a_benchmark_picked_in_a_task_column_ranks_its_line() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        for (m, s) in data.models.iter_mut().zip([0.5, 0.9, 0.9, 0.7]) {
            m.scores.insert("FrontierSWE".into(), s);
        }
        a.set_data(data);
        let front = |a: &App| {
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, s)| (m.key.clone(), *s)).collect::<Vec<_>>()
        };
        assert_eq!(front(&a).len(), 2, "mini and gpt55 by the task's score");
        let col = TEXT + COLS.iter().position(|c| c.id == "coding").unwrap();
        let i = col_benches(col).unwrap().1.iter().position(|&b| b == "FrontierSWE").unwrap();
        a.pick_bench(col, i + 1);
        a.rebuild();
        let want = [("mini".to_string(), 70.0), ("opus5".to_string(), 90.0)];
        assert_eq!(front(&a), want, "gpt55 is beaten on FrontierSWE for less, opus5 has no coding score but this one");
        // Kept for the CLI and the next start, which ranks the same.
        assert!(a.take_bounds_changed(), "to be saved");
        assert_eq!(a.store.bench.get("coding").map(String::as_str), Some("FrontierSWE"));
        let b = App::new(a.data.clone(), a.store.clone());
        assert_eq!((b.col_bench(col), front(&b)), (Some("FrontierSWE"), want.to_vec()));
        a.pick_bench(col, 0);
        a.rebuild();
        assert_eq!(front(&a).len(), 2, "back to the task's score");
        assert!(a.store.bench.is_empty());
    }

    #[test]
    fn a_task_starts_at_the_low_tier() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.push(model("weak", true, Some(59.0), 0.01));
        data.models.push(model("edge", true, Some(60.0), 0.05));
        a.set_data(data);
        let front: Vec<&str> =
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.as_str()).collect();
        assert_eq!(front, ["edge", "gpt55"], "edge is the best at its price level, weak is not");
    }

    #[test]
    fn a_task_keeps_the_best_of_each_price_level() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.push(model("flash", true, Some(70.0), 1.5));
        a.set_data(data);
        let front: Vec<&str> =
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.as_str()).collect();
        assert_eq!(front, ["flash", "gpt55"], "flash is its level's best, mini is not");
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        assert_eq!(keys(&a), ["gpt55", "flash"], "enter shows the same line as the panel");
    }

    #[test]
    fn a_search_on_excluded_ranks_its_exact_matches_alone() {
        let mut a = app();
        let mut data = std::mem::take(&mut a.data);
        data.models.push(model("mint", true, Some(99.0), 0.01));
        a.set_data(data);
        press(&mut a, "eE/mini");
        code(&mut a, KeyCode::Enter);
        let front: Vec<&str> =
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.as_str()).collect();
        assert_eq!((a.only, a.typos), (Some(EXCLUDED), true), "no excluded model is mini, so the table takes typos");
        assert_eq!(front, ["mini"], "recommend has mini itself, so not mint, a typo away");
    }

    #[test]
    fn excluded_models_leave_the_recommendations() {
        let mut a = app();
        let front = |a: &App| {
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.clone()).collect::<Vec<_>>()
        };
        assert_eq!(press(&mut a, "e"), Some(Effect::Save));
        assert!(a.store.is_excluded("gpt55"));
        assert_eq!(a.rows.len(), 3, "the table still shows it");
        assert_eq!(front(&a), ["mini"]);
        press(&mut a, "E");
        assert_eq!((keys(&a), front(&a)), (vec!["gpt55"], vec!["mini".to_string()]), "E narrows no line");
        assert_eq!((a.among_on(), a.filtered_too()), (MINE, false), "nor does recommend say so");
        press(&mut a, "E/mini");
        code(&mut a, KeyCode::Enter);
        assert!(a.filtered_too());
        // Recommend opens on its `from` line, before the first task: h l run over the tabs with
        // something to show, and enter picks the models it ranks, the panel staying open.
        press(&mut a, "cR");
        assert_eq!((a.among, a.current().is_none()), (Some(MINE), true), "on the one in use");
        press(&mut a, "l");
        assert_eq!((a.among, a.all), (Some(ALL), false), "moving picks none");
        press(&mut a, "l");
        assert_eq!(a.among, Some(MINE), "nothing selected: past it, round the end");
        a.only = Some(FAV);
        assert_eq!(a.among_on(), MINE, "F narrows none, as E");
        a.only = None;
        press(&mut a, "$");
        code(&mut a, KeyCode::Enter);
        assert_eq!((&a.view, a.among_on(), a.all), (&View::Recommend, ALL, true));
        assert_eq!(a.mouse(Mouse::Model(Stop::Among(MARKED))), None);
        assert_eq!(
            (&a.view, a.among_on(), a.status.as_str()),
            (&View::Recommend, ALL, NO_SELECTED),
            "an empty one says why"
        );
        assert_eq!(a.among, Some(ALL), "and the cursor stays off it");
        press(&mut a, "f");
        assert!(a.status.starts_with("the cursor is on the from line"), "{}", a.status);
        a.mouse(Mouse::Model(Stop::Among(MINE)));
        assert_eq!((&a.view, a.among_on()), (&View::Recommend, MINE), "a click picks too");
        press(&mut a, "jj");
        assert_eq!((a.among, a.task_cur), (None, 0), "j is back on the first task");
        press(&mut a, "Ggg");
        assert_eq!(a.among, Some(MINE), "gg is the top, the from line");
        press(&mut a, "1gg");
        assert_eq!((a.among, a.task_cur), (None, 0), "1gg is the first task");
        // Mine, all and ✓ selected are the from line's, so their key picks there, the panel
        // staying open and the cursor on its line, as a click on their tab does.
        press(&mut a, "a");
        assert_eq!((&a.view, a.all, a.among, a.task_cur), (&View::Recommend, true, None, 0), "a picks all");
        press(&mut a, "gg");
        press(&mut a, "m");
        assert_eq!((&a.view, a.all, a.among), (&View::Recommend, false, Some(MINE)), "the from line's cursor follows");
        a.mouse(Mouse::Tab(ALL));
        assert_eq!((&a.view, a.all, a.among), (&View::Recommend, true, Some(ALL)), "a click on all's tab picks it");
        press(&mut a, "S");
        assert_eq!((&a.view, a.status.as_str()), (&View::Recommend, NO_SELECTED), "an empty one says why");
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.all), (&View::Table, true), "esc leaves for the table on the one picked");
        press(&mut a, "R");
        // The other tabs' keys leave recommend for them.
        press(&mut a, "t");
        assert!(a.view == View::Table && a.theme_preview().is_some(), "theme's key opens its list over the table");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "m");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "a");
        assert_eq!((&a.view, a.all), (&View::Table, true), "and a model's details, as it leaves every panel");
        press(&mut a, "m");
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        assert_eq!(keys(&a), ["mini"], "nor does the table");
        press(&mut a, "c");
        a.store.toggle_excluded("gpt55");
        a.rebuild();
        assert_eq!(front(&a), ["mini", "gpt55"], "e again brings it back");
    }

    #[test]
    fn a_selected_model_shows_out_of_reach_but_is_never_a_pick() {
        let mut a = app();
        let shown = |a: &App| a.rows.iter().map(|&i| a.data.models[i].key.clone()).collect::<Vec<_>>();
        let front = |a: &App| {
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.clone()).collect::<Vec<_>>()
        };
        let mut data = std::mem::take(&mut a.data);
        let llama = &mut data.models[2];
        (llama.offers[0].input, llama.offers[0].output) = (0.1, 0.1);
        llama.scores.insert("FrontierCode".into(), 60.0 / 100.0);
        a.store.toggle_marked("llama4");
        a.set_data(data);
        assert!(shown(&a).contains(&"llama4".into()), "{:?}", shown(&a));
        assert!(!front(&a).contains(&"llama4".into()), "{:?}", front(&a));
        // Deselecting drops its row at once, and the cursor stays where it was.
        let at = shown(&a).iter().position(|k| k == "llama4").unwrap();
        a.select(at);
        a.key(KeyCode::Char(' ').into());
        assert!(!shown(&a).contains(&"llama4".into()), "{:?}", shown(&a));
        assert_eq!(a.selected(), at.min(a.rows.len() - 1));
        // In details the model stays on screen until you are back on the table, however.
        for leave in [&[KeyCode::Esc][..], &[KeyCode::Char('?'), KeyCode::Char('?'), KeyCode::Esc]] {
            a.store.toggle_marked("llama4");
            a.rebuild();
            a.select(at);
            a.key(KeyCode::Enter.into());
            a.key(KeyCode::Char(' ').into());
            assert_eq!((&a.view, a.current().unwrap().key.as_str()), (&View::Detail(Back::Table), "llama4"));
            leave.iter().for_each(|&k| _ = a.key(k.into()));
            assert_eq!(a.view, View::Table);
            assert!(!shown(&a).contains(&"llama4".into()), "{leave:?}: {:?}", shown(&a));
        }
        // Details keep their model through a refresh that drops its row.
        a.store.toggle_marked("llama4");
        a.rebuild();
        a.select(at);
        a.key(KeyCode::Enter.into());
        a.store.toggle_marked("llama4");
        let data = std::mem::take(&mut a.data);
        a.refreshed(Ok(data), tools());
        assert!(!shown(&a).contains(&"llama4".into()), "{:?}", shown(&a));
        assert_eq!(a.current().unwrap().key, "llama4");
        a.key(KeyCode::Esc.into());
        // Comparing a selection replaces the marks, so one out of reach drops out.
        a.store.toggle_marked("llama4");
        a.rebuild();
        a.select(0);
        press(&mut a, "vjC");
        assert!(!shown(&a).contains(&"llama4".into()), "{:?}", shown(&a));
        a.key(KeyCode::Esc.into());
        a.store.toggle_marked("llama4");
        a.all = true;
        a.rebuild();
        assert!(front(&a).contains(&"llama4".into()), "with `a` it is ranked as any: {:?}", front(&a));
    }

    #[test]
    fn a_favorite_stays_in_recommend_whatever_the_filters() {
        let mut a = app();
        let front = |a: &App| {
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.clone()).collect::<Vec<_>>()
        };
        a.store.toggle_favorite("coding:high", "mini");
        a.query = "gpt".into();
        a.rebuild();
        assert_eq!(front(&a), ["mini", "gpt55"], "the filter hides mini from the table, not from recommend");
        let coding = fit::task("coding").unwrap();
        assert!(a.favorite_unrecommended(coding, "mini"), "hidden, so not recommended");
        // A hidden favorite is not ranked, so it drops no model the filter shows: mini is
        // cheaper and as good as gptlite, yet gptlite stays.
        let mut data = std::mem::take(&mut a.data);
        let mut lite = model("gptlite", true, Some(60.0), 2.0);
        (lite.developer, lite.via) = ("openai".into(), vec!["codex".into()]);
        data.models.push(lite);
        a.set_data(data);
        assert_eq!(front(&a), ["mini", "gptlite", "gpt55"]);
        let mut data = std::mem::take(&mut a.data);
        data.models.pop();
        a.set_data(data);
        a.store.toggle_excluded("mini");
        a.rebuild();
        assert_eq!(front(&a), ["gpt55"], "an excluded favorite still leaves");
        // opus5 has no coding score: it joins the line all the same, its score shown as `-`.
        a.store.toggle_favorite("coding:high", "opus5");
        a.query.clear();
        a.rebuild();
        assert_eq!(front(&a), ["opus5", "gpt55"]);
        let (m, s) = a.task_frontier(fit::task("coding").unwrap())[0];
        let shown = crate::view::line_shown(crate::view::ranking(&a.store, "coding"), s);
        assert!(crate::view::priced(m, &shown, false, true).ends_with("· -"));
        assert_eq!(
            crate::view::pick([(m, s)].iter(), f64::INFINITY).map(|e| e.0.key.as_str()),
            Some("opus5"),
            "the only entry, at high"
        );
        assert!(a.favorite_unrecommended(coding, "opus5"), "no score, so not recommended");
        // A tier's favorite joins the line too, beside the task's.
        a.store.toggle_favorite("coding:low", "mini");
        a.store.toggle_excluded("mini");
        a.rebuild();
        assert_eq!(front(&a), ["mini", "opus5", "gpt55"]);
        assert!(!a.favorite_unrecommended(coding, "mini"), "on the frontier on its own");
        a.store.toggle_favorite("coding:high", "gpt55");
        a.rebuild();
        assert!(!a.favorite_unrecommended(coding, "gpt55"), "the best model is recommended on its own");
    }

    #[test]
    fn enter_on_a_task_of_your_own_lands_on_its_model_or_says_why() {
        let mut a = app();
        a.store.toggle_favorite("debugging:high", "opus5");
        a.rebuild();
        // After a built-in task's line, which its model is not on. j k land on what it is about,
        // in the models' column, and h goes to its name.
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "RG5k");
        assert_eq!((a.task_sel, a.rec_cell()), (0, MODEL_CELL), "on what it is about");
        press(&mut a, "h");
        assert_eq!(a.rec_cell(), NAME_CELL, "on its name");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.task.is_none(), a.current().map(|m| m.key.as_str())), (true, Some("opus5")));
        // Filtered out, it says so rather than name the row the cursor is on.
        press(&mut a, "/gpt");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "RG5kh");
        code(&mut a, KeyCode::Enter);
        assert!(a.failed && a.status.contains("hidden by a filter"), "{}", a.status);
        // Compare with one selected shows no model, so a model's keys act on none.
        let mut a = app();
        press(&mut a, "j ggC");
        assert_eq!((press(&mut a, "e"), a.store.excluded.is_empty()), (None, true));
    }

    #[test]
    fn enter_on_a_task_of_your_own_with_no_model_stays_in_recommend() {
        let mut a = app();
        a.store.set_about("tool-dispatch", "routing tool calls");
        a.rebuild();
        // Recommend stays open, where d on a tier gives it one, and the table keeps the line of
        // the built-in task picked before.
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        press(&mut a, "RG5kh");
        code(&mut a, KeyCode::Enter);
        assert_eq!((&a.view, a.custom_at(), a.task.is_some()), (&View::Recommend, Some("tool-dispatch"), true));
        assert_eq!(a.status, "tool-dispatch has no model yet, press d on a tier to choose one");
    }

    #[test]
    fn a_task_of_your_own_has_the_model_you_give_it() {
        let mut a = app();
        let on = a.current().unwrap().key.clone();
        // The last entry of f's grid takes a new task right there, its name and what it is
        // about, the list open.
        press(&mut a, "fG");
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        let edit = |a: &App| {
            let e = a.open_list()?.edit.as_ref()?;
            e.fields().map(|(n, x)| (n.to_string(), x.to_string()))
        };
        let err = |a: &App| a.open_list().and_then(|l| l.edit.as_ref()?.err.clone());
        let under = |a: &App| match &a.input {
            Input::Choose { items, list, .. } => items[list.sel].0.clone(),
            _ => String::new(),
        };
        let ticked = |a: &App| crate::store::task_slots("tool-dispatch").any(|s| a.store.favorite(&s).is_some());
        assert_eq!(edit(&a), Some((String::new(), String::new())));
        a.paste("Tool Dispatch:");
        // Enter goes from the name to what it is about, and there adds the task.
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!(edit(&a), Some(("Tool Dispatch".into(), String::new())), "no : in a name");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(
            a.store.favorite("tool-dispatch:high"),
            Some(on.as_str()),
            "no : in it, on the cheapest tier it fits"
        );
        // The list is on the new task, which has the model and needs no description.
        assert_eq!((under(&a).as_str(), edit(&a), a.store.about("tool-dispatch")), ("tool-dispatch", None, None));
        assert!(a.choosing_favs(), "the list is open still");
        // T on it writes its name and what it is about together, starting from what they are,
        // the cursor in what it is about, tab going from one to the other, and its entry shows them.
        press(&mut a, "T");
        assert_eq!(edit(&a), Some(("tool-dispatch".into(), String::new())));
        a.paste("routing tool calls");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.about("tool-dispatch"), under(&a).as_str()), (Some("routing tool calls"), "tool-dispatch"));
        // While writing, the keys that move are text, the wheel is still and esc leaves the entry alone.
        press(&mut a, "T");
        press(&mut a, "jk");
        a.mouse(Mouse::Scroll(-3));
        assert_eq!(edit(&a), Some(("tool-dispatch".into(), "routing tool callsjk".into())));
        code(&mut a, KeyCode::Esc);
        assert_eq!(
            (edit(&a), a.choosing_favs(), a.store.about("tool-dispatch")),
            (None, true, Some("routing tool calls"))
        );
        // Unticked it stays for what it is about, which T then does not empty. With neither it
        // is gone, but keeps its row while the grid is open, and T says what it lacks.
        press(&mut a, " ");
        assert_eq!(a.store.custom_tasks(), ["tool-dispatch"]);
        press(&mut a, "T");
        ctrl(&mut a, 'u');
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert!(err(&a).is_some_and(|e| e.starts_with("a task with no model keeps its description")), "{:?}", err(&a));
        code(&mut a, KeyCode::Esc);
        a.store.set_about("tool-dispatch", "");
        assert_eq!((a.store.custom_tasks().len(), under(&a).as_str()), (0, "tool-dispatch"));
        press(&mut a, "T");
        assert_eq!(
            (edit(&a), a.status.as_str()),
            (None, "tool-dispatch has no favorite left, tick one of its tiers first")
        );
        press(&mut a, " ");
        assert!(ticked(&a) && under(&a) == "tool-dispatch");
        // T, then tab, writes another name on it, starting from its own, and one a task has is said
        // under the list, the name still there to change.
        press(&mut a, "T");
        code(&mut a, KeyCode::Tab);
        ctrl(&mut a, 'u');
        a.paste("coding");
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!(
            (err(&a).as_deref(), edit(&a).unwrap().0.as_str()),
            (Some("a task named coding already exists"), "coding")
        );
        ctrl(&mut a, 'u');
        a.paste("Dispatch");
        assert_eq!((err(&a), code(&mut a, KeyCode::Enter)), (None, None));
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.custom_tasks(), under(&a).as_str(), edit(&a)), (vec!["dispatch"], "dispatch", None));
        assert_eq!(a.status, "tool-dispatch renamed to dispatch");
        // One an agent renames meanwhile is said under the list, and not written back under the
        // name it had.
        press(&mut a, "T");
        code(&mut a, KeyCode::Tab);
        a.store.rename_task("dispatch", "elsewhere").unwrap();
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!(
            (err(&a).as_deref(), a.store.custom_tasks()),
            (Some("dispatch was renamed or deleted meanwhile"), vec!["elsewhere"])
        );
        code(&mut a, KeyCode::Esc);
        a.store.rename_task("elsewhere", "dispatch").unwrap();
        // On + new task T says where it works.
        press(&mut a, "GT");
        assert!(a.failed && edit(&a).is_none(), "{}", a.status);
        press(&mut a, "ggT");
        assert_eq!((edit(&a), a.failed), (None, true), "overall is built in, and T says so");
        assert!(a.status.starts_with("overall is built in"), "{}", a.status);
        code(&mut a, KeyCode::Esc);
        a.store.rename_task("dispatch", "tool-dispatch").unwrap();
        // Recommend lists it after the built-in tasks, the cursor on its name, its model after
        // it; enter on the name goes to the table, on that model.
        press(&mut a, "RG5k");
        assert_eq!((a.task_cur, a.custom_at(), a.task_at_hand().is_none()), (TASKS.len(), Some("tool-dispatch"), true));
        assert!(a.current().is_none(), "on the name");
        press(&mut a, "j");
        assert!(a.current().is_none(), "free holds a free model alone");
        press(&mut a, "j");
        assert!(a.current().is_none(), "low holds it alone at its price or under");
        press(&mut a, "2j");
        assert_eq!(a.current().map(|m| m.key.clone()), Some(on.clone()), "its model is high's");
        press(&mut a, "4k0");
        code(&mut a, KeyCode::Enter);
        assert_eq!((&a.view, a.current().unwrap().key.as_str()), (&View::Table, on.as_str()));
        assert!(a.status.ends_with("your model for tool-dispatch"), "{}", a.status);
        // f on its row starts on it; without its model the task is gone, and the cursor is on
        // + new task after the task before.
        press(&mut a, "RG5kf");
        assert!(a.failed && a.input == Input::None, "f on a task's name has no model to favorite");
        press(&mut a, "4jf");
        assert!(ticked(&a) && under(&a) == "tool-dispatch");
        press(&mut a, " ");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.task_cur, ticked(&a)), (TASKS.len(), false));
        // Nothing written adds nothing, and a description with no name says it needs one.
        assert_eq!(a.task_sel, 0, "on + new task, which has no tiers");
        press(&mut a, "2gg4jfG");
        code(&mut a, KeyCode::Enter);
        assert_eq!(edit(&a), Some((String::new(), String::new())));
        assert_eq!((code(&mut a, KeyCode::Enter), edit(&a), a.store.custom_tasks().len()), (None, None, 0));
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Tab);
        a.paste("calls");
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!((err(&a).as_deref(), a.store.custom_tasks().len()), (Some("a task needs a name"), 0));
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        // Each tier of it takes a model of its own, as a built-in task's: in recommend its low
        // tier has that model, high the other and the rest none.
        a.store.toggle_favorite("tool-dispatch:high", &on);
        a.store.toggle_favorite("tool-dispatch:low", "mini");
        a.rebuild();
        press(&mut a, "G3k");
        assert_eq!((&a.view, a.current().map(|m| m.key.as_str())), (&View::Recommend, Some("mini")));
        press(&mut a, "2j");
        assert_eq!(a.current().map(|m| m.key.clone()), Some(on.clone()), "j k move along its tiers: high's");
        press(&mut a, "fl");
        assert_eq!(
            (under(&a).as_str(), a.open_list().map(|l| l.col)),
            ("tool-dispatch", Some(3)),
            "l: past the tiers it is dearer than, to high"
        );
        press(&mut a, "T");
        a.paste(" fast");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.open_list().map(|l| l.col), Some(3), "what it is about leaves the cursor on its box");
        press(&mut a, "4l");
        assert_eq!(a.open_list().map(|l| l.col), Some(3), "l stops at the end of the row");
        press(&mut a, "j");
        assert_eq!(under(&a), "+ new task", "after the last task");
        // A task named before it in the order leaves recommend's cursor on its own.
        code(&mut a, KeyCode::Enter);
        a.paste("api");
        code(&mut a, KeyCode::Tab);
        a.paste("http calls");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.custom_tasks(), a.custom_at()), (vec!["api", "tool-dispatch"], Some("tool-dispatch")));
        // Without its model it stays, for what it is about.
        a.store.clear_favorite("api:high");
        assert_eq!(a.store.custom_tasks(), ["api", "tool-dispatch"]);
    }

    #[test]
    fn h_in_recommend_puts_a_tier_model_on_a_harness() {
        let mut a = app();
        for m in &mut a.data.models {
            let via = m.via.clone();
            m.offers[0].via = via;
        }
        press(&mut a, "R");
        // Off a tier, the status says where one is, as for the other model keys.
        press(&mut a, "H");
        assert!(a.input == Input::None && a.status.ends_with("j moves down to a task"), "the from line: {}", a.status);
        let coding = TASKS.iter().position(|t| t.name == "coding").unwrap();
        (a.among, a.task_cur, a.task_sel) = (None, coding, 1);
        press(&mut a, "H");
        assert_eq!(a.status, "this tier has no model", "free");
        // Any model a tier shows has a harness, a favorite or not.
        a.task_sel = TIERS.len();
        let (key, name) = a.current().map(|m| (m.key.clone(), m.name.clone())).unwrap();
        press(&mut a, "H");
        assert!(matches!(&a.input, Input::Choose { kind: Kind::Via, items, .. } if items.len() == 3));
        let Input::Choose { title, .. } = &a.input else { panic!() };
        assert_eq!(title, &format!("harness for {name}?"), "the list names its model");
        code(&mut a, KeyCode::Esc);
        assert!(a.input == Input::None && a.view == View::Recommend, "esc: back on recommend");
        press(&mut a, "Hj");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.runs_on(&key), Some("opencode"));
        assert!(a.input == Input::None && a.view == View::Recommend, "a pick: back on recommend");
    }

    /// `x` and `Y` on a tier's pick start it where its price fits the tier, as `--cmd` does: on
    /// opencode, which has mini free, not on codex, your preferred one, which charges for it.
    #[test]
    fn x_in_recommend_starts_a_tier_pick_where_its_price_fits() {
        let mut a = app();
        let mini = a.data.models.iter_mut().find(|m| m.key == "mini").unwrap();
        let free =
            Offer { input: 0.0, output: 0.0, via: vec!["opencode".into()], available: true, ..mini.offers[0].clone() };
        let paid = Offer { provider: "q".into(), via: vec!["codex".into()], ..free.clone() };
        mini.offers = vec![free, Offer { input: 1.0, output: 1.0, ..paid }];
        a.store.harness = "codex".into();
        a.rebuild();
        press(&mut a, "R");
        let coding = TASKS.iter().position(|t| t.name == "coding").unwrap();
        (a.among, a.task_cur, a.task_sel) = (None, coding, 1);
        assert_eq!(a.current().map(|m| m.key.as_str()), Some("mini"), "the free tier's");
        press(&mut a, "x");
        let sel = |a: &App| match &a.input {
            Input::Choose { kind: Kind::Launch, items, list, .. } => Some(items[list.sel].0.clone()),
            _ => None,
        };
        assert!(sel(&a).is_some_and(|c| c.starts_with("opencode")), "{:?}", sel(&a));
        let cmd = sel(&a).unwrap();
        assert_eq!(press(&mut a, "y"), Some(Effect::Copy(cmd)), "y in the list copies its command");
        assert_eq!(press(&mut a, "Y"), Some(Effect::Copy("p/mini".into())), "Y the id it takes");
        code(&mut a, KeyCode::Esc);
        assert_eq!(press(&mut a, "Y"), Some(Effect::Copy("p/mini".into())), "opencode's id");
        // In the table, with no tier, x starts on your preferred one.
        code(&mut a, KeyCode::Esc);
        let row = a.rows.iter().position(|&i| a.data.models[i].key == "mini").unwrap();
        a.table.select(Some(row));
        press(&mut a, "x");
        assert!(sel(&a).is_some_and(|c| c.starts_with("codex")), "{:?}", sel(&a));
    }

    #[test]
    fn h_in_fs_grid_goes_back_to_the_box() {
        let mut a = app();
        for m in &mut a.data.models {
            let via = m.via.clone();
            m.offers[0].via = via;
        }
        let kind = |a: &App| match &a.input {
            Input::Choose { kind, list, .. } => Some((*kind, list.sel)),
            _ => None,
        };
        // On any box, ticked or not: the harness is the model's.
        press(&mut a, "fjH");
        assert!(matches!(&a.input, Input::Choose { items, .. } if items.len() == 3), "any, opencode and codex");
        assert_eq!(kind(&a), Some((Kind::Via, 0)), "on any: it has none yet");
        press(&mut a, "j");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.runs_on("gpt55"), Some("opencode"));
        assert_eq!(kind(&a), Some((Kind::Fav, 1)), "back on the task in f's grid");
        press(&mut a, "H");
        assert_eq!(kind(&a), Some((Kind::Via, 1)), "on the one it has");
        code(&mut a, KeyCode::Esc);
        assert_eq!(
            (kind(&a), a.store.runs_on("gpt55")),
            (Some((Kind::Fav, 1)), Some("opencode")),
            "esc: back, as it was"
        );
        press(&mut a, " ");
        assert_eq!(a.store.runs_on("gpt55"), Some("opencode"), "a favorite or not, it keeps its harness");
        press(&mut a, " ");
        // A tier is a budget: gpt55, at $10, is no favorite for mid, and a click there says why.
        assert_eq!(a.mouse(Mouse::Tick(1, 2)), None);
        assert_eq!(
            (a.store.favorite("coding:mid"), a.status.as_str()),
            (None, "gpt55 costs $10 and mid takes models up to $5")
        );
        // h l skip the tiers it is dearer than: free, low and mid.
        press(&mut a, "l");
        assert_eq!(a.open_list().map(|l| l.col), Some(3), "past mid to high");
        press(&mut a, "4h");
        assert_eq!(a.open_list().map(|l| l.col), Some(3), "high, the only one open");
        // One a lowered cap left there is still reached, so space can clear it.
        a.store.set_favorite("coding:mid", "gpt55");
        press(&mut a, "h");
        assert_eq!(a.open_list().map(|l| l.col), Some(2), "its stale favorite");
        press(&mut a, "j");
        assert_eq!(a.open_list().map(|l| l.col), Some(3), "j: agentic's mid can't take it, nor a box before, so high");
        press(&mut a, "kh");
        assert_eq!(a.open_list().map(|l| l.col), Some(2));
        press(&mut a, " ");
        assert_eq!(a.store.favorite("coding:mid"), None, "cleared");
        assert_eq!(a.open_list().map(|l| l.col), Some(3), "off the box it can't take now");
        // H comes back to the box it was opened on.
        press(&mut a, "Hk");
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.store.runs_on("gpt55"), a.open_list().map(|l| l.col)), (None, Some(3)));
    }

    #[test]
    fn f_favorites_a_model_for_the_task_at_hand() {
        let mut a = app();
        // No task in context: f asks which, a row per task with a box for each tier, the cursor
        // on the first the model fits, high's for gpt55 at $10.
        assert_eq!(press(&mut a, "f"), None);
        assert!(matches!(&a.input, Input::Choose { items, .. } if items.len() == TASKS.len() + 1));
        press(&mut a, "j");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert!(a.choosing_favs() && a.store.favorite("coding:high").is_some(), "enter ticks as space does");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.store.favorite("coding:high"), Some("gpt55"), "the second task is coding");
        assert!(a.starred("gpt55") && !a.starred("mini"), "★ with no task: favorite to any");
        press(&mut a, "f");
        assert!(
            matches!(&a.input, Input::Choose { list: List { sel: 1, col: 3, .. }, .. }),
            "f starts on the box it is the favorite for"
        );
        code(&mut a, KeyCode::Esc);
        // In recommend, f starts on the task under the cursor, on the box its favorite has there.
        press(&mut a, "R2gg2j");
        assert_eq!(a.current().unwrap().key, "mini", "high's favorite is not low's");
        press(&mut a, "2j");
        assert_eq!(a.current().unwrap().key, "gpt55", "but high's");
        press(&mut a, "f");
        assert!(matches!(&a.input, Input::Choose { list: List { sel: 1, col: 3, .. }, .. }));
        code(&mut a, KeyCode::Esc);
        a.store.toggle_favorite("coding:high", "gpt55");
        a.rebuild();
        // On a tier's own pick, f starts on that tier's box, so f enter is for the tier alone.
        press(&mut a, "2k");
        assert_eq!(a.current().unwrap().key, "mini");
        assert_eq!(press(&mut a, "f"), None);
        assert!(matches!(&a.input, Input::Choose { list: List { sel: 1, col: 1, .. }, .. }));
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.favorite("coding:low"), a.store.favorite("coding:high")), (Some("mini"), None));
        assert!(a.status.starts_with("★ mini"));
        code(&mut a, KeyCode::Esc);
        // Space ticks and keeps the list open, its boxes following.
        press(&mut a, "f");
        assert_eq!(press(&mut a, " "), Some(Effect::Save));
        assert_eq!(a.store.favorite("coding:low"), None, "again unfavorites");
        // And again: --tier low picks mini, the others the computed one.
        press(&mut a, " ");
        assert_eq!((a.store.favorite("coding:low"), a.store.favorite("coding:mid")), (Some("mini"), None));
        assert!(a.status.ends_with("coding:low"));
        // ] [ go round the rows with a tick: coding at 1 and, once ticked, overall at 0. The
        // box under the cursor stays the tier's from row to row.
        press(&mut a, "]");
        assert!(a.failed && a.status == "no other ticked task is shown", "{}", a.status);
        press(&mut a, "k ");
        assert_eq!(a.store.favorite("overall:low"), Some("mini"));
        for (key, sel) in [("]", 1), ("]", 0), ("[", 1), ("2[", 0), ("2]", 1)] {
            press(&mut a, key);
            assert!(matches!(&a.input, Input::Choose { list: List { sel: s, .. }, .. } if *s == sel), "{key} to {sel}");
        }
        // h skips free before low, which mini at $1 is dearer than, and goes round to high, the
        // last, as $ does. l from there goes round to low, the first it can tick, as 0 does.
        let col = |a: &App| a.open_list().map(|l| l.col);
        press(&mut a, "h");
        assert_eq!(col(&a), Some(BOXES - 1));
        press(&mut a, "l");
        assert_eq!(col(&a), Some(1));
        press(&mut a, "$");
        assert_eq!(col(&a), Some(BOXES - 1));
        press(&mut a, "0");
        assert_eq!(col(&a), Some(1));
        press(&mut a, " k");
        assert_eq!((a.store.favorite("coding:low"), a.store.favorite("overall:low")), (None, Some("mini")));
        press(&mut a, " ");
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.input, a.store.favorite_for("mini").len()), (&Input::None, 0));
        // A favorite model joins the task's line even off the frontier: opus5 has no coding score
        // in this fixture, so llama4 (40, below the floor) stands in once it is shown with a.
        press(&mut a, "R");
        press(&mut a, "a");
        a.store.toggle_favorite("coding:high", "llama4");
        a.rebuild();
        press(&mut a, "R2gg");
        assert_eq!(a.task_cur, 1, "on coding");
        let front: Vec<_> = a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.clone()).collect();
        assert_eq!(front, ["llama4", "mini", "gpt55"], "cheapest first, the favorite one among them");
        // enter shows the task in the table, where f acts on the picked task and ★ marks its model.
        a.data.models.iter_mut().find(|m| m.key == "llama4").unwrap().eci = Some(300.0);
        code(&mut a, KeyCode::Enter);
        assert_eq!(
            keys(&a),
            ["gpt55", "mini", "llama4"],
            "priciest first, then by the task's score: llama4 and mini both cost 1, llama4 has the higher ECI"
        );
        assert!(a.starred("llama4") && !a.starred("gpt55"));
        press(&mut a, "ggf");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save), "f starts on the picked task");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.store.favorite("coding:high"), Some("gpt55"));
        assert_eq!(keys(&a), ["gpt55", "mini"], "llama4 leaves the line with the fav");
    }

    #[test]
    fn h_l_in_recommend_move_along_a_line_where_enter_changes_what_is_there() {
        let mut a = app();
        // Each on its harnesses.
        for m in &mut a.data.models {
            m.offers.iter_mut().for_each(|o| o.via = m.via.clone());
        }
        // Coding's mid: its cap, its model and the harness it starts on, the cursor on the model.
        press(&mut a, "R2gg3j");
        assert_eq!((a.task_cur, a.task_sel, a.rec_cells(), a.rec_cell()), (1, 3, vec![0, 1, 2], MODEL_CELL));
        press(&mut a, "l");
        assert_eq!(a.rec_cell(), HARNESS_CELL);
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.input, Input::Choose { kind: Kind::Via, .. }), "enter on the harness: H's list");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "d");
        assert!(matches!(a.input, Input::Choose { kind: Kind::Via, .. }), "and d, its ▾");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "l");
        assert_eq!(a.rec_cell(), NAME_CELL, "from the last, l wraps to the cap");
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.input, Input::Cap { tier: 2, .. }), "enter on the cap writes it: {:?}", a.input);
        code(&mut a, KeyCode::Esc);
        press(&mut a, "l");
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.input, Input::Choose { kind: Kind::Pick, .. }), "enter on the model opens its dropdown");
        code(&mut a, KeyCode::Esc);
        // The column stays as the cursor moves: high has no cap, so its model, and the next
        // task's name.
        press(&mut a, "hj");
        assert_eq!((a.task_sel, a.rec_cell()), (4, MODEL_CELL), "high has no cap");
        press(&mut a, "k");
        assert_eq!((a.task_sel, a.rec_cell()), (3, NAME_CELL), "mid's cap again");
        press(&mut a, "$j");
        assert_eq!(a.rec_cell(), HARNESS_CELL, "$ to the harness, kept down the column");
        // The sideways wheel moves as h l do.
        a.mouse(Mouse::Cols(-1));
        assert_eq!(a.rec_cell(), MODEL_CELL);
        // A task of your own: its name and what it is about, enter writing that, T the field
        // under the cursor.
        a.store.toggle_favorite("bugs:high", "mini");
        a.store.set_about("bugs", "finding bugs");
        a.rebuild();
        press(&mut a, "G5k");
        assert_eq!((a.custom_at(), a.rec_cells(), a.rec_cell()), (Some("bugs"), vec![0, 1], MODEL_CELL));
        code(&mut a, KeyCode::Enter);
        assert!(matches!(&a.input, Input::Task(e) if matches!(e.what, What::Task { about: true, .. })));
        code(&mut a, KeyCode::Esc);
        press(&mut a, "hT");
        let Input::Task(e) = &a.input else { panic!("{:?}", a.input) };
        assert_eq!(
            (e.text.as_str(), &e.what),
            ("bugs", &What::Task { was: Some("bugs".into()), other: "finding bugs".into(), about: false }),
            "T on its name, in the name"
        );
        code(&mut a, KeyCode::Esc);
        // A built-in task's name has one cell, which keeps the column for the next line.
        press(&mut a, "R2ggl");
        assert_eq!((a.rec_cells(), a.rec_col), (vec![NAME_CELL], MODEL_CELL));
    }

    #[test]
    fn lt_in_recommend_writes_a_tier_cap_on_its_line() {
        let mut a = app();
        press(&mut a, "Rjj<");
        assert!(a.failed && a.input == Input::None, "on a task's name: no tier");
        press(&mut a, "jj<");
        assert_eq!(
            a.input,
            Input::Cap { tier: 1, text: "2".into(), cur: 1, fresh: true },
            "low's, from the cap it has"
        );
        assert_eq!(press(&mut a, "9"), None);
        assert_eq!(
            a.input,
            Input::Cap { tier: 1, text: "9".into(), cur: 1, fresh: false },
            "the first typed replaces it"
        );
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert!(a.failed && matches!(a.input, Input::Cap { .. }), "dearer than mid: still written");
        code(&mut a, KeyCode::Backspace);
        press(&mut a, "3");
        assert!(a.status.is_empty(), "typing clears why");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((&a.input, a.store.tier_cap("low")), (&Input::None, 3.0));
        press(&mut a, "<");
        code(&mut a, KeyCode::Backspace);
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.tier_cap("low"), 2.0, "nothing typed: back to the default");
        press(&mut a, "<");
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.input, a.store.tiers.len()), (&Input::None, 0), "esc leaves it");
        press(&mut a, "k<");
        assert!(a.failed && a.input == Input::None, "free has no cap");
        press(&mut a, "jjj<");
        assert!(a.failed && a.input == Input::None, "nor high");
        press(&mut a, "k<");
        assert_eq!(a.input, Input::Cap { tier: 2, text: "5".into(), cur: 1, fresh: true }, "mid's");
        code(&mut a, KeyCode::Left);
        press(&mut a, "1");
        assert_eq!(a.input, Input::Cap { tier: 2, text: "15".into(), cur: 1, fresh: false }, "after a move it inserts");
        code(&mut a, KeyCode::Esc);
        // A click on the label writes it, on that task's line.
        a.mouse(Mouse::Model(Stop::Cap(1, 2)));
        assert_eq!(a.input, Input::Cap { tier: 2, text: "5".into(), cur: 1, fresh: true }, "a click on mid's label");
        assert_eq!((a.task_cur, a.task_sel), (1, 3), "on coding's mid");
    }

    /// A click outside recommend while a tier cap is written only leaves the cap, as for a task's name.
    #[test]
    fn a_click_outside_recommend_only_leaves_the_tier_cap_being_written() {
        let mut a = app();
        press(&mut a, "Rjjjjj<");
        press(&mut a, "9");
        assert_eq!(a.input, Input::Cap { tier: 2, text: "9".into(), cur: 1, fresh: false });
        a.mouse(Mouse::Close);
        assert_eq!((&a.view, &a.input, a.task_sel), (&View::Recommend, &Input::None, 3), "still on mid's line");
        assert_eq!(a.store.tier_cap("mid"), 5.0, "as it was");
        a.mouse(Mouse::Close);
        assert_eq!(a.view, View::Table, "the next click closes it");
    }

    /// `d` on a task's name in recommend lists its column's benchmarks, as the header's
    /// dropdown does, and the pick ranks the task.
    #[test]
    fn d_on_a_tasks_name_picks_its_benchmark() {
        let mut a = app();
        press(&mut a, "R");
        let col = a.col;
        (a.task_cur, a.task_sel, a.among) = (1, 0, None);
        press(&mut a, "d");
        let Input::Choose { kind: Kind::Bench, items, list, .. } = &a.input else { panic!("{:?}", a.input) };
        assert!(items.iter().all(|i| matches!(i.1, Effect::Bench(c, _) if c == ECI + 1)), "coding's alone");
        assert!(items[0].0.starts_with("FrontierCode") && items[0].0.contains("· Coding"), "{items:?}");
        assert_eq!(list.sel, 0, "on the task's own score");
        press(&mut a, "/frontierswe");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        assert!(a.view == View::Recommend && a.input == Input::None, "{}", a.status);
        assert_eq!(a.col, col, "the table's cursor stays");
        assert_eq!(a.task_bench(crate::fit::task("coding").unwrap()), Some("FrontierSWE"));
        a.mouse(Mouse::Model(Stop::Menu(2, 0)));
        let Input::Choose { kind: Kind::Bench, items, .. } = &a.input else { panic!("{:?}", a.input) };
        assert!(matches!(items[0].1, Effect::Bench(c, None) if c == ECI + 2), "a click on agentic's ▾");
        code(&mut a, KeyCode::Esc);
        // Vision has no column of its own, so no ▾ and nothing to list.
        assert_eq!((a.name_menu(0), a.name_menu(3)), (Some(ECI), None));
        (a.task_cur, a.task_sel) = (3, 0);
        press(&mut a, "d");
        assert!(a.failed && a.input == Input::None, "{}", a.status);
        // With a task in use the ▾ goes, as on its header, and `d` says why.
        (a.task, a.task_cur) = (crate::fit::task("overall"), 0);
        assert_eq!(a.name_menu(0), None);
        press(&mut a, "d");
        assert!(a.input == Input::None && a.status.starts_with("a task is in use"), "{}", a.status);
    }

    /// `d` on the name of a task of your own lists the benchmarks that can rank it: picked, its
    /// tiers choose on merit as a built-in task's, your favorite still first.
    #[test]
    fn d_on_a_task_of_your_own_ranks_it_by_a_benchmark() {
        let mut a = app();
        a.store.set_about("debugging", "finding and fixing a bug");
        a.rebuild();
        (a.view, a.task_cur, a.task_sel) = (View::Recommend, TASKS.len(), 0);
        assert_eq!(a.name_marked(TASKS.len()), Some(false), "a ▾, nothing picked");
        press(&mut a, "d");
        let Input::Choose { kind: Kind::Bench, items, .. } = &a.input else { panic!("{:?}", a.input) };
        assert!(matches!(&items[0].1, Effect::TaskBench(t, None) if t == "debugging"), "none first");
        assert!(a.ticked(&items[0].1), "and ticked");
        let at = items.iter().position(|(_, e)| matches!(e, Effect::TaskBench(_, Some("FrontierCode")))).unwrap();
        assert!(items[at].0.starts_with("FrontierCode · Epoch AI · Coding"), "{}", items[at].0);
        if let Input::Choose { list, .. } = &mut a.input {
            list.sel = at;
        }
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!((a.store.task_bench("debugging"), a.name_marked(TASKS.len())), (Some("FrontierCode"), Some(true)));
        let keys = |a: &App| a.tier_picks(TASKS.len()).map(|p| p.map(|(m, _)| m.key.clone()));
        let merit = [None, Some("mini".into()), Some("mini".into()), Some("gpt55".into())];
        assert_eq!(keys(&a), merit, "on merit, as coding's");
        a.store.set_favorite("debugging:high", "opus5");
        a.rebuild();
        assert_eq!(keys(&a)[3].as_deref(), Some("opus5"), "your favorite first");
        assert_eq!(a.recommended("debugging", "high").0.map(|(m, _)| m.key.as_str()), Some("gpt55"), "over the pick");
        // Picked again, the benchmark is cleared, as in a column's dropdown: back to your models alone.
        press(&mut a, "d");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save), "the list opens on the one it has");
        assert_eq!((a.store.task_bench("debugging"), keys(&a)), (None, [None, None, None, Some("opus5".into())]));
        assert!(a.recommended("debugging", "high").0.is_none(), "nothing ranks it");
    }

    #[test]
    fn d_in_recommend_picks_a_tiers_model() {
        let mut a = app();
        press(&mut a, "R2ggd");
        assert!(matches!(a.input, Input::Choose { kind: Kind::Bench, .. }), "on a task's name: its benchmarks");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "4j");
        let was = a.current().map(|m| m.key.clone());
        press(&mut a, "d");
        let Input::Choose { kind: Kind::Pick, items, list, .. } = &a.input else { panic!("{:?}", a.input) };
        let Effect::Pick(slot, None) = &items[0].1 else { panic!("{items:?}") };
        let slot = slot.clone();
        assert!(slot.ends_with(":high") && items[0].0.starts_with("recommended: "), "{items:?}");
        let widths: Vec<_> = items.iter().map(|i| i.0.chars().count()).collect();
        assert!(widths.iter().all(|&w| w == widths[0]), "prices and scores line up: {items:?}");
        assert_eq!(list.sel, 0, "no favorite yet: on the recommended one");
        let Effect::Pick(_, Some(key)) = &items.last().unwrap().1 else { panic!() };
        let key = key.clone();
        assert_ne!(Some(&key), was.as_ref(), "the worst is not the pick");
        let top = a.recommended(a.cur_task().unwrap().name, "high").0.map(|(m, _)| m.name.clone());
        assert_eq!(press(&mut a, "y"), top.map(Effect::Copy), "y on recommended copies that model's name");
        let worst = a.data.models.iter().find(|m| m.key == key).unwrap().name.clone();
        assert_eq!(press(&mut a, "Gy"), Some(Effect::Copy(worst)), "y in the dropdown copies its model's name");
        press(&mut a, "gg");
        press(&mut a, "G");
        a.data.models.iter_mut().find(|m| m.key == key).unwrap().offers[0].via = vec!["opencode".into()];
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.favorite(&slot), Some(key.as_str()));
        // On to its harnesses, on the one it starts on with none of its own.
        let Input::Choose { kind: Kind::PickedVia, items, list, .. } = &a.input else { panic!("{:?}", a.input) };
        assert_eq!((items[0].0.as_str(), list.sel), ("any harness (default: opencode)", 0));
        assert!(a.status.starts_with('★') && !a.failed, "the pick is said under it: {}", a.status);
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.input, Input::None);
        assert_eq!(a.current().map(|m| &m.key), Some(&key), "the box has it");
        press(&mut a, "d");
        let Input::Choose { items, list, .. } = &a.input else { panic!() };
        assert_eq!(list.sel, items.len() - 1, "on the favorite");
        assert!(items[list.sel].0.starts_with('★'));
        press(&mut a, "gg");
        let top = was.clone().unwrap();
        a.data.models.iter_mut().find(|m| m.key == top).unwrap().offers[0].via = vec!["opencode".into()];
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(
            (a.store.favorite(&slot), a.current().map(|m| m.key.clone())),
            (None, was),
            "back to the recommended"
        );
        // And on to the recommended one's harnesses.
        let Input::Choose { kind: Kind::PickedVia, items, .. } = &a.input else { panic!("{:?}", a.input) };
        assert!(matches!(&items[0].1, Effect::Via(k, None, None) if *k == top), "{items:?}");
        code(&mut a, KeyCode::Esc);
        a.mouse(Mouse::Model(Stop::Menu(a.task_cur, 1)));
        assert!(matches!(a.input, Input::Choose { kind: Kind::Pick, .. }) && a.task_sel == 1, "a click on free's ▾");
    }

    #[test]
    fn a_tick_in_fs_grid_goes_on_to_the_harnesses_and_back() {
        let mut a = app();
        a.data.models.iter_mut().find(|m| m.key == "gpt55").unwrap().offers[0].via = vec!["opencode".into()];
        press(&mut a, "fj");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        let Input::Choose { kind: Kind::PickedVia, items, .. } = &a.input else { panic!("{:?}", a.input) };
        assert!(matches!(&items[0].1, Effect::Via(k, None, Some(s)) if k == "gpt55" && s == "coding:high"));
        code(&mut a, KeyCode::Esc);
        assert!(a.choosing_favs(), "esc goes back to the grid");
        // Unticked, the grid stays.
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert!(a.choosing_favs() && a.store.favorite("coding:high").is_none());
    }

    #[test]
    fn d_keeps_a_favorite_over_the_cap() {
        let mut a = app();
        // A cap lowered after it: the grid keeps it, so d lists it, on it, and enter keeps it.
        a.store.set_favorite("coding:mid", "gpt55");
        a.rebuild_in_place();
        press(&mut a, "Rjjj");
        (a.task_cur, a.task_sel) = (TASKS.iter().position(|t| t.name == "coding").unwrap(), 3);
        press(&mut a, "d");
        let Input::Choose { kind: Kind::Pick, items, list, .. } = &a.input else { panic!("{:?}", a.input) };
        assert!(
            matches!(&items[list.sel].1, Effect::Pick(s, Some(k)) if s == "coding:mid" && k == "gpt55"),
            "{items:?}"
        );
        assert_eq!(code(&mut a, KeyCode::Enter), None);
        assert_eq!(a.store.favorite("coding:mid"), Some("gpt55"));
    }

    #[test]
    fn d_clears_a_favorite_whose_model_left_the_data() {
        let mut a = app();
        // Its model gone, as a harness logged out takes its models: recommended clears it all the same.
        a.store.set_favorite("coding:high", "gone");
        a.rebuild_in_place();
        press(&mut a, "Rjjj");
        (a.task_cur, a.task_sel) = (TASKS.iter().position(|t| t.name == "coding").unwrap(), 4);
        press(&mut a, "d");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(
            (a.store.favorite("coding:high"), a.status.as_str()),
            (None, "gone is no longer the favorite for coding:high")
        );
    }

    #[test]
    fn shift_r_toggles_the_recommend_overlay() {
        let mut a = app();
        press(&mut a, "R");
        assert_eq!(a.view, View::Recommend);
        press(&mut a, "R");
        assert_eq!(a.view, View::Table, "R again closes it");
        press(&mut a, "R");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Table, "esc closes it too");
    }

    #[test]
    fn recommend_moves_a_model_cursor_that_the_row_keys_act_on() {
        let mut a = app();
        press(&mut a, "R");
        assert_eq!((a.among, a.current().is_none()), (Some(MINE), true), "the cursor starts on the from line");
        // Your preferred harness, overall's name and its four tiers, then coding's name.
        press(&mut a, "7j");
        let front: Vec<String> =
            a.task_frontier(fit::task("coding").unwrap()).iter().map(|(m, _)| m.key.clone()).collect();
        assert_eq!(front, ["mini", "gpt55"], "cheapest first, best last");
        assert!(a.current().is_none(), "j k land on the name");
        assert!(press(&mut a, "o").is_none() && a.failed, "where the row keys have no model");
        assert_eq!(a.status, "no model under the cursor, j moves to a tier");
        press(&mut a, "j");
        assert!(a.current().is_none(), "free has no model here");
        press(&mut a, "j");
        assert_eq!(a.current().unwrap().key, "mini", "low is the cheapest");
        press(&mut a, "j");
        assert_eq!(a.current().unwrap().key, "mini", "mid's too: none up to $5 is better");
        press(&mut a, "j");
        assert_eq!(a.current().unwrap().key, "gpt55", "high is the best");
        press(&mut a, "j");
        assert_eq!((a.task_cur, a.task_sel), (2, 0), "then the next task's name");
        press(&mut a, "k");
        assert_eq!(a.current().unwrap().key, "gpt55", "and back");
        press(&mut a, "hl0$");
        assert_eq!((a.task_cur, a.task_sel), (1, TIERS.len()), "a list has nothing sideways");
        press(&mut a, "k");
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.input, Input::Choose { .. }), "enter on a model opens its dropdown: {:?}", a.input);
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.current().unwrap().key.as_str()), (&View::Recommend, "mini"), "esc goes back");
        press(&mut a, "j");
        assert_eq!(a.current().unwrap().key, "gpt55");
        // A task with no ranking but the favorites of its tiers.
        let tiers = [crate::store::slot(TASKS[2].name, "low"), crate::store::slot(TASKS[2].name, "high")];
        tiers.iter().for_each(|s| a.store.toggle_favorite(s, "mini"));
        a.rebuild();
        press(&mut a, "5j");
        assert_eq!((a.task_cur, a.task_sel, a.current().unwrap().key.as_str()), (2, TIERS.len(), "mini"));
        press(&mut a, "5k");
        assert_eq!((a.task_cur, a.current().unwrap().key.as_str()), (1, "gpt55"), "high again");
        tiers.iter().for_each(|s| a.store.toggle_favorite(s, "mini"));
        a.rebuild();
        press(&mut a, "oG");
        assert_eq!(
            code(&mut a, KeyCode::Enter),
            Some(Effect::Open("https://openrouter.ai/x/gpt55".into())),
            "o opens the picked model"
        );
        assert!(matches!(press(&mut a, "Y"), Some(Effect::Copy(id)) if id.contains("gpt55")));
        assert_eq!(press(&mut a, "e"), Some(Effect::Save), "e excludes it, so the tier picks another");
        assert_eq!(a.current().unwrap().key, "mini", "the best of what is left");
        assert_eq!(press(&mut a, "e"), Some(Effect::Save));
        assert!(a.current().is_none(), "a tier with no model left has none");
        assert!(press(&mut a, "o").is_none() && a.failed, "where the row keys say so");
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.input, Input::Choose { .. }), "and enter opens the dropdown to give it one");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "RR");
        assert_eq!((a.among, a.task_sel), (Some(MINE), 0), "reopening starts on the from line");
    }

    #[test]
    fn the_table_cursor_follows_the_model_picked_in_an_overlay() {
        let mut a = app();
        let row = |a: &App, key: &str| a.rows.iter().position(|&i| a.data.models[i].key == key).unwrap();
        press(&mut a, "R2gg2j");
        assert_eq!(a.selected(), row(&a, "mini"), "recommend's pick");
        press(&mut a, "j");
        assert_eq!(a.selected(), row(&a, "mini"), "mid's too");
        press(&mut a, "j");
        assert_eq!(a.selected(), row(&a, "gpt55"), "high's");
        press(&mut a, "j");
        assert_eq!(a.selected(), row(&a, "gpt55"), "a task's name leaves it");
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.current().unwrap().key.as_str()), (&View::Table, "gpt55"), "esc lands on it");
        a.store.marked = vec!["gpt55".into(), "mini".into()];
        a.rebuild();
        press(&mut a, "Cj");
        assert_eq!(a.selected(), row(&a, "mini"), "compare's too");
        press(&mut a, "k");
        assert_eq!(a.selected(), row(&a, "gpt55"));
    }

    #[test]
    fn a_sort_keeps_the_range_on_its_models() {
        let mut a = app();
        press(&mut a, "vj");
        let mut before = a.targets();
        before.sort();
        // Every column both ways: whichever parts the two, they stay the two.
        for col in TEXT..NCOLS {
            a.col = col;
            for _ in 0..2 {
                press(&mut a, "s");
                let mut now = a.targets();
                now.sort();
                assert_eq!(now, before, "sorted by {}", a.col_name(col));
            }
        }
    }

    #[test]
    fn a_sort_and_a_search_after_none_find_no_rows_again() {
        let mut a = app();
        // Finding the rows, the tasks' lines and the local bests is slow (`rebuild`), and a sort
        // keeps the same models, as `/` does with no search to take away.
        a.fronts.clear();
        press(&mut a, "s/");
        assert!(a.fronts.is_empty(), "no task's line is found again");
        assert_eq!(keys(&a), ["mini", "gpt55", "opus5"], "the rows are sorted all the same");
    }

    #[test]
    fn a_refresh_keeps_the_selection() {
        let mut a = app();
        press(&mut a, "vj");
        let same = Data { models: std::mem::take(&mut a.data.models), ..Data::default() };
        a.refreshed(Ok(same), tools());
        assert_eq!((a.visual_range(), a.selected()), (Some(0..=1), 1), "the range follows its models");
        a.mouse(Mouse::Pick(2));
        let same = Data { models: std::mem::take(&mut a.data.models), ..Data::default() };
        a.refreshed(Ok(same), tools());
        assert_eq!(a.picked, [0, 1, 2], "so do picked rows");
    }

    #[test]
    fn compare_on_one_highlighted_row_keeps_the_selection() {
        let mut a = app();
        press(&mut a, " G ");
        assert_eq!(press(&mut a, "vC"), None);
        assert_eq!((&a.view, a.store.marked.len(), a.refused), (&View::Table, 2, true));
    }

    #[test]
    fn mark_only_marked_and_compare() {
        let mut a = app();
        assert_eq!(press(&mut a, "C"), None);
        assert_eq!(a.view, View::Compare, "opens to say models must be marked first");
        code(&mut a, KeyCode::Esc);
        press(&mut a, " G ");
        assert_eq!(a.store.marked, vec!["gpt55", "opus5"]);
        press(&mut a, "S");
        assert_eq!(keys(&a), ["gpt55", "opus5"]);
        press(&mut a, "S");
        assert_eq!(a.rows.len(), 3);
        press(&mut a, "C");
        assert_eq!(a.view, View::Compare);
        press(&mut a, "jj");
        assert_eq!(a.compare_sel, 0, "j moves down the models and wraps");
        press(&mut a, "k");
        assert_eq!(a.compare_sel, 1, "k wraps the other way");
        press(&mut a, "gg");
        assert_eq!(a.compare_sel, 0, "gg goes to the first model");
        press(&mut a, "G");
        assert_eq!(a.compare_sel, 1, "G to the last");
        let last = a.compare_cols() - 1;
        press(&mut a, "3l");
        assert_eq!((a.compare_sel, a.compare_col), (1, 3), "l moves the column cursor");
        press(&mut a, "h");
        assert_eq!(a.compare_col, 2, "h back");
        press(&mut a, "$");
        assert_eq!(a.compare_col, last, "$ to the last column");
        press(&mut a, "l");
        assert_eq!(a.compare_col, 0, "and from there l to the first, as in the table");
        press(&mut a, "2");
        a.mouse(Mouse::Model(Stop::Compare(0)));
        assert_eq!((&a.view, a.compare_sel), (&View::Compare, 0), "a click moves to the model");
        press(&mut a, "j");
        assert_eq!(a.compare_sel, 1, "and drops a count typed before it");
        press(&mut a, "k");
        a.mouse(Mouse::Open(Stop::Compare(1)));
        assert_eq!(
            (&a.view, a.current().unwrap().key.as_str()),
            (&View::Detail(Back::Compare(0)), "opus5"),
            "a double click opens it"
        );
        code(&mut a, KeyCode::Esc);
        a.scroll = 3;
        code(&mut a, KeyCode::Enter);
        assert_eq!(
            (&a.view, a.current().unwrap().key.as_str(), a.scroll),
            (&View::Detail(Back::Compare(3)), "opus5", 0),
            "enter shows its details"
        );
        code(&mut a, KeyCode::Esc);
        assert_eq!(
            (&a.view, a.compare_sel, a.scroll),
            (&View::Compare, 1, 3),
            "esc goes back to compare, where it was"
        );
        assert_eq!(press(&mut a, "o"), None, "o lists the sites even when only OpenRouter has it");
        assert_eq!(
            code(&mut a, KeyCode::Enter),
            Some(Effect::Open("https://openrouter.ai/x/opus5".into())),
            "o opens the selected model"
        );
        press(&mut a, "/eci");
        assert_eq!((a.overlay_query.as_str(), a.query.as_str()), ("eci", ""), "/ in compare filters its rows");
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.input, Input::None);
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.overlay_query.as_str(), a.back_query.0.as_str()), ("", "eci"), "details open unfiltered");
        press(&mut a, "/price");
        code(&mut a, KeyCode::Enter);
        assert_eq!((&a.input, a.overlay_query.as_str(), a.query.as_str()), (&Input::None, "price", ""), "/ in details");
        code(&mut a, KeyCode::Esc);
        assert!(matches!(a.view, View::Detail(_)) && a.overlay_query.is_empty(), "esc clears the filter first");
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.overlay_query.as_str()), (&View::Compare, "eci"), "compare's filter is back");
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.overlay_query.as_str()), (&View::Compare, ""), "esc clears the filter first");
        assert_eq!(a.input, Input::None);
        press(&mut a, "$e");
        assert!(
            a.store.is_excluded("opus5") && a.selected() == 2,
            "e on the compared model leaves the table row alone"
        );
        press(&mut a, "e");
        press(&mut a, "q");
        assert_eq!(a.input, Input::Quit, "q asks to quit from any view");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Compare, "any other key only cancels the question");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.view, View::Table, "esc closes the overlay");
        press(&mut a, "Sc");
        assert_eq!(
            (a.marked_models().len(), a.only == Some(MARKED), a.rows.len()),
            (2, false, 3),
            "c keeps them and leaves S"
        );
        press(&mut a, "ggj S");
        assert_eq!(keys(&a), ["gpt55", "mini", "opus5"]);
        press(&mut a, "ggvG ");
        assert_eq!(
            (a.store.marked.len(), a.only == Some(MARKED), a.rows.len()),
            (0, false, 3),
            "unmarking every marked model leaves S for every model"
        );
        press(&mut a, "u");
        assert_eq!(a.status, NO_SELECTED);
        press(&mut a, "gg j S");
        assert_eq!(press(&mut a, "u"), Some(Effect::Save), "u saves");
        assert_eq!(
            (a.store.marked.len(), a.only == Some(MARKED), a.rows.len()),
            (0, false, 3),
            "u unmarks all and leaves S"
        );
    }

    #[test]
    fn brackets_jump_between_selected_models() {
        let mut a = app();
        a.store.toggle_marked("gone");
        a.rebuild();
        for k in ["]", "S", "u"] {
            press(&mut a, k);
            assert_eq!(a.status, NO_SELECTED, "{k}: a model gone is none");
        }
        a.store.toggle_marked("opus5");
        a.rebuild();
        assert_eq!(press(&mut a, "u"), Some(Effect::Save), "u clears the gone model's mark too");
        assert_eq!((a.store.marked.len(), a.status.as_str()), (0, "deselected 1, and 1 no longer listed"));
        a.store.toggle_marked("opus5");
        a.store.toggle_marked("gpt55");
        a.rebuild();
        press(&mut a, "S");
        a.data.models.retain(|m| m.key != "gpt55");
        a.rebuild();
        assert!(a.only == Some(MARKED), "a refresh that drops one selected model keeps S");
        press(&mut a, "gg ");
        assert!(a.only != Some(MARKED), "unmarking the last one shown leaves S though a gone one's mark stays");
        a = app();
        press(&mut a, "a");
        assert_eq!(keys(&a), ["gpt55", "mini", "llama4", "opus5"]);
        for k in ["gpt55", "llama4", "opus5"] {
            a.store.toggle_marked(k);
        }
        a.rebuild();
        press(&mut a, "2gg]");
        assert_eq!(a.selected(), 2, "from mini, not selected, to the next selected below");
        press(&mut a, "2gg[");
        assert_eq!(a.selected(), 0, "and the previous above");
        press(&mut a, "]");
        assert_eq!(a.selected(), 2);
        press(&mut a, "2]");
        assert_eq!(a.selected(), 3, "a count stops at the last, as 5j does");
        press(&mut a, "]");
        assert_eq!(a.selected(), 0, "past the last back to the first");
        press(&mut a, "[");
        assert_eq!(a.selected(), 3, "before the first back to the last");
        a.query = "gpt55".into();
        a.rebuild();
        press(&mut a, "]");
        assert_eq!(a.status, "no other selected model is shown");
        a.query = "mini".into();
        a.rebuild();
        press(&mut a, "]");
        assert_eq!(a.status, "no selected model is shown");
    }

    #[test]
    fn braces_jump_between_available_models() {
        let mut a = app();
        press(&mut a, "a");
        press(&mut a, "2gg}");
        assert_eq!(a.selected(), 3, "past llama4, which you have no access to");
        press(&mut a, "{");
        assert_eq!(a.selected(), 1);
        press(&mut a, "}}");
        assert_eq!(a.selected(), 0, "past the last back to the first");
        a.query = "opus".into();
        a.rebuild();
        press(&mut a, "}");
        assert_eq!(a.status, "no other available model is shown");
        a.query = "llama".into();
        a.rebuild();
        press(&mut a, "}");
        assert_eq!(a.status, "no available model is shown");
        a.any_available = false;
        press(&mut a, "}");
        assert_eq!(a.status, NO_ACCESS, "as a says with access to no model");
        press(&mut a, "Ra");
        assert_eq!((&a.view, a.status.as_str()), (&View::Recommend, NO_ACCESS), "and in recommend, which stays open");
        a.status.clear();
        a.mouse(Mouse::Tab(ALL));
        assert_eq!((&a.view, a.status.as_str()), (&View::Recommend, NO_ACCESS), "a click on the tab too");
        a.store.toggle_marked("gpt55");
        a.rebuild();
        press(&mut a, "Sa");
        assert_eq!((&a.view, a.only), (&View::Recommend, None), "from ✓ selected a picks all, as enter on it does");
        a.store.toggle_marked("gpt55");
        press(&mut a, "R");
        // A refresh's early data, a harness yet to list its models: too soon to say so.
        a.data.listing = true;
        assert!(!a.no_access());
    }

    #[test]
    fn esc_backs_out_of_views_and_toggles_close_what_they_open() {
        let mut a = app();
        press(&mut a, "S");
        assert_eq!((a.only == Some(MARKED), a.status.as_str()), (false, NO_SELECTED));
        press(&mut a, " S/x");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.query.as_str(), a.only == Some(MARKED)), ("", true), "esc clears the search first");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.only == Some(MARKED), a.rows.len()), (false, 3), "then leaves S");
        assert_eq!(a.store.marked, ["gpt55"], "without touching the marks");
        press(&mut a, "F");
        assert_eq!(
            (a.only == Some(FAV), a.status.as_str()),
            (false, "no favorites: f favorites the one under the cursor")
        );
        a.store.toggle_favorite("coding:high", "opus5");
        a.rebuild();
        press(&mut a, "F");
        assert_eq!(keys(&a), ["opus5"], "F shows the favorites only");
        press(&mut a, "Sc");
        assert_eq!((a.only == Some(MARKED), a.only == Some(FAV), a.rows.len()), (false, false, 3), "c leaves S and F");
        press(&mut a, "SF");
        assert_eq!((a.only == Some(MARKED), keys(&a)), (false, vec!["opus5"]), "F leaves S for the favorites alone");
        press(&mut a, "F");
        a.mouse(Mouse::Tab(FAV));
        a.mouse(Mouse::Tab(MARKED));
        press(&mut a, "G");
        a.mouse(Mouse::Top);
        assert_eq!(a.selected(), 0, "the # header goes to the first row");
        assert!((a.only == Some(MARKED), a.only == Some(FAV)) == (true, false), "the ✓ and ★ tabs do what S and F do");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.only == Some(MARKED), a.rows.len()), (false, 3), "esc leaves S");
        press(&mut a, "F");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.only == Some(FAV), a.rows.len()), (false, 3), "and F");
        a.store.toggle_favorite("coding:high", "opus5");
        press(&mut a, "R2gg");
        code(&mut a, KeyCode::Enter);
        assert!(a.task.is_some());
        code(&mut a, KeyCode::Esc);
        assert!(a.task.is_none(), "esc drops the task");
        assert_eq!((&a.view, a.task_cur), (&View::Recommend, 1), "and goes back to recommend");
        assert_eq!((a.sort_col, a.descending), default_sort(), "and the sort it started with");
        code(&mut a, KeyCode::Esc);
        press(&mut a, "CC");
        assert_eq!(a.view, View::Table, "C closes compare, as ? and R close theirs");
        press(&mut a, "c");
        a.mouse(Mouse::Tab(EXCLUDED));
        assert_eq!(
            (a.only == Some(EXCLUDED), a.status.as_str()),
            (false, "no excluded models: e excludes the one under the cursor")
        );
        a.store.toggle_excluded("mini");
        a.rebuild();
        a.mouse(Mouse::Tab(EXCLUDED));
        assert_eq!(keys(&a), ["mini"], "the ✗ tab, as E, shows the excluded only");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.only == Some(EXCLUDED), a.rows.len()), (false, 3), "esc leaves E");
    }

    #[test]
    fn visual_ranges_and_marks_act_on_groups() {
        let mut a = app();
        press(&mut a, "vj");
        assert_eq!(a.visual_range(), Some(0..=1));
        assert_eq!(press(&mut a, "e"), Some(Effect::Save));
        assert!(a.store.is_excluded("gpt55") && a.store.is_excluded("mini") && !a.store.is_excluded("opus5"));
        assert_eq!((a.visual, a.status.as_str()), (None, "excluded 2 models"), "an action ends the range");
        press(&mut a, "ggvje");
        assert!(!a.store.is_excluded("gpt55") && !a.store.is_excluded("mini"), "all had it: cleared");
        press(&mut a, "Gvk");
        code(&mut a, KeyCode::Esc);
        assert_eq!((a.visual, a.rows.len()), (None, 3), "esc cancels the range only");
        press(&mut a, "ggvj ");
        assert_eq!(a.store.marked, ["gpt55", "mini"]);
        press(&mut a, "Ge");
        assert!(a.store.is_excluded("opus5") && !a.store.is_excluded("gpt55"), "e on an unmarked row acts on it alone");
        press(&mut a, "Gegge");
        assert!(a.store.is_excluded("gpt55") && !a.store.is_excluded("mini"), "e on a mark acts on it alone too");
        press(&mut a, "Ve");
        assert!(
            a.store.is_excluded("gpt55") && a.store.is_excluded("mini") && !a.store.is_excluded("opus5"),
            "Ve: all marks"
        );
        press(&mut a, "ggvjj ");
        assert_eq!(a.store.marked, ["gpt55", "mini", "opus5"], "space on a partly marked range marks the rest");
        press(&mut a, "ggvjj ");
        assert_eq!(
            (a.store.marked.len(), a.status.as_str()),
            (0, "deselected 3 models"),
            "space on an all-marked range unmarks it"
        );
        press(&mut a, " GvkC");
        assert_eq!(
            (&a.view, a.marked_models().len()),
            (&View::Compare, 2),
            "C compares the range alone, the earlier mark dropped"
        );
    }

    #[test]
    fn e_in_a_panel_keeps_the_tables_highlight() {
        let mut a = app();
        press(&mut a, "vj");
        code(&mut a, KeyCode::Enter);
        let key = a.current().unwrap().key.clone();
        // e in the details is for their model alone, so the range stays for the table, as space leaves it.
        assert_eq!(press(&mut a, "e"), Some(Effect::Save));
        assert!(a.store.excluded.iter().eq([&key]));
        code(&mut a, KeyCode::Esc);
        assert_eq!((&a.view, a.visual_range()), (&View::Table, Some(0..=1)));
    }

    #[test]
    fn box_click_toggles_the_mark_and_star_click_picks_tasks() {
        let mut a = app();
        assert_eq!(a.mouse(Mouse::Box(1)), Some(Effect::Save));
        assert_eq!((a.selected(), a.store.is_marked("mini")), (1, true), "☐ → ✓, and the cursor goes there");
        a.mouse(Mouse::Box(1));
        assert!(!a.store.is_marked("mini"), "✓ → ☐");
        assert_eq!(a.mouse(Mouse::Star(2)), None);
        assert!(a.choosing_favs() && a.selected() == 2, "the ☆ lists the tasks for its row");
        assert_eq!(a.mouse(Mouse::Tick(1, 3)), Some(Effect::Save));
        assert!(a.choosing_favs(), "a click ticks a box and keeps the grid open");
        assert_eq!(a.mouse(Mouse::Tick(1, 2)), Some(Effect::Save));
        assert_eq!((a.store.favorite("coding:high"), a.store.favorite("coding:mid")), (Some("opus5"), Some("opus5")));
        a.mouse(Mouse::Tick(1, 2));
        code(&mut a, KeyCode::Esc);
        // On a selected row f is for that row alone, the others selected or not.
        a.mouse(Mouse::Box(1));
        a.mouse(Mouse::Box(2));
        press(&mut a, "f");
        assert!(
            matches!(&a.input, Input::Choose { items, .. } if matches!(&items[0].1, Effect::Fav(k, ..) if k == "opus5")),
            "{:?}",
            a.input
        );
        code(&mut a, KeyCode::Esc);
        // A task has one favorite: with several highlighted, f says so and asks nothing.
        assert_eq!((press(&mut a, "Vf"), a.choosing_favs()), (None, false));
        assert_eq!(a.status, "a tier has one favorite, so f takes one model, not the 2 highlighted");
        // e on a selected row excludes that row alone, and Ve every selected one.
        code(&mut a, KeyCode::Esc);
        press(&mut a, "e");
        assert!(a.store.excluded.iter().eq(["opus5"]));
        press(&mut a, "eVe");
        assert_eq!((a.store.excluded.len(), a.status.as_str(), a.selecting()), (2, "excluded 2 models", false));
        press(&mut a, "Ve");
        assert!(a.store.excluded.is_empty());
        press(&mut a, "ggvjf");
        assert!(!a.choosing_favs() && a.status.ends_with("not the 2 highlighted"), "{}", a.status);
        a.mouse(Mouse::Star(2));
        assert!(a.choosing_favs(), "a click on the ☆ is for its row alone");
        code(&mut a, KeyCode::Esc);
        // One highlighted row is the one f takes, as e does, wherever the cursor went.
        a.mouse(Mouse::Pick(1));
        press(&mut a, "jf");
        assert!(
            matches!(&a.input, Input::Choose { items, .. } if matches!(&items[0].1, Effect::Fav(k, ..) if k == "mini")),
            "{:?}",
            a.input
        );
    }

    #[test]
    fn a_click_on_the_box_excludes_the_model_and_takes_it_back() {
        let mut a = app();
        let key = |a: &App, n: usize| a.data.models[a.rows[n]].key.clone();
        let (k, other) = (key(&a, 1), key(&a, 2));
        a.mouse(Mouse::Row(2));
        a.mouse(Mouse::Extend(0));
        assert_eq!(a.mouse(Mouse::Exclude(1)), Some(Effect::Save));
        assert!(a.store.is_excluded(&k) && !a.store.is_excluded(&other), "the clicked row alone, not the range");
        assert_eq!((a.selected(), a.selecting()), (1, false));
        assert_eq!(a.mouse(Mouse::Exclude(1)), Some(Effect::Save));
        assert!(!a.store.is_excluded(&k), "a second click takes the exclusion off");
        press(&mut a, "gg ");
        a.mouse(Mouse::Box(1));
        a.mouse(Mouse::Exclude(1));
        assert!(a.store.is_excluded(&k) && !a.store.is_excluded(&key(&a, 0)), "on a mark, that row alone");
        // Under E a click that drops the row leaves the cursor where it was, as e does.
        for n in 0..3 {
            if !a.store.is_excluded(&key(&a, n)) {
                a.mouse(Mouse::Exclude(n));
            }
        }
        press(&mut a, "E");
        a.select(1);
        a.mouse(Mouse::Exclude(1));
        assert_eq!((a.rows.len(), a.selected()), (2, 1));
    }

    #[test]
    fn via_sorts_as_it_reads() {
        let mut a = app();
        a.store.toggle_marked("llama4");
        (a.sort_col, a.descending) = (VIA, false);
        a.rebuild();
        assert_eq!(keys(&a), ["opus5", "gpt55", "mini", "llama4"], "not available after codex");
        // The ones that read alike by the size of their download, one with none last either way.
        a.data.models.iter_mut().for_each(|m| m.hf = Some(format!("o/{}", m.key)));
        a.tools = (vec![crate::data::OLLAMA], vec![]);
        a.sized([("mini", Download::Size(1))]);
        assert_eq!(keys(&a), ["opus5", "mini", "gpt55", "llama4"], "a size coming in sorts again");
        a.sized([("gpt55", Download::Size(2))]);
        assert_eq!(keys(&a), ["opus5", "mini", "gpt55", "llama4"], "the smaller first");
        a.descending = true;
        a.rebuild();
        assert_eq!(keys(&a), ["llama4", "gpt55", "mini", "opus5"], "and the larger");
        // With `↓ downloadable` the only pick, by the size alone, whatever else has them.
        a.store.via_pick = vec![DOWNLOAD.into()];
        (a.descending, a.page) = (false, 1);
        a.sized([("opus5", Download::Size(3))]);
        assert_eq!(keys(&a), ["mini", "gpt55", "opus5", "llama4"], "by size, the unknown last");
        assert!(a.unsized_models().any(|m| m.key == "llama4"), "and asked for, off screen too");
    }

    #[test]
    fn notes_copy_open() {
        let mut a = app();
        assert_eq!(press(&mut a, "ifast"), None);
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Save));
        assert_eq!(a.store.note("gpt55"), Some("fast"));
        assert_eq!(press(&mut a, "o"), None, "o asks which site");
        assert!(
            matches!(&a.input, Input::Choose { items, .. } if items.len() == 2),
            "epoch.ai, openrouter.ai: neither models.dev nor Artificial Analysis has a page for it"
        );
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Open("https://epoch.ai/models/gpt55".into())));
        press(&mut a, "oG");
        let last = Some(Effect::Open("https://openrouter.ai/x/gpt55".into()));
        assert_eq!(code(&mut a, KeyCode::Enter), last, "openrouter.ai last");
        assert_eq!(press(&mut a, "oG "), last, "space picks as enter does");
        let both = vec!["https://epoch.ai/models/gpt55".into(), "https://openrouter.ai/x/gpt55".into()];
        assert_eq!(press(&mut a, "ovj "), Some(Effect::OpenAll(both)), "v opens a range, a tab each");
        press(&mut a, "ov");
        a.mouse(Mouse::Cols(1));
        assert!(matches!(&a.input, Input::Choose { list, .. } if list.visual.is_some()), "the sideways wheel keeps it");
        assert_eq!(code(&mut a, KeyCode::Esc), None);
        assert!(matches!(&a.input, Input::Choose { list, .. } if list.visual.is_none()), "esc cancels the range only");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Open("https://epoch.ai/models/gpt55".into())));
        a.data.models[0].openrouter = None;
        assert_eq!(press(&mut a, "o"), None, "one page: still listed");
        assert_eq!(code(&mut a, KeyCode::Enter), Some(Effect::Open("https://epoch.ai/models/gpt55".into())));
        a.data.models[0].epoch = None;
        assert_eq!((press(&mut a, "o"), a.status.as_str()), (None, "no site has a page for gpt55"), "none: it says so");
        assert!(a.failed, "in red, as nothing was opened");
        a.data.models[0].epoch = Some("gpt55".into());
        assert_eq!(press(&mut a, "Y"), Some(Effect::Copy("p/gpt55".into())));
        a.data.models[0].name = "GPT 5.5".into();
        assert_eq!(press(&mut a, "y"), Some(Effect::Copy("GPT 5.5".into())));
        assert_eq!(press(&mut a, "oy"), Some(Effect::Copy("GPT 5.5".into())), "in o's list too");
        assert_eq!(press(&mut a, "Y"), Some(Effect::Copy("p/gpt55".into())), "with its id");
        assert!(matches!(a.input, Input::Choose { kind: Kind::Open, .. }), "the list stays open");
    }

    #[test]
    fn a_refresh_that_drops_models_keeps_the_cursors_valid() {
        let mut a = app();
        press(&mut a, " j CG");
        assert_eq!((&a.view, a.compare_sel), (&View::Compare, 1));
        let one = Data { models: a.data.models.drain(..1).collect(), ..Data::default() };
        a.refreshed(Ok(one), tools());
        assert_eq!((a.compare_sel, a.rows.len(), a.selected()), (0, 1, 0), "clamped to the models left");
        assert_eq!(a.current().map(|m| m.key.as_str()), Some("gpt55"));
    }

    #[test]
    fn refresh_once_at_a_time() {
        let mut a = app();
        assert_eq!(press(&mut a, "r"), Some(Effect::Refresh));
        assert!(a.refreshing && a.status.is_empty(), "only the ⟳ indicator says so");
        assert_eq!(press(&mut a, "r"), None);
        a.refreshed(Err("offline".into()), tools());
        assert!(a.failed && a.refresh_failed, "a failure is shown as one");
        assert_eq!(a.status, "refresh failed: offline");
        assert_eq!(press(&mut a, "r"), Some(Effect::Refresh));
        assert!(!a.failed && a.status.is_empty() && a.refresh_failed, "the frame keeps saying it failed");
        a.refreshed(Ok(Data::default()), tools());
        assert!(!a.refresh_failed, "until one succeeds");
        assert_eq!(a.status, "data refreshed");
        // Nor after a refusal a key has since cleared.
        press(&mut a, "u");
        press(&mut a, "j");
        a.status = "benchmarks from Epoch AI".into();
        a.refreshed(Ok(Data::default()), tools());
        assert_eq!(a.status, "benchmarks from Epoch AI", "what a switch said outlasts its download");
        a.report(Err("user.json is not valid".into()));
        a.refreshed(Ok(Data::default()), tools());
        assert_eq!(a.status, "user.json is not valid", "an error still standing is not replaced by good news");
        a.refreshed(Ok(Data { warning: Some("pi did not list its models".into()), ..Default::default() }), tools());
        assert_eq!(a.status, "user.json is not valid", "nor by a warning, which `!` lists");
        // Why a key did nothing is red too, and no error: the refresh's outcome replaces it.
        press(&mut a, "u");
        assert!(a.failed && a.status.starts_with("no selected models"));
        a.refreshed(Ok(Data::default()), tools());
        assert_eq!((a.failed, a.status.as_str()), (false, "data refreshed"));
        press(&mut a, "u");
        a.refreshed(Ok(Data { warning: Some("pi did not list its models".into()), ..Default::default() }), tools());
        assert_eq!((a.failed, a.status.as_str()), (false, "data refreshed"), "its warning is the frame's ⚠");
        // A message set under an open list is no error, whatever stood before it.
        a.report(Ok("done".into()));
        assert!(!a.failed);
    }

    #[test]
    fn a_refresh_says_what_changed_in_mine() {
        let mut a = app();
        let refresh = |a: &mut App, models: Vec<Model>| {
            press(a, "r");
            a.refreshed(Ok(Data { models, ..Data::default() }), tools());
            (a.status.clone(), std::mem::take(&mut a.mine_changed))
        };
        let models = a.data.models.clone();
        let said = refresh(&mut a, models.clone());
        assert_eq!(said, ("data refreshed".into(), true), "the first time nothing is told, only kept");
        assert_eq!(refresh(&mut a, models.clone()), ("data refreshed".into(), false), "none changed");
        // llama4 new, opus5 out of reach and mini no longer listed at all.
        let mut changed = models.clone();
        (changed[2].available, changed[1].available) = (true, false);
        changed.truncate(3);
        let said = refresh(&mut a, changed.clone());
        assert_eq!(said, ("mine: 1 new, 2 gone (+llama4, −mini, −opus5)".into(), true));
        // Under another message it waits for the next refresh.
        a.report(Err("user.json is not valid".into()));
        a.refreshed(Ok(Data { models: models.clone(), ..Data::default() }), tools());
        assert_eq!((a.status.as_str(), a.mine_changed), ("user.json is not valid", false));
        let more = (1..=4).map(|i| model(&format!("new{i}"), true, None, 1.0));
        let all: Vec<Model> = models.iter().cloned().chain(more).collect();
        let said = refresh(&mut a, all.clone());
        assert_eq!(said, ("mine: 6 new, 1 gone (+mini, +new1, +new2 and 4 more)".into(), true), "three named");
        // A key changed, not its name: neither new nor gone, though kept.
        let mut renamed = all;
        renamed[0].key = "gpt55-2".into();
        assert_eq!(refresh(&mut a, renamed.clone()), ("data refreshed".into(), true));
        // No harness answered: no news that every one is gone, nor kept, so access back is no news.
        let none = renamed.iter().cloned().map(|m| Model { available: false, ..m }).collect();
        assert_eq!(refresh(&mut a, none), ("data refreshed".into(), false));
        assert_eq!(refresh(&mut a, renamed), ("data refreshed".into(), false));
        assert_eq!(refresh(&mut a, vec![]), ("data refreshed".into(), false), "no models is no news");
    }

    #[test]
    fn mouse_selects_sorts_and_scrolls() {
        let mut a = app();
        a.mouse(Mouse::Tab(MARKED));
        assert!(a.failed && a.status.starts_with("no selected models"), "{}", a.status);
        assert_eq!(a.mouse(Mouse::Row(2)), None);
        assert!(!a.failed && a.status.is_empty(), "the next click clears it, as a key does");
        assert_eq!(a.selected(), 2);
        assert_eq!(a.mouse(Mouse::Row(2)), None);
        assert_eq!(a.view, View::Table, "a click only highlights, however often");
        // A click on a cell takes the column's cursor too, as one on its header does.
        assert_eq!((a.mouse(Mouse::At(0, PRICE)), a.selected(), a.col), (None, 0, PRICE));
        a.mouse(Mouse::Row(2));
        assert_eq!((a.selected(), a.col), (2, PRICE), "one on the row's number keeps the column");
        a.mouse(Mouse::Row(1));
        assert_eq!(a.mouse(Mouse::Cell(2, 0)), None);
        assert_eq!(
            (a.selected(), &a.view),
            (2, &View::Detail(Back::Table)),
            "a double click on the name opens the details"
        );
        assert_eq!(a.mouse(Mouse::Scroll(3)), None);
        assert_eq!(a.scroll, 3);
        assert_eq!(a.mouse(Mouse::Row(0)), None, "clicks do nothing behind an overlay");
        assert_eq!(a.view, View::Detail(Back::Table));
        press(&mut a, "i");
        a.mouse(Mouse::Close);
        assert_eq!((&a.view, &a.input), (&View::Detail(Back::Table), &Input::None), "a note being written: only it");
        a.mouse(Mouse::Close);
        assert_eq!(a.view, View::Table, "a click outside the panel closes it");
        press(&mut a, "?/sort");
        a.mouse(Mouse::Close);
        assert_eq!((&a.view, &a.input, a.overlay_query.as_str()), (&View::Table, &Input::None, ""), "filtered too");
        // Every prompt is left by a click, as esc leaves it, and the wheel keeps it.
        for keys in ["q", ">", "/"] {
            press(&mut a, keys);
            a.mouse(Mouse::Scroll(1));
            assert_ne!(a.input, Input::None, "{keys}: the wheel keeps it open");
            a.mouse(Mouse::Row(0));
            assert_eq!(a.input, Input::None, "{keys}: a click leaves it");
        }
        // A search is kept, as enter keeps it, and the click is on what it found.
        let name = a.data.models[a.rows[1]].name.clone();
        press(&mut a, "/");
        press(&mut a, &name);
        a.mouse(Mouse::Row(0));
        let found = a.current().map(|m| m.name.clone());
        assert_eq!((&a.input, a.query.as_str(), found), (&Input::None, name.as_str(), Some(name.clone())));
        a.query.clear();
        a.rebuild();
        a.mouse(Mouse::Row(2));
        // Back in the details, for what follows.
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Esc);
        a.mouse(Mouse::Scroll(-1));
        assert_eq!(a.selected(), 1);
        assert_eq!(a.mouse(Mouse::Row(9)), None, "past the end is ignored");
        assert_eq!(a.selected(), 1);
        let open = |url: &str| Some(Effect::Open(url.into()));
        assert_eq!(a.mouse(Mouse::Cell(0, ECI)), open("https://epoch.ai/models/gpt55"), "a score: its source's page");
        assert_eq!((a.selected(), &a.view), (0, &View::Table), "its row highlighted");
        let provider = open("https://models.dev/providers/p/");
        assert_eq!(a.mouse(Mouse::Cell(0, PRICE)), provider, "a price: the page of the provider you'd pay");
        let arena = TEXT + COLS.iter().position(|c| c.id == "agentic").unwrap();
        (a.data.models[0].arena, a.data.models[0].tool_call) = (Some(8.7), true);
        a.fill();
        assert_eq!(
            a.mouse(Mouse::Cell(0, arena)),
            open("https://arena.ai/leaderboard/agent"),
            "Arena's: its leaderboard"
        );
        a.data.models[0].epoch = None;
        let said = (a.mouse(Mouse::Cell(0, ECI)), a.status.as_str());
        assert_eq!(said, (None, "gpt55 has no page on epoch.ai"), "a score Epoch has no page for says so");
        assert_eq!(a.mouse(Mouse::Cell(2, ECI)), None, "an empty cell opens nothing");
        let key = a.data.models[a.rows[2]].key.clone();
        a.store.set_note(&key, "slow");
        a.mouse(Mouse::Row(0));
        let back = (a.col, a.hscroll);
        assert_eq!(a.mouse(Mouse::Cell(2, NOTES)), None);
        assert_eq!(
            a.input,
            Input::Note { key: key.clone(), text: "slow".into(), cur: 4, back },
            "a note: written, as i"
        );
        assert_eq!(a.mouse(Mouse::Scroll(1)), None);
        assert!(matches!(a.input, Input::Note { .. }), "the wheel keeps it open");
        a.mouse(Mouse::Row(0));
        assert_eq!((&a.input, a.selected()), (&Input::None, 2), "a click leaves it, as esc does");
        a.store.set_note(&key, "");
        a.mouse(Mouse::Row(1));
        a.mouse(Mouse::Mark(2));
        assert_eq!((a.selected(), a.store.marked.len()), (2, 1), "right click marks and stays");
        a.mouse(Mouse::Mark(2));
        assert!(a.store.marked.is_empty(), "again unmarks");
        a.mouse(Mouse::Row(0));
        a.mouse(Mouse::Extend(1));
        a.mouse(Mouse::Extend(9));
        assert_eq!(a.visual_range(), Some(0..=2), "a drag selects from the click, clamped to the end");
        a.mouse(Mouse::Row(2));
        assert_eq!((a.visual, &a.view, a.selected()), (None, &View::Table, 2), "a plain click drops the range");
        a.mouse(Mouse::Extend(0));
        a.mouse(Mouse::Pick(1));
        assert_eq!(
            (a.visual, &a.picked, a.selected()),
            (None, &vec![0, 2], 1),
            "ctrl click: the range becomes picks, the row toggles off"
        );
        a.mouse(Mouse::Pick(1));
        assert!(a.is_selected(1) && !a.is_selected(9));
        assert_eq!(press(&mut a, "C"), Some(Effect::Save));
        assert_eq!((&a.view, a.store.marked.len(), a.selecting()), (&View::Compare, 3, false), "C compares the picks");
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.selected(), 0, "the cursor stays on the model compare had picked");
        a.store.marked.clear();
        press(&mut a, "j");
        a.mouse(Mouse::Row(0));
        a.mouse(Mouse::Extend(1));
        a.mouse(Mouse::Mark(2));
        assert_eq!((a.selecting(), a.store.marked.len()), (false, 3), "right click: the range becomes marks too");
        a.store.marked.clear();
        a.mouse(Mouse::Row(0));
        a.mouse(Mouse::Extend(1));
        a.mouse(Mouse::Mark(0));
        assert_eq!((a.selecting(), a.store.marked.len(), a.selected()), (false, 2, 0), "inside the range: no unmark");
        assert_eq!(a.marked_shown, 2, "and the count of selected models follows");
        // From a panel, tab to compare keeps the selected models, as `C` there does.
        a.mouse(Mouse::Row(0));
        press(&mut a, "v");
        press(&mut a, "R");
        a.set_tab(COMPARE);
        assert_eq!((&a.view, a.store.marked.len()), (&View::Compare, 2), "the highlight is not what gets compared");
        // The details opened from a filtered compare go back to it filtered, by esc or a click.
        press(&mut a, "/pri");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        assert!(matches!(a.view, View::Detail(_)));
        a.mouse(Mouse::Close);
        assert_eq!((&a.view, a.overlay_query.as_str()), (&View::Compare, "pri"), "a click outside keeps the filter");
        a.overlay_query.clear();
        code(&mut a, KeyCode::Esc);
        code(&mut a, KeyCode::Esc);
        a.store.marked.clear();
        a.mouse(Mouse::Row(1));
        a.mouse(Mouse::Header(1));
        assert_eq!((a.col, a.sort_col, a.descending), (1, 1, false));
        a.mouse(Mouse::Header(1));
        assert!(a.descending);
        let sel = a.selected();
        press(&mut a, "/");
        a.mouse(Mouse::Scroll(1));
        assert_eq!(a.selected(), sel, "the wheel does nothing while typing");
        code(&mut a, KeyCode::Esc);
        a.mouse(Mouse::Cols(2));
        assert_eq!(a.col, 3);
        a.mouse(Mouse::Cols(-3));
        assert_eq!(a.col, 0);
        let last = (0..NCOLS).rfind(|&c| !hidden(c)).unwrap();
        a.mouse(Mouse::Cols(NCOLS as isize));
        assert_eq!(a.col, last, "a screen past the end stops at the last column");
        a.mouse(Mouse::Cols(NCOLS as isize));
        assert_eq!(a.col, 0, "and from there wraps");
        a.mouse(Mouse::Menu(0));
        assert_eq!(a.input, Input::None, "Model has no dropdown");
        a.mouse(Mouse::Menu(1));
        assert!(matches!(a.input, Input::Menu { col: 1, .. }));
        a.mouse(Mouse::Scroll(1));
        a.mouse(Mouse::Outside);
        assert_eq!((a.input == Input::None, a.col), (true, 1), "a click outside closes the dropdown");
        a.mouse(Mouse::Menu(1));
        assert_eq!(a.mouse(Mouse::Item(9)), None);
        assert!(matches!(a.input, Input::Menu { .. }), "past the end is ignored");
        a.mouse(Mouse::Item(1));
        assert!(matches!(a.input, Input::Menu { .. }), "a click keeps a multi-choice dropdown open");
        assert_eq!(a.store.dev_pick, ["anthropic"]);
        a.mouse(Mouse::Item(2));
        assert_eq!(a.store.dev_pick, ["anthropic", "openai"]);
        a.mouse(Mouse::Item(1));
        assert_eq!(a.store.dev_pick, ["openai"]);
        a.mouse(Mouse::Exclude(1));
        assert_eq!((a.store.dev_not.as_slice(), keys(&a)), (&["anthropic".to_string()][..], vec!["mini", "gpt55"]));
        press(&mut a, "/a");
        a.mouse(Mouse::Exclude(1));
        assert!(
            a.store.dev_not.is_empty() && a.open_list().is_some_and(|l| !l.typing && l.query == "a"),
            "its ✗ again takes it back, the search kept as enter keeps it"
        );
        code(&mut a, KeyCode::Esc);
        a.mouse(Mouse::Exclude(0));
        assert_eq!(a.status, "all cannot be left out");
        a.mouse(Mouse::Row(0));
        assert_eq!((a.input == Input::None, a.store.dev_pick.as_slice()), (true, &["openai".to_string()][..]));
        a.mouse(Mouse::Menu(PRICE));
        a.mouse(Mouse::Item(2));
        assert!(matches!(a.input, Input::Menu { .. }), "a click picks a Price level and keeps the dropdown open");
        assert_eq!((a.store.price_pick, a.bounds.len()), (Some(1), 0));
    }

    #[test]
    fn detail_and_quit() {
        let mut a = app();
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.view, View::Detail(Back::Table));
        press(&mut a, "jjj");
        assert_eq!(a.scroll, 3);
        press(&mut a, "gg");
        assert_eq!(a.scroll, 0);
        assert_eq!((press(&mut a, "q"), &a.input), (None, &Input::Quit), "q asks even in the detail");
        press(&mut a, "n");
        assert_eq!(code(&mut a, KeyCode::Esc), None, "esc closes the detail");
        assert_eq!(a.view, View::Table);
        assert_eq!((press(&mut a, "q"), &a.input), (None, &Input::Quit), "then asks");
        assert_eq!(press(&mut a, "n"), None);
        assert_eq!(a.input, Input::None, "any other key cancels");
        press(&mut a, "q");
        assert_eq!((press(&mut a, "y"), &a.input), (None, &Input::None), "only q confirms");
        assert_eq!(press(&mut a, "qq"), Some(Effect::Quit));
        for open in ["t", "f"] {
            let mut a = app();
            press(&mut a, open);
            assert!(matches!(a.input, Input::Choose { .. }), "{open} opens a list");
            assert_eq!(press(&mut a, "qq"), Some(Effect::Quit), "qq quits from {open}'s list");
            let mut a = app();
            press(&mut a, open);
            assert_eq!((press(&mut a, "jq"), &a.input), (None, &Input::Quit));
            press(&mut a, "n");
            let back = matches!(a.input, Input::Choose { list: List { sel: 1, .. }, .. });
            assert!(back, "any other key is back on {open}'s list, where it was");
            let mut a = app();
            press(&mut a, open);
            assert_eq!((press(&mut a, "/qq"), a.input == Input::Quit), (None, false), "a search types it");
        }
        let mut a = app();
        a.col = 0;
        press(&mut a, "ld");
        assert!(matches!(a.input, Input::Menu { .. }), "d opens a dropdown");
        assert_eq!((press(&mut a, "q"), &a.input), (None, &Input::Quit), "a dropdown asks too");
        press(&mut a, "n");
        assert!(matches!(a.input, Input::Menu { .. }), "and is back");
        assert_eq!(press(&mut a, "qq"), Some(Effect::Quit));
        let mut a = app();
        assert_eq!(ctrl(&mut a, 'c'), Some(Effect::Quit), "ctrl-c quits at once");
    }

    #[test]
    fn upgrade_only_to_a_newer_release() {
        let mut a = app();
        assert_eq!((press(&mut a, "U"), &a.input), (None, &Input::None), "nothing newer: nothing to ask");
        assert!(a.status.contains("could not check"), "{}", a.status);
        a.data.latest = env!("CARGO_PKG_VERSION").into();
        press(&mut a, "U");
        assert!(a.status.contains("no newer version"), "{}", a.status);
        a.data.latest = "99.0.0".into();
        assert_eq!((press(&mut a, "U"), &a.input), (None, &Input::Upgrade), "U asks");
        assert_eq!((press(&mut a, "q"), &a.input), (None, &Input::None), "any other key cancels");
        assert_eq!(press(&mut a, "UU"), Some(Effect::Upgrade));
        assert_eq!(a.input, Input::None, "the TUI stays open when there is no command to run");
        press(&mut a, "U");
        a.set_data(Data::default());
        assert_eq!(a.input, Input::None, "a refresh that lost the release takes the question back");
        assert_eq!(press(&mut a, "O"), Some(Effect::Open(REPO.into())), "O opens the GitHub page");
    }

    #[test]
    fn dd_unfavorites_every_model() {
        let mut a = app();
        assert_eq!((press(&mut a, "D"), &a.input), (None, &Input::None), "no favorites: nothing to ask");
        assert!(a.status.contains("no favorites"), "{}", a.status);
        a.store.set_favorite("coding:high", "gpt55");
        a.store.set_favorite("coding:low", "flash");
        a.rebuild();
        press(&mut a, "F");
        assert_eq!((press(&mut a, "D"), &a.input), (None, &Input::Unfavorite), "D asks");
        assert_eq!((press(&mut a, "q"), a.store.favorite.len()), (None, 2), "any other key cancels");
        assert_eq!(press(&mut a, "DD"), Some(Effect::Save));
        assert!(a.store.favorite.is_empty() && a.only.is_none(), "and F is left");
    }

    #[test]
    fn xx_unexcludes_every_model() {
        let mut a = app();
        assert_eq!((press(&mut a, "X"), &a.input), (None, &Input::None), "none excluded: nothing to ask");
        assert!(a.status.contains("no excluded"), "{}", a.status);
        a.store.toggle_excluded("gpt55");
        a.store.toggle_excluded("flash");
        a.rebuild();
        press(&mut a, "E");
        assert_eq!((press(&mut a, "X"), &a.input), (None, &Input::Unexclude), "X asks");
        assert_eq!((press(&mut a, "q"), a.store.excluded.len()), (None, 2), "any other key cancels");
        assert_eq!(press(&mut a, "XX"), Some(Effect::Save));
        assert!(a.store.excluded.is_empty() && a.only.is_none(), "and E is left");
        a.store.price_not = Some(0);
        a.rebuild();
        assert_eq!((press(&mut a, "X"), &a.input), (None, &Input::None), "no model free: E and X have none");
        (a.store.price_not, a.store.dev_not) = (None, vec!["meta".into()]);
        a.rebuild();
        let asked = (a.tab_has(EXCLUDED), press(&mut a, "X"), &a.input);
        assert_eq!(asked, (false, None, &Input::Unexclude), "X asks for one out of reach, which E leaves out");
        press(&mut a, "q");
        (a.store.dev_not, a.store.via_not, a.store.price_not) =
            (vec!["anthropic".into()], vec!["codex".into(), "opencode".into()], Some(2));
        a.rebuild();
        press(&mut a, "E");
        assert_eq!((press(&mut a, "X"), &a.input), (None, &Input::Unexclude), "X asks for the dropdowns' too");
        assert_eq!(press(&mut a, "X"), Some(Effect::Save));
        assert!(!a.any_left_out() && a.only.is_none(), "every entry left out is taken back, and E is left");
    }

    #[test]
    fn ctrl_w_takes_a_word_after_a_wide_space() {
        let mut a = app();
        a.input = Input::Note { key: "gpt55".into(), text: "a\u{3000}b".into(), cur: 5, back: (0, 0) };
        ctrl(&mut a, 'w');
        assert_eq!(a.input, Input::Note { key: "gpt55".into(), text: "a\u{3000}".into(), cur: 4, back: (0, 0) });
    }

    #[test]
    fn a_refresh_keeps_the_cursor_and_highlight_on_their_models() {
        let mut a = app();
        press(&mut a, "Gv");
        let key = a.current().unwrap().key.clone();
        let mut models = a.data.models.clone();
        models.reverse();
        a.refreshed(Ok(Data { fetched: 0, models, ..Default::default() }), tools());
        assert_eq!(a.current().unwrap().key, key);
        assert_eq!(a.targets(), [key.as_str()]);
    }

    #[test]
    fn a_new_note_refilters_the_table() {
        let mut a = app();
        a.store.set_note("mini", "speedy");
        press(&mut a, "/speedy");
        code(&mut a, KeyCode::Enter);
        assert_eq!(keys(&a), ["mini"]);
        press(&mut a, "i");
        ctrl(&mut a, 'u');
        press(&mut a, "slow");
        code(&mut a, KeyCode::Enter);
        assert!(keys(&a).is_empty());
    }

    #[test]
    fn new_task_with_a_name_there_is_goes_to_it() {
        let mut a = app();
        a.store.toggle_favorite("debugging:low", "llama4");
        a.rebuild();
        let i = a.rows.iter().position(|&r| a.data.models[r].key == "mini").unwrap();
        a.select(i);
        press(&mut a, "fG");
        code(&mut a, KeyCode::Enter);
        a.paste("debugging");
        assert_eq!(code(&mut a, KeyCode::Enter), None, "nothing ticked");
        let unedited = |a: &App| a.open_list().is_some_and(|l| l.edit.is_none());
        assert!(unedited(&a) && a.store.favorite("debugging:low") == Some("llama4"), "low keeps its favorite");
        // A new one has the model at high, whatever it costs, so agents can use it.
        press(&mut a, "G");
        code(&mut a, KeyCode::Enter);
        a.paste("triage");
        code(&mut a, KeyCode::Enter);
        code(&mut a, KeyCode::Enter);
        assert_eq!((a.store.favorite("triage:low"), a.store.favorite("triage:high")), (None, Some("mini")));
    }

    /// On a tier in recommend, f is for that tier, though the model is another tier's favorite.
    #[test]
    fn f_in_recommend_starts_on_the_cursor_s_tier() {
        let mut a = app();
        a.store.toggle_favorite("coding:high", "mini");
        a.rebuild();
        press(&mut a, "R2gg2j");
        assert_eq!(a.current().unwrap().key, "mini", "low's pick on merit");
        press(&mut a, "f");
        assert!(matches!(&a.input, Input::Choose { list: List { sel: 1, col: 1, .. }, .. }), "low's box, not high's");
    }

    /// A model your machine runs that took a tier it lists a price above: f says it cannot
    /// take it, on the next box that can.
    #[test]
    fn f_says_a_tier_the_model_is_dearer_than_cannot_take_it() {
        let mut a = app();
        // In reach, as `apply_available` makes a model a runner has.
        a.data.models[2].available = true;
        a.data.models[2].via.push(crate::data::OLLAMA.into());
        a.rebuild();
        press(&mut a, "R");
        let coding = TASKS.iter().position(|t| t.name == "coding").unwrap();
        (a.among, a.task_cur, a.task_sel) = (None, coding, 1);
        let m = a.current().unwrap();
        assert!(m.key == "llama4" && crate::view::over_cap(&a.store, "coding:free", m).is_some());
        press(&mut a, "f");
        assert!(matches!(&a.input, Input::Choose { list: List { sel: 1, col: 1, .. }, .. }), "low's box");
        assert!(a.status.contains("free takes only free models"), "{}", a.status);
    }

    #[test]
    fn the_fav_list_keeps_its_model_when_the_rows_move() {
        let mut a = app();
        a.store.toggle_favorite("coding:high", "opus5");
        a.task = Some(&TASKS[1]);
        a.rebuild();
        let i = a.rows.iter().position(|&r| a.data.models[r].key == "opus5").unwrap();
        a.select(i);
        // Unfavorited, opus5 leaves the task's line; the second tick is still for it.
        press(&mut a, "f  ");
        assert_eq!(a.store.favorite("coding:high"), Some("opus5"));
    }
}
