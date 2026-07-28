//! measure_hand -- runs the direction-weight harness against the user's REAL
//! recorded `user_templates.ron` (read-only), sweeping the direction blend
//! weight, so the actual per-user confusions are visible and a weight can be
//! chosen from data instead of guessed. Loads via
//! `store::load(paths::templates_file())`; NEVER writes.
//!
//! Run: cargo run --release --bin measure_hand

#[cfg(windows)]
fn main() {
    use handwriting::config::RecognitionConfig;
    use handwriting::paths;
    use handwriting::recognizer::{eval, store};
    use std::collections::{BTreeMap, HashSet};

    fn tally(pairs: Vec<(String, String)>) -> Vec<((String, String), usize)> {
        let mut m: BTreeMap<(String, String), usize> = BTreeMap::new();
        for p in pairs {
            *m.entry(p).or_insert(0) += 1;
        }
        let mut v: Vec<_> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    }
    fn fmt(pairs: &[((String, String), usize)]) -> String {
        if pairs.is_empty() {
            return "(none)".into();
        }
        pairs.iter().map(|((t, w), n)| format!("{t}->{w}({n})")).collect::<Vec<_>>().join("  ")
    }

    let path = paths::templates_file();
    let samples = store::load(&path);
    let labels: HashSet<_> = samples.iter().map(|s| &s.label).collect();
    println!("templates: {}\n{} samples, {} labels\n", path.display(), samples.len(), labels.len());

    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for s in &samples {
        *counts.entry(s.label.clone()).or_insert(0) += 1;
    }
    let multi: Vec<_> = counts.iter().filter(|(_, &c)| c >= 2).map(|(l, _)| l.as_str()).collect();
    let single: Vec<_> = counts.iter().filter(|(_, &c)| c == 1).map(|(l, _)| l.as_str()).collect();
    println!(">=2 samples (leave-one-out works): {}", multi.join(" "));
    println!("1 sample  (leave-one-out skips):   {}\n", single.join(" "));

    let cfg = RecognitionConfig::default();
    let (reject, margin) = (cfg.reject_p, cfg.margin_p);
    const K: usize = 24;
    let weights = [0.0f32, 0.05, 0.10, 0.15, 0.25, 0.40];

    println!("=== LEAVE-ONE-OUT confusions (your real samples vs your OTHER samples; skips 1-sample labels) ===");
    for &w in &weights {
        let conf = tally(eval::top1_confusions_weighted(&samples, w));
        let n: usize = conf.iter().map(|(_, c)| c).sum();
        println!("  w={w:.2}  {n} confused:  {}", fmt(&conf));
    }

    println!("\n=== JITTERED-redraw confusions (all labels incl digits; k={K} per sample) ===");
    for &w in &weights {
        let conf = eval::confusion_pairs_weighted(&samples, w, K);
        let n: usize = conf.iter().map(|(_, c)| c).sum();
        let top: Vec<_> = conf.into_iter().take(14).collect();
        println!("  w={w:.2}  {n} confused:  {}", fmt(&top));
    }

    println!("\n=== FULL classify() pipeline (reject={reject:.2} margin={margin:.2}, jittered k={K}) ===");
    for &w in &weights {
        let (rej, mis) = eval::reject_rate_weighted(&samples, w, reject, margin, K);
        println!("  w={w:.2}  rejected(Unsure)={rej}  misclassified={mis}");
    }

    println!("\nshipped default direction_weight = {:.2}", cfg.direction_weight);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("measure_hand is windows-only (reads %APPDATA%\\TrackpadHandwriting)");
}
