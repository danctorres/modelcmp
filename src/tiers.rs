//! Price levels and the tiers `--tier` names.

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

/// `--tier` names and the dearest each takes, in blended $/1M, edges of `LEVELS`: `free`, `low`
/// up to Flash and Haiku, `mid` up to Sonnet and Pro, `high` any. A tier picks the best frontier
/// entry at its price or under, so `high` the best, and two tiers the same model when none
/// dearer that the next may take is better.
pub const TIERS: [(&str, f64); 4] = [("free", 0.0), ("low", 2.0), ("mid", 5.0), ("high", f64::INFINITY)];

/// Whether you may set `tier`'s cap (`modelcmp tier`): not `free`'s or `high`'s.
pub fn capped(tier: &str) -> bool {
    TIERS[1..TIERS.len() - 1].iter().any(|t| t.0 == tier)
}
