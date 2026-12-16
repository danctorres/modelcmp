//! Text shared by the CLI and the TUI: number formatting, the detail page, the comparison grid.

use crate::app::found;
use crate::data::{Data, Model, Offer, norm};
use crate::fit::{self, TASKS};
use crate::store::Store;
use std::ops::Range;

pub fn money(x: f64) -> String {
    match x {
        0.0 => "free".into(),
        // Under a cent is not free: a cache read at 0.0036.
        x if x < 0.01 => format!("{x:.3}"),
        x if x < 1.0 => format!("{x:.2}"),
        x if x < 10.0 => format!("{x:.1}"),
        x => format!("{x:.0}"),
    }
}

/// A theme's colours: the terminal's 16 in ANSI order (black, red, green, yellow, blue,
/// magenta, cyan, white, then the bright ones), default text, the background, and the accents
/// developers and harnesses take theirs from. There have to be at least as many as Via names
/// (`data::vias`, less omp, which has pi's), their count has to divide the 210 of `dev_color` (6, 10 and 14 do), and
/// they have to stand far enough apart to tell two developers by colour
/// (`accents_are_told_apart`). Nord's own palette is four blues, so its last two are tints of it rather than a fifth near-blue.
/// Every colour here is drawn as text on the background, so each has to read on it
/// (`every_theme_reads_on_its_own_background`); a status pill takes its text from `bg`
/// and its fill from the half of a colour furthest from it, so `ansi[0]` need not stand out.
/// What a colour says has to stay apart from what another says (`roles_are_told_apart`): red,
/// green, `text` and the muted `ansi[8]` as a worst, a best, a plain and a greyed value, the
/// six task colours from each other, and every accent from the muted one.
pub struct Palette {
    pub ansi: [u32; 16],
    pub text: u32,
    /// Painted under everything, so a dark theme stays dark on a light terminal and the other way round.
    pub bg: u32,
    /// The share of the mark colour in a marked row's fill, in percent (`tui::fill`): 12, but on
    /// sepia's cream, where that much blue is the grey of the cursor's fill.
    pub wash: u32,
    pub accents: &'static [u32],
}

/// `t` in the TUI: the terminal's own colours, or one of these palettes in their place, in
/// tuiman's order: the dark ones, then the light ones, then the retro machines. Left out as
/// twins of one that is in: everforest (nord, the same slate), rose-pine (catppuccin, the same
/// dark plum), paper (github-light, the same white) and gruvbox-light (sepia, the same cream).
/// A theme's own palette is only the starting point:
/// what a colour is here has to read on the background and stay apart from its neighbours, so a
/// light theme keeps the darker half of a pair and a monochrome one drifts in hue as it ramps.
pub const THEMES: [(&str, Option<Palette>); 19] = [
    ("terminal", None),
    (
        "gruvbox",
        Some(Palette {
            ansi: [
                0x282828, 0xea6962, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934,
                0xb8bb26, 0xfabd2f, 0x9ecfe0, 0xd3869b, 0x8ec07c, 0xebdbb2,
            ],
            text: 0xebdbb2,
            bg: 0x282828,
            wash: 12,
            accents: &[
                0xfb4934, 0xb8bb26, 0xfabd2f, 0xd3869b, 0xfe8019, 0xea6962, 0x98971a, 0xd79921, 0x458588, 0xb16286,
                0x689d6a, 0xd65d0e, 0xa89984, 0x7daea3,
            ],
        }),
    ),
    (
        "nord",
        Some(Palette {
            ansi: [
                0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x6f9bd6, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x7b88a1, 0xd08770,
                0xc0dba2, 0xf0d399, 0xa3d0e8, 0xc895bf, 0x8fbcbb, 0xeceff4,
            ],
            text: 0xd8dee9,
            bg: 0x2e3440,
            wash: 12,
            accents: &[
                0xbf616a, 0xd08770, 0xebcb8b, 0xa3be8c, 0xb48ead, 0x88c0d0, 0x81a1c1, 0xe5e9f0, 0xd6c1d2, 0x5fa8a0,
            ],
        }),
    ),
    (
        "catppuccin",
        Some(Palette {
            ansi: [
                0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de, 0x7f849c, 0xeba0ac,
                0xd0f0a0, 0xfae3c0, 0x74c7ec, 0xf7d0ee, 0xa8e8dd, 0xa6adc8,
            ],
            text: 0xcdd6f4,
            bg: 0x1e1e2e,
            wash: 12,
            accents: &[
                0xf5e0dc, 0xf5c2e7, 0xcba6f7, 0xf38ba8, 0xfab387, 0xf9e2af, 0xa6e3a1, 0x94e2d5, 0x89b4fa, 0xbac2de,
            ],
        }),
    ),
    (
        "dracula",
        Some(Palette {
            ansi: [
                0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x7f8bb8, 0xff6e6e,
                0x8affa6, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
            ],
            text: 0xf8f8f2,
            bg: 0x282a36,
            wash: 12,
            accents: &[
                0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xffb86c, 0xf8f8f2, 0x6a9fe8, 0xd6acff,
            ],
        }),
    ),
    (
        "tokyonight",
        Some(Palette {
            ansi: [
                0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6, 0x565f89, 0xff7a93,
                0xb9f27c, 0xff9e64, 0x2ac3de, 0xc7a9ff, 0x8ddfff, 0xc0caf5,
            ],
            text: 0xc0caf5,
            bg: 0x1a1b26,
            wash: 12,
            accents: &[
                0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0x2ac3de, 0x73daca, 0xc0caf5, 0xff007c,
            ],
        }),
    ),
    (
        "kanagawa",
        Some(Palette {
            ansi: [
                0x16161d, 0xc34043, 0x98bb6c, 0xc0a36e, 0x7e9cd8, 0x957fb8, 0x6a9589, 0xc8c093, 0x727169, 0xe82424,
                0x76946a, 0xe6c384, 0xa3d4d5, 0x938aa9, 0x7aa89f, 0xdcd7ba,
            ],
            text: 0xdcd7ba,
            bg: 0x1f1f28,
            wash: 12,
            accents: &[
                0xe46876, 0x98bb6c, 0xe6c384, 0x957fb8, 0xffa066, 0xdcd7ba, 0x7fb4ca, 0xc0a36e, 0xd27e99, 0x6a9589,
            ],
        }),
    ),
    (
        "monokai",
        Some(Palette {
            ansi: [
                0x272822, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf8f8f2, 0x75715e, 0xff5c9b,
                0xc3ee5e, 0xfd971f, 0x8ee7fa, 0xc9a6ff, 0xc4f7f0, 0xf9f8f5,
            ],
            text: 0xf8f8f2,
            bg: 0x272822,
            wash: 12,
            accents: &[
                0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xfd971f, 0xf8f8f2, 0xcc7833, 0xff5c9b,
            ],
        }),
    ),
    (
        "github",
        Some(Palette {
            ansi: [
                0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xb1bac4, 0x6e7681, 0xffa198,
                0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xf0f6fc,
            ],
            text: 0xe6edf3,
            bg: 0x0d1117,
            wash: 12,
            accents: &[
                0xff7b72, 0x3fb950, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xf0883e, 0xdb61a2, 0xb1bac4, 0xa5d6ff, 0xe3b341,
            ],
        }),
    ),
    (
        "solarized",
        Some(Palette {
            ansi: [
                0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x657b83, 0xcb4b16,
                0xa4b81c, 0xd4a520, 0x6c9fd8, 0x6c71c4, 0x48c4b8, 0xfdf6e3,
            ],
            text: 0x93a1a1,
            bg: 0x002b36,
            wash: 12,
            accents: &[
                0xdc322f, 0xd33682, 0x6c71c4, 0x268bd2, 0x2aa198, 0x859900, 0xd4a520, 0x48c4b8, 0x93a1a1, 0x6c9fd8,
            ],
        }),
    ),
    (
        "synthwave",
        Some(Palette {
            ansi: [
                0x262335, 0xfe4450, 0x72f1b8, 0xfede5d, 0x2de2e6, 0xff7edb, 0x36f9f6, 0xffffff, 0x848bbd, 0xf97e72,
                0x9cf7cf, 0xfff08a, 0x6be8ff, 0xffa3e8, 0x8ffcfa, 0xffffff,
            ],
            text: 0xf0eff1,
            bg: 0x241b2f,
            wash: 12,
            accents: &[
                0xff7edb, 0xfede5d, 0xf97e72, 0x72f1b8, 0xfe4450, 0xb893ce, 0x2de2e6, 0x6be8ff, 0x9cf7cf, 0xff8b39,
            ],
        }),
    ),
    (
        "cyberpunk",
        Some(Palette {
            ansi: [
                0x000b1e, 0xff0055, 0x00ff9c, 0xfcee0c, 0x0abdc6, 0xea00d9, 0x00e8ff, 0xd7d7d5, 0x5a6a8a, 0xff3377,
                0x5fffb8, 0xfff35c, 0x3dd8ff, 0xff5cf0, 0x7cf3ff, 0xffffff,
            ],
            text: 0x0abdc6,
            bg: 0x000b1e,
            wash: 12,
            accents: &[
                0xfcee0c, 0xff0055, 0x00ff9c, 0xea00d9, 0xff8a00, 0xb14aeb, 0x3dd8ff, 0xff5cf0, 0x5fffb8, 0xd7d7d5,
            ],
        }),
    ),
    (
        "github-light",
        Some(Palette {
            ansi: [
                0xffffff, 0xca212d, 0x116329, 0x8f5f00, 0x0550ae, 0x7b4cd3, 0x0f6b5f, 0x6e7781, 0x57606a, 0xa40e26,
                0x4d6f00, 0x633c01, 0x0865d3, 0xb53682, 0x1a6e96, 0x1f2328,
            ],
            text: 0x1f2328,
            bg: 0xffffff,
            wash: 12,
            accents: &[
                0xca212d, 0x8f5f00, 0x187834, 0x0865d3, 0x7b4cd3, 0xb53682, 0x197379, 0x953800, 0x6639ba, 0x4d2d00,
            ],
        }),
    ),
    (
        "sepia",
        Some(Palette {
            ansi: [
                0xf4ecd8, 0xa33a2a, 0x2f6a1a, 0x7e5600, 0x2f5f8a, 0x7b4a7a, 0x1f6b55, 0x5b4636, 0x8a7660, 0xaa2e57,
                0x5a5c00, 0x8b4513, 0x24506f, 0x8a3a6a, 0x33605c, 0x3b2d22,
            ],
            text: 0x5b4636,
            bg: 0xf4ecd8,
            wash: 16,
            accents: &[
                0xa33a2a, 0x7e5600, 0x7b4a7a, 0x376662, 0x5b4636, 0x1f4f8f, 0x4c631f, 0xaa2e57, 0x6b4f9e, 0x3b2d22,
            ],
        }),
    ),
    (
        "catppuccin-light",
        Some(Palette {
            ansi: [
                0xeff1f5, 0xc10d34, 0x296e1b, 0x795b00, 0x1957d2, 0x7b33d9, 0x106a6f, 0x6c6f85, 0x7a7d91, 0xae343f,
                0x546600, 0xa34207, 0x07669a, 0x9a3c7f, 0x4858b7, 0x4c4f69,
            ],
            text: 0x4c4f69,
            bg: 0xeff1f5,
            wash: 12,
            accents: &[
                0xc10d34, 0xa34207, 0x795b00, 0x296e1b, 0x106a6f, 0x1957d2, 0x7b33d9, 0x9a3c7f, 0x4858b7, 0x8b5042,
            ],
        }),
    ),
    (
        "amber",
        Some(Palette {
            ansi: [
                0x1a1000, 0xcc5500, 0xffd966, 0xffcc00, 0xe07b00, 0xff9900, 0xffe8a3, 0xffb000, 0x8f6200, 0xc9a227,
                0xff7700, 0xffee99, 0xffe8a3, 0xffb84d, 0xfff8e7, 0xfffbf0,
            ],
            text: 0xffb000,
            bg: 0x1a1000,
            wash: 12,
            accents: &[
                0xffcc00, 0xffe8a3, 0xff9900, 0xcc5500, 0xfff3d0, 0xb87333, 0xff7700, 0xe0c080, 0xffe066, 0xffffff,
            ],
        }),
    ),
    (
        "phosphor",
        Some(Palette {
            ansi: [
                0x0a0f0a, 0x00cc44, 0xccffcc, 0x99ffaa, 0x33ccaa, 0x66ff99, 0xccffcc, 0x33ff66, 0x1a7f33, 0x2fbf55,
                0x66ff99, 0xccff66, 0xe6ffe6, 0x99ffaa, 0xffffff, 0xffffff,
            ],
            text: 0x33ff66,
            bg: 0x0a0f0a,
            wash: 12,
            accents: &[
                0x33ff66, 0x99ffaa, 0xccffcc, 0xccff66, 0x66ff99, 0x2ecc71, 0x00cc44, 0xa0d8a0, 0xffffff, 0x7fbf8f,
            ],
        }),
    ),
    (
        "c64",
        Some(Palette {
            ansi: [
                0x40318d, 0xe8958c, 0xa9ff9f, 0xedf171, 0x9a97ff, 0xd08ad3, 0x75cec8, 0xb8b0ff, 0x9a8fd8, 0xffb3ab,
                0xcfffc9, 0xf8fbb0, 0xffffff, 0xe4b3e6, 0xa8e6e2, 0xffffff,
            ],
            text: 0xb8b0ff,
            bg: 0x40318d,
            wash: 12,
            accents: &[
                0xedf171, 0xa9ff9f, 0x75cec8, 0xb2b2b2, 0xffffff, 0xd08ad3, 0xe8958c, 0xb8b0ff, 0xcfffc9, 0xf8fbb0,
            ],
        }),
    ),
    (
        "gameboy",
        Some(Palette {
            ansi: [
                0x9bbc0f, 0x553311, 0x046800, 0x6b4a00, 0x0d4f3c, 0x3b2d0c, 0x073b26, 0x0f380f, 0x306230, 0x0b2b0b,
                0x5c3a10, 0x4a5a10, 0x00355f, 0x46360a, 0x7a2e0e, 0x0b2b0b,
            ],
            text: 0x0f380f,
            bg: 0x9bbc0f,
            wash: 12,
            // Seven, not ten: the DMG screen is four shades of green, and ten colours that far
            // apart would have to leave it for navy and purple. Seven still divide the 210 and
            // keep the Via names apart, as the terminal's own seven do. Only the mark (slot 12)
            // is a blue, as a green or a brown would give its fill the cursor's.
            accents: &[0x0f380f, 0x5a5a00, 0x3b2d0c, 0x13463a, 0x704214, 0x046800, 0x8a1c00],
        }),
    ),
];

/// Index into `THEMES` of a saved name; an unknown or empty one is the terminal's.
pub fn theme(name: &str) -> usize {
    THEMES.iter().position(|t| t.0 == name).unwrap_or(0)
}

/// Upper edges of the price levels in blended $/1M: free, then up to 0.5, 2, 5 and 15, then above.
/// They fall between model families: Flash-Lite, Flash and Haiku, Sonnet and Pro, Opus, Fable.
pub const LEVELS: [f64; 5] = [0.0, 0.5, 2.0, 5.0, 15.0];

/// Price level of a blended price, 0 (free) to 5 (above the last edge).
pub fn level(x: f64) -> usize {
    LEVELS.iter().take_while(|&&e| x > e).count()
}

/// Name of price level `l`: `free`, `≤$0.5` ... `≤$15`, `>$15`.
pub fn level_label(l: usize) -> String {
    match LEVELS.get(l) {
        Some(0.0) => "free".into(),
        Some(e) => format!("≤${e}"),
        None => format!(">${}", LEVELS[LEVELS.len() - 1]),
    }
}

/// How long ago the data was fetched: `5m`, `3h`, `2d`.
pub fn age(d: std::time::Duration) -> String {
    match d.as_secs() {
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 48 * 3600 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

pub fn ctx(n: u64) -> String {
    match n {
        0 => "-".into(),
        n if n >= 1_000_000 => format!("{}M", (n as f64 / 1e6 * 10.0).round() / 10.0),
        n if n >= 1000 => format!("{}k", n / 1000),
        n => n.to_string(),
    }
}

pub fn score(x: Option<f64>) -> String {
    x.map_or("-".into(), |v| format!("{v:.0}"))
}

/// An Arena score, "+8.7" or "-1.2", and "0.0" with no sign.
pub fn signed(v: f64) -> String {
    if v == 0.0 { "0.0".into() } else { format!("{v:+.1}") }
}

/// The model's score on the task (`fit::fit`), when it qualifies.
pub fn task_score(m: &Model, task: &str) -> Option<f64> {
    fit::fit(m, fit::task(task)?)
}

/// The items whose model no other beats on both `score` and blended price: the cheapest at
/// every quality level. Scores compare as `score` gives them, rounded as they are shown
/// (`line_rounded`), so a fraction that does not show never justifies a higher price. Free
/// models count at $0; ties on both keep every tied item.
pub fn frontier<'m, T: Copy>(
    items: &[T],
    model: impl Fn(T) -> &'m Model,
    score: impl Fn(&Model) -> Option<f64>,
) -> Vec<T> {
    let pts: Vec<Option<(f64, f64)>> = items.iter().map(|&i| Some((score(model(i))?, model(i).cost()?))).collect();
    let beats = |(s, c): (f64, f64), (t, d): (f64, f64)| s >= t && c <= d && (s > t || c < d);
    // ponytail: O(n²), fine for the few hundred rows the harnesses list.
    items
        .iter()
        .zip(&pts)
        .filter(|(_, a)| a.is_some_and(|a| !pts.iter().any(|b| b.is_some_and(|b| beats(b, a)))))
        .map(|(&i, _)| i)
        .collect()
}

/// A task's price frontier, cheapest first: each entry costs more and scores higher, the last
/// being the best model for the task. Each price level keeps only its best entry, since models
/// that close in price are not worth choosing between. Models without a price or a score are
/// left out. A favorite of the frontier stays on the line though its level has a better entry. The `favorites` join the line
/// whether or not they earn a place on it, and are ranked only if they are among `models`;
/// with no score for the task, a favorite's score is NaN, which `priced` shows as `-`, and no
/// tier picks it on merit.
/// With the line come the keys on it only for being favorites. `caps` split the levels too, the
/// tiers' (`Store::tier_cap`), so each tier has the best at its price to pick. Each entry's
/// score is as the task's column shows it, by what ranks the line (`r`): the task's own score,
/// or a benchmark picked in its column or for a task of your own.
pub fn task_frontier<'a>(
    models: impl Iterator<Item = &'a Model>,
    r: Ranking<'_>,
    favorites: &[&'a Model],
    caps: &[f64],
) -> (Vec<(&'a Model, f64)>, Vec<&'a str>) {
    let score = |m: &Model| line_score(m, r);
    // Not one only your machine runs, whose scores and context are not that copy's: free, it
    // would take every tier it has the score for. A favorite is still on the line.
    let mut ranked: Vec<_> = models.filter(|m| !m.local()).filter_map(|m| Some((m, score(m)?))).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut v = frontier(&ranked, |(m, _)| m, |m| score(m).map(|s| line_rounded(r, s)));
    let fav = |m: &Model| favorites.iter().any(|f| f.key == m.key);
    let dearest =
        |a: &(&Model, f64), b: &(&Model, f64)| b.0.cost().partial_cmp(&a.0.cost()).unwrap_or(std::cmp::Ordering::Equal);
    // A favorite ahead of the models it ties, as on the frontier the same price is the same score.
    let favored = |a: &(&Model, f64), b: &(&Model, f64)| fav(b.0).cmp(&fav(a.0));
    // Dearest first so each level keeps its best, then back to cheapest first.
    v.sort_by(|a, b| dearest(a, b).then_with(|| favored(a, b)));
    let mut last = None;
    v.retain(|(m, _)| {
        let c = m.cost().unwrap_or(0.0);
        let l = Some((level(c), caps.iter().filter(|&&e| c > e).count()));
        std::mem::replace(&mut last, l) != l || fav(m)
    });
    let mut off = Vec::new();
    for &f in favorites {
        if !v.iter().any(|(m, _)| m.key == f.key) {
            v.push((f, score(f).unwrap_or(f64::NAN)));
            off.push(f.key.as_str());
        }
    }
    v.sort_by(dearest);
    v.reverse();
    (v, off)
}

/// What ranks a task's line: the built-in task, when it is one, and the benchmark picked for
/// it, in its column (`app::task_bench`) or for a task of your own (`Store::task_bench`). A
/// task of your own with no benchmark has nothing: its models are on its line only as favorites.
#[derive(Clone, Copy)]
pub struct Ranking<'a> {
    pub task: Option<&'static fit::Task>,
    pub bench: Option<&'a str>,
}

impl Ranking<'_> {
    /// Whether anything ranks the line.
    pub fn ranks(self) -> bool {
        self.task.is_some() || self.bench.is_some()
    }
}

/// What ranks the task named `name`, built in or your own (`Ranking`).
pub fn ranking(store: &Store, name: &str) -> Ranking<'static> {
    match fit::task(name) {
        Some(t) => Ranking { task: Some(t), bench: crate::app::task_bench(store, t) },
        None => Ranking { task: None, bench: store.task_bench(name) },
    }
}

/// A model's score on a task's line, as the task's column shows it: the task's own, or the
/// benchmark picked for it (`Ranking`), which a built-in task still asks what it needs of.
pub fn line_score(m: &Model, r: Ranking<'_>) -> Option<f64> {
    match (r.bench, r.task) {
        (Some(b), t) => m.picked(b).filter(|_| t.is_none_or(|t| fit::qualifies(m, t))),
        (None, Some(t)) => fit::fit(m, t),
        (None, None) => None,
    }
}

/// Whether a line ranked by `r` shows scores signed and to a tenth, as the table's Agentic
/// column does (`app::show`): Arena's agent score, or one of its signals picked in the column.
/// The rest are whole points.
pub fn tenths(r: Ranking<'_>) -> bool {
    match r.bench {
        Some(b) => b == crate::data::ARENA_AGENT || crate::data::ARENA_MORE.iter().any(|s| s.0 == b),
        None => r.task.is_some_and(|t| t.bench == Some(crate::data::ARENA_AGENT)),
    }
}

/// A score on a line ranked by `r` as it is shown: `+8.7` with `tenths`, else `48`, and `-` for
/// none (NaN).
pub fn line_shown(r: Ranking<'_>, s: f64) -> String {
    if s.is_nan() {
        "-".into()
    } else if tenths(r) {
        signed(line_rounded(r, s))
    } else {
        format!("{s:.0}")
    }
}

/// A score on a line ranked by `r` rounded as `line_shown` shows it, which is how it ranks: a
/// half to even, so 46.5 reads 46.
pub fn line_rounded(r: Ranking<'_>, s: f64) -> f64 {
    if tenths(r) { (s * 10.0).round_ties_even() / 10.0 } else { s.round_ties_even() }
}

/// What of the memory a model runs in its download may take: the rest holds its context.
const HEADROOM: f64 = 0.8;

/// The memory local models run in, in bytes: the one you set (`modelcmp memory`), in GB as a
/// GPU's is said, which are 2^30 bytes each, else the one found (`data::memory`).
pub fn memory(store: &Store) -> Option<u64> {
    store.memory.map(|gb| (gb * (1u64 << 30) as f64) as u64).or_else(crate::data::memory)
}

/// The largest download your machine runs, in bytes: `HEADROOM` of its `memory`. None when that
/// is not known.
pub fn room(store: &Store) -> Option<u64> {
    Some((memory(store)? as f64 * HEADROOM) as u64)
}

/// The best model for the task `r` ranks among `models` that your machine runs: one on it already, or with
/// `room` (the TUI's `all` tab, `list --all`) one whose download (`size`, in bytes) is at most
/// that, which `x` and `modelcmp get` fetch. With no `room` a download `x` has yet to fetch never
/// takes a tier. Scored as the full model, a quantized copy scoring a little lower.
pub fn local_best<'a>(
    models: impl Iterator<Item = &'a Model>,
    r: Ranking<'_>,
    store: &Store,
    size: impl Fn(&Model) -> Option<u64>,
    room: Option<u64>,
) -> Option<(&'a Model, f64)> {
    // Not one whose runner is left out in Via, nor a download with "↓ downloadable" left out.
    let runs = |m: &Model| match m.here() {
        true => m.via.iter().any(|h| crate::data::runs_here(h) && !left_out(store, h)),
        false => {
            // The size first, as the repo is slow to find.
            !left_out(store, crate::app::DOWNLOAD)
                && size(m).zip(room).is_some_and(|(b, r)| b <= r)
                && m.hf_repo().is_some()
        }
    };
    models.filter(|m| runs(m)).filter_map(|m| Some((m, line_score(m, r)?))).max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Whether `local_best` needs the size of `m`'s download: one not on your machine, with a
/// Hugging Face repo and a score for a task it ranks, as that task's column shows it.
pub fn wants_size(m: &Model, store: &Store) -> bool {
    let scored = |name: &str| line_score(m, ranking(store, name)).is_some();
    !m.here()
        && m.hf_repo().is_some()
        && (fit::task_names().any(scored) || store.custom_tasks().into_iter().any(scored))
}

/// `tier`'s pick, `local` in place of `pick` when it scores higher, as the best model your
/// machine runs (`local_best`) costs you nothing: not in place of your favorite.
pub fn or_local<'m>(
    pick: Option<(&'m Model, f64)>,
    local: Option<(&'m Model, f64)>,
    store: &Store,
    task: &str,
    tier: &str,
) -> Option<(&'m Model, f64)> {
    let fav = pick.is_some_and(|(m, _)| store.tier_favorite(task, tier) == Some(m.key.as_str()));
    if fav { pick } else { local_over(pick, local) }
}

/// `local` in place of `pick` when it scores higher, as `or_local` takes a tier with no favorite.
pub fn local_over<'m>(pick: Option<(&'m Model, f64)>, local: Option<(&'m Model, f64)>) -> Option<(&'m Model, f64)> {
    match local {
        Some(l) if pick.is_none_or(|(_, s)| l.1 > s) => Some(l),
        _ => pick,
    }
}

/// What a tier capped at `cap` picks with no favorite, from a task's `front` less `off`, the best
/// model your machine runs (`local`) over it when it scores higher, and whether that one took it.
pub fn recommended<'m>(
    front: &[(&'m Model, f64)],
    off: &[&str],
    cap: f64,
    local: Option<(&'m Model, f64)>,
) -> (Option<(&'m Model, f64)>, bool) {
    let pick = merit_pick(front, off, cap);
    let best = local_over(pick, local);
    (best, best.map(|e| &e.0.key) != pick.map(|e| &e.0.key))
}

/// Each tier's pick, as `tier_picks` gives them.
pub type Picks<'m> = [Option<(&'m Model, f64)>; TIERS.len()];

/// `or_local` for every tier, and which tiers `local` took.
pub fn with_local<'m>(
    own: Picks<'m>,
    local: Option<(&'m Model, f64)>,
    store: &Store,
    task: &str,
) -> (Picks<'m>, [bool; TIERS.len()]) {
    let picks: Picks = std::array::from_fn(|i| or_local(own[i], local, store, task, TIERS[i].0));
    let took = std::array::from_fn(|i| picks[i].map(|e| &e.0.key) != own[i].map(|e| &e.0.key));
    (picks, took)
}

/// The line of the task named `name`, built in or your own: `task_frontier` by what ranks it
/// (`ranking`), with the favorites `store` has for it among `pool`. A task of your own with no
/// benchmark has nothing to rank by: its line is the models you gave it and its tiers, cheapest
/// first, each on it only as a favorite.
pub fn line<'a>(
    models: impl Iterator<Item = &'a Model>,
    pool: impl Iterator<Item = &'a Model>,
    store: &Store,
    name: &str,
) -> (Vec<(&'a Model, f64)>, Vec<&'a str>) {
    let mut fav: Vec<&Model> = pool.filter(|m| fav_on_line(store, name, m)).collect();
    let r = ranking(store, name);
    if !r.ranks() {
        fav.sort_by(|a, b| a.cost().partial_cmp(&b.cost()).unwrap_or(std::cmp::Ordering::Equal));
        return (fav.iter().map(|&m| (m, f64::NAN)).collect(), fav.iter().map(|m| m.key.as_str()).collect());
    }
    let caps: Vec<f64> = TIERS.iter().filter(|x| capped(x.0)).map(|x| store.tier_cap(x.0)).collect();
    task_frontier(models, r, &fav, &caps)
}

/// Two values of a column in order, the highest first with `desc`: blanks last either way.
pub fn by_value(x: Option<f64>, y: Option<f64>, desc: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Greater, Less};
    match (x, y) {
        (Some(x), Some(y)) if desc => y.total_cmp(&x),
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => Less,
        (None, Some(_)) => Greater,
        (None, None) => Equal,
    }
}

/// Two rows as `list` and the table sort them: by their values, the highest first with `desc`,
/// the ties and blanks by `tie` (ECI, or a task's score), the highest first, then by name.
pub fn ranked(
    a: (Option<f64>, Option<f64>, &str),
    b: (Option<f64>, Option<f64>, &str),
    desc: bool,
) -> std::cmp::Ordering {
    by_value(a.0, b.0, desc).then_with(|| by_value(a.1, b.1, true)).then_with(|| a.2.cmp(b.2))
}

/// `--tier` names and the dearest each takes, in blended $/1M, edges of `LEVELS`: `free`, `low`
/// up to Flash and Haiku, `mid` up to Sonnet and Pro, `high` any. A tier picks the best frontier
/// entry at its price or under, so `high` the best, and two tiers the same model when none
/// dearer that the next may take is better.
pub const TIERS: [(&str, f64); 4] = [("free", 0.0), ("low", 2.0), ("mid", 5.0), ("high", f64::INFINITY)];

/// Whether you may set `tier`'s cap (`modelcmp tier`): not `free`'s or `high`'s.
pub fn capped(tier: &str) -> bool {
    TIERS[1..TIERS.len() - 1].iter().any(|t| t.0 == tier)
}

/// `free, low up to $2, mid up to $5 and high any`, at your caps.
pub fn tiers_said(store: &Store) -> String {
    let cap = |t| store.tier_cap(t);
    format!("free, low up to ${}, mid up to ${} and high any", cap("low"), cap("mid"))
}

/// Whether `m` is at or under `tier`'s cap (`Store::tier_cap`), as a favorite must be to be its
/// pick: a favorite dearer than the tier is passed over there, and one of unknown price too.
pub fn fits(store: &Store, tier: &str, m: &Model) -> bool {
    let cap = store.tier_cap(tier);
    cap.is_infinite() || m.cost().is_some_and(|c| c <= cap)
}

/// Makes `m`'s offers yours only where `harnesses` list them, so its price (`Model::cost`) is the
/// one paid there. False, leaving it as it was, when none of them has it.
pub fn reach(m: &mut Model, harnesses: &[String]) -> bool {
    let on = |o: &Offer| o.via.iter().any(|v| harnesses.iter().any(|h| h.eq_ignore_ascii_case(v)));
    if !m.offers.iter().any(on) {
        return false;
    }
    for o in &mut m.offers {
        o.available = on(o);
    }
    true
}

/// `reach` on the harnesses the TUI's Via dropdown keeps: the ones picked, else all but the ones
/// left out, so the price is the cheapest among them. Every offer is first yours again where a
/// harness lists it, as `Data::apply_available` left it, so a pick taken back gives the price back.
pub fn reach_kept(m: &mut Model, store: &Store) {
    for o in &mut m.offers {
        o.available = !o.via.is_empty();
    }
    if !store.via_pick.is_empty() {
        reach(m, &store.via_pick);
    } else if !store.via_not.is_empty() {
        let kept: Vec<String> = crate::data::vias().filter(|h| !left_out(store, h)).map(String::from).collect();
        reach(m, &kept);
    }
}

/// `m` on the harnesses alone whose own offer of it (`reach`) fits `tier`'s cap (`fits`), so a
/// tier's pick starts where it costs what the tier allows: on opencode, which has it free, not
/// on pi, which charges for it.
pub fn within(store: &Store, tier: &str, m: &Model) -> Model {
    let mut harnesses: Vec<&String> = m.offers.iter().flat_map(|o| &o.via).collect();
    harnesses.sort();
    harnesses.dedup();
    // One copy, priced at each harness in turn: `reach` sets every offer's access anew.
    let mut one = m.clone();
    let fit = |h: &&String| reach(&mut one, std::slice::from_ref(*h)) && fits(store, tier, &one);
    let ok: Vec<String> = harnesses.into_iter().filter(fit).cloned().collect();
    for (o, was) in one.offers.iter_mut().zip(&m.offers) {
        o.available = was.available;
        o.via.retain(|h| ok.contains(h));
    }
    one
}

/// Why `m` can be no favorite for `slot`, a tier's it is dearer than (`fits`). None when it can.
pub fn over_cap(store: &Store, slot: &str, m: &Model) -> Option<String> {
    let tier = slot.split_once(':')?.1;
    if fits(store, tier, m) {
        return None;
    }
    let costs = m.cost().map_or("has no known price".into(), |c| format!("costs {}", usd(c)));
    let takes = match store.tier_cap(tier) {
        0.0 => "only free models".to_string(),
        c => format!("models up to ${c}"),
    };
    Some(format!("{} {costs} and {tier} takes {takes}", m.name))
}

/// Whether `m` may be ticked for `slot`, by `f` or `fav`: not on a tier it is dearer than
/// (`over_cap`), unless it is the favorite there already, a cap lowered after it, which can then
/// be cleared or given a harness. Err says why not.
pub fn can_fav(store: &Store, slot: &str, m: &Model) -> Result<(), String> {
    if store.favorite(slot) == Some(m.key.as_str()) {
        return Ok(());
    }
    over_cap(store, slot, m).map_or(Ok(()), Err)
}

/// Whether `m` joins `task`'s line as a favorite, of a tier it fits. One a
/// lowered cap left dearer than its tier is no tier's pick, so not on the line either.
fn fav_on_line(store: &Store, task: &str, m: &Model) -> bool {
    // Asked of every model, so through the few favorites rather than a slot made for each tier.
    let of_task = |s: &str| {
        s.strip_prefix(task).and_then(|s| s.strip_prefix(':')).is_some_and(|tier| TIERS.iter().any(|x| x.0 == tier))
    };
    store.favorite.iter().any(|(s, k)| *k == m.key && of_task(s) && over_cap(store, s, m).is_none())
}

/// The entry of a task's cheapest-first frontier that a tier picks: the last at its price or
/// under, `cap` in blended $/1M (`Store::tier_cap`), which is the best of them. `None` when
/// nothing is: a tier is a budget, `free`'s too.
pub fn pick<'a, 'm: 'a>(front: impl Iterator<Item = &'a (&'m Model, f64)>, cap: f64) -> Option<&'a (&'m Model, f64)> {
    // The dearest of them, the first of two at one price: a favorite, as `task_frontier` has them.
    let within = front.filter(|(m, _)| m.cost().is_some_and(|c| c <= cap));
    within.reduce(|best, e| if e.0.cost() > best.0.cost() { e } else { best })
}

/// The entry of a task's line (`line`) that `tier` picks, as `--tier` does: your favorite
/// for the tier, when at or under its cap (`fits`), beats the pick on merit, which a favorite on the line only
/// for being one (`off`) is neither best nor good enough for; one the line lacks gives way to
/// it.
pub fn tier_pick<'m>(
    front: &[(&'m Model, f64)],
    off: &[&str],
    store: &Store,
    task: &str,
    tier: &str,
) -> Option<(&'m Model, f64)> {
    let on_line = |k| front.iter().find(|(m, _)| m.key == k && fits(store, tier, m));
    let fav = store.tier_favorite(task, tier).and_then(on_line).copied();
    fav.or_else(|| merit_pick(front, off, store.tier_cap(tier)))
}

/// What a tier at `cap` picks on merit, with no favorite: the best entry of the line at its price
/// or under, not one on it only for being a favorite (`off`).
pub fn merit_pick<'m>(front: &[(&'m Model, f64)], off: &[&str], cap: f64) -> Option<(&'m Model, f64)> {
    pick(front.iter().filter(|(m, _)| !off.contains(&m.key.as_str())), cap).copied()
}

/// What each tier of a task picks (`tier_pick`), as recommend in the TUI and `modelcmp recommend` show them.
pub fn tier_picks<'m>(
    front: &[(&'m Model, f64)],
    off: &[&str],
    store: &Store,
    task: &str,
) -> [Option<(&'m Model, f64)>; TIERS.len()] {
    TIERS.map(|x| tier_pick(front, off, store, task, x.0))
}

/// Whether `m`, `tier`'s pick of `task`, is your favorite there.
pub fn fav_pick(store: &Store, task: &str, tier: &str, m: &Model) -> bool {
    store.tier_favorite(task, tier) == Some(m.key.as_str())
}

/// `$1.5`, or `free`.
pub fn usd(x: f64) -> String {
    if x == 0.0 { "free".into() } else { format!("${}", money(x)) }
}

/// A model's blended price as `usd`: after a `~` when it is the list one (`Model::listed`), `-` when unknown.
pub fn price(m: &Model) -> String {
    m.quoted().map_or("-".into(), |(o, listed)| format!("{}{}", if listed { "~" } else { "" }, usd(o.blended())))
}

/// What a tier's line of `modelcmp recommend` shows, as recommend in the TUI picks them.
/// `{tiers}` is `tiers_said`.
pub const RECOMMEND_LEGEND: &str = "The best model for each task at each price: {tiers}. \
     Each line shows name [key] · $ per 1M tokens · score on the task. ★ marks your favorite, \
     with \"not recommended\" when it is not among the task's best models. \
     Under a favorite, recommended: names the model the tier would pick without it. \
     A model that runs free on your machine takes a tier when it scores higher.";

/// When a task of your own is the one to pick, where a built-in one has its `when`.
pub const CUSTOM_WHEN: &str = "work that fits it, even when a built-in task fits too";

/// When agents use the task of your own `t`: what you wrote, over a built-in task that fits too,
/// which the TUI leaves unsaid.
pub fn custom_when(store: &Store, t: &str) -> String {
    store.about(t).map_or(CUSTOM_WHEN.into(), |a| format!("{a}, even when a built-in task fits too"))
}

/// `name · $price · score` for a frontier entry, `name [key] · $price · score` with `keyed`,
/// `★ name ...` when it is your favorite for the task, the `score` as `line_shown` has it.
pub fn priced(m: &Model, score: &str, keyed: bool, favorite: bool) -> String {
    let key = if keyed { format!(" [{}]", m.key) } else { String::new() };
    let flag = if favorite { "★ " } else { "" };
    format!("{flag}{}{key} · {} · {score}", m.name, price(m))
}

pub fn truncate(s: &str, n: usize) -> String {
    match n {
        _ if s.chars().count() <= n => s.into(),
        0 => String::new(),
        _ => s.chars().take(n - 1).chain(['…']).collect(),
    }
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() { "-" } else { s }
}

/// Where every word of the search `q` starts a word of one of `fields`, any case, punctuation
/// ignored: char ranges in each field, for highlighting. "opus 4.5", "anthropic opus" and
/// "gpt5" match a name and developer; "mini" misses Gemini. None when a word misses them all.
/// With `typos`, a word of 3+ letters that starts no word may be one slip off one ("opsu").
pub fn hits<const N: usize>(q: &str, fields: [&str; N], typos: bool) -> Option<[Vec<Range<usize>>; N]> {
    let mut out = [(); N].map(|_| vec![]);
    // A "+" is dropped, not spelled out as in a key: `word_hit` reads the fields without it.
    for w in q.split_whitespace().map(|w| w.replace('+', "")) {
        let t = norm(&w);
        // A word of letters `norm` drops, as "日本語" or "é", is found as typed, as a panel's search
        // finds it. One of punctuation alone is left out.
        if t.is_empty() {
            if w.chars().any(char::is_alphanumeric) {
                let (i, r) =
                    fields.iter().enumerate().find_map(|(i, s)| Some((i, found(s, &w).into_iter().next()?)))?;
                out[i].push(r);
            }
            continue;
        }
        let find = |typo| fields.iter().enumerate().find_map(|(i, s)| Some((i, word_hit(s, &t, typo)?)));
        let fuzzy = typos && t.len() >= 3 && t.bytes().all(|b| b.is_ascii_alphabetic());
        let (i, r) = find(false).or_else(|| fuzzy.then(|| find(true)).flatten())?;
        out[i].push(r);
    }
    Some(out)
}

/// The chars of `s` that normalized `t` covers where it starts a word of `s`: at the beginning,
/// after a space or punctuation, or where letters turn to digits or back ("Qwen3", "4o").
/// With `typo`, what it covers is instead one slip away from `t`, see `one_typo`.
fn word_hit(s: &str, t: &str, typo: bool) -> Option<Range<usize>> {
    if !typo {
        return exact_hit(s, t);
    }
    // `s` normalized, the char index in `s` of each of its bytes, and where its words start.
    let (mut n, mut pos, mut starts, mut prev) = (String::new(), vec![], vec![], ' ');
    for (i, c) in s.chars().enumerate() {
        if c.is_ascii_alphanumeric() {
            let c = c.to_ascii_lowercase();
            if !prev.is_ascii_alphanumeric() || prev.is_ascii_digit() != c.is_ascii_digit() {
                starts.push(n.len());
            }
            n.push(c);
            pos.push(i);
        }
        prev = c;
    }
    let (n, t) = (n.as_bytes(), t.as_bytes());
    let (at, len) = starts.into_iter().find_map(|k| {
        [t.len(), t.len() + 1, t.len() - 1]
            .into_iter()
            .find(|&l| k + l <= n.len() && one_typo(&n[k..k + l], t))
            .map(|l| (k, l))
    })?;
    Some(pos[at]..pos[at + len - 1] + 1)
}

/// `word_hit` with no slip, which a search asks of every field of every model at each key: read
/// in place from each word start, punctuation skipped, rather than from a normalized copy.
fn exact_hit(s: &str, t: &str) -> Option<Range<usize>> {
    let mut prev = ' ';
    for (i, (b, c)) in s.char_indices().enumerate() {
        let start =
            c.is_ascii_alphanumeric() && (!prev.is_ascii_alphanumeric() || prev.is_ascii_digit() != c.is_ascii_digit());
        prev = c;
        if !start {
            continue;
        }
        let (mut rest, mut end) = (s[b..].chars().zip(i..).filter(|(c, _)| c.is_ascii_alphanumeric()), i);
        let hit = t.bytes().all(|w| match rest.next() {
            Some((c, j)) if c.to_ascii_lowercase() as u8 == w => {
                end = j;
                true
            }
            _ => false,
        });
        if hit {
            return Some(i..end + 1);
        }
    }
    None
}

/// `a` is `b` with one letter wrong, missing, extra, or swapped with the next.
fn one_typo(a: &[u8], b: &[u8]) -> bool {
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[p..], &b[p..]);
    match (a.len(), b.len()) {
        (0, 0) => false,
        (x, y) if x == y => a[1..] == b[1..] || (x >= 2 && a[..2] == [b[1], b[0]] && a[2..] == b[2..]),
        (x, y) if x == y + 1 => a[1..] == *b,
        (x, y) if x + 1 == y => *a == b[1..],
        _ => false,
    }
}

/// Via of a model you have no access to.
pub const OUT_OF_REACH: &str = "not available";

/// Said with access to no model, when every model is shown instead.
pub const NO_ACCESS: &str = "no harness models found, showing all models";

/// Said by a key that acts on the selected models when none is.
pub const NO_SELECTED: &str = "no selected models: space selects the one under the cursor";

/// Whether `m` is one to use: any with `all`, else the ones you have access to, or every model
/// when you have access to none (`any` is whether you have access to one).
pub fn in_reach(m: &Model, all: bool, any: bool) -> bool {
    all || m.available || !any
}

/// Via as shown: the harnesses, or `OUT_OF_REACH` for a model you have no access to.
/// A harness as Via names it, short so a model's harnesses fit on its line. The dropdown says
/// which is which.
pub fn short(harness: &str) -> &str {
    match harness {
        "opencode" => "oc",
        "claude" => "cc",
        "codex" => "cx",
        "gemini" => "gem",
        "copilot" => "cp",
        crate::data::OLLAMA => "oll",
        crate::data::LLAMA => "llm",
        h => h,
    }
}

/// The names a search finds `harness` by: its own, then the short one when it has another.
pub fn via_names(harness: &str) -> String {
    let short = short(harness);
    if short == harness { short.into() } else { format!("{harness} {short}") }
}

/// What a search reads of `m`'s Via: each harness by its names, joined by ", ".
pub fn via_text(m: &Model) -> String {
    m.via.iter().map(|h| via_names(h)).collect::<Vec<_>>().join(", ")
}

pub fn shown_via(m: &Model, any: bool) -> Vec<&str> {
    if in_reach(m, false, any) { m.via.iter().map(String::as_str).collect() } else { vec![OUT_OF_REACH] }
}

/// `shown_via` on one line, "-" with no harness: `claude, opencode, pi`. `get` is the mark of a
/// download `x` offers in the TUI (`↓ 2.5 GB`, `App::download`), which follows the harnesses
/// and stands for `OUT_OF_REACH`, as in the table.
pub fn via(m: &Model, any: bool, get: Option<&str>) -> String {
    let mut said = via_harnesses(m, any, get.is_some()).join(", ");
    if let Some(get) = get {
        said = format!("{said} {get}").trim_start().into();
    }
    or_dash(&said).into()
}

/// The harnesses `via` names, the download (`get`) standing for `OUT_OF_REACH`.
pub fn via_harnesses(m: &Model, any: bool, get: bool) -> Vec<&str> {
    shown_via(m, any).into_iter().filter(|v| !get || *v != OUT_OF_REACH).collect()
}

/// Whether `m` is excluded: with `e`, or by the TUI's filters (`left_out_by`). Recommendations
/// skip it.
pub fn excluded(m: &Model, store: &Store, any: bool) -> bool {
    store.is_excluded(&m.key) || left_out_by(m, store, any, false).is_some()
}

/// What of the TUI's filters excludes `m`: an entry left out of its Dev, Price or Via dropdown,
/// as `OpenAI left out in Dev`, the entries picked in one, as `≤$2 picked in Price`, or a bound
/// typed with `>` or `<`, as `Coding≥60`. `download` is whether `x` can download `m` (`via_out`).
pub fn left_out_by(m: &Model, store: &Store, any: bool, download: bool) -> Option<String> {
    if let Some(d) = m.devs().find(|d| store.dev_not.iter().any(|x| x == d)) {
        return Some(format!("{d} left out in Dev"));
    }
    // The price only with a level left out, as it is slow to find.
    if store.price_not.is_some() && price_out(m.cost(), store) {
        return Some(format!("{} left out in Price", level_label(store.price_not?)));
    }
    if via_out(m, store, any, download) {
        let by = if download { crate::app::DOWNLOAD.to_string() } else { shown_via(m, any).join(", ") };
        return Some(format!("{by} left out in Via"));
    }
    let picks = |l: &[String]| l.join(", ");
    if !picked(m, any, &store.dev_pick, &[], None, None) {
        return Some(format!("{} picked in Dev", picks(&store.dev_pick)));
    }
    let price = store.price_pick.filter(|_| crate::app::bound_applies(crate::app::PRICE, &store.hide));
    if !picked(m, any, &[], &[], price, None) {
        return Some(format!("{} picked in Price", level_label(store.price_pick?)));
    }
    if !picked(m, any, &[], &store.via_pick, None, None) {
        return Some(format!("{} picked in Via", picks(&store.via_pick)));
    }
    let b = store.bounds.iter().find(|b| !in_bound(m, b, store))?;
    let at = crate::app::COLS.iter().position(|c| c.id == b.col)?;
    let col = crate::app::TEXT + at;
    let (lo, hi) = (b.min.unwrap_or(f64::NEG_INFINITY), b.max.unwrap_or(f64::INFINITY));
    Some(bound_said_in(store, col, lo, hi))
}

/// Whether `m` is within a bound typed in the TUI: every model is in one that does not apply
/// (`app::bound_applies`) or is on no column.
fn in_bound(m: &Model, b: &crate::store::Bound, store: &Store) -> bool {
    let Some(at) = crate::app::COLS.iter().position(|c| c.id == b.col) else { return true };
    let (lo, hi) = (b.min.unwrap_or(f64::NEG_INFINITY), b.max.unwrap_or(f64::INFINITY));
    !crate::app::bound_applies(crate::app::TEXT + at, &store.hide)
        || crate::app::pick_gone(store, crate::app::TEXT + at)
        || crate::app::col_value(m, at, store)
            .is_some_and(|v| crate::app::meets(at, crate::app::stored_bench(store, crate::app::TEXT + at), v, lo, hi))
}

/// `bound_said` for a bound the store keeps, named by the benchmark picked in its column.
fn bound_said_in(store: &Store, col: usize, lo: f64, hi: f64) -> String {
    let bench = crate::app::stored_bench(store, col);
    bound_said(bench.unwrap_or_else(|| crate::app::base_col_name(col)), col, lo, hi, bench)
}

/// The bounds the store keeps that apply, as the TUI says them after its tab.
pub fn bounds_said(store: &Store) -> impl Iterator<Item = String> {
    store.bounds.iter().filter_map(|b| {
        let col = crate::app::TEXT + crate::app::COLS.iter().position(|c| c.id == b.col)?;
        let (lo, hi) = (b.min.unwrap_or(f64::NEG_INFINITY), b.max.unwrap_or(f64::INFINITY));
        (crate::app::bound_applies(col, &store.hide) && !crate::app::pick_gone(store, col))
            .then(|| bound_said_in(store, col, lo, hi))
    })
}

/// A bound as the TUI says it after its tab, `Coding≥60` or `Price≤2.0`, `name` the header of the
/// column at cursor index `col`, `bench` picked in its dropdown.
pub fn bound_said(name: &str, col: usize, lo: f64, hi: f64, bench: Option<&str>) -> String {
    // Via's bound is on the download's size, wherever it is said.
    let name = if col == crate::app::VIA { "size" } else { name };
    let (sign, v) = if lo.is_finite() { ("≥", lo) } else { ("≤", hi) };
    // The level label would repeat what the number says.
    let shown = match crate::app::numeric(col) {
        _ if col == crate::app::PRICE => money(v),
        _ if col == crate::app::VIA => crate::data::gb((v * 1e9) as u64),
        Some(_) => crate::app::show(col - crate::app::TEXT, bench)(v),
        None => v.to_string(),
    };
    format!("{name}{sign}{shown}")
}

/// The entries picked in the TUI's Dev, Price and Via dropdowns and left out of them, as the
/// TUI says them after its tab: `Dev=OpenAI`, `Price≤$2`, `Via≠claude`, each after its kind.
pub fn picks_said(store: &Store) -> Vec<(Pick, String)> {
    let mut v = vec![];
    let list = |l: &[String]| l.join(",");
    if !store.dev_pick.is_empty() {
        v.push((Pick::Dev, format!("Dev={}", list(&store.dev_pick))));
    }
    if let Some(l) = store.price_pick.filter(|_| crate::app::bound_applies(crate::app::PRICE, &store.hide)) {
        let l = level_label(l);
        v.push((Pick::Price, if l.starts_with('≤') { format!("Price{l}") } else { format!("Price={l}") }));
    }
    if !store.via_pick.is_empty() {
        v.push((Pick::Via, format!("Via={}", list(&store.via_pick))));
    }
    if !store.dev_not.is_empty() {
        v.push((Pick::DevNot, format!("Dev≠{}", list(&store.dev_not))));
    }
    if let Some(l) = store.price_not.map(level_label) {
        // Leaving out a level's "up to" is asking for more than it: `Price>$2`, but `Price≠free`.
        v.push((Pick::PriceNot, l.strip_prefix('≤').map_or(format!("Price≠{l}"), |above| format!("Price>{above}"))));
    }
    if !store.via_not.is_empty() {
        v.push((Pick::ViaNot, format!("Via≠{}", list(&store.via_not))));
    }
    v
}

/// What of a dropdown filters: the entries picked in Dev, Price or Via, or the ones left out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pick {
    Dev,
    Price,
    Via,
    DevNot,
    PriceNot,
    ViaNot,
}

/// The entries of a pick or of what is left out, none for the price's level.
pub fn pick_list(store: &Store, p: Pick) -> &[String] {
    match p {
        Pick::Dev => &store.dev_pick,
        Pick::Via => &store.via_pick,
        Pick::DevNot => &store.dev_not,
        Pick::ViaNot => &store.via_not,
        Pick::Price | Pick::PriceNot => &[],
    }
}

/// Whether a developer of `m` is left out (`Store::dev_not`).
pub fn dev_out(m: &Model, store: &Store) -> bool {
    m.devs().any(|d| store.dev_not.iter().any(|x| x == d))
}

/// Whether a `price` is at or under the level left out (`Store::price_not`).
pub fn price_out(price: Option<f64>, store: &Store) -> bool {
    store.price_not.is_some_and(|l| price.is_some_and(|v| v <= LEVELS[l]))
}

/// Whether every harness that has `m` is left out (`Store::via_not`). One `x` can download
/// (`download`, which only the TUI knows) is out only with "↓ downloadable" left out, whoever else has it.
pub fn via_out(m: &Model, store: &Store, any: bool, download: bool) -> bool {
    if download {
        return left_out(store, crate::app::DOWNLOAD);
    }
    let v = if store.via_not.is_empty() { vec![] } else { shown_via(m, any) };
    !v.is_empty() && v.iter().all(|h| left_out(store, h))
}

/// Whether `entry` of the Via dropdown is left out.
pub fn left_out(store: &Store, entry: &str) -> bool {
    store.via_not.iter().any(|x| x == entry)
}

/// Whether `m` is among the entries picked in the TUI's Dev, Price (a level of `LEVELS`) and Via
/// dropdowns, each any when none is. `download` is whether `x` can download it, which only the
/// TUI knows: with None a pick of it is passed over.
pub fn picked(
    m: &Model,
    any: bool,
    dev: &[String],
    via: &[String],
    price: Option<usize>,
    download: Option<bool>,
) -> bool {
    let dl = crate::app::DOWNLOAD;
    let known = |v: &&String| download.is_some() || *v != dl;
    let has = |v: &str| match v {
        _ if v == dl => download == Some(true),
        h => shown_via(m, any).contains(&h),
    };
    (dev.is_empty() || m.devs().any(|d| dev.iter().any(|x| x == d)))
        && price.is_none_or(|l| m.cost().is_some_and(|v| v <= LEVELS[l]))
        && (!via.iter().any(|v| known(&v)) || via.iter().filter(known).any(|v| has(v)))
}

/// Models the user should see: the ones in reach, with `marked_only` only the selected ones.
/// Unlike `S` in the TUI, it leaves out a selected model out of reach, as an agent cannot call it.
pub fn visible<'a>(
    data: &'a Data,
    store: &'a Store,
    all: bool,
    marked_only: bool,
) -> impl Iterator<Item = (usize, &'a Model)> {
    let any = data.any_available();
    data.models
        .iter()
        .enumerate()
        .filter(move |(_, m)| in_reach(m, all, any) && (!marked_only || store.is_marked(&m.key)))
}

/// Everything about one model, one line per entry; `any` is whether you have access to a model.
pub fn detail_lines(m: &Model, store: &Store, any: bool) -> Vec<String> {
    detail_rows(m, store, any, None, None).into_iter().map(|r| r.1).collect()
}

/// `detail_lines`, each task's fit line with the task's name, for the TUI to colour it. `get`
/// is the mark of its download (`via`) and `size` the bytes of its GGUF copy, which the TUI
/// knows (`App::size`).
pub fn detail_rows(
    m: &Model,
    store: &Store,
    any: bool,
    get: Option<&str>,
    size: Option<u64>,
) -> Vec<(Option<&'static str>, String)> {
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut v = vec![
        format!("{}{}", m.name, if excluded(m, store, any) { " (excluded)" } else { "" }),
        format!("  developer:  {}", or_dash(&m.developer)),
        format!("  country:    {}", or_dash(&m.country)),
        format!("  via:        {}", via(m, any, get)),
        // What you'd pay and to whom, `~` as in the table; the list price when it is not yours.
        // Per 1M tokens, as the providers below say.
        format!(
            "  price:      {}",
            m.quoted().map_or("-".into(), |(o, listed)| {
                let whom: &str = if o.available { &o.provider_name } else { "list price" };
                if o.input + o.output == 0.0 {
                    return format!("free  ({whom})");
                }
                let p = |x| format!("{}{}", if listed { "~" } else { "" }, money(x));
                let cached = o.cache_read.map_or("-".into(), p);
                format!("{} in · {cached} cached · {} out  ({whom})", p(o.input), p(o.output))
            })
        ),
        format!("  context:    {} (max output {})", ctx(m.context), ctx(m.max_output)),
    ];
    // What it takes on your machine, next to what it holds.
    v.extend(size.map(|b| format!("  size:       {} (GGUF copy on Hugging Face)", crate::data::gb(b))));
    // Under context: what the model costs in time, next to what it holds.
    v.extend(
        m.tps.map(|t| format!("  speed:      {t:.0} tokens/s in OpenRouter's GPQA runs, thinking included (median)")),
    );
    v.extend(m.arena.map(|a| format!("  arena:      {}% net improvement in agent sessions (arena.ai)", signed(a))));
    for (b, ..) in crate::data::ARENA_BOARDS {
        v.extend(
            m.arena_more
                .get(b)
                .map(|&r| format!("  arena:      {} {} rating (arena.ai)", score(Some(r)), b.to_lowercase())),
        );
    }
    v.extend([
        format!(
            "  features:   tools {} · reasoning {} · vision {} · open weights {}",
            yes(m.tool_call),
            yes(m.reasoning),
            yes(m.vision),
            yes(m.open_weights)
        ),
        format!("  released:   {}   knowledge: {}", or_dash(&m.release), or_dash(&m.knowledge)),
    ]);
    v.extend([
        format!("  note:       {}", store.note(&m.key).unwrap_or("-")),
        format!(
            "  favorite:   {}",
            Some(store.favorite_for(&m.key).join(", ")).filter(|s| !s.is_empty()).unwrap_or("-".into())
        ),
    ]);
    let mut fits = vec![];
    for t in TASKS {
        if let Some(s) = fit::fit(m, t) {
            if fits.is_empty() {
                v.extend([String::new(), "  task fit (and what the score is from):".into()]);
            }
            fits.push((v.len(), t.name));
            let s = line_shown(Ranking { task: Some(t), bench: None }, s);
            let ranked = t.ranked.map_or(String::new(), |r| format!(", ranked by {r}"));
            v.push(format!("    {:<13}{s:>5}  from {}{ranked}", t.name, fit::basis(t)));
        }
    }
    if !m.scores.is_empty() {
        v.push(String::new());
        v.push("  benchmarks (Epoch AI, best reasoning setting):".into());
        v.extend(m.scores.iter().map(|(b, s)| format!("    {:<36}{:>5.1}%", b, s * 100.0)));
    }
    v.push(String::new());
    // A page per line, as the details panel cuts a line at its width. Down here, as `o` opens them.
    let mut pages = m.links().into_iter().map(|(_, url)| url);
    v.push(format!("  pages:      {}", pages.next().unwrap_or("-".into())));
    v.extend(pages.map(|url| format!("              {url}")));
    v.push(String::new());
    v.push("  providers ($ per 1M tokens):".into());
    // Each label over its column of the rows below.
    v.push(format!("{:26}{:>8} {:>8} {:>8}  model id", "", "in", "cached", "out"));
    let mut offers: Vec<&Offer> = m.offers.iter().collect();
    // Available first, then cheapest, then by name; unknown price ("-") last.
    let cost = |o: &Offer| if o.unpriced { f64::MAX } else { o.blended() };
    // By name first, each lowercased once; the stable sort after keeps it at one price.
    offers.sort_by_cached_key(|&o| (o.provider_name.to_lowercase(), &o.id));
    offers.sort_by(|a, b| b.available.cmp(&a.available).then(cost(a).total_cmp(&cost(b))));
    for o in offers {
        // The prices before the id, which is what a panel 80 columns wide cuts.
        let line = format!(
            "    {} {:<20}{:>8} {:>8} {:>8}  {:<34}{}",
            if o.available { "●" } else { " " },
            truncate(&o.provider_name, 19),
            if o.unpriced { "-".into() } else { money(o.input) },
            o.cache_read.map_or("-".into(), money),
            if o.unpriced { "-".into() } else { money(o.output) },
            truncate(&o.id, 33),
            o.via.join(", ")
        );
        // No padding left after an id without a harness, for a terminal to wrap.
        v.push(line.trim_end().to_string());
    }
    let mut rows: Vec<_> = v.into_iter().map(|s| (None, s)).collect();
    for (i, t) in fits {
        rows[i].0 = Some(t);
    }
    rows
}

#[derive(Default)]
pub struct Row {
    pub label: String,
    pub cells: Vec<String>,
    /// The value of each cell, empty for rows not compared.
    pub vals: Vec<Option<f64>>,
    /// The best and the worst value, colouring every cell that has one; none when they all agree.
    pub ext: Option<(f64, f64)>,
    /// The cells holding a list price (`Model::listed`), drawn muted; empty off the price rows.
    pub listed: Vec<bool>,
    /// Whether a higher value is the better, as the sort takes it: highest first, else lowest.
    pub higher: bool,
    /// The group of columns the row is in, as the table's, split from the next by a rule: `""`
    /// for the model, price and context rows at the top.
    pub section: &'static str,
}

/// The mark of a model's download, when `x` offers one in the TUI (`App::download`).
pub type Get<'a> = &'a dyn Fn(&Model) -> Option<String>;

/// Rows for side-by-side comparison, named and ordered as the table's columns, with the
/// model's first; Via as the table shows it (`shown_via`), and a task as its line ranks it with
/// `store`'s picks (`line_score`). A model with no value in a row has a `-` there, so no column
/// of the table seems to be missing. Only Arena, a task and the speed are left out, when no
/// model has a value for them.
pub fn compare_rows(models: &[&Model], any: bool, get: Get, store: &Store) -> Vec<Row> {
    fn row(label: &str, vals: Vec<Option<f64>>, fmt: impl Fn(f64) -> String, higher: bool) -> Row {
        let mut it = vals.iter().flatten();
        // As shown, like the verdict: 60.6 and 61.4 both read 61, and neither is the better.
        let ext = it.next().and_then(|&first| {
            let (lo, hi) = it.fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            (fmt(lo) != fmt(hi)).then_some(if higher { (hi, lo) } else { (lo, hi) })
        });
        let cells: Vec<String> = vals.iter().map(|v| v.map_or("-".into(), &fmt)).collect();
        // A value that reads as the best or the worst is coloured as it. Read off its cell, as
        // formatting is slow and the frame asks it of every value.
        let read = ext.map(|(b, w)| [(fmt(b), b), (fmt(w), w)]);
        let snap =
            |v: f64, cell: &String| read.as_ref().and_then(|r| r.iter().find(|e| e.0 == *cell)).map_or(v, |e| e.1);
        let vals = vals.into_iter().zip(&cells).map(|(v, cell)| v.map(|v| snap(v, cell))).collect();
        Row { label: label.into(), cells, vals, ext, higher, ..Default::default() }
    }
    // A list price, yours having none, after a `~` as in the table, and as there neither the
    // best nor the worst: it has no value to colour. Found once for the four rows, as it is slow
    // to find.
    let quoted: Vec<_> = models.iter().map(|m| m.quoted()).collect();
    let price = |label: &str, f: fn(&Offer) -> f64| {
        let offers: Vec<_> = quoted.iter().map(|q| (q.map(|q| f(q.0)), q.is_some_and(|q| q.1))).collect();
        let mut r = row(label, offers.iter().map(|&(v, listed)| v.filter(|_| !listed)).collect(), money, false);
        for (c, v) in r.cells.iter_mut().zip(&offers).filter_map(|(c, &(v, listed))| Some((c, v.filter(|_| listed)?))) {
            *c = format!("~{}", money(v));
        }
        r.listed = offers.iter().map(|o| o.1).collect();
        r
    };
    // Named as the table's columns, and a task with none, as vision, by its name.
    let head = |id: &str| {
        crate::app::COLS
            .iter()
            .find(|c| c.id == id)
            .map_or_else(|| id[..1].to_uppercase() + &id[1..], |c| c.head().into())
    };
    let mut rows = vec![
        Row { label: "Model".into(), cells: models.iter().map(|m| m.name.clone()).collect(), ..Default::default() },
        // Blended, as the table's Price and the verdict take it.
        price(&head("price"), Offer::blended),
        price(&head("in"), |o| o.input),
        // No cache discount: cached input costs full price.
        price(&head("cache"), |o| o.cache_read.unwrap_or(o.input)),
        price(&head("out"), |o| o.output),
        // Unknown is no context to rank.
        row(
            &head("ctx"),
            models.iter().map(|m| (m.context > 0).then_some(m.context as f64)).collect(),
            |c| ctx(c as u64),
            true,
        ),
    ];
    // ECI as the table's column has it: the overall, or a benchmark picked there, marked `*`.
    let r = ranking(store, TASKS[0].name);
    let label = head("eci") + if r.bench.is_some() { "*" } else { "" };
    let eci = |v| line_shown(r, v);
    let vals = models.iter().map(|m| line_score(m, r)).collect();
    rows.push(Row { section: "scores", ..row(&label, vals, eci, true) });
    for t in TASKS.iter().filter(|t| t.name != "overall" && !as_overall(models, t.name)) {
        // A benchmark picked in the task's column, marked `*` as the table's header is.
        let r = ranking(store, t.name);
        let vals: Vec<Option<f64>> = models.iter().map(|m| line_score(m, r)).collect();
        if vals.iter().any(Option::is_some) {
            let label = head(t.name) + if r.bench.is_some() { "*" } else { "" };
            let fmt = |v| line_shown(r, v);
            rows.push(Row { section: "scores", ..row(&label, vals, fmt, true) });
        }
    }
    if models.iter().any(|m| m.tps.is_some()) {
        let tps = models.iter().map(|m| m.tps).collect();
        rows.push(Row { section: "speed", ..row(&head("tps"), tps, |v| format!("{v:.0}"), true) });
    }
    rows.push(Row {
        label: "Via".into(),
        section: "via",
        cells: models.iter().map(|m| via(m, any, get(m).as_deref())).collect(),
        ..Default::default()
    });
    rows
}

/// The TUI's compare: the model row, which names its rows, and its columns, the other rows of
/// `compare_rows`.
pub fn compare_cols(models: &[&Model], any: bool, get: Get, store: &Store) -> (Row, Vec<Row>) {
    let mut cols = compare_rows(models, any, get, store);
    let names = cols.remove(0);
    (names, cols)
}

/// The order of `n` models by the column labelled `label`, highest first when `desc`, a model
/// with no value last, and a column of text A-Z: the index of each in turn. Models that tie
/// keep their order, as all do with no such column.
pub fn compare_order(n: usize, cols: &[Row], (label, desc): (&str, bool)) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let Some(c) = cols.iter().find(|c| c.label == label) else { return order };
    if c.vals.is_empty() {
        order.sort_by(|&a, &b| if desc { c.cells[b].cmp(&c.cells[a]) } else { c.cells[a].cmp(&c.cells[b]) });
    } else {
        order.sort_by(|&a, &b| by_value(c.vals[a], c.vals[b], desc));
    }
    order
}

impl Row {
    /// The row with its models in `order` (`compare_order`), so it need not be made again.
    pub fn reorder(&mut self, order: &[usize]) {
        self.cells = order.iter().map(|&i| std::mem::take(&mut self.cells[i])).collect();
        // Empty off the rows that have none.
        self.vals = order.iter().filter_map(|&i| self.vals.get(i).copied()).collect();
        self.listed = order.iter().filter_map(|&i| self.listed.get(i).copied()).collect();
    }
}

/// The conclusion above a comparison, as `[question, winner, margin]`: which model is cheaper,
/// by how much against the runner-up, then a row per task (`task_verdict`). Values compare as
/// shown, so two that print the same tie, and the winner cell names every tied model, except in
/// a task's row, where the cheaper of a tie is the one worth paying for. With fewer than two
/// models to compare, the winner is `-`.
pub fn verdict(models: &[&Model], store: &Store) -> Vec<[String; 3]> {
    let mut row = best(models, "cheaper", paid, false, usd);
    // Left with fewer than two by a list price, when two have one, the row says so, not that
    // data is missing.
    if row[1] == "-" && models.iter().filter(|m| m.cost().is_some()).count() > 1 {
        row[2] = "only a list price (~)".into();
    }
    let mut rows = vec![row];
    // Each model's price once for every task, as it is slow to find.
    let paid: Vec<Option<f64>> = models.iter().map(|m| paid(m)).collect();
    let tasks = TASKS.iter().filter(|t| !as_overall(models, t.name));
    rows.extend(tasks.filter_map(|t| task_verdict(models, &paid, t, store)));
    rows
}

/// Whether `task` scores every one of `models` as overall does, as shown, so it adds nothing:
/// vision, when they all take images.
fn as_overall(models: &[&Model], task: &str) -> bool {
    let shown = |m: &Model, t| task_score(m, t).map(f64::round_ties_even);
    task != "overall" && models.iter().all(|m| shown(m, task) == shown(m, "overall"))
}

/// The blended price you'd pay for `m`. A list price is not one: it wins nothing in the
/// verdict, as in the rows below it.
fn paid(m: &Model) -> Option<f64> {
    m.quoted().filter(|q| !q.1).map(|q| q.0.blended())
}

/// For task `t`, the models worth paying for, best first: the best, then each cheaper one
/// that scores less, cheaper than every one before it, so a dearer model that is no better
/// is left out. The best alone is said against the runner-up. Your favorite for the task has
/// a ★. None when fewer than two models have a score. `paid` is each model's (`paid`). Scored
/// as the task's line is, by a benchmark picked in its column (`line_score`).
fn task_verdict(models: &[&Model], paid: &[Option<f64>], t: &fit::Task, store: &Store) -> Option<[String; 3]> {
    let r = ranking(store, t.name);
    // As shown: 60.6 and 61.4 both read 61. With the price, which the sort asks at every step.
    let mut scored: Vec<(&Model, f64, Option<f64>)> =
        models.iter().zip(paid).filter_map(|(m, &c)| Some((*m, line_rounded(r, line_score(m, r)?), c))).collect();
    if scored.len() < 2 {
        return None;
    }
    // Best first, the cheaper of a tie first, an unknown or list price last.
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(by_value(a.2, b.2, false)));
    let mut front: Vec<(&Model, f64, Option<f64>)> = vec![];
    for &(m, v, c) in &scored {
        let cheaper = |fc: Option<f64>| c.is_some_and(|c| fc.is_none_or(|fc| c < fc));
        if front.iter().all(|f| cheaper(f.2)) {
            front.push((m, v, c));
        }
    }
    let name = |m: &Model| if store.is_favorite(Some(t), &m.key) { format!("★ {}", m.name) } else { m.name.clone() };
    let at = |m: &Model, v: f64| format!("{} ({})", line_shown(r, v), price(m));
    let (top, v, _) = front[0];
    let margin = match &front[1..] {
        [] => format!("{} vs {}", at(top, v), line_shown(r, scored[1].1)),
        rest => {
            let rest = rest.iter().map(|&(m, v, _)| format!("{} {}", name(m), at(m, v)));
            std::iter::once(at(top, v)).chain(rest).collect::<Vec<_>>().join(" · ")
        }
    };
    Some([t.name.into(), name(top), margin])
}

fn best(
    models: &[&Model],
    question: &str,
    val: impl Fn(&Model) -> Option<f64>,
    higher: bool,
    fmt: impl Fn(f64) -> String,
) -> [String; 3] {
    let mut vals: Vec<(&str, f64)> = models.iter().filter_map(|m| Some((m.name.as_str(), val(m)?))).collect();
    vals.sort_by(|a, b| if higher { b.1.total_cmp(&a.1) } else { a.1.total_cmp(&b.1) });
    if vals.len() < 2 {
        return [question.into(), "-".into(), "not enough data".into()];
    }
    let top = fmt(vals[0].1);
    let tied: Vec<&str> = vals.iter().take_while(|v| fmt(v.1) == top).map(|v| v.0).collect();
    let next = vals.get(tied.len()).map(|v| fmt(v.1));
    let (winner, margin) = match (tied.len(), next) {
        (1, Some(n)) => (tied[0].into(), format!("{top} vs {n}")),
        (_, Some(n)) => (format!("tie: {}", tied.join(", ")), format!("{top} each, next {n}")),
        (_, None) => (format!("tie: {}", tied.join(", ")), format!("{top} each")),
    };
    [question.into(), winner, margin]
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    /// What ranks a built-in task's line with no benchmark picked in its column.
    fn own(t: &'static fit::Task) -> Ranking<'static> {
        Ranking { task: Some(t), bench: None }
    }

    /// What ranks it with `b` picked in its column.
    fn by(t: &'static fit::Task, b: &'static str) -> Ranking<'static> {
        Ranking { task: Some(t), bench: Some(b) }
    }

    /// The TUI's Via pick and the CLI's are one: a harness, local or not, and a download that
    /// only the TUI knows of, which the CLI passes over.
    #[test]
    fn a_via_pick_is_the_same_in_the_tui_and_the_cli() {
        let m = Model { via: vec!["claude".into()], ..Default::default() };
        let via =
            |v: &[&str], dl| picked(&m, false, &[], &v.iter().map(|s| s.to_string()).collect::<Vec<_>>(), None, dl);
        assert!(via(&[], None) && via(&["claude"], None) && !via(&["pi"], None));
        assert!(!via(&["↓ downloadable"], Some(false)) && via(&["↓ downloadable"], Some(true)), "the TUI knows");
        assert!(via(&["↓ downloadable"], None) && !via(&["↓ downloadable", "pi"], None), "the CLI passes it over");
    }

    #[test]
    fn details_show_the_price_then_pages_before_the_providers_by_name() {
        let offer = |name: &str| Offer { provider_name: name.into(), input: 1.0, output: 2.0, ..Default::default() };
        let offers = vec![offer("Zed"), offer("abc")];
        let m = Model { md: Some("a/b".into()), epoch: Some("b".into()), offers, ..Default::default() };
        let lines = detail_lines(&m, &Store::default(), false);
        let at = |start: &str| lines.iter().position(|l| l.starts_with(start)).unwrap();
        let pages = at("  pages:");
        assert_eq!(lines[pages], "  pages:      https://models.dev/models/a/b/");
        assert_eq!(lines[pages + 1], "              https://epoch.ai/models/b");
        assert_eq!(at("  providers"), pages + 3, "pages last before the providers");
        assert_eq!(lines[at("  price:")], "  price:      1.0 in · - cached · 2.0 out  (list price)");
        assert!(at("      abc") < at("      Zed"), "at one price, by name");
        let free = Offer { provider_name: "Zed".into(), available: true, ..Default::default() };
        let m = Model { offers: vec![free], ..Default::default() };
        assert!(detail_lines(&m, &Store::default(), true).contains(&"  price:      free  (Zed)".to_string()));
    }

    #[test]
    fn details_say_each_tasks_score_and_what_it_is_from() {
        let scores = [("FrontierCode", 0.5), ("FrontierSWE", 0.4)].map(|(b, s)| (b.to_string(), s)).into();
        let mut m = Model { scores, tool_call: true, ..Default::default() };
        m.eci = Some(160.4);
        m.arena = Some(-0.3);
        let lines = detail_lines(&m, &Store::default(), false);
        let at = |start: &str| lines.iter().position(|l| l.starts_with(start)).unwrap();
        assert_eq!(lines[at("    overall")], "    overall        160  from ECI");
        assert_eq!(lines[at("    coding")], "    coding          50  from FrontierCode");
        assert_eq!(
            lines[at("    agentic")],
            "    agentic       -0.3  from Arena",
            "Arena's score as the table shows it, to a tenth"
        );
        assert!(!lines.iter().any(|l| l.starts_with("    vision")), "no image input");
        assert_eq!(at("    FrontierCode"), at("  benchmarks") + 1, "every benchmark, under the task fit");
        assert_eq!(lines[at("    FrontierSWE")], format!("    {:<36} 40.0%", "FrontierSWE"));
        assert!(!lines.iter().any(|l| l.starts_with("  ECI")), "said once, on the overall's line");
        m.vision = true;
        let lines = detail_lines(&m, &Store::default(), false);
        let vision = lines.iter().find(|l| l.starts_with("    vision")).unwrap();
        assert_eq!(vision, "    vision         160  from ECI, ranked by overall");
    }

    #[test]
    fn a_tier_takes_the_best_model_your_machine_runs() {
        let t = fit::task("coding").unwrap();
        let model = |key: &str, score: f64, price: f64| Model {
            key: key.into(),
            hf: Some(format!("org/{key}")),
            scores: [("FrontierCode".to_string(), score / 100.0)].into(),
            offers: vec![Offer { input: price, output: price, available: true, ..Default::default() }],
            ..Default::default()
        };
        let ollama = Model { via: vec![crate::data::OLLAMA.into()], ..model("pulled", 20.0, 0.3) };
        let ms =
            [model("hosted", 30.0, 0.0), model("paid", 50.0, 1.0), model("fits", 40.0, 0.2), model("big", 45.0, 0.2)];
        let size = |m: &Model| [("fits", 10), ("big", 30)].into_iter().find(|s| s.0 == m.key).map(|s| s.1);
        let store = Store::default();
        let best =
            |ms: &[&Model], room| local_best(ms.iter().copied(), own(t), &store, size, room).map(|e| e.0.key.clone());
        let all: Vec<&Model> = ms.iter().chain([&ollama]).collect();
        assert_eq!(best(&all, Some(20)).as_deref(), Some("fits"), "not big, whose download is over the room");
        assert_eq!(best(&all, Some(40)).as_deref(), Some("big"));
        assert_eq!(best(&all, None).as_deref(), Some("pulled"), "no room, as on mine: only the one on your machine");
        let left = |entry: &str| {
            let mut s = Store::default();
            s.via_not = vec![entry.into()];
            local_best(all.iter().copied(), own(t), &s, size, Some(20)).map(|e| e.0.key.clone())
        };
        assert_eq!(left(crate::app::DOWNLOAD).as_deref(), Some("pulled"), "no download");
        assert_eq!(left(crate::data::OLLAMA).as_deref(), Some("fits"), "not the one ollama runs");
        let mut s = Store::default();
        s.via_not = vec![crate::data::OLLAMA.into()];
        assert!(via_out(&ollama, &s, false, false), "only ollama has it");
        assert!(!via_out(&ollama, &s, false, true), "x can download it");
        assert_eq!(left_out_by(&ollama, &s, false, false).as_deref(), Some("ollama left out in Via"));
        let mut gpu = Store::default();
        gpu.memory = Some(24.0);
        assert_eq!(memory(&gpu), Some(24 << 30), "a GPU's GB, of 2^30 bytes");
        let front: Vec<(&Model, f64)> = vec![(&ms[0], 30.0), (&ms[1], 50.0)];
        let local = local_best(all.iter().copied(), own(t), &store, size, Some(20));
        let keys = |s: &Store| {
            let (picks, took) = with_local(tier_picks(&front, &[], s, "coding"), local, s, "coding");
            (picks.map(|p| p.unwrap().0.key.clone()), took)
        };
        assert_eq!(keys(&store).0, ["fits", "paid", "paid", "paid"], "free only, as paid scores higher");
        assert_eq!(keys(&store).1, [true, false, false, false], "the tier it took");
        let mut fav = Store::default();
        fav.set_favorite(&crate::store::slot("coding", "free"), "hosted");
        assert_eq!(keys(&fav).0[0], "hosted", "your favorite stays");
    }

    #[test]
    fn tiers_pick_the_best_at_their_price() {
        let model = |key: &str, price: f64| Model {
            key: key.into(),
            offers: vec![Offer { input: price, output: price, ..Default::default() }],
            ..Default::default()
        };
        let ms = [model("free", 0.0), model("flash", 1.0), model("sonnet", 3.0), model("opus", 5.4)];
        let front: Vec<(&Model, f64)> = ms.iter().map(|m| (m, 0.0)).collect();
        let cap = |tier| Store::default().tier_cap(tier);
        let key = |front: &[(&Model, f64)], tier| pick(front.iter(), cap(tier)).map(|e| e.0.key.clone());
        let picks = |front: &[(&Model, f64)]| TIERS.map(|t| key(front, t.0).unwrap_or_default());
        assert_eq!(picks(&front), ["free", "flash", "sonnet", "opus"], "the best free, up to $2, up to $5, of all");
        assert_eq!(picks(&front[..2])[1..], ["flash", "flash", "flash"], "the best is cheap: every tier's");
        assert_eq!(picks(&[front[0], front[3]]), ["free", "free", "free", "opus"], "none between: not opus for mid");
        assert_eq!(key(&front[2..], "low"), None, "none at low's price: a tier is a budget");
        let mut mine = Store::default();
        mine.tiers.insert("mid".into(), 6.0);
        mine.tiers.insert("high".into(), 1.0);
        assert_eq!((mine.tier_cap("mid"), mine.tier_cap("high")), (6.0, f64::INFINITY), "high takes no cap");
        let picked = pick(front.iter(), mine.tier_cap("mid")).map(|e| e.0.key.as_str());
        assert_eq!(picked, Some("opus"), "your cap for mid");
        assert_eq!(key(&front[1..], "free"), None, "and none for free: it never costs");
        assert_eq!(key(&[], "low"), None);
    }

    #[test]
    fn a_favorite_takes_the_place_of_a_model_it_ties() {
        let model = |key: &str, coding: f64, price: f64| Model {
            key: key.into(),
            scores: [("FrontierCode".to_string(), coding / 100.0)].into(),
            offers: vec![Offer { input: price, output: price, ..Default::default() }],
            ..Default::default()
        };
        let ms = [model("a", 60.4, 1.0), model("b", 59.8, 1.0), model("weak", 55.0, 1.5), model("top", 90.0, 10.0)];
        fn keys<'a>(ms: &'a [Model], fav: &[&'a Model]) -> (Vec<&'a str>, Vec<&'a str>) {
            let (line, off) = task_frontier(ms.iter(), own(fit::task("coding").unwrap()), fav, &[]);
            (line.iter().map(|(m, _)| m.key.as_str()).collect(), off)
        }
        let line = |fav: &[usize]| keys(&ms, &fav.iter().map(|&i| &ms[i]).collect::<Vec<_>>());
        assert_eq!(line(&[]), (vec!["a", "top"], vec![]));
        assert_eq!(line(&[1]), (vec!["b", "top"], vec![]), "the same price and shown score: recommended");
        assert_eq!(line(&[2]), (vec!["a", "weak", "top"], vec!["weak"]), "beaten: there only as the favorite");
    }

    #[test]
    fn search_words_start_words_of_the_name_or_developer() {
        let matches = |q, f| hits(q, f, false).is_some();
        let (opus, pro, mini, qwen) = (
            ["Claude Opus 4.5", "anthropic"],
            ["Gemini 3.1 Pro", "google"],
            ["GPT-5 mini", "openai"],
            ["Qwen3-235B-A22B", "alibaba"],
        );
        for q in ["opus", "anthropic opus", "opus claude", "OPUS 4.5", "claudeopus45", ""] {
            assert!(matches(q, opus), "{q}");
        }
        assert!(matches("gemini pro", pro) && matches("gpt5", mini) && matches("qwen 3", qwen));
        assert!(matches("235b", qwen) && matches("mini", mini));
        assert!(!matches("mini", pro), "mini is not a word of Gemini");
        assert!(!matches("laude", opus) && !matches("opus sonnet", opus));
        assert_eq!(hits("4.5 anthropic", opus, false), Some([vec![12..15], vec![0..9]]), "the dot sits inside the hit");
        assert_eq!(hits("a22b", qwen, false), Some([vec![11..15], vec![]]));
        assert_eq!(hits("qwen3235", qwen, false), Some([vec![0..9], vec![]]), "across the dash");
        assert_eq!(hits("turbo", ["Kimi — Turbo", ""], false), Some([vec![7..12], vec![]]), "in chars, not bytes");
    }

    #[test]
    fn a_search_word_of_letters_past_ascii_is_found_as_typed() {
        // A note in another language: its words have no letter `norm` keeps.
        let note = ["GPT-5 mini", "openai", "", "日本語のメモ"];
        assert_eq!(hits("メモ mini", note, false), Some([vec![6..10], vec![], vec![], vec![4..6]]));
        assert!(hits("é", note, false).is_none(), "a word no field has matches no model");
        assert!(hits("— mini", note, false).is_some(), "punctuation alone is still left out");
    }

    #[test]
    fn typos_are_one_slip_in_a_word_of_letters() {
        let (opus, son) = (["Claude Opus 4.5", "anthropic"], ["Claude Sonnet 4.5", "anthropic"]);
        let typo = |q, f| hits(q, f, true);
        for q in ["opsu", "anthorpic opus", "claud sonet", "sonnnet", "snonet", "sonbet", "sonen"] {
            assert!(typo(q, son).is_some() || typo(q, opus).is_some(), "{q}");
        }
        assert_eq!(typo("sonet", son), Some([vec![7..13], vec![]]), "the whole word lights up");
        assert_eq!(typo("opsu", opus), Some([vec![7..11], vec![]]));
        assert!(hits("opsu", opus, false).is_none(), "only when asked");
        assert!(typo("4.6", opus).is_none() && typo("op", son).is_none(), "digits and short words stay exact");
        assert!(typo("sonnet", opus).is_none() && typo("osup", opus).is_none(), "one slip, not two");
    }

    #[test]
    fn formats() {
        assert_eq!(money(0.0), "free");
        assert_eq!(
            [0.0, 0.3, 0.5, 2.0, 10.0, 20.0].map(level),
            [0, 1, 1, 2, 4, 5],
            "an edge belongs to the level below"
        );
        assert_eq!(money(0.153), "0.15");
        assert_eq!(money(0.0036), "0.004", "under a cent is not free");
        assert_eq!(money(2.5), "2.5");
        assert_eq!(money(15.0), "15");
        assert_eq!(ctx(0), "-");
        assert_eq!(ctx(448), "448");
        assert_eq!(ctx(128_000), "128k");
        assert_eq!(ctx(1_048_576), "1M");
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
    }

    #[test]
    fn compare_keeps_a_column_with_one_value() {
        let a = Model { eci: Some(150.0), context: 1, ..Default::default() };
        let b = Model { context: 2, ..Default::default() };
        let cols = compare_cols(&[&a, &b], false, &|_| None, &Store::default()).1;
        let eci = cols.iter().find(|c| c.label == "ECI").expect("ECI stays with one value");
        assert_eq!(eci.cells, ["150", "-"], "the model without shows -");
        let price = cols.iter().find(|c| c.label == "Price").expect("Price stays with no value");
        assert_eq!(price.cells, ["-", "-"], "neither has an offer");
        assert_eq!(cols.last().unwrap().label, "Via");
        // A benchmark picked in the ECI column, as the table and the verdict take it, marked `*`.
        let a = Model { scores: [("LMCA".to_string(), 0.6)].into(), ..a };
        let mut store = Store::default();
        store.bench.insert("eci".into(), "LMCA".into());
        let cols = compare_cols(&[&a, &b], false, &|_| None, &store).1;
        let eci = cols.iter().find(|c| c.label == "ECI*").expect("marked as the table's header is");
        assert_eq!(eci.cells, ["60", "-"], "LMCA's score, 0-100");
    }

    #[test]
    fn compare_marks_best() {
        let mk = |n: &str, c: u64, eci: Option<f64>| Model { name: n.into(), context: c, eci, ..Default::default() };
        let (a, b) = (mk("a", 100, Some(150.0)), mk("b", 200, None));
        let rows = compare_rows(&[&a, &b], false, &|_| None, &Store::default());
        let find = |l: &str| rows.iter().find(|r| r.label == l).unwrap();
        // With access to no model, Via is empty; with access to another, it says so, as the table.
        assert_eq!(find("Via").cells, vec!["-", "-"]);
        assert_eq!(compare_rows(&[&a], true, &|_| None, &Store::default()).last().unwrap().cells, vec![OUT_OF_REACH]);
        assert_eq!(via(&a, true, Some("↓ 2.5 GB")), "↓ 2.5 GB", "a download stands for it");
        assert!(detail_lines(&a, &Store::default(), true).contains(&format!("  via:        {OUT_OF_REACH}")));
        let sized = detail_rows(&a, &Store::default(), true, None, Some(2_500_000_000));
        assert_eq!(sized[6].1, "  size:       2.5 GB (GGUF copy on Hugging Face)", "under context, once known");
        assert_eq!(find("Ctx").ext, Some((200.0, 100.0)));
        assert_eq!(find("ECI").ext, None, "a single value is not a comparison");
        assert_eq!(find("ECI").cells, vec!["150", "-"]);
        assert_eq!((find("Ctx").section, find("ECI").section), ("", "scores"));
        let same = compare_rows(&[&a, &a], false, &|_| None, &Store::default());
        assert_eq!(same.iter().find(|r| r.label == "Ctx").unwrap().ext, None, "equal values are not marked");
        let ms = [100_000, 200_400, 200_000, 0].map(|c| mk("m", c, None));
        let rows = compare_rows(&ms.each_ref(), false, &|_| None, &Store::default());
        let context = rows.iter().find(|r| r.label == "Ctx").unwrap();
        let best = Some(200_400.0);
        assert_eq!(context.vals, [Some(100_000.0), best, best, None], "200k twice, and unknown is not the worst");
        // A list price is neither the best nor the worst, as in the table.
        let at = |p: f64| Offer { input: p, output: p, available: true, ..Default::default() };
        let yours = |p: f64| Model { offers: vec![at(p)], ..Default::default() };
        let unpriced = Offer { unpriced: true, ..at(0.0) };
        let listed = Model { offers: vec![unpriced, Offer { available: false, ..at(1.0) }], ..Default::default() };
        let rows = compare_rows(&[&yours(3.0), &yours(5.0), &listed], false, &|_| None, &Store::default());
        let price = rows.iter().find(|r| r.label == "$in").unwrap();
        assert_eq!((price.cells[2].as_str(), price.ext), ("~1.0", Some((3.0, 5.0))));
    }

    #[test]
    fn verdict_picks_a_winner_per_question() {
        let offer = |p: f64| Offer { input: p, output: p, ..Default::default() };
        let mk = |n: &str, coding: Option<f64>, p: f64| Model {
            name: n.into(),
            scores: coding.map(|c| ("FrontierCode".to_string(), c / 100.0)).into_iter().collect(),
            offers: vec![offer(p)],
            ..Default::default()
        };
        let ms = [mk("big", Some(90.0), 10.0), mk("small", Some(60.0), 2.0), mk("new", None, 1.0)];
        let [big, small, new] = &ms;
        let store = Store::default();
        let verdict = |ms: &[&Model]| verdict(ms, &store);
        let v = verdict(&[big, small, new]);
        let s = |r: [&str; 3]| r.map(String::from);
        assert_eq!(v[0], s(["cheaper", "new", "$1.0 vs $2.0"]));
        assert_eq!(v[1], s(["coding", "big", "90 ($10) · small 60 ($2.0)"]), "the best, then a cheaper one");
        assert_eq!(verdict(&[big, new]).len(), 1, "no row for a task fewer than two have a score on");
        assert_eq!(verdict(&[small, small])[0], s(["cheaper", "tie: small, small", "$2.0 each"]));
        let twin = mk("twin", Some(60.0), 2.0);
        assert_eq!(verdict(&[big, small, &twin])[0], s(["cheaper", "tie: small, twin", "$2.0 each, next $10"]));
        let unpriced = Offer { available: true, unpriced: true, ..Default::default() };
        let offers = vec![unpriced, Offer { available: false, ..offer(1.0) }];
        let ms = [ms[0].clone(), ms[1].clone(), Model { offers, ..mk("est", Some(95.0), 0.0) }];
        let v = verdict(&[&ms[0], &ms[1], &ms[2]]);
        assert_eq!(v[0], s(["cheaper", "small", "$2.0 vs $10"]), "a list price is not one you'd pay");
        let v = verdict(&[&ms[1], &ms[2]]);
        assert_eq!(v[0], s(["cheaper", "-", "only a list price (~)"]), "a pair with one says why it has no winner");
        assert_eq!(v[1][1], "est", "coding does not hang on the price");
        let none = Model { offers: vec![], ..mk("none", None, 0.0) };
        let v = verdict(&[&ms[2], &none]);
        assert_eq!(v[0][2].as_str(), "not enough data", "one price at all");
    }

    #[test]
    fn vision_shows_only_when_it_differs_from_overall() {
        let mk = |eci: f64, vision| Model { eci: Some(eci), vision, ..Default::default() };
        let has = |ms: &[&Model]| {
            let col = compare_rows(ms, false, &|_| None, &Store::default()).iter().any(|r| r.label == "Vision");
            (col, verdict(ms, &Store::default()).iter().any(|r| r[0] == "vision"))
        };
        let (a, b, blind) = (mk(150.0, true), mk(140.0, true), mk(145.0, false));
        assert_eq!(has(&[&a, &b]), (false, false), "both take images: vision is overall");
        assert_eq!(has(&[&a, &b, &blind]), (true, true), "one does not, so vision leaves it out");
    }

    #[test]
    fn a_task_verdict_leaves_out_a_dearer_model_no_better() {
        let offer = |p: f64| Offer { input: p, output: p, ..Default::default() };
        let mk = |n: &str, coding: f64, p: f64| Model {
            key: n.into(),
            name: n.into(),
            scores: [("FrontierCode".to_string(), coding / 100.0)].into(),
            offers: vec![offer(p)],
            ..Default::default()
        };
        let (big, mid, dear, cheap) =
            (mk("big", 90.0, 10.0), mk("mid", 70.0, 5.0), mk("dear", 70.0, 20.0), mk("cheap", 70.2, 1.0));
        let mut store = Store::default();
        let coding = |ms: &[&Model], store: &Store| verdict(ms, store).into_iter().find(|r| r[0] == "coding").unwrap();
        assert_eq!(coding(&[&dear, &mid, &big], &store)[2], "90 ($10) · mid 70 ($5.0)", "dear is no better than mid");
        assert_eq!(
            coding(&[&mid, &cheap], &store),
            ["coding", "cheap", "70 ($1.0) vs 70"].map(String::from),
            "as shown, a tie goes to the cheaper"
        );
        // Yours unpriced, so the price shown is a list one, ~$1.0.
        let unpriced = Offer { available: true, unpriced: true, ..Default::default() };
        let offers = vec![unpriced, Offer { available: false, ..offer(1.0) }];
        let listed = Model { offers, ..mk("listed", 60.0, 0.0) };
        assert_eq!(coding(&[&big, &listed], &store)[2], "90 ($10) vs 60", "a list price is not cheaper");
        store.toggle_favorite("coding:high", "mid");
        assert_eq!(coding(&[&big, &mid], &store)[2], "90 ($10) · ★ mid 70 ($5.0)", "your favorite has a ★");
    }

    #[test]
    fn a_half_point_compares_as_it_reads() {
        let mk = |n: &str, coding: f64, p: f64| Model {
            key: n.into(),
            name: n.into(),
            scores: [("FrontierCode".to_string(), coding / 100.0)].into(),
            offers: vec![Offer { input: p, output: p, ..Default::default() }],
            ..Default::default()
        };
        // 46.5 reads 46, as `{:.0}` rounds a half to even, so it is no better than 46.4.
        let (dear, cheap) = (mk("dear", 46.5, 1.8), mk("cheap", 46.4, 1.0));
        let (line, _) = task_frontier([&dear, &cheap].into_iter(), own(fit::task("coding").unwrap()), &[], &[]);
        assert_eq!(line.iter().map(|(m, _)| m.key.as_str()).collect::<Vec<_>>(), ["cheap"], "the cheaper of a tie");
        let coding = verdict(&[&dear, &cheap], &Store::default()).into_iter().find(|r| r[0] == "coding").unwrap();
        assert_eq!(coding, ["coding", "cheap", "46 ($1.0) vs 46"].map(String::from), "the score the row shows");
    }

    /// Arena's agent score shows signed and to a tenth, as the table's Agentic column, and ranks
    /// so: a tenth apart is no tie. Epoch's benchmarks picked in the column are whole, as elsewhere.
    #[test]
    fn agentic_shows_and_ranks_to_a_tenth() {
        let agentic = fit::task("agentic").unwrap();
        assert_eq!(line_shown(own(agentic), 1.44), "+1.4");
        assert_eq!(line_shown(own(agentic), -0.04), "0.0", "not -0.0, nor -0");
        assert_eq!(line_shown(by(agentic, "Steerability"), -1.24), "-1.2", "one of Arena's signals, as its score");
        assert_eq!(line_shown(by(agentic, "APEX-Agents"), 41.6), "42", "Epoch's benchmark in the column, whole");
        assert_eq!(line_shown(own(fit::task("coding").unwrap()), 46.5), "46");
        assert_eq!((line_rounded(own(agentic), 1.44), line_rounded(by(agentic, "APEX-Agents"), 41.6)), (1.4, 42.0));
        let mk = |n: &str, arena: f64, p: f64| Model {
            key: n.into(),
            name: n.into(),
            arena: Some(arena),
            tool_call: true,
            offers: vec![Offer { input: p, output: p, ..Default::default() }],
            ..Default::default()
        };
        let (dear, cheap) = (mk("dear", 1.4, 1.8), mk("cheap", 1.0, 0.0));
        let (line, _) = task_frontier([&dear, &cheap].into_iter(), own(agentic), &[], &[]);
        assert_eq!(line.iter().map(|(m, _)| m.key.as_str()).collect::<Vec<_>>(), ["cheap", "dear"], "no tie");
        let row = verdict(&[&dear, &cheap], &Store::default()).into_iter().find(|r| r[0] == "agentic").unwrap();
        assert_eq!(row, ["agentic", "dear", "+1.4 ($1.8) · cheap +1.0 (free)"].map(String::from));
        let rows = compare_rows(&[&dear, &cheap], false, &|_| None, &Store::default());
        assert_eq!(rows.iter().find(|r| r.label == "Agentic").unwrap().cells, ["+1.4", "+1.0"]);
    }

    #[test]
    fn a_task_verdict_and_column_go_by_the_benchmark_picked_in_it() {
        let offer = |p: f64| Offer { input: p, output: p, ..Default::default() };
        let mk = |n: &str, agentic: f64, rli: f64, p: f64| Model {
            key: n.into(),
            name: n.into(),
            tool_call: true,
            arena: Some(agentic),
            scores: [("Remote Labor Index".to_string(), rli)].into(),
            offers: vec![offer(p)],
            ..Default::default()
        };
        let (opus, argon) = (mk("opus", 60.0, 0.1, 5.0), mk("argon", 57.0, 0.5, 2.7));
        let mut store = Store::default();
        store.bench.insert("agentic".into(), "Remote Labor Index".into());
        let agentic = verdict(&[&opus, &argon], &store).into_iter().find(|r| r[0] == "agentic").unwrap();
        // As the line ranks it, and recommend, pick and --task: opus scores 60 on the task, argon 57.
        assert_eq!(agentic, ["agentic", "argon", "50 ($2.7) vs 10"].map(String::from));
        let rows = compare_rows(&[&opus, &argon], false, &|_| None, &store);
        let col = rows.iter().find(|r| r.label.starts_with("Agentic")).unwrap();
        assert_eq!((col.label.as_str(), col.cells.as_slice()), ("Agentic*", &["10", "50"].map(String::from)[..]));
    }

    #[test]
    fn a_tier_picks_the_best_of_its_price_on_the_line() {
        let model = |key: &str, score: f64, price: f64| Model {
            key: key.into(),
            scores: [("FrontierCode".to_string(), score / 100.0)].into(),
            offers: vec![Offer { input: price, output: price, ..Default::default() }],
            ..Default::default()
        };
        fn keys<'a>(ms: &'a [Model], fav: &[&'a Model], task: &str) -> (Vec<&'a str>, Vec<&'a str>) {
            let (line, off) = task_frontier(ms.iter(), own(fit::task(task).unwrap()), fav, &[]);
            (line.iter().map(|(m, _)| m.key.as_str()).collect(), off)
        }
        let pick = |ms: &[Model], tier| {
            let (line, off) = task_frontier(ms.iter(), own(fit::task("coding").unwrap()), &[], &[]);
            tier_pick(&line, &off, &Store::default(), "coding", tier).unwrap().0.key.clone()
        };
        // a and b share the ≤$2 level, c is beaten: b is the level's best, and low's and mid's.
        let ms = [model("a", 162.0, 0.6), model("c", 160.0, 0.8), model("b", 164.0, 1.9), model("top", 165.0, 10.0)];
        assert_eq!(keys(&ms, &[], "coding"), (vec!["b", "top"], vec![]), "a is cheaper, and not the best at its price");
        assert_eq!((pick(&ms, "low"), pick(&ms, "mid"), pick(&ms, "high")), ("b".into(), "b".into(), "top".into()));
        let ms = [ms[0].clone(), ms[2].clone(), model("mini", 163.0, 1.0), ms[3].clone()];
        assert_eq!(keys(&ms, &[], "coding").0, ["b", "top"], "b is its level's best");
        assert_eq!(keys(&ms, &[&ms[2]], "coding"), (vec!["mini", "b", "top"], vec![]), "a favorite of the frontier");
        let mut ms = ms;
        ms[0].offers = vec![Offer { local: true, available: true, ..Default::default() }];
        assert_eq!(keys(&ms, &[], "coding").0, ["b", "top"], "one only your machine runs is not picked");
        assert_eq!(keys(&ms, &[&ms[0]], "coding"), (vec!["a", "b", "top"], vec!["a"]), "but as a favorite");
        // A cap of yours inside a level splits it: low at $3 keeps the best up to $3.
        let ms = [model("a", 162.0, 1.5), model("b", 164.0, 2.5), model("c", 166.0, 4.5)];
        let mut store = Store::default();
        store.tiers.insert("low".into(), 3.0);
        let (line, off) = line(ms.iter(), ms.iter(), &store, "coding");
        assert_eq!(tier_pick(&line, &off, &store, "coding", "low").unwrap().0.key, "b", "not a, the best up to $2");
        // None at low's price: low has none, as free has none with no free model.
        let dear = [model("a", 157.0, 16.0), model("top", 165.0, 75.0)];
        let (line, off) = task_frontier(dear.iter(), own(fit::task("coding").unwrap()), &[], &[]);
        assert!(tier_pick(&line, &off, &Store::default(), "coding", "low").is_none());
        assert_eq!(pick(&dear, "high"), "top");
    }

    #[test]
    fn a_favorite_over_its_tiers_cap_is_off_the_line() {
        let offers = vec![Offer { input: 10.0, output: 10.0, ..Default::default() }];
        let m = Model { key: "dear".into(), offers, ..Default::default() };
        let mut store = Store::default();
        store.set_favorite("debugging:low", "dear");
        let of = |store: &Store| line(std::iter::empty(), [&m].into_iter(), store, "debugging");
        assert!(of(&store).0.is_empty(), "low's, a cap lowered after it");
        store.set_favorite("debugging:high", "dear");
        assert_eq!((of(&store).0.len(), of(&store).1), (1, vec!["dear"]), "high's, only as a favorite");
    }

    /// A task of your own with a benchmark has a built-in task's line: a frontier by that score,
    /// its favorites ahead and one with no score on it only as a favorite.
    #[test]
    fn a_task_of_your_own_is_ranked_by_its_benchmark() {
        let scored = |key: &str, s: Option<f64>, price: f64| {
            let offers = vec![Offer { input: price, output: price, ..Default::default() }];
            let scores = s.map(|s| ("FrontierMath T4".to_string(), s)).into_iter().collect();
            Model { key: key.into(), name: key.into(), offers, scores, ..Default::default() }
        };
        let ms = [
            scored("a", Some(0.3), 1.0),
            scored("b", Some(0.5), 3.0),
            scored("c", Some(0.4), 8.0),
            scored("d", None, 2.0),
        ];
        let mut store = Store::default();
        store.set_task_bench("math", Some("FrontierMath T4"));
        store.set_favorite("math:high", "d");
        let (front, off) = line(ms.iter(), ms.iter(), &store, "math");
        let keys: Vec<&str> = front.iter().map(|(m, _)| m.key.as_str()).collect();
        assert_eq!((keys, &off), (vec!["a", "d", "b"], &vec!["d"]), "c is dearer and worse, d only as a favorite");
        assert_eq!(front[2].1, 50.0, "in percent");
        assert_eq!(tier_pick(&front, &off, &store, "math", "mid").unwrap().0.key, "b", "the best on merit up to $5");
        assert_eq!(tier_pick(&front, &off, &store, "math", "high").unwrap().0.key, "d", "your favorite first");
        store.set_task_bench("math", None);
        let (front, off) = line(ms.iter(), ms.iter(), &store, "math");
        assert_eq!((front.len(), off), (1, vec!["d"]), "back to your models alone");
        store.set_task_bench("math", Some("no such benchmark"));
        assert_eq!(store.task_bench("math"), None, "one the columns do not list ranks nothing");
    }
}
