//! The TUI's keys: what `?` lists, and which of them can be moved to another key.

use std::collections::BTreeMap;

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
pub fn action(d: char) -> &'static str {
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
