<h1 align="center"><img src="https://github.com/user-attachments/assets/175d7284-8b17-4ce4-bfd9-36790017ccca" alt="modelcmp" width="480"></h1>

<p align="center"><b>The right AI model for each agent, automatically.</b></p>

<p align="center">
  <a href="https://github.com/danctorres/modelcmp/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/danctorres/modelcmp/ci.yml?branch=main&event=push&label=ci" alt="CI"></a>
  <a href="https://github.com/danctorres/modelcmp/releases"><img src="https://img.shields.io/github/v/release/danctorres/modelcmp" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/danctorres/modelcmp" alt="License"></a>
  <img src="https://img.shields.io/badge/rust-1.89%2B-orange" alt="Rust 1.89+">
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#usage">Usage</a> ·
  <a href="#for-agents">For agents</a> ·
  <a href="https://www.youtube.com/watch?v=JN2O32m3spE">Video</a> ·
  <a href="KEYS.md">Keys</a> ·
  <a href="REFERENCE.md">Reference</a>
</p>

`modelcmp` picks the AI model for each of your agents, by benchmarks and price.

- **You** get a TUI to compare models, set your favorites and see the recommended ones for each task.
- **Your agents** get a CLI and a skill, so an orchestrator picks a model for each subtask by itself:
  your favorite, or the recommended one for its price tier. It can hand the subtask to a cheaper model
  in another harness, or to a local one. For example, `Opus 5.5` in `Claude Code` can hand work to
  `GLM-5.3` in `pi` or to `Qwen3.8 27B` in `ollama`.

[![Stop picking AI models by hand](https://github.com/user-attachments/assets/e4dbc8b8-f1b7-4b9c-85af-2196eed4a782)](https://www.youtube.com/watch?v=JN2O32m3spE)

<p align="center"><i>Watch: stop picking AI models by hand.</i></p>

![Filtering to the Opus models, sorting them by price and opening a model's details](https://github.com/user-attachments/assets/ec554a4a-0f82-4a77-91fc-ac2d1e5c155b)

<p align="center"><i>Filter to the Opus models, sort by price and open a model's details.</i></p>

![Listing the best models for coding, comparing two and printing the command that starts one](https://github.com/user-attachments/assets/31cfd9f0-b286-4fac-ac17-f61caca59631)

<p align="center"><i>List the best models for coding, compare two, print the command that starts one.</i></p>

It works with:

- **Harnesses:** `opencode`, `pi`, `omp`, `Claude Code`, `GitHub Copilot CLI`, `Codex`
- **Harnesses not tested yet:** `Gemini CLI`
- **Local runners:** `ollama`, `llama.cpp`

## Install

`modelcmp` runs on Linux and macOS.

With Homebrew:

```sh
brew install danctorres/tap/modelcmp
```

With Cargo, which builds it and needs Rust 1.89 or later:

```sh
cargo install --locked --git https://github.com/danctorres/modelcmp
```

Or download a binary from the [releases page](https://github.com/danctorres/modelcmp/releases).

The TUI says when a newer version is out, and `UU` upgrades to it.

Install the [skill](skills/modelcmp/SKILL.md) for your agents:

```sh
npx skills add https://github.com/danctorres/modelcmp/releases/latest/download/SKILL.md -g
```

`UU` updates it too. After an upgrade outside the TUI, run `npx skills update modelcmp -g`.

## Usage

### TUI

```sh
modelcmp   # start the TUI
```

Move with vim keys, the arrow keys or the mouse. `R` recommends, `/` filters, `space` selects
models and `C` compares them. `enter` shows everything about a model, `f` makes it your favorite
for a task and `x` starts it in a harness, or downloads and runs a local one. `?` lists every key,
and `qq` quits.

![The model recommended for each task and tier](https://github.com/user-attachments/assets/353230e6-b2cc-4a88-901f-5d83db1b80fa)

<p align="center"><i>The model recommended for each task and tier.</i></p>

In recommend, `h` `l` move along a tier's line, and `enter` changes its price cap, its model or
its harness. To add a task of your own, pick `+ new task` there or in the grid `f` opens on a model.

To get a local model, press `a` to list every model, then `x` on one and pick its
`download and run` entry. The Via column shows how big each download is.
Models on your machine show as free.

### CLI

```sh
modelcmp recommend                         # best model per price for each task
modelcmp list --task coding                # best model per price for coding, cheapest first
modelcmp compare sonnet-5 gpt-5            # side by side, with a verdict
modelcmp show sonnet-5                     # everything about one model
modelcmp fav coding sonnet-5 --tier mid    # set your favorite for coding's mid tier
modelcmp fav debugging opus-5.5 --tier high --about "finding and fixing a bug"   # a task of your own, agents pick it by its about
modelcmp get gemma-3-4b-it                 # download a model and run it on your machine
```

### How recommendations work

Recommendations come from each task's Pareto frontier of price and score. Coding is the model's
FrontierCode score and Agentic is its Arena agent score, each the same measure for every model.
Overall is Epoch AI's ECI. A model with no score for a task is never
recommended for it, but you can still make it your favorite.

Each task has four tiers, `free`, `low`, `mid` and `high`. `free` gets the best free model, `low`
the best up to $2 per 1M tokens, `mid` the best up to $5 and `high` the best at any price. A
favorite you set for a tier beats its pick when it costs no more than the cap. Your own tasks show
up last in recommend, ranked by a benchmark you pick or made of your favorites alone.

## For agents

The [skill](skills/modelcmp/SKILL.md), set up in [Install](#install), lets an orchestrator agent run a
multi-agent workflow without being told which models to use. It picks a model for each subtask, hands
the subtask to that model and has another model review the work.

![An agent using the modelcmp skill to pick a model for a deadlock fix and a different one for the review](https://github.com/user-attachments/assets/19fb06aa-d46c-4184-9a6d-ea315ba61973)

<p align="center"><i>An agent uses the modelcmp skill to pick a model for a deadlock fix and a different one for the review, then reports which model did what.</i></p>

## Data

- [models.dev](https://models.dev): prices, context windows and what each model can do
  (tools, reasoning, vision).
- [Epoch AI](https://epoch.ai/benchmarks) (CC-BY): benchmarks.
- [Cognition](https://cognition.com/frontiercode): FrontierCode (the Coding column).
- [OpenRouter](https://openrouter.ai/benchmarks/gpqa-diamond) (CC BY 4.0): the speed of its GPQA
  diamond runs (Tok/s).
- [Arena](https://arena.ai/leaderboard/agent) (CC-BY): how models do in real agent sessions
  (the Agentic column), chat and web development.

None needs an API key. Data is cached for 24 hours.

## More

- [KEYS.md](KEYS.md): every key and mouse action in the TUI.
- [REFERENCE.md](REFERENCE.md): the columns, scores, commands, files and JSON fields.
- `modelcmp --help`: available options.

## License

[MIT](LICENSE). Benchmark data from Epoch AI and Arena is licensed CC-BY, and OpenRouter's CC BY 4.0.
