# modelcmp reference

The columns, every command and the JSON fields. The [README](README.md) covers install and the
basics, and [KEYS.md](KEYS.md) covers every TUI key. `modelcmp --help` and
`modelcmp <command> --help` list every flag.

## Columns

Each model has one row. In the TUI, the line over the header says what the column under the cursor
means. Green and red mark the best and worst value in a column, here and in compare.

| Column | What it is |
|---|---|
| Model, Dev | the model and its developer |
| Released | year and month |
| Price | $ per 1M tokens, blended as [below](#price) |
| $in | $ per 1M input tokens |
| $cache | $ per 1M cached input tokens, `$in` when a provider has no discount |
| $out | $ per 1M output tokens |
| Ctx | context window, in tokens |
| ECI | Epoch Capabilities Index, from Epoch AI. Blank when Epoch has not rated the model |
| Coding, Agentic | the [task scores](#task-columns) |
| Tok/s | output tokens per second in OpenRouter's GPQA diamond runs, end to end with the thinking. From OpenRouter |
| Via | the harnesses that have the model, by a [short name](#what-you-have). `↓` with the download's size when ollama or llama.cpp can download it, grey when it is too big for your machine's memory. A harness left out in the Via dropdown is grey, here and in `x`, the details and compare. The one the model runs on (`H`) is dark on its colour, here, in the details and compare |
| Notes | your note on it |

The table starts sorted by Agentic, Arena's agent score. ECI orders the ties and the models with no
score. In the TUI, `|` picks the columns to show.

### Price

- It blends input and output 3:1, with 90% of the input read from the prompt cache, as in an agent
  session. `%` in the TUI or `--cache` changes the share.
- A provider without a cache price pays full input.
- When a provider charges more past a context size, its price is the one at 100k tokens.
- When a provider charges more for output while the model thinks, its price is that higher one.
- A price after a `~` is the list price of other providers, because yours lists none.

### Task columns

Coding is the model's FrontierCode 2.0 score, in percent: how well it solves Cognition's 132 coding
tasks, written by the maintainers of the projects they come from. A solution that a maintainer would
not merge scores 0. Every model runs the same tasks, most of them in their developer's own agent,
and has the score of its best reasoning setting.

Agentic is Arena's agent score: the net improvement arena.ai measures in real agent sessions, in
percent. It is the same measure for every model (see [Scores](#scores)). Agentic needs a model with
tool calling.

A model without a task's score is not recommended for that task, whatever other benchmarks it has.

Each column's dropdown (`d`) lists other benchmarks. The column shows the one you pick in place of
the task's score:

- ECI: CritPt v2, FrontierMath T4, SimpleQA Verified, Chess Puzzles, Mystery Game Puzzles, LMCA,
  Furniture Assembly, ARC-AGI-2, SimpleBench and Blueprint-Bench 2, which belong to no built-in
  task, and Arena's chat rating
- Coding: FrontierSWE, CursorBench, ALE-Bench, DeepSWE, MirrorCode, GSO-Bench, WeirdML v3, Surface
  Evolver Bench, FrontierCode 1.1 and Arena's WebDev rating
- Agentic: the signals Arena's agent score is made of, then APEX-Agents, Remote Labor Index, OSWorld
  2.0, EBR-bench and SpireClimb

The overall score, in ECI, is Epoch's own ECI. A model Epoch has not rated has no overall score,
whatever benchmarks it has. Vision is ranked by overall. `modelcmp show` says where each task's
score comes from.

A row has no scores when its offers are for another release than the one scored. A `-latest` id is
one case.

`modelcmp recommend --json` names in `benchmarks` what ranks each task, as `modelcmp show` does:
`ECI` for overall and vision, `FrontierCode` for coding and `Arena` for agentic. A benchmark picked
in the task's column in the TUI takes its place, and the column then shows that benchmark's score
alone, 0-100, or its rating for ALE-Bench and Arena's Chat and WebDev.

[Scores](#scores) says how each of these numbers is obtained.

## Scores

Where the numbers in the score columns come from.

What a refresh downloads:

- Epoch AI's benchmark data.
- Cognition's FrontierCode leaderboard.
- Epoch AI's and Artificial Analysis's sitemaps, to link the models that have a page there (`o`).
- OpenRouter's list of models, for the Hugging Face repo it names for each.
- OpenRouter's benchmark leaderboard (<https://openrouter.ai/api/v1/datasets/exports/README.md>, CC
  BY 4.0), for the speed of its GPQA diamond runs. A refresh that cannot get it says so and
  continues.
- For an open model that OpenRouter names no repo for, the Hugging Face repo under an id that a
  provider gives the model. modelcmp asks Hugging Face once the early data is in, for up to 400 ids
  per refresh. It asks again about an id with no repo a month later.

Epoch AI (<https://epoch.ai/data/benchmark_data.zip>):

- ECI is Epoch's Capabilities Index as Epoch publishes it. modelcmp does not compute it.
- A benchmark score is the best one Epoch lists for any version of the model. modelcmp has every
  benchmark in Epoch's index, plus CursorBench, DeepSWE, ALE-Bench and Blueprint-Bench 2, which Epoch lists
  outside it.
- ALE-Bench is a rating, up to about 3500 and higher is better. It places a model's solutions to 40
  AtCoder optimisation contests among those of the people who took part.
- A task's benchmarks are in its column's dropdown (`d`). `B` finds a benchmark of any task without
  knowing which task it is for.

Cognition (<https://cognition.com/frontiercode>):

- Coding is the FrontierCode score that Cognition publishes. modelcmp reads it from the leaderboard's
  page, because Epoch's data only has version 1.1. That one is in Coding's dropdown. It has no model
  released after October 2026, and its scores do not compare with 2.0's.
- A refresh that cannot read the page says so and keeps the scores of an earlier refresh for up to 60
  days. With none to keep, the column is empty, and the first start or command an hour later tries
  again.

OpenRouter (its benchmark leaderboard, updated daily):

- Tok/s is the output tokens a GPQA diamond run produced, divided by the time it took. It is the
  median over the providers that ran the model in the last 90 days, or OpenRouter's auto-routing run
  when no provider has one.
- Tok/s is an end-to-end rate. It includes the thinking and the time to the first token, which a
  provider's streaming rate does not.
- modelcmp does not use the accuracy of these runs, because GPQA diamond is too easy to tell today's
  best models apart. It does not use OpenRouter's tau-bench results either.

Arena (its Agent, Text and WebDev leaderboards):

- Agentic is the score arena.ai publishes, its net improvement in real agent sessions, in percent.
  The score can be negative, and higher is better. modelcmp does not compute it.
- Arena lists a model once per reasoning setting, and the column has the best of them.
- Agentic's dropdown (`d`) has the signals the agent score is made of, each as Arena publishes it,
  in percent: task outcome, tool hallucination, steerability, bash reliability and praise.
- ECI's dropdown has Arena's Chat rating, and Coding's has its WebDev rating. Both come from
  people's votes in its Text and WebDev leaderboards. They are around 1500, and higher is better.
- A click on a signal or a rating opens its leaderboard. One that a refresh could not get is empty
  until the next refresh, and a rating is empty once its leaderboard is more than two months old.
- Arena's agent score ranks agentic in recommend, `pick` and `--task`.
- A refresh that cannot reach Arena keeps the last refresh's scores. With none to keep, the column
  is empty, and the first start or command an hour later tries again. The column is also empty once
  Arena's newest leaderboard is more than two months old.
- The TUI shows the table before Arena has answered, with the last refresh's scores until then.

A row has the scores of the model that Epoch lists under the row's name. When Epoch lists none, it
has the scores of the model under the id that most of the row's offers use. When those offers are
for another release, the row has no scores.

## Commands

```sh
# list
modelcmp list                                  # models you have access to
modelcmp list --task coding                    # best model per price level, cheapest first
modelcmp list --task coding --tier mid         # just one, the tier's pick
modelcmp list --task coding --tier mid --via opencode --id    # only its provider/model, for opencode -m $(...)
modelcmp list --task coding --tier mid --cmd   # the command that opens a harness on it
modelcmp list --min coding=60 --sort price    # good enough, cheapest first
modelcmp list --max price=2 --via opencode --dev anthropic --dev openai
modelcmp list --dev china                      # every model of a developer from there

# one model
modelcmp show sonnet-5                         # everything about it, --all adds the price at providers you have no harness for
modelcmp compare sonnet-5 gpt-5 --json         # side by side, with a verdict
modelcmp open sonnet-5 --on epoch              # its web page: models.dev, epoch, aa, openrouter or hf
modelcmp get gemma-3-4b-it --via ollama        # download its GGUF copy and run it here
modelcmp models-dir ~/models                   # the folder of the .gguf files you downloaded
modelcmp memory 24                             # the GB your GPU has, when the one found is wrong

# your choices
modelcmp select sonnet-5                       # shortlist it, list --selected shows them
modelcmp note sonnet-5 "fast enough for refactors"
modelcmp exclude llama-4-maverick              # have it, can't use it
modelcmp harness opencode                      # your preferred harness (`P` in the TUI)
modelcmp harness claude opus-5.5 sonnet-5      # the harness these run on (`H` in the TUI)
modelcmp fav coding gemini-3.7-flash --tier low   # your favorite for one tier of a task, at its price or under
modelcmp tier mid 8                            # mid takes models up to $8, `modelcmp tier` shows every cap

# tasks of your own
modelcmp fav debugging opus-5.5 --tier high --about "finding and fixing a bug"
modelcmp fav debugging --about "bugs and flaky tests"   # rewrite what it is about, "" clears it
modelcmp fav debugging gemini-3.7-flash --tier low   # its model for one tier
modelcmp fav debugging --rename triage         # another name, its models stay
modelcmp fav math --bench "FrontierMath T4" --about "proofs and hard math"   # ranked by a benchmark, as a built-in task is

# recommendations
modelcmp recommend                             # best model per price for each task, and when to use it
modelcmp recommend --cache 0                   # priced as one-off prompts
modelcmp pick                                  # for an agent: every task and tier, with the command to run
modelcmp pick --via opencode                   # the same among opencode's models, by the id opencode takes
modelcmp pick --via claude --min ctx=600       # only models that hold a 600,000-token prompt
modelcmp pick --not opus-5.5                   # without a model, as one your note rules out
```

`--rm` undoes `select`, `note`, `exclude`, `harness`, `tier`, `models-dir`, `memory` and `fav`. With
no arguments, `harness`, `tier`, `models-dir`, `memory` and `fav` show what is set. `note <model>`
without text shows the note, which agents weigh when they choose a model.

- `open` without `--on` opens the first site to have a page for the model.
- `get` downloads the model's copy from Hugging Face and runs it with ollama or `llama-cli`. It uses
  the one `--via` names, else the one you have. When you have neither, it installs one first if you
  agree. It says the size of the download before it starts.
- `models-dir` is read at the next `--refresh`.

### Common flags

| Flag | What it does |
|---|---|
| `--refresh` | re-downloads the data first |
| `--cache PERCENT` | the percent of input tokens read from the prompt cache, for Price. 90 by default |
| `--all` | on `list`, includes the models you have no access to. On `show`, adds the price at providers you have no harness for |
| `--json` | on `list`, `show`, `compare` and `recommend`, as [JSON](#json) says |

### Tasks

The built-in tasks are `overall`, `coding`, `agentic` and `vision`. No task is for large prompts.
Bound the context for those: `--min ctx=200`.

Any other name given to `fav` is a task of your own (`debugging`, and `"Tool Dispatch"` is stored as
`tool-dispatch`).

- `--bench` ranks it by a benchmark from the task columns' dropdowns, as a built-in task is ranked
  by its score. Each tier then picks the best model at its price, your favorite first. `d` on the
  task's name in recommend sets the benchmark too. Without a benchmark, each tier has only the model
  you give it.
- `--task` lists its models, cheapest first. With `--tier`, it returns that tier's model when the
  model fits the tier's cap, unless you excluded the model or lost access to it.
- `recommend` lists it after the built-in tasks, with what you wrote it is about and the model of
  each tier.
- It is the task to pick for work that fits it, even when a built-in task fits too: for a bug, your
  `debugging` over `coding`.
- `--about` alone makes a task with no model yet, as recommend's `+ new task` does in the TUI.
  Agents see the task only once it has a model or a benchmark.
- The task is gone when its last model, what it is about and its benchmark are all cleared.
- `fav <task> --rm`, then `fav <task> --about ""` and `--bench ""` delete it, as `D` on its name in
  recommend does.
- `--rename` gives it another name, which no other task can have.

### Sorting and bounds

`--sort`, `--min` and `--max` take these columns:

| Column | Notes |
|---|---|
| `price`, `in`, `cache`, `out` | $ per 1M tokens |
| `ctx` | thousands of tokens, and a value of 10000 or more is read as tokens |
| `release` | a date: `--min release=2026-06` is June 2026 on, and `--max release=2026-06` is up to the end of June |
| `eci`, `coding`, `agentic` | the scores as the table shows them: `eci` and `coding` in whole points, and `agentic`, Arena's agent score, in percent to a tenth |
| `tps` | tokens per second, from OpenRouter's GPQA runs |

`list` prints every match unless `-n` limits it, and then says how many it left out. It shows
excluded models marked `✗` and your selected ones `✓`. `--task`, `pick` and `recommend` leave
excluded models out.

#### Filters set in the TUI

The commands also treat the models that the TUI's filters hide as excluded. These filters hide
models:

- an entry left out of the Dev, Price or Via dropdown
- the entries picked in one of them, which hide the models of the entries not picked
- a bound typed with `>` or `<`

The TUI keeps the filters across restarts, and only the TUI can clear them, with `XX` or `c`. The
commands that leave models out this way name the filters on stderr. `exclude --rm` on such a model
says which filter hides it, such as `Coding≥60`.

- `--dev`, `--via`, `--min` and `--max` each replace their own filter. `--dev` replaces the Dev
  pick, `--max price` the Price level and `--min coding` a `>` on Coding.
- `list --no-picks` ignores every pick and bound, for a script whose answer should not depend on
  what you last browsed. An entry left out of a dropdown still holds.
- `--via`, and a harness picked or left out in the TUI's Via dropdown, price each model at the
  cheapest offer on the harnesses kept. With only `ollama` or `llama-cli` kept, a task keeps a
  model's local copy off the ranking.
- A bound or the Price level on a column hidden with `|` hides nothing until the column is back.

#### How the commands match the TUI

`recommend` gives the same picks as the TUI's `R` on the `mine` tab with no search. The TUI keeps
neither its tab nor its search when it closes.

- The commands ignore a pick of `↓ downloadable` in Via, because only the TUI knows what can be
  downloaded. Leaving that entry out only keeps the downloads off the tiers of the TUI's `all` and
  `✓ selected` tabs.
- A benchmark picked in a task column's dropdown ranks that task in both, and a bound on that column
  is on the benchmark. Both are kept across restarts until `c`. The commands say on stderr which
  tasks a pick ranks.
- The commands and the TUI each price at their own cache share. `%` or `--cache` sets the TUI's.
  With different shares, a Price level or bound can hide different models.

### Tiers

`--task` keeps the best model of each price level (free, up to $0.5, $2, $5, $15, and above).
`--tier` picks one model from that list, the best at the tier's price:

| Tier | Its pick |
|---|---|
| `free` | the best free model, and none when the list has no free one |
| `low` | the best up to $2 per 1M tokens |
| `mid` | the best up to $5 |
| `high` | the best at any price. Scores count as the table shows them, whole points or Arena's tenths, so of two models with the same shown score it takes the cheaper |

- `modelcmp tier low 1` or `modelcmp tier mid 8` changes a cap. `--rm` puts the cap back to its
  default, as an empty cap on a tier's line in the TUI's recommend does. `low` can't cost more than
  `mid`. The list splits at the caps too, so a tier picks the best model up to its cap.
- Two tiers pick the same model when the higher tier's cap lets in no better one. A tier never takes
  a worse model just to differ from the next.
- A model your machine runs takes a tier when it scores higher than the tier's pick, as it is free
  there. See [models on your machine](#models-on-your-machine).
- A tier never holds a model that costs more than its cap, your favorite included. When no model
  fits its price, the tier is empty, as `free` is when there is no free model. `pick` then says
  `no model`.
- A tier goes by the price paid where the model runs. With `--via`, that is what those harnesses
  charge, and the Price column, `--max price` and the JSON's `price` use it too.
- `--id`, `--cmd` and `pick` start a tier's pick on a harness whose own price fits the tier, among
  those `--via` names when given. For example, a model that is free on opencode runs there and not
  on pi, which charges for it.

### Favorites

- A model you `fav` for a tier beats the tier's pick when it costs no more than the tier's cap.
  `fav` needs `--tier` with a model and refuses one over the cap. Without `--tier`, `fav <task>`
  shows the task's favorites and `--rm` clears them all.
- Every favorite of the task that you have and did not exclude sits on the task's list, whatever
  `--dev`, `--via`, `--min`, `--max` or `--selected` narrow it to.
- `recommend` marks a favorite `★`, even when it is off the frontier or has no score for the task. A
  missing score shows as `-`.
- `--tier` with `--no-fav` gives the tier's pick without your favorites, for when a favorite is on
  no harness you can start (`--tier mid --via claude --no-fav --id`). A task of your own has no pick
  without your favorites.

### `--id` and `--cmd`

`--id` prints only the model's id, the first of these that applies:

1. With `--via` naming a harness, the id that harness takes (`--via claude --id` gives
   `claude-opus-5-5`, `--via opencode` the id opencode takes, for a script that always starts
   opencode). It is an error when the harness lacks the model.
2. The id the model's harness takes (`modelcmp harness claude opus-5.5`, `H`), while it has the
   model.
3. The id your preferred harness takes (`modelcmp harness`, `P`), when it has the model.
4. The id its developer's own harness takes (claude for a Claude model), as `--cmd` starts it.
5. The id the harness running modelcmp takes, when an agent in claude, opencode, pi, omp, codex or
   gemini runs it. copilot does not say that it is the one running.
6. The id the first harness to have the model takes, in Via's order: opencode, pi, omp. For a model
   only your machine runs, that is the tag `ollama run` takes, or the repo (`-hf`) or file (`-m`)
   `llama-cli` takes.
7. The id at the provider you'd pay.

`--cmd` prints the command that starts the harness on the model instead
(`claude --model claude-opus-5-5`). It starts the first of these harnesses, among those `--via`
names when given:

1. The model's own harness.
2. Your preferred harness.
3. The harness of the model's developer: claude for a Claude model, codex for OpenAI's, gemini for
   Google's.
4. The harness running modelcmp.
5. The first harness that has the model, in Via's order.

Without `--via`, the last three skip a harness you left out in the TUI's Via dropdown while another
has the model. That holds for `--id` too. With `--tier`, only the harnesses whose own price fits the
tier count. A model that no harness has is an error.

- With any of `--tier`, `--id` and `--cmd`, no match is an error (exit code 1), so a harness never
  starts on an empty model. Without them, `list` says `no models match` and exits with 0.
- When you add `--tier` to `--id` or `--cmd`, they also print the model's context and your note on
  stderr (`Claude Opus 5.5: context 1000000, note: slow`). An agent sees them there, and a `$(...)`
  does not capture them.

### `pick`

`pick` is `list --task --tier` for every task and tier at once, your own tasks last.

- Under each task and what it is for, it prints a line per tier with the model, its context and your
  note. Tiers with the same model share a line (`low/mid`), and tasks with the same lines are listed
  together above them, so an agent reads each line once.
- Each line has the command that runs one prompt on the model and exits, on the harness `--cmd` goes
  by (`modelcmp quiet opencode run --model opencode/ling-3.1-flash-free "<prompt>"`,
  `modelcmp quiet pi --model ... -p "<prompt>"`), so an agent in one harness reaches a model only
  another has.
- `modelcmp quiet <command>` runs the command and hides what it prints on stderr (the harness's
  steps), so the agent reads only the answer. When the run fails, it prints the last 20 lines of
  stderr instead and exits with the command's exit code.
- The command has the flags that let claude, codex, gemini or copilot edit files and run commands
  (tests, builds) without asking, as opencode, pi and omp do. `ollama run` gets
  `--nowordwrap --hidethinking`, so it prints the answer alone.
- With `--via` the model is named by the id that harness takes. A favorite the harness lacks is
  shown after the tier's own pick, with the command that starts it where it runs:
  `(★ favorite Ling 3.1 Flash is not on claude, run it with: modelcmp quiet opencode run --model opencode/ling-3.1-flash-free "<prompt>")`.
- `--min` and `--not` can leave a favorite out too. The tier's own pick then takes its place, and a
  task of your own whose model is out says `no model`.
- When no task has a model, `pick` fails and tells the agent to choose no model and tell the user.
  That happens with `--via ollama`, whose copies are picked only as favorites, or with a `--min`
  that no model meets. With `--task`, `pick` tells the agent to try another task.
- `--task` and `--tier` print only that task or tier, for an agent that chose it already.

### Naming a model

Model names match by substring, among the models you have first. The shortest match wins only when
every other match contains it, as `opus-4.5` wins over its `-thinking` variant. Otherwise the name
is ambiguous. The id a harness takes matches too, `pick`'s `llama-cli -hf` repo included.

| Exit code | When |
|---|---|
| 1 | an unknown `--dev` or `--via`, rather than an empty list |
| 2 | an unknown task or harness, or a `models-dir` that is not a folder |
| 3 | an ambiguous model name, and it lists the candidates |

## What you have

A refresh asks each harness on your `PATH` which models it has, and the Via column names them:

- `opencode models`, `pi --list-models` and `omp models` list theirs.
- The `claude`, `codex` and `gemini` binaries each count as their own provider, once logged in. A
  binary that is logged out has no models, and `!` says so. When the check cannot tell, the binary
  counts as logged in. gemini has no status command, so it counts as logged out when no Google login
  is saved and no key or other auth type is set.
- `copilot` gives the models GitHub Copilot's CLI takes on your plan. modelcmp asks the CLI itself
  with `copilot --acp`, under the CLI's own login. Each refresh leaves an empty folder in
  `~/.copilot/session-state/`. The VS Code extension alone is not enough, so install the CLI. When
  you are logged out, it lists no models, and `!` says so.
- ollama and llama.cpp give the models on your machine, as below.

Via shortens the names, so a model's harnesses fit on its line: `oc` opencode, `pi`, `omp`, `cc`
claude, `cx` codex, `gem` gemini, `cp` copilot, `oll` ollama and `llm` llama-cli. The Via dropdown
(`d`) says which is which, and a search (`/`) takes either name.

Under WSL, modelcmp asks the harnesses in a new session, as `x` launches them, so a key you exported
by hand in your shell does not count. A harness that fails to list its models keeps the ones from
the last refresh, and the refresh says so.

The TUI's status bar says which models you gained or lost access to since it last said so. It names
three at most: `mine: 2 new, 1 gone (+GPT-5.5, +Opus 5, −Gemini 3 Pro)`. It says so after a refresh.
It also says so at start when no refresh runs and the cache changed meanwhile, for example because
an agent's command refreshed it.

## Models on your machine

The models that ollama and llama.cpp run on your machine show as free, with `oll` or `llm` in Via.
`ollama`, or llama.cpp's `llama-cli` (else its `llama` or `llama-server`), must be on `PATH`, and
the model must be one of these:

| You have | What makes it show |
|---|---|
| a model pulled by ollama | `ollama list` shows it, with ollama running. The tag must say the size: `qwen3.5:4b`, not `:latest` |
| a model llama.cpp downloaded | `llama-cli --cache-list` shows it, as after `llama-cli -hf unsloth/Qwen3.5-4B-GGUF:Q4_K_M` |
| a `.gguf` file you downloaded | `modelcmp models-dir ~/models` names its folder, or `LLAMA_ARG_MODELS_DIR`, llama.cpp's own variable, does when it is set. Subfolders are not read |

Then run `modelcmp --refresh`, which opens the TUI, or `modelcmp list --refresh` in a script.

### How local models take tiers

A tier takes the best model your machine runs when that model scores higher than the tier's pick,
because it is free there. `recommend --json` names it under `local` for each task. `pick` and
`--cmd` start such a model on your machine with ollama or llama.cpp, even when a harness offers it
at a price.

A model you have not downloaded never takes a tier on `mine`, which is what `recommend` and `pick`
use. It can take one on the TUI's `all` tab, and on `✓ selected` when you selected it. Its download
must take at most 80% of your machine's memory, which leaves the rest for the context. The tier
marks it `↓` with the size, because `modelcmp get` or `x` has to download it first.

The scores are those of the full weights, and a quantized copy scores a little lower. The context
shown is not the copy's either.

To keep local models off the tiers:

- With `--via`, a tier never takes a local model this way. `--via ollama` and `--via llama-cli` on a
  task pick a copy only as your favorite.
- Leave out `ollama` and `llama-cli` in the TUI's Via dropdown for the models on your machine. That
  holds in `recommend` and `pick` too.
- Leave out `↓ downloadable` there for the downloads on `all` and `✓ selected`.

### Your machine's memory

The memory is that of the NVIDIA GPUs (`nvidia-smi`, looked up once a week), else the RAM, which a
Mac's GPU shares. For another GPU, or a model split between GPU and RAM, `modelcmp memory 24` sets
it by hand, in GB as a GPU's memory is given. `modelcmp memory` shows it.

The TUI shows a download's size in Via, in `x` and in the details. The size is grey when it is over
that 80%. When it fits, it is in the text colour, on a greyed row too.

### Run a local model as an agent

`ollama run` and `llama-cli` answer a prompt with text alone. For the model to edit files and run
commands, run it in pi, opencode or omp:

1. Add your runner to the harness's config under the provider `ollama`. For llama.cpp, use the
   provider `llama-cli`, with `llama-server` and its own address. modelcmp knows the model by that
   provider name alone. For pi, the config is `~/.pi/agent/models.json`, as below.
2. Refresh. Via then shows `pi` beside `oll`.

```json
{ "providers": { "ollama": {
  "baseUrl": "http://localhost:11434/v1", "api": "openai-completions", "apiKey": "ollama",
  "models": [{ "id": "qwen3.5:4b" }]
} } }
```

After `modelcmp fav coding qwen3.5-4b --tier free`, `pick` starts it in pi for that task as it does
any other model: `modelcmp quiet pi --model ollama/qwen3.5:4b -p "<prompt>"`. The run is a process
of its own with its own context, so the agent that starts it reads only the answer.

By default, ollama gives a model 4096 tokens of context. That is too few for pi's prompt and tools,
so the model writes a command instead of running it. Set `OLLAMA_CONTEXT_LENGTH=16384` where ollama
serves (`systemctl edit ollama` on Linux). `ollama ps` then shows 16384 under CONTEXT. With 16384,
Qwen3.5 4B counted files with a tool in 70 seconds.

### How names match

modelcmp matches a model by its tag, repo or file name, without the quantization, so the name must
be the one the model has here (`modelcmp list --all` shows them): `gemma-3-4b-it-Q4_K_M.gguf` is
Gemma 3 4B IT. A name that says `it` is the instruction-tuned model, never the base one beside it. A
tag of ollama's own library (`llama3.2:1b`) is the instruct model, as that is what ollama holds
under it. A repo that repeats the developer in its name (`bartowski/Qwen_Qwen3.5-4B-GGUF`) matches
none.

### Download a model

`modelcmp get <model>` finds the most downloaded GGUF copy of the model's Hugging Face repo. It
starts `llama-cli -hf <repo>` or `ollama run hf.co/<repo>`, which downloads the copy, and it first
says the size of the download, such as `2.5 GB`. When neither runner is installed, it asks before it
installs one: llama.cpp with Homebrew, else ollama with its own script on Linux. It cannot get a
model with no repo on Hugging Face, and it does not check that the model fits your machine.

In the TUI, `x` on a model and then `download and run` does the same, with an entry for each runner
you have. For a model that no runner here has, there is also an `install, download and run` entry
for each runner you lack that modelcmp can install.

## Files

| What | Linux | macOS |
|---|---|---|
| the downloaded data | `~/.cache/modelcmp/` | `~/Library/Caches/modelcmp/` |
| your selected models, favorites, exclusions, notes and settings | `~/.config/modelcmp/user.json` | `user.json` in `~/Library/Application Support/modelcmp/` |

Both are safe to delete. modelcmp downloads the data again on the next run. Removing `user.json`
resets everything it holds. The `?` help shows its path.

The first run downloads the data, which can take up to a minute, so a command says so on stderr. The
data is cached for 24 hours. After that a command still answers from it at once, says how old it is on
stderr and refreshes it in the background. A command waits for the download when the data is more
than 48 hours old, or with `--refresh`. The TUI's first start of a day also refreshes it, in the
background behind the table. modelcmp tries a failed download again up to three times, unless the site says
that the request itself is wrong.

Each refresh and each start of the TUI also asks GitHub for the latest release, to say when a new
version is out. `UU` in the TUI upgrades to it.

## Data age

The row under the table always shows the refresh state, one of these:

- `⟳ refreshing 7/9, waiting for opencode`: how many downloads and harnesses have answered, and the
  last one or two still awaited.
- `refresh failed` in red, with the age of the data still shown.
- `⚠ ! issues` in yellow, with its key in the keys' colour: the last refresh had issues, and `!`
  lists them. It stays until a refresh has none.
- The data age alone, red once it is past 24h. The status bar then says it too, in red with the hint
  `r refresh`: `data 25h old`.

`!` or a click on the `⚠` lists the issues. The status bar itself says only what a key or a refresh
you started did.

`z` silences the issues listed, for example a harness you never log in to. The `⚠` goes and the
commands stop warning of them, until a refresh has an issue with another text. `z` again brings them
back.

Sometimes Epoch AI sends no scores for one of the benchmarks a task uses, for example because its
index names no file for it. A warning then names the benchmark, in `!` and at every command. The
first start or command an hour later downloads the data again.

## JSON

`list`, `show`, `compare` and `recommend` take `--json`. It is indented at a terminal and one line
in a pipe.

```sh
opencode -m $(modelcmp list --task coding --tier mid --via opencode --id)   # --id prints just provider/model
modelcmp recommend --json                      # choose the task by its "when"
modelcmp list --task coding --tier mid --json  # the one model to use: the user's favorite for the tier when set, else the tier's
```

Each model carries these fields:

| Field | What it is |
|---|---|
| `key` | the model's key |
| `name`, `developer` | as the table shows them |
| `available` | a harness of yours has it |
| `via` | the harnesses that have it |
| `selected` | on your shortlist |
| `excluded` | you excluded it, or one of the TUI's filters hides it |
| `note` | your note on it, null when it has none |
| `favorite_for` | the tiers it is the user's favorite for, as `task:tier` |
| `price` | the offer you'd pay, as below |
| `context`, `max_output` | in tokens |
| `tool_call`, `reasoning`, `vision`, `open_weights` | what it can do, true or false |
| `release`, `knowledge` | its release date and knowledge cutoff, empty when unknown |
| `url` | its page, the first of `pages` below, null when no site has one |
| `eci` | the Epoch Capabilities Index, as Epoch publishes it |
| `tasks` | each task's table column: coding's FrontierCode score, 0-100, agentic's Arena agent score in percent, the others on the ECI scale, or a benchmark's 0-100 score or rating when one is picked in the TUI |
| `arena_agent` | Arena, in percent, when Arena ranks the model |
| `arena_chat`, `arena_webdev` | Arena's chat and WebDev ratings, when Arena rates the model |
| `tokens_per_second` | from OpenRouter's GPQA diamond runs, when it ran the model |

`price` has:

| Field | What it is |
|---|---|
| `provider` | the provider the price is from |
| `id` | the provider's model id, which opencode takes after `provider/` |
| `available`, `via` | whether a harness of yours has this offer, and which |
| `input_per_mtok`, `output_per_mtok` | null when no provider lists a price, which the tables show as `-`, not `free` |
| `cache_read_per_mtok` | null when input is never discounted |
| `listed` | true when yours lists none and they are the list prices of other providers, `~` in the tables |

`show` and `compare` add:

| Field | What it is |
|---|---|
| `benchmarks` | every score, as a fraction: 0.545 is 54.5%. ALE-Bench is its rating |
| `providers` | every provider's price |
| `pages` | site to URL, for the sites that have a page for it |

`recommend --json` has a list of tasks. Each task has:

- `when`: when to use the task
- `frontier`: its models, as below
- `tiers`: the key that each of `free`, `low`, `mid` and `high` picks, as the TUI's `R` shows, or
  one `pick` for a task with one
- `tier_favorites`: the user's favorites

More on the entries and the text output:

- A frontier entry carries its `context` in tokens, `via` (the harnesses that have the model, as in
  `list --json`), the `harness` the user runs it on when they chose one that has it, and the user's
  `note` when the model has one.
- A favorite that is on the line only as the favorite has `"recommended": false`, and the text
  output marks it `not recommended`.
- The text output prints each tier's pick as `name [key] · $price · score`, the score being the
  task's table column, the same as `tasks`. Under a favorite that is not the tier's own pick, a
  `recommended:` line names that pick, which the JSON leaves out.

A task of your own follows the built-in ones with the same fields and `"custom": true`:

| Field | What it is |
|---|---|
| `when` | what the user wrote, and that it wins over a built-in task that fits too |
| `benchmarks` | the benchmark that ranks it, when the user picked one, else empty |
| `tier_favorites` | the models the user gave its tiers |
| `frontier` | with a benchmark, as a built-in task's, else those models, cheapest first, with a null `score` |
