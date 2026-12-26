//! The table's columns: what each shows, what its bounds read, and the benchmark picked in it.
//! Shared by the CLI and the TUI.

use crate::data::Model;
use crate::fit::{Ranking, Task, benched, line_rounded, task_score, tenths};
use crate::fmt::{ctx, money, score, signed};
use crate::store::Store;
use std::collections::BTreeSet;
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

/// A benchmark's entry in a task column's dropdown: its name and the source that runs it.
pub fn bench_label(b: &str) -> String {
    let source = match b {
        crate::data::FRONTIERCODE => "Cognition",
        _ if arena_bench(b) => "Arena",
        _ => "Epoch AI",
    };
    format!("{b} · {source}")
}

/// Whether `b` is Arena's: its agent score, one of its signals or another of its leaderboards.
pub fn arena_bench(b: &str) -> bool {
    b == crate::data::ARENA_AGENT || crate::data::ARENA_MORE.iter().any(|s| s.0 == b) || arena_board(b)
}

/// Whether `b` is one of `ARENA_BOARDS`, rated and not in percent.
pub fn arena_board(b: &str) -> bool {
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
pub fn released(m: &Model) -> Option<f64> {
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
pub fn month(v: f64) -> String {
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
    col("Coding", "coding", "FrontierCode, % scored for code good enough to merge", |m| task_score(m, "coding")),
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
/// shows it (`fit::tenths`), Arena's agent score and signals signed to a tenth, the other
/// scores and Arena's ratings whole.
pub fn show(i: usize, bench: Option<&str>) -> fn(f64) -> String {
    match col_task(i).and_then(crate::fit::task) {
        Some(t) if tenths(Ranking { task: Some(t), bench }) => signed,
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
pub const MEASURED: usize = TEXT + 9;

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

pub fn set_off(mask: u32) {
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
pub fn col_id(col: usize) -> &'static str {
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
pub const AGENTIC: usize = ECI + 2;

/// ECI, Coding and Agentic: the columns `col_benches` has benchmarks for. Asked of every header
/// on every frame, so not looked up.
pub const TASK_COLS: [usize; 3] = [ECI, ECI + 1, AGENTIC];

/// The benchmarks the dropdown of the task column at cursor index `col` lists.
pub fn col_benches(col: usize) -> Option<(&'static str, Vec<&'static str>)> {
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

/// The benchmark `store` has picked in task `t`'s column, which ranks its line.
pub fn task_bench(store: &Store, t: &Task) -> Option<&'static str> {
    stored_bench(store, TEXT + task_col(t)?)
}

/// The index in `COLS` of task `t`'s column: ECI for overall.
pub fn task_col(t: &Task) -> Option<usize> {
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
/// its cell shows it (`fit::line_rounded`), so a model shown at 64 meets a minimum of 64.
pub fn meets(at: usize, bench: Option<&str>, v: f64, lo: f64, hi: f64) -> bool {
    let v = match col_task(at).and_then(crate::fit::task) {
        Some(t) => line_rounded(Ranking { task: Some(t), bench }, v),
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
