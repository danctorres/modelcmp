# modelcmp keys

Every key and mouse action in the TUI. The tables say what each key does, and the sections under
them give the details. Press `?` in the TUI for the short list. The [README](README.md) covers
install and the basics, and [REFERENCE.md](REFERENCE.md) covers the columns, commands and JSON.

Movement follows vim. The arrow keys, `PgUp`/`PgDn` and the mouse work as well. To change a key,
press `enter` on it in `?`.

- [General](#general)
- [Move](#move)
- [Filter and sort](#filter-and-sort)
- [Selected ✓, favorite ★, excluded ✗](#selected--favorite--excluded-)
- [Model under the cursor](#model-under-the-cursor)
- [Panels](#panels)
- [Input](#input)
- [Mouse](#mouse)

## General

| Key | Action |
|-----|--------|
| `?` | [help](#help-and-changing-keys): every key and what it does. `enter` on a key changes it |
| `esc` | go [back](#back) one step |
| `K` | list [all keys](#all-keys) of the status bar, to see and press them on a narrow screen |
| `qq` `^c` | [quit](#quit). The first `q` asks, `^c` does not |
| `r` | [refresh](#refresh-and-issues) the data now |
| `!` | list the [issues](#refresh-and-issues) of the last refresh |
| `z` | silence the [issues](#refresh-and-issues) that `!` lists, or bring them back |
| `UU` | [upgrade](#upgrade-and-version) modelcmp when a newer version is out. The first `U` asks |
| `O` | open modelcmp's GitHub page in the browser |

### Help and changing keys

`?` opens a list with a cursor on one key. `/` finds a key, and `n` `N` go to the next / previous
match.

To change a key:

1. Press `enter` on a key of one letter or sign. The hint `enter change key` shows on the rows whose
   key can change.
2. Press the new key, or `esc` to cancel.

- If another action had the new key, that action takes the old one, as in a game's settings menu.
- If the new key was free, the old key does nothing from then on.
- A key takes everything it does with it, in the lists too. For example, moving `T` also moves
  editing a task in `f`'s grid.
- `space`, `enter`, `esc`, `tab`, the arrows and the digits can't be changed, and they are grey.
- `Z` puts every key back to its default, from any row. A second `Z` confirms it. The hint
  `Z reset keys` is always in the panel's status bar.

The tabs, the hints and `?` show the keys you set. `?` also shows the default after each key you
changed.

Keys are saved in `user.json`. If you edit that file by hand and give two actions one key, or give a
key to no action, modelcmp ignores only that entry and says so at start.

### Back

Each press of `esc` goes back one step, in this order:

1. It closes an overlay.
2. It drops the highlight.
3. It clears the `/` search.
4. It leaves `S`, `F` or `E`.
5. It goes from a task picked in recommend back to recommend.

### All keys

`K` lists every key of the status bar, one per line, so you can see and press them all on a narrow
terminal or a phone. The list scrolls on a short screen.

- `enter`, `space` or a click presses a key where you opened `K`.
- `/` searches the keys, as in every list.
- A hint that names several keys, such as `↓ ↑ G extend`, tells you to press one of them.
- `esc` or `K` closes the list.

`K` works in the table, a panel or an open list, while nothing is being typed or asked.

When the status bar is too narrow for every hint, hints drop from the left in the order of the list,
`q quit` first. `? help` and `K all keys` stay on the right and are the last to go. `o open` and
`y copy name` are only in the list. Where they apply, the status bar ends with `K all keys`, however
wide it is.

### Quit

Two clicks on `q quit` in the status bar quit too. `qq` also works from an open list, unless you are
typing in it. Any key other than `q` after the first `q` goes back to the list.

### Refresh and issues

After `r`, the status bar says `data refreshed`. If you gained or lost access to models, it names
them instead: `mine: 1 new, 1 gone (+GPT-5.5, −Gemini 3 Pro)`.

`!` lists what the last refresh warned about, one issue per line, such as a harness that is
installed but not logged in. While there are issues, the bottom right of the table says
`⚠ ! issues`. A click on the `⚠` opens the list too. `!` or `esc` closes it.

`z` silences the issues listed. The table's `⚠` goes, the commands stop printing the issues as
warnings, and `!` shows them in grey with the key under them. An issue with another text still
shows. `z` again brings them all back.

### Upgrade and version

`UU` closes the TUI, upgrades modelcmp, updates the skill when it is installed, and starts the new
version. The upgrade depends on how you installed modelcmp:

- Homebrew: `brew upgrade`.
- Cargo: `cargo install` of the new release.
- A binary installed by hand: `UU` opens the release's page instead.

The version is right of the tabs and ends in `↗`. A click on it opens the GitHub page, as `O` does.
When the tabs leave it no room, it is not shown, and `K`'s list has `O github` to click.

When a newer version is out, the frame's bottom border says so first, even when the version itself
has no room. A click there upgrades, as `U` does.

## Move

| Key | Action |
|-----|--------|
| `j` `k` | move the [cursor](#cursor) down / up |
| `h` `l` | move to the [column](#columns) on the left / right |
| `0` `_` | go to the first column |
| `$` | go to the last column |
| `w` `b` | go to the next / previous [group of columns](#columns) |
| `gg` `G` | go to the top / bottom |
| `3gg` | go to row 3. Any number works, in dropdowns and lists too |
| `(` `)` `^u` `^d` | move half a page up / down, stopping at the first / last row |
| `PgUp` `PgDn` | move a page up / down, stopping at the first / last row |
| `Home` `End` | go to the top / bottom |
| `]` `[` | go to the next / previous [selected model](#next-and-previous-model) |
| `}` `{` | go to the next / previous [model you have access to](#next-and-previous-model) |
| `v` | [highlight](#highlight) a range of rows |

The arrow keys work as `h` `j` `k` `l`.

### Cursor

The cursor is a faint grey fill across the row. The row keeps its colours on it, and its number is
in the text's colour, where the other numbers are grey. On a name inside a panel, the cursor has a
bar at each end, `▌` `▐`. It looks the same in dropdowns and lists, on a model's row in compare, and
on a task's name or tier in recommend.

A count repeats the move: `3j` moves three rows. From the last row, `j` goes back to the first.

### Columns

Model stays in view while the columns right of it scroll, and Dev is the first to go. A count
repeats the move, as in `3l`, and stops at the last column. From there, `l` goes back to the first.

`w` and `b` move between these groups of columns:

- names and release date
- prices and context
- scores
- speed, which is what a run measured
- Via and Notes

In compare, `h` `l` move along the columns too, and `0` `_` `$` go to the first / last one.

In recommend, `h` `l` move along the line: a tier's cap (`low` and `mid` have one), its model and
its harness, or a task's name and what a task of your own is about. `0` `_` go to a task's name or a
tier's cap, and `$` goes to a tier's harness. The cursor keeps its column as `j` `k` move. On a line
without that column, it is on the nearest cell.

### Scroll bars

A scroll bar on the bottom border shows where the view is in the columns. One on the right border
shows where it is in the rows. Compare, overlays and dropdowns have the same bars.

- The bar has an arrow at each end, `◀` `▶` or `▲` `▼`. An arrow is grey when there is nothing more
  that way.
- The thumb between the arrows is a heavy line on the border that moves by whole cells.
- A block on the thumb marks the cursor's row or column. It moves along the thumb with the cursor,
  and the thumb moves on once the block is at its end.

### Next and previous model

`]` `[` move between selected models, and `}` `{` between the models you have access to. The second
pair skips the greyed `not available` rows that `a` shows. Both pairs wrap from the last model to
the first, and a count repeats the move, as in `2]`.

In `f`'s grid and the dropdowns, `]` `[` go to the next / previous ticked entry.

### Highlight

Press `v`, then move to extend the range. `space`, `e` or `C` then act on all of it. `C` compares
only the range, and its models become the selected ones, in place of the models selected before. `v`
again or `esc` cancels.

## Filter and sort

| Key | Action |
|-----|--------|
| `s` | [sort](#sort) by the column, and again to reverse |
| `/` | [search](#search) by name, developer, Via or note |
| `n` `N` | go to the next / previous [match](#search-in-a-panel-or-a-list) in a panel or a list |
| `>` `<` | set a [minimum / maximum](#bounds) for the column |
| `d` | open the column's [dropdown](#dropdowns), on a header marked `▾` |
| `B` | [find a benchmark](#find-a-benchmark) without knowing its task |
| `a` | the `all` [tab](#tabs): every model |
| `m` | the `mine` [tab](#tabs): the models you have access to |
| `tab` `shift+tab` | next / previous [tab](#tabs) |
| `\|` | pick the [columns to show](#columns-to-show) |
| `%` | [Price with no input cached](#price-with-no-input-cached), and again to go back |
| `c` | [clear the filters](#clear-the-filters) |

### Sort

In compare, `s` sorts the models by the column.

On Via, it sorts by the harnesses, then by download size. When `↓ downloadable` is the only entry
picked in Via's dropdown (`d`), it sorts by size alone, and the top border says `by Via size`.
modelcmp asks Hugging Face for the sizes it does not know yet, a screenful at a time.

### Search

Words can come in any order (`anthropic opus`). When nothing matches, a typo is forgiven (`opsu`).

- `enter` keeps what you typed.
- `/` again starts a new search.
- `esc` while typing goes back to the search before it. In a panel or a list, the cursor also goes
  back to where it was.
- `esc` after `enter` clears the search.

In the table, a search leaves only the matching rows. You type it on the line under the tabs, after
the tab that is on, and it stays there with the other filters. When that line has no room for it,
you type it in the status bar.

Matches are underlined in yellow everywhere. On a selected row's solid fill, they get a yellow
background instead.

### Search in a panel or a list

In a panel (compare, the help, a model's details or recommend), every line stays. The cursor goes to
the first match, and `n` `N` go to the next / previous one, wrapping at either end as in vim. `↓`
`↑` do the same while you type. In a panel, the status bar says which line you are on of how many.
In recommend, it says which match.

- Compare matches its rows by their labels.
- Recommend matches task names and the models in its tiers.
- A list, such as the theme panel, matches its entries. `f`'s grid matches a task by its name. After
  the search, `space` or `enter` picks the entry under the cursor, or does nothing when nothing
  matches.

You type the search of a panel or a list on the top line of its box, after the title, and it stays
there while it is on. A dropdown names it in the status bar. When the top line has no room, the
search is in the status bar.

### Bounds

For example, `>` `60` `enter` on Coding hides the models that score under 60. You type the bound on
the line under the tabs, as `Coding≥60`, and it stays there with the other filters. When that line
has no room for it, you type it in the status bar.

| Column | What a bound takes |
|---|---|
| Ctx | thousands of tokens: `>` `200` is 200k |
| Released | a date: `>` `2026-06` is June 2026 on, and `<` `2026-06` is up to the end of June |
| Via | the size of the model's download in GB: `<` `8` is 8 GB at most |
| Price | a maximum replaces the level picked in its dropdown |
| a task column showing another benchmark | that benchmark's score, in the commands too |

- Models outside a bound are hidden, and `E` shows them.
- A bound is kept across restarts until `c` or `XX`. `recommend`, `pick` and `--task` skip the
  hidden models too, unless `--min` or `--max` on the same column replaces the bound.
- A bound on Via hides the models of unknown size and asks Hugging Face for every size not known
  yet. Typing it again asks again for the sizes that did not arrive. It lasts only until the TUI
  closes.
- A bound on a column hidden with `|` hides nothing until the column is back.

In recommend, `<` on a `low` or `mid` tier writes that tier's [price cap](#price-caps). The status
bar shows `< price cap` on those tiers.

### Dropdowns

`d` opens the dropdown of a header marked `▾`: Dev, Price, the task scores and Via. For the
dropdowns of recommend, see [Change a tier's model or harness](#change-a-tiers-model-or-harness) and
[Rank a task by a benchmark](#rank-a-task-by-a-benchmark).

In every dropdown:

- `space` or `enter` toggles an entry. Several entries can be on, as `space` selects several models.
- A picked entry has a `✓`. An entry not picked has a grey `✓`, as a model not selected does.
- `/` searches the entries.
- `esc` or `d` closes the dropdown. It stays open until then.

A header's `▾` is yellow while an entry of its dropdown is picked or left out.

#### Pick or leave out entries

On Dev, Price and Via you can pick entries or leave them out. Both hide models:

- **Pick** an entry with `space` or `enter`, which hides the models of the entries not picked. A
  pick is kept until `c`, `XX` or a pick of `all`.
- **Leave out** an entry with `e` or a click on the `✗` after it, which turns the `✗` red. Doing it
  again takes the entry back. What you leave out is kept across restarts until `c`, `XX` or `e` on
  it again. Picking `all` keeps it left out.

What leaving out hides depends on the column:

| Left out | Hidden models |
|---|---|
| a developer or a country | its models |
| a price level | the models at or under it |
| a harness | the models that only left-out harnesses have. On `all` and `✓ selected`, only those that `x` cannot download |
| `↓ downloadable` | every model `x` can download, whoever else has it. The models you cannot download stay |

Recommendations (`R`, `recommend`, `pick` and `--task`) skip the hidden models too, and `E` shows
them. On the command line, `--dev`, `--via` and `--max price` replace the picks.

On Dev and Via, `v` highlights a range of entries, as in the table. Move to extend it, then press
`space` or `enter` to pick them all, or `e` to leave them all out. When they are all left out
already, `e` takes them all back. `v` again or `esc` cancels.

#### Dev

Countries come first, such as `China` or `USA`, when Epoch AI knows where the developers are from. A
country shows every model of a developer from there.

#### Price

Only one level applies at a time. Each entry picks its level or drops it.

#### ECI, Coding and Agentic

An entry shows another benchmark in the column, such as `CursorBench`. ECI lists the benchmarks of
no built-in task, such as `CritPt v2`. Each entry names its source, as in `APEX-Agents · Epoch AI`,
and the list says how many models each benchmark scored.

The column then shows that benchmark's score, 0-100, and is blank for a model not tested on it.
`ALE-Bench` shows a rating instead, up to about 3500. `s` sorts by the score, and `>` `<` bound it. The header keeps its name, marked `*`, and its `▾` is
yellow. The top border names the benchmark while the cursor is on the column.

The picked benchmark also ranks the task in recommend, which shows its scores and says `ranked by`
it on the task's line. The same goes for `recommend`, `pick`, `--task`, `compare` and the compare
panel (`C`), which marks the column `*`.

The first entry is the column's own score: `ECI`, `FrontierCode` or Arena's `Agent`. To go back to
it, pick it, pick the picked entry again, or press `c`. The pick is kept across restarts until then.

Arena's entries are listed with their task:

- ECI has its `Chat` rating and Coding its `WebDev` rating, both from people's votes. The column
  shows the rating.
- Agentic starts with the signals its agent score is made of: `Task outcome`, `Tool hallucination`,
  `Steerability`, `Bash reliability` and `Praise`. The column shows the net improvement on the
  signal, in percent.

#### Via

The harnesses come first, then `ollama` and `llama-cli` for the models your machine runs, then
`↓ downloadable`. That last entry is the models ollama or llama.cpp can download from their Hugging
Face repo (`x`, `download and run`). Most of them are only in `all`.

The models on your machine and the downloads can take recommend's tiers, as free models. To keep
them off the tiers:

- Leave out `ollama` or `llama-cli` for the models on your machine.
- Leave out `↓ downloadable` for the downloads on `all` and `✓ selected`.

### Find a benchmark

`B` lists every benchmark of ECI, Coding and Agentic. Each has its source and its column, as in
`Remote Labor Index · Epoch AI · Agentic`, and the number of models it scored. The ones the columns
show have a `✓`. The list opens on the benchmark that the column under the cursor shows.

- `/` searches the list, and `]` `[` go to the next / previous ticked benchmark.
- `space` or `enter` picks the benchmark in its column, as that column's dropdown does. It also
  moves the cursor there and closes the list. Picking the one a column already shows puts the task's
  score back.
- `esc` or `B` closes the list without a pick.

A column hidden with `|` is not listed. While a task is in use, the list does not open.

### Tabs

The line above the table has the tabs, each after its key:
`m mine   a all   S ✓ selected   F ★ favorites   E ✗ excluded   R recommend   C compare   t theme`.

| Tab | What it shows |
|---|---|
| `mine` | the models you have access to, plus the selected ones you don't, which its `+2` counts |
| `all` | every model. The ones you have no access to are grey, with `not available` under Via |
| `✓ selected`, `★ favorites`, `✗ excluded` | only those models, one tab at a time (`S` `F` `E`) |
| `recommend`, `compare` | their [panels](#panels) |
| `theme` | the [theme list](#themes) |

If you have access to no model, `mine` shows every model and a line above the first says so.

**Moving between tabs.** `tab`, a tab's key or a click on a tab leaves a panel or a model's details
for that tab. `m` and `a` also leave `S`, `F` and `E`. In recommend, `mine`, `all` and `✓ selected`
instead pick its `from` line and the panel stays open, and `tab` and `shift+tab` step past them.
Over the help and the issues, only the panels' keys work. The help is no tab, and `? help` is always
in the status bar.

**How tabs look.** The tab that is on is bold, in a frame of its own that opens into the table's
frame, like a browser tab. A panel's tab sits closed on top of the frame, as the panel is a box of
its own. A thin line separates two tabs that are off. A tab with nothing to show is grey and
skipped, and so is compare with fewer than 2 models selected. In a narrow terminal, a tab that is
cut off shows as a hint in the status bar instead, in a panel too.

**Filters under the tabs.** The search, bounds, dropdowns and a task still narrow the tab shown. The
line under the tab names them, as in `/opus ×  Coding≥50 ×`, so you can see that they still apply
when you switch from `mine` to `all`.

- A click on a filter's `×` drops that filter alone, and `c` clears them all.
- When you picked or left out several entries in a dropdown, as in `Via≠omp × pi ×`, each entry has
  its own `×`. It takes back that entry alone, as `space` or `e` on it in the dropdown does.
- Filters that do not fit go on a line of their own under it, above the table's header. On a screen
  too short for that line, they go in the status bar.
- They stay there under the theme list.
- Recommend names them on its `from` line, after `mine`, `all` and `✓ selected`. It leaves out the
  task, which does not narrow its tiers.
- Compare, a model's details, `?` and `!` show the same whatever the filters, so they do not name
  them.

### Columns to show

`|` lists every column right of Model, with what it means and a `✓` while it shows. `space` or
`enter` toggles one, `/` searches, and `]` `[` go to the next / previous ticked one. The list stays
open until `esc` or `|`. The choice is saved in `user.json`. The command line prints every column,
whatever you pick here.

### Price with no input cached

`%` shows Price as for a one-off prompt, with no input cached. Press it again to go back to the
cached share the TUI started with, which is an agent's 90% or what `--cache` says. For any other
share, start the TUI with `modelcmp --cache 50`.

The cheapest provider and recommend follow the share. The top border on Price says which one is in
use. The hint shows on the price columns, and anywhere while no input is cached.

### Clear the filters

`c` clears the filters, bounds, task, `S`, `F`, `E` and the entries picked and left out in the
dropdowns. The selected models and the ones excluded with `e` stay. `c` also works in an open
dropdown, which stays open.

## Selected ✓, favorite ★, excluded ✗

- A **selected** model (`✓`) is on your shortlist until you deselect it, across restarts too.
- A **favorite** (`★`) is your pick for a tier of a task. Recommend shows it on that task's line as
  long as you have it and have not excluded it.
- An **excluded** model (`✗`) is one you have but cannot use, so recommendations skip it.

| Key | Action |
|-----|--------|
| `space` | [select](#select) or deselect the model |
| `f` | [favorite](#favorite) the model for tiers of tasks |
| `T` | [edit a task](#edit-a-task) you added |
| `e` | [exclude](#exclude) the model, or take it back |
| `V` | highlight the selected models that are shown, as `v` highlights a range |
| `u` | deselect every model |
| `DD` | [unfavorite every model](#clear-favorites-and-exclusions). The first `D` asks |
| `XX` | [unexclude every model](#clear-favorites-and-exclusions) and show the ones the filters hide. The first `X` asks |
| `S` | show [selected models only](#show-only-selected-favorite-or-excluded-models) |
| `F` | show [favorites only](#show-only-selected-favorite-or-excluded-models) |
| `E` | show [excluded and hidden models only](#show-only-selected-favorite-or-excluded-models) |

### Select

When you select a model, its grey `✓` turns light blue, its name turns bold, and its row gets a
faint light-blue fill on which it keeps its colours. A click on the `✓` toggles it.

After `V`, `e` excludes all the highlighted models, or unexcludes them when all are excluded. `esc`
cancels. The status bar hints `V` and `u` while a model is selected.

With the `terminal` theme, the fill is mixed from the terminal's background, which modelcmp asks the
terminal for at start. Some terminals don't report it, or don't say that they draw 24-bit colour. A
terminal says so in one of these ways:

- `COLORTERM` is `truecolor` or `24bit`. `ssh` drops `COLORTERM`, so set it on the remote.
- `TERM` names kitty, alacritty, ghostty, foot, wezterm or a `-direct` terminal.
- It runs under WSL.

On a terminal that fails either one, the fill is solid with the row in black, and the cursor is a reverse-video
bar without the row's colours. Grey would not show there, so a model not selected has a `☐` and one
not excluded a `·`.

### Favorite

Every row has a `☆`, which is a filled bold `★` for a favorite. With a task picked, the `★` marks
that task's favorite, in the colour of the task's name in recommend. With no task picked, a gold `★`
marks a favorite of any task. The status bar names the tasks the model under the cursor is the
favorite for.

A tier has one favorite, and `--tier` picks it even when it is off the price frontier. Recommend
shows such a favorite in its usual colour, marked `not recommended` under the grid.

`f`, or a click on the `☆`, opens a grid with a row per task and a box per tier, `free` `low` `mid`
`high`. For example, `coding:low` is the `low` box of coding. The grid stays open until `f` again or
`esc`.

| Box | Meaning |
|---|---|
| `✓` | this model is the favorite |
| `●` | another model is the favorite |
| `☐` | the tier has no favorite |
| `×` | the model costs more than the tier's cap, so the tier can't take it |
| bold `×` | the model is still the favorite, but the cap was lowered after it. `space` clears it |

Each row ends with what the task is about. The line under the grid says what the box under the
cursor holds.

**Move in the grid.** `j` `k` move between tasks and `h` `l` along a row's boxes. A count repeats
the move, and the ends wrap. `0` `$` go to the first and last box of the row. `h` `l` skip the `×`
boxes except a bold one. When `j` `k` reach a `×` box, the cursor goes to the nearest open box
before it, else after it. `]` `[` go to the next / previous task with a tick, wrapping from the last
to the first, and a count repeats.

**Tick a box.** `space`, `enter` or a click ticks the box. A click on a `×` box says why it can't
take the model, and a click on a task's name goes to its row. A tick that makes the model a favorite
opens `H`'s list for it, as a tier's dropdown in recommend does. A pick or `esc` there goes back to
the grid.

**Set its harness.** `H` lists the model's harnesses, as on a row. A pick or `esc` goes back to the
box, and the line under the grid shows the harness, as in `via claude`.

**Where the grid starts.** It depends on where you press `f`:

- With a task picked, it starts on that task, on the box the model has there, else on the first box
  that can take it.
- With no task picked, it starts on the first box the model has.
- In recommend, it starts on the box of the cursor's task and tier, so `f` `enter` is for that tier
  alone. When the model costs more than that tier, the grid says why and starts on the next box that
  can take it. That happens with a download that took the tier on `all` or `✓ selected`.

**Several models.** On a selected row, `f` is for that row alone. With several models highlighted,
`f` says that it takes only one. A click on a `☆` is always for its own row.

#### Tasks of your own

Your own tasks follow the built-in ones, with the same tier boxes (`tool-dispatch:low`). The `★` and
name of each get a colour that no built-in task has, picked by its name.

To add one, use the last entry, `+ new task`. You type its name and what it is about on the entry,
as with `T`, while the grid stays open.

- `Tool Dispatch` is saved as `tool-dispatch`.
- What the task is about can stay empty here.
- The new task gets the model on `high`, which takes any price.
- If a task already has the name and you wrote nothing about it, the cursor goes to that task's row
  and nothing is ticked.

A task of your own is gone once nothing in it is ticked and it has no about and no benchmark.

### Edit a task

`T` edits a task you added, in recommend (`R`) or in `f`'s grid. You write its name and what it is
about together on the task's line, starting from what they are. The cursor starts at the end of the
name when it was on the name, else at the end of what the task is about. In recommend, a click on
what the task is about edits it too.

| Key | While you edit |
|---|---|
| `enter` in the name | go on to what the task is about, once the name is valid |
| `enter` in what it is about | save both |
| `tab` `shift+tab` | go from one to the other |
| `esc` | drop both |

`f`'s grid shows what the task is about on its row, and recommend shows it as when to use the task.
Agents pick the task by it, over a built-in task that fits too.

- If the name is empty or another task has it, the line under it says so, with the cursor in the
  name. It also says so when an agent renamed or deleted the task meanwhile.
- In recommend, the line under the list says what `enter` does there, or why it did not take the
  text.
- A task with no model and no benchmark keeps its description, as it is all the task has. `D` in
  recommend deletes the task.
- In the grid, `T` on a task with nothing ticked and no about says why it can't edit it.
- On a built-in task, `T` says it can't. Elsewhere, it says where it works.

### Exclude

An excluded model stays in the table, greyed like a model you have no access to. Recommendations
(`R`, `recommend`, `pick` and `--task`) skip it. A greyed row keeps only the colours of its `✓`, `★`
and `✗`, and the best and worst values are coloured among the other rows. Compare greys its column
the same way.

Every row has a grey `✗`, which is red when the model is excluded. `e` or a click on the `✗` toggles
the exclusion of that row alone, even on a selected one.

### Clear favorites and exclusions

`DD` clears the favorites of every tier. Your own tasks lose their models too, and the ones with no
about are gone. The status bar hints it in `F`. In recommend, `D` instead
[deletes a task of your own](#add-or-delete-a-task).

`XX` takes back every exclusion, the entries left out and picked in the Dev, Price and Via
dropdowns, and the bounds. The status bar hints it in `E`, and outside `E` while the filters hide
models.

After the first `D` or `X`, any other key cancels.

### Show only selected, favorite or excluded models

The same key again or `esc` goes back to every model. `F` and `E` show the same models from `mine`
as from `all`, including the ones you have no access to.

- `S` shows the selected models. In recommend, it picks the `from` line, as `m` `a` do, and the
  panel stays open.
- `F` shows the rows with a `★`. With a task picked, that is the task's favorites.
- `E` shows the rows with a red `✗`. With a grey `✗`, it also shows the models you have access to or
  selected that the filters hide: by an entry left out or picked in the Dev, Price or Via dropdown,
  or by a bound. The status bar names the filter that hides the model under the cursor, as in
  `hidden: OpenAI left out in Dev`.

## Model under the cursor

| Key | Action |
|-----|--------|
| `i` | write a [note](#note) for the model |
| `y` | copy the model's [name](#copy-the-name-or-the-id) |
| `Y` | copy the model's [id](#copy-the-name-or-the-id) |
| `o` | open one of the model's [web pages](#web-pages) |
| `x` | [open a harness](#open-a-harness) on the model, or [download and run](#download-and-run) it |
| `H` | pick this [model's own harness](#the-models-harness) |
| `P` | pick your [preferred harness](#your-preferred-harness) |

### Note

You write the note in the model's Notes cell, or on the `note:` line in details. You write it in the
status bar where there is no such place: in compare and recommend, when `|` leaves Notes out, or
when the table is too narrow for it. `esc` and `enter` put the cursor back on the column it was on.

`pick` and `recommend --json` show the note to agents, who use it to choose between models.

### Copy the name or the id

`y` and `Y` work on a row, in details, compare and recommend. They also work in every list opened on
a model: `o`'s, `H`'s, `f`'s grid and a tier's dropdown (`d`), on the model under the cursor there.
In `x`'s list, `y` copies the command under the cursor, a download's as you would type it, and `Y`
copies the id its harness takes.

`Y` copies the first of these ids that applies:

1. The id the model's harness (`H`) takes.
2. The id your preferred harness (`P`) takes, when it has the model.
3. The id the harness of the model's developer takes, such as `claude-opus-5-5` for claude.
4. `provider/model` as opencode takes it, or as pi or omp take it when only they have the model.
5. For a model only your machine runs, the tag `ollama run` takes, or the repo (`-hf`) or file
   (`-m`) `llama-cli` takes.

### Web pages

`o` lists the sites that have a page for the model, even when only one does: models.dev, epoch.ai,
artificialanalysis.ai, openrouter.ai and huggingface.co. A model with an Arena score also has
arena.ai's agent leaderboard.

- `space` or `enter` opens a site.
- `v` highlights a range of sites, as in the table. Move to extend it, then press `space` or `enter`
  to open each in a browser tab of its own. `v` again or `esc` cancels.
- `o` again or `esc` closes the list.

### Open a harness

`x` lists the harnesses that have the model, even when only one does. The cursor starts on the one
`--cmd` starts (`H`). On a tier in recommend, it starts on one whose own price fits the tier, as
with `--tier`, and `Y` copies the id that harness takes.

1. Press `space` or `enter` on a harness. The entry then asks for a folder, starting from the one
   modelcmp runs in.
2. Type a folder, or keep that one. `~` is your home folder.
3. Press `enter`. The harness opens in that folder, in a new terminal. If the path is not a folder,
   the line under the list says so.

So `x` `enter` `enter` opens the harness right here. `esc` leaves the folder for the list, and `x`
again or `esc` closes the list.

The new terminal is Windows Terminal under WSL, else `$TERMINAL`, else `x-terminal-emulator`.

`tab` completes the folder's name, as in a shell. When one folder starts with what you typed, `tab`
completes to it, else to the first of them. The lines under the list name them all, with the one in
the path in bold. On a path ending in `/`, they name every folder in it.

- `tab` again goes to the next folder, and `shift-tab` to the one before.
- `enter` takes the folder in the path, so the next `tab` completes inside it.
- The word keys move by one folder of the path at a time.

### Download and run

`x`'s list ends with `download and run` for a model that has a repo on Hugging Face and that ollama
or llama.cpp does not have here. It does what `modelcmp get` does. When you have neither runner, the
entry is `install, download and run`.

The entry shows the size of the download, as in `(2.5 GB)`. modelcmp asks Hugging Face for the size
once the cursor rests, for the model under it and the local ones on screen, and keeps it for the
next runs. If Hugging Face has no GGUF copy of the model, the entry says so. After that, the model
has no such entry until a refresh (`r`) or a week later.

A model `x` can download has a `↓` under Via, in its details and in compare, followed by the size
once known. The `↓` replaces `not available` when a download is the only way to get the model. The
details also show the size of the GGUF copy on Hugging Face for a model that a runner here already
has.

### The model's harness

`H` sets the harness this model runs on, ahead of your preferred one (`P`). Via shows it dark on its
colour. The list has `any harness`, then the harnesses that have the model, by name, with the cursor
on the one it has. `space` or `enter` picks one, and `esc` leaves it as it was.

`H` works on a row, in details, compare, recommend and `f`'s grid, and a pick or `esc` goes back
there. `x`'s list starts on the harness, `Y` copies the id it takes, and `--cmd`, `--id` and `pick`
start the model on it.

With none chosen, they use the first of these:

1. Your preferred harness (`P`).
2. The harness of the model's developer: claude for a Claude model, codex for OpenAI's and gemini
   for Google's.
3. The harness running modelcmp, as when an agent runs `pick`.
4. The first harness in Via's order.

The last three skip a harness you left out in the Via dropdown while another has the model.
`any harness` names the one they come to, as in `any harness (default: codex)`. In recommend, it is
among the harnesses whose price fits the tier.

The choice is saved in `user.json`. `modelcmp harness claude opus-5.5` sets the same thing.

### Your preferred harness

`P` sets the harness for the models with no harness of their own (`H`). The list has:

- `none (each model on its developer's default harness)`. A model whose developer has no harness
  runs on the first harness that has it.
- the harnesses you have a model on and did not leave out in Via

The cursor starts on yours. `space` or `enter` picks one, and `esc` or `P` leaves it as it was.

Recommend shows your preferred harness under its `from` line, as a dropdown that opens this list,
and has `P` in its status bar. The choice is saved in `user.json`. `modelcmp harness opencode` sets
the same thing.

## Panels

| Key | Action |
|-----|--------|
| `enter` | details: every benchmark, and the price per provider. `space` `f` `e` `i` `o` `x` `H` `y` act on the model there too |
| `C` | [compare](#compare) 2 or more selected models |
| `R` | [recommend](#recommend) a model for each task and tier |
| `t` | pick a [theme](#themes) |

### Compare

Compare opens with a verdict, then has a row per model and a column per price, index and task.

The verdict says which model is cheapest. For each task, it names the best model, then each cheaper
one that scores less. It leaves out a dearer model that is no better. Your favorite for the task has
a `★`.

A model with no value in a column has a `-` there. A task or Tok/s is left out only when no selected
model has a value for it.

- `j` `k` pick a model for `o` `x` `H` `y` `f` `e` `i`, and the table's cursor follows it.
- `h` `l` move along the columns, and `s` sorts the models by one, as in the table.
- `enter` shows the model's details, and `esc` there goes back to compare.
- `C` again or `esc` closes compare.

### Recommend

Each task has its name and when to use it. For a task of your own, that is the description you
wrote. When the task's own score does not rank it, the line says what does: `ranked by overall` for
vision, or `ranked by` the benchmark you picked.

Under it is a line per tier, `free` `low ≤$2` `mid ≤$5` `high`, in columns under one header,
`task model $/1M score harness`. A line has the model `--tier` picks, its price, its score and the
harness `x` starts it on. The model is the first of these that applies:

1. Your favorite for the tier, marked `★`, when it costs no more than the tier's cap.
2. A model your machine runs, shown as free, when it scores higher than the tier's pick.
3. The best model at the tier's price: free for `free`, up to $2 for `low`, up to $5 for `mid` and
   any price for `high`.

On `mine`, a model you have not downloaded never takes a tier. On `all`, and on `✓ selected` when
you selected it, one that fits in your memory (`modelcmp memory`) does. It has a `↓` and its size,
as `x` has to download it first.

Only models with a score are recommended. A task of your own has no score unless a benchmark ranks
it. A tier with no model shows `-`, and the model keys say that it has none. On a favorite that is
not the tier's own pick, a `recommended:` line under the list names the model the tier picks without
it. That line stays in view while the others scroll.

A blank line separates the tasks. A model's name too long for its column wraps inside it, so every
name shows in full.

#### Choose which models it ranks

The first line says which models recommend ranks, as in `from: ● mine · ○ all · ○ ✓ selected`. The
one in use is bold with a filled dot `●`. After it come the search, dropdowns and bounds that narrow
them too, as in `/claude ×  Coding≥50 ×`. A click on a `×` drops that one. With `all`, recommend
also ranks the models you have no access to, greyed as in the table.

`F` and `E` narrow none of it. A favorite already takes its own tier, and an excluded model is never
recommended.

On the `from` line, `h` `l` move over the entries with something to show, and `enter`, `space` or a
click picks one. `m` `a` `S`, or a click on their tab, pick from anywhere in recommend, and the
cursor stays on its line. The panel stays open, and the table is on that tab when you leave, so `a`
then `esc` leaves for `all`. The keys of the other tabs leave recommend for that tab, as a click on
the tab does.

The line under it is your preferred harness, or `none`, as a dropdown. `enter`, `space`, `d` or a
click opens `P`'s list there.

#### Move and act

The cursor starts on the `from` line. `j` goes on to your preferred harness, then to the first task,
and `k` or `gg` goes back. `j` `k` move over each task's name and then its tiers, and `h` `l` along
a line (see [Columns](#columns)).

`enter` changes what is under the cursor:

| On | `enter` |
|---|---|
| a tier's label | writes its [price cap](#price-caps) |
| a tier's model | opens its [dropdown](#change-a-tiers-model-or-harness) |
| a tier's harness | opens `H`'s list |
| the name of a built-in task | shows the task's price frontier in the table: the best model at each price level, best first, each row cheaper and scoring lower |
| the name of a task of your own | goes to the cheapest model of its line in the table |
| what a task of your own is about | [edits it](#edit-a-task) |
| `+ new task` | [adds a task](#add-or-delete-a-task) |

`space` `o` `x` `H` `y` `f` `e` `i` act on the tier's model. Where no model is under the cursor, as
on a task's name or `+ new task`, `space` does what `enter` does. The table's cursor follows the
tier's model when the table has it, so `R` again or `esc` lands on it. A model to download is in
`a`.

#### Price caps

To change the cap of `low` or `mid`, press `<` on its line, press `enter` on its label, or click the
label. The cap it has shows in grey, and the first character you type replaces it, so `1` makes it
$1.

- `enter` applies the cap, and an empty one puts the default back.
- `esc` leaves it as it was.

The line under the list says what the tier picks. `low` can't cost more than `mid`. Each task's line
splits at these caps too, so a tier picks the best model up to its cap. `modelcmp tier` sets the
same caps.

#### Change a tier's model or harness

A tier's model and its harness each have a `▾` after the name, grey except on the line under the
cursor.

To change the harness, press `H`, `enter` or `d` on it, or click it or its `▾`. That opens `H`'s
list for the model.

To change the model, press `d` on the tier or `enter` on its model, or click the model's name or its
`▾`. The dropdown has:

1. `recommended:`, the model the tier picks with no favorite. On a task of your own, this entry is
   `none`.
2. All the models recommend ranks at the tier's price or under, best score first and unscored ones
   last.
3. The favorite, whatever the filters and the cap, with a `★` and the cursor on it.

`/` searches the list. `space` or `enter` makes a model the tier's favorite, as `f` does, and
`recommended` clears the favorite. Either then opens `H`'s list for the tier's model. Its first line
names the harness the model starts on by default, and `esc` skips the list.

#### Rank a task by a benchmark

Overall, coding and agentic have a `▾` after their name too. `d` on the name, or a click on its `▾`,
lists the benchmarks of the task's column, as [the column's dropdown](#eci-coding-and-agentic) does.
A pick closes the list and ranks the task by that benchmark, which the task's line names after
`ranked by`. The table's column shows it too, as the pick is the column's. The `▾` is yellow while a
benchmark is picked.

While a task is in use or the column is hidden with `|`, the `▾` is gone, as on its header, and `d`
says why. Vision has no `▾`, as it is ranked by overall.

On the name of a task of your own, `d` lists the benchmarks that can rank it, with how many models
each scored, as `B` does. The one picked has a `✓`. `none` leaves the task with only the models you
give it. With a benchmark picked, each tier has the best model at its price.

#### Add or delete a task

Your own tasks come after the built-in ones, and `+ new task` after them. `enter` or `space` on it
adds a task: you type its name and a description on its line, as with `T`. `Tool Dispatch` is saved
as `tool-dispatch`.

- The description is needed here, as agents know when to use the task by it.
- `esc` cancels.
- If a task already has the name and you wrote nothing about it, the cursor goes to that task.
- `d` on the new task's tiers picks its models.

`D` on a task's name deletes it, with its models and description. The first `D` asks, and a second
one confirms.

### Themes

In the theme panel, `j` `k` preview a theme, `/` searches, `space` or `enter` saves, and `esc` or
`t` closes. The choice is saved in `user.json`.

- Default: `terminal`, the terminal's own colours.
- Dark: `gruvbox`, `nord`, `catppuccin`, `dracula`, `tokyonight`, `kanagawa`, `monokai`, `github`,
  `solarized`, `synthwave` and `cyberpunk`.
- Light: `github-light`, `sepia` and `catppuccin-light`.
- Retro: `amber`, `phosphor`, `c64` and `gameboy`.

A theme sets the 16 terminal colours, the text colour and 7 to 14 colours for developers. Each of
those has to read well on the theme's background and stay distinct from the others.

Every theme paints its own background, so a dark one stays dark on a light terminal. Only `terminal`
keeps a transparent background, except for the fill of a selected row and the cursor.

## Input

These keys work while you type:

| Key | Action |
|-----|--------|
| `←` `→` `^b` `^f` | move by character |
| `alt-b` `alt-f` `^←` `^→` `alt-←` `alt-→` | move by word |
| `^a` `^e` `Home` `End` | go to the start / end |
| `^d` | delete the character under the cursor |
| `^w` `alt-backspace` `alt-d` | delete a word |
| `^u` `^k` | delete to the start / end |
| `↓` `↑` | under a `/` search, move the table's cursor. In a panel or a list, go to the next / previous match |

A paste is typed as one line. When nothing is being typed, a paste only says that there is nothing
to paste into.

## Mouse

| Action | In the table |
|---|---|
| click a cell | highlight its row and move the column cursor to its column |
| click a row's number | highlight the row alone |
| double click a cell | [open what it shows](#double-click) |
| ctrl click | add a row to the highlight, or remove it |
| shift click, or drag across rows | highlight a range |
| plain click | drop the highlight |
| right click | select the row |
| click a row's `✓` | select or deselect it |
| click a row's `☆` | open its tasks |
| click a row's `✗` | exclude it |
| click the `#` header | go to the first row |
| click a header | sort by it, in compare too |
| click a header's `▾` | open its dropdown |
| click a tab | show it. `✓` `★` `✗` turn on or off, as `S` `F` `E` do |
| click the frame's `⚠` | open the issues, as `!` does |

In a dropdown, a click toggles an entry, and a click on its `✗` leaves it out, as `e` does. A click
elsewhere closes the dropdown.

A click on a filter's `×` under the tabs drops that filter. Like any click there, it first closes an
open list or leaves what is being typed.

### Double click

| On | Opens |
|---|---|
| the name or developer | the model's details |
| a harness in Via | that harness, as `x` does |
| a price, the context or the release date | the model's page on models.dev, else that of the provider you'd pay |
| Coding | Cognition's FrontierCode leaderboard |
| ECI, or a benchmark of Epoch AI's picked in a dropdown | epoch.ai |
| Agentic | arena.ai's agent leaderboard |
| an Arena rating picked in a dropdown | arena.ai's chat or WebDev leaderboard |
| Tok/s | openrouter.ai |
| a note, even an empty one | the note, for writing, as `i` does |

Any other empty cell opens nothing, and neither does a number on a site with no page for the model.

### While you type

A click on the note, search or bound being written, or on the status bar's prompt, keeps it. A click
anywhere else leaves it, as `esc` does.

### Hints in the status bar

A click on a key hint presses that key. When the hint names keys that do the same, as `esc t close`
does, the click presses the first one. A hint that names different keys, such as `↓ ↑ G extend`,
presses none. The arrows that only move the cursor have no hint. Where the status bar is too narrow
for every hint, it ends with `K all keys` (see [All keys](#all-keys)).

While `q`, `U`, `D`, `X` or `Z` asks, the status bar shows only the key that confirms. It is where
the hint that asked was, or at the right end when that hint was not in the bar. So a second click
there confirms, and so does a click anywhere on `q confirms` in the box. A click anywhere else
cancels, and an open panel stays open.

A double click on a hint presses it once, so it never confirms what it asked or closes the list it
opened.

### Click in a panel

In compare, recommend and `?`, a click on a model or a key moves the cursor to it. A double click on
a key in `?` waits for its new key. A click outside an open panel (keys, details, compare,
recommend) closes it, as `esc` does.

In recommend:

- A click on a line moves to it.
- A click on a model's name or harness opens its list.
- A click on a cap or on what a task of your own is about writes it there. A double click on those
  does too.
- A double click elsewhere does what `enter` does there.
- A right click does what `space` does.

### Scroll

The wheel scrolls, and stops at the first / last row. The sideways wheel, or shift, alt or ctrl with
the wheel, moves the column, in compare and along a line of recommend too.

A click on a scroll bar's track, or a drag along it, takes the cursor there, as far down the list as
the pointer is down the bar. A drag begun on a bar stays with it when the pointer strays off it or
past its ends.

A click on a bar's `▲` `▼` moves a page, as `PgUp` `PgDn` do. A click on its `◀` `▶` moves a screen
of columns, starting the view at the first column that was cut off. In compare, it moves a screen
further. With a prompt open, the click also leaves the prompt, as any click does.

So a phone or a mouse alone can get around: a vertical swipe scrolls, and a tap on `◀` `▶` moves
sideways.
