//! Diagnostics shown on the shot receipt. Never send log text, paths or prompts to the UI.
use serde_json::{json, Value};
use std::{io::SeekFrom, path::Path};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncSeekExt},
};

fn stats(log: &str) -> Value {
    let perf = log
        .lines()
        .rev()
        .find_map(|s| s.trim().strip_prefix("[tela:perf] "))
        .unwrap_or_default();
    let number = |prefix: &str, unit: &str| {
        perf.split_ascii_whitespace()
            .find_map(|p| p.strip_prefix(prefix))?
            .strip_suffix(unit)?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.)
    };
    let dense = log
        .lines()
        .any(|s| s.trim_start().starts_with("plan spark_skipped=dense"));
    let spectral = log
        .lines()
        .any(|s| s.trim_start().starts_with("spectral step="));
    // The reported PCRG counts precede the keep-mask override. They are not a speedup.
    let pcrg = log
        .lines()
        .any(|s| s.trim_start().starts_with("pcrg grid="));
    let held_last = log
        .lines()
        .filter_map(|s| s.trim_start().strip_prefix("controlnet control="))
        .flat_map(str::split_ascii_whitespace)
        .filter_map(|s| s.strip_prefix("held_last=")?.parse::<u32>().ok())
        .filter(|n| *n < 144000)
        .max();
    json!({"kind":"single","peak_gib":number("peak_vram=","GiB"),"dit_sec":number("dit=","s"),
        "pcrg":pcrg,"held_last":held_last,
        "dense_fallback":dense,"spectral_step":spectral})
}
pub(super) async fn from_log(dir: &Path) -> Value {
    let mut data = Vec::new();
    if let Ok(mut f) = fs::File::open(dir.join("render.log")).await {
        let end = f.metadata().await.map_or(0, |m| m.len());
        if f.seek(SeekFrom::Start(end.saturating_sub(98304)))
            .await
            .is_ok()
        {
            let _ = f.take(98304).read_to_end(&mut data).await;
        }
    }
    stats(&String::from_utf8_lossy(&data))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_metrics() {
        let got = stats(
            "private location / secret\nplan spark_skipped=dense rows=7300\nspectral step=3 end\n[tela:perf] dit=28.62s peak_vram=10.32GiB name=secret\n",
        );
        assert_eq!(got["peak_gib"], 10.32);
        assert_eq!(got["dit_sec"], 28.62);
        assert_eq!(got["dense_fallback"], true);
        assert_eq!(got["spectral_step"], true);
        assert!(!got.to_string().contains("secret"));
        let again = stats("pcrg grid=12x20 rho=0.25\ncontrolnet control=secret held_last=72 x=1");
        assert_eq!(again["held_last"], 72);
        assert_eq!(again["pcrg"], true);
        assert!(!again.to_string().contains("secret"));
        let got = stats("[tela:perf] peak_vram=NaNGiB dit=-1s");
        assert!(got["peak_gib"].is_null() && got["dit_sec"].is_null());
    }
}
