//! How numbers and ages are written, in the CLI and the TUI alike.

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
