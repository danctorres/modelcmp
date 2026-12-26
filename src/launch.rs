//! The command that starts a harness on a model, and the runners that can download one.

use crate::data::Model;
use crate::store::Store;
use std::collections::BTreeMap;

/// The Via dropdown's entries that are no harness, after the harnesses: the models your machine
/// runs through ollama or llama.cpp, and the ones `x` can download.
pub const DOWNLOAD: &str = "↓ downloadable";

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
pub fn start_cmd(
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

/// The runners `get_items` gets the model by, each with how it is said.
pub fn getters<'a>(
    m: &'a Model,
    (have, install): &'a Tools,
) -> impl Iterator<Item = (&'static str, &'static str)> + 'a {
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
