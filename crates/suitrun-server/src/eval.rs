//! Gold-set eval for triage clustering + mocked labels (issue #11).
//!
//! Pure metrics; no DB, LLM, or network. Run:
//! `cargo test -p suitrun triage_gold_eval -- --nocapture`
//!
//! Live model benchmark (issue #66), opt-in / ignored by default:
//! `SUITRUN_AI_MODEL=<id> cargo test -p suitrun triage_gold_eval_live -- --ignored --nocapture`

use std::collections::BTreeMap;
use std::time::Instant;

use serde_json::json;

use crate::config::AiConfig;
use crate::gold::{self, GoldItem};
use crate::labeling::{self, AdapterError, Label};
use crate::triage::{self, signature_from_raw};

#[derive(Debug, Clone, PartialEq)]
struct ClusterMetrics {
    /// Weighted average of majority-`cluster_key` share per signature.
    purity: f64,
    /// Signatures that mix more than one `cluster_key`, over all non-empty signatures.
    signature_collision_rate: f64,
}

/// Outcome of one gold item under a live (or mock) predictor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pred {
    /// Parsed + validated label.
    Ok(Label),
    /// JSON / schema decode failure (`AdapterError::Decode` or `MissingContent`).
    InvalidJson,
    /// Model JSON was valid but failed `validate_suggestion` after retry.
    ValidateFail,
}

#[derive(Debug, Clone, PartialEq)]
struct LabelMetrics {
    accuracy: f64,
    per_class: BTreeMap<Label, f64>,
    /// Predicted `flaky` where truth is `product_bug`, over product_bug items.
    false_quarantine_rate: f64,
    /// Share of items with JSON/schema decode failure (not HTTP, not validate).
    invalid_json_rate: f64,
    /// Share of items whose JSON decoded but failed evidence/confidence validation.
    validate_fail_rate: f64,
    /// Wall-clock request latencies in ms (empty for the offline mock eval).
    latency_ms: Vec<u64>,
}

impl LabelMetrics {
    fn latency_percentile(&self, p: f64) -> Option<u64> {
        if self.latency_ms.is_empty() {
            return None;
        }
        let mut sorted = self.latency_ms.clone();
        sorted.sort_unstable();
        let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
        Some(sorted[idx])
    }
}

fn ratio(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        num as f64 / den as f64
    }
}

fn signatures(items: &[GoldItem]) -> Vec<String> {
    items
        .iter()
        .map(|it| {
            signature_from_raw(&it.raw_failure)
                .unwrap_or_else(|| panic!("gold item {} has no signature", it.id))
        })
        .collect()
}

fn cluster_metrics(items: &[GoldItem], sigs: &[String]) -> ClusterMetrics {
    let mut by_sig: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for (it, sig) in items.iter().zip(sigs) {
        *by_sig
            .entry(sig.as_str())
            .or_default()
            .entry(it.cluster_key.as_str())
            .or_default() += 1;
    }
    let mut majority_sum = 0usize;
    let mut total = 0usize;
    let mut mixed = 0usize;
    for keys in by_sig.values() {
        let size: usize = keys.values().sum();
        majority_sum += keys.values().copied().max().unwrap_or(0);
        total += size;
        if keys.len() > 1 {
            mixed += 1;
        }
    }
    ClusterMetrics {
        purity: ratio(majority_sum, total),
        signature_collision_rate: ratio(mixed, by_sig.len()),
    }
}

fn label_metrics(truth_and_pred: &[(Label, Pred)], latency_ms: &[u64]) -> LabelMetrics {
    let n = truth_and_pred.len();
    let mut correct = 0usize;
    let mut class_total: BTreeMap<Label, usize> = BTreeMap::new();
    let mut class_ok: BTreeMap<Label, usize> = BTreeMap::new();
    let mut product_bugs = 0usize;
    let mut false_quarantine = 0usize;
    let mut invalid_json = 0usize;
    let mut validate_fail = 0usize;
    for &(truth, pred) in truth_and_pred {
        *class_total.entry(truth).or_default() += 1;
        match pred {
            Pred::Ok(p) if p == truth => {
                correct += 1;
                *class_ok.entry(truth).or_default() += 1;
            }
            Pred::Ok(_) => {}
            Pred::InvalidJson => invalid_json += 1,
            Pred::ValidateFail => validate_fail += 1,
        }
        if truth == Label::ProductBug {
            product_bugs += 1;
            if pred == Pred::Ok(Label::Flaky) {
                false_quarantine += 1;
            }
        }
    }
    let per_class = class_total
        .iter()
        .map(|(&label, &den)| {
            (
                label,
                ratio(class_ok.get(&label).copied().unwrap_or(0), den),
            )
        })
        .collect();
    LabelMetrics {
        accuracy: ratio(correct, n),
        per_class,
        false_quarantine_rate: ratio(false_quarantine, product_bugs),
        invalid_json_rate: ratio(invalid_json, n),
        validate_fail_rate: ratio(validate_fail, n),
        latency_ms: latency_ms.to_vec(),
    }
}

fn print_label_metrics(model: &str, n: usize, m: &LabelMetrics) {
    let p50 = m
        .latency_percentile(0.50)
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".into());
    let p95 = m
        .latency_percentile(0.95)
        .map(|v| v.to_string())
        .unwrap_or_else(|| "-".into());
    eprintln!("model={model} n={n}");
    eprintln!(
        "accuracy={:.3} false_quarantine={:.3} invalid_json={:.3} validate_fail={:.3} latency_ms_p50={p50} latency_ms_p95={p95}",
        m.accuracy, m.false_quarantine_rate, m.invalid_json_rate, m.validate_fail_rate
    );
    eprintln!("per_class={:?}", m.per_class);
}

/// Same `cluster_key` must share one signature (splits fail the build).
fn assert_same_key_same_sig(items: &[GoldItem], sigs: &[String]) {
    let mut key_to_sig: BTreeMap<&str, &str> = BTreeMap::new();
    for (it, sig) in items.iter().zip(sigs) {
        let key = it.cluster_key.as_str();
        if let Some(prev) = key_to_sig.insert(key, sig.as_str()) {
            assert_eq!(
                prev, sig,
                "cluster_key {key} has split signatures ({prev} vs {sig})"
            );
        }
    }
}

const GOLD_JSONL: &str = include_str!("../../../testdata/triage-gold/gold.jsonl");

/// Max gold false-quarantine rate allowed for shipping the opt-in quarantine policy (#67).
const FALSE_QUARANTINE_POLICY_MAX: f64 = 0.25;

/// Env var that names the model for the live gold benchmark (`#[ignore]`d by default).
const LIVE_MODEL_ENV: &str = "SUITRUN_AI_MODEL";

#[test]
fn triage_gold_eval() {
    let from_env = std::env::var(gold::GOLD_PATH_ENV).is_ok();
    let items = gold::load_gold_or_fallback(GOLD_JSONL).expect("parse gold.jsonl");
    // Committed fixture requires ≥10 items. Custom `SUITRUN_GOLD_PATH` exports may be smaller;
    // cluster gates still run. Label metrics skip rows without `mock_label`.
    if !from_env {
        assert!(
            items.len() >= 10,
            "expected at least 10 gold items, got {}",
            items.len()
        );
    }
    let sigs = signatures(&items);
    assert_same_key_same_sig(&items, &sigs);

    let clusters = cluster_metrics(&items, &sigs);
    assert!(
        (clusters.purity - 1.0).abs() < f64::EPSILON,
        "purity={:?}",
        clusters.purity
    );
    assert!(
        clusters.signature_collision_rate.abs() < f64::EPSILON,
        "collision={:?}",
        clusters.signature_collision_rate
    );

    let pairs: Vec<_> = items
        .iter()
        .filter_map(|it| it.mock_label.map(|m| (it.label, Pred::Ok(m))))
        .collect();
    // Built-in fixture must keep mock_label on every row (no silent shrink).
    if !from_env {
        assert_eq!(
            pairs.len(),
            items.len(),
            "committed gold fixture is missing mock_label on some rows"
        );
    }
    if pairs.is_empty() {
        eprintln!(
            "triage gold eval: n={} (no mock_label rows; label metrics skipped)",
            items.len()
        );
        return;
    }
    let labels = label_metrics(&pairs, &[]);
    // Fixture-tuned thresholds only apply to the committed gold set. Custom
    // `SUITRUN_GOLD_PATH` exports print the same metrics without failing them.
    if !from_env {
        assert!(labels.accuracy > 0.5 && labels.accuracy < 1.0, "{labels:?}");
        assert!(
            labels.false_quarantine_rate > 0.0,
            "fixture should include one false quarantine"
        );
        assert!(
            labels.false_quarantine_rate <= FALSE_QUARANTINE_POLICY_MAX,
            "false_quarantine_rate={:?} exceeds {}",
            labels.false_quarantine_rate,
            FALSE_QUARANTINE_POLICY_MAX
        );
        assert_eq!(labels.invalid_json_rate, 0.0);
        assert_eq!(labels.validate_fail_rate, 0.0);
    }

    eprintln!(
        "triage gold eval: n={} labeled={} clusters purity={:.3} collision={:.3}",
        items.len(),
        pairs.len(),
        clusters.purity,
        clusters.signature_collision_rate,
    );
    print_label_metrics("mock_label", pairs.len(), &labels);
}

fn pred_from_adapter(err: AdapterError) -> Pred {
    match err {
        AdapterError::Decode(_) | AdapterError::MissingContent => Pred::InvalidJson,
        AdapterError::Invalid(_) => Pred::ValidateFail,
        other => panic!("transport/AI error (not a metric): {other}"),
    }
}

#[tokio::test]
#[ignore = "set SUITRUN_AI_MODEL and run with --ignored; needs a live OpenAI-compatible endpoint"]
async fn triage_gold_eval_live() {
    assert!(
        std::env::var(LIVE_MODEL_ENV)
            .ok()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false),
        "{LIVE_MODEL_ENV} must name the model to benchmark"
    );
    let ai = AiConfig {
        enabled: true,
        ..AiConfig::from_env()
    };

    let items = gold::load_gold_or_fallback(GOLD_JSONL).expect("parse gold.jsonl");
    crate::tls::ensure_crypto_provider();
    let http = reqwest::Client::new();
    let mut pairs = Vec::with_capacity(items.len());
    let mut latencies = Vec::with_capacity(items.len());

    for it in &items {
        let signature = signature_from_raw(&it.raw_failure)
            .unwrap_or_else(|| panic!("gold item {} has no signature", it.id));
        let representative = triage::representative_text(&it.raw_failure);
        let user = labeling::label_user_prompt(&signature, 1, &json!({}), &representative, &[]);
        let failure_text = labeling::label_failure_text(&representative, &[]);
        let started = Instant::now();
        let pred = match labeling::suggest_validated(&http, &ai, &user, &failure_text).await {
            Ok((suggestion, _)) => Pred::Ok(suggestion.label),
            Err(e) => pred_from_adapter(e),
        };
        let ms = started.elapsed().as_millis() as u64;
        eprintln!(
            "item={} truth={:?} pred={pred:?} latency_ms={ms}",
            it.id, it.label
        );
        pairs.push((it.label, pred));
        latencies.push(ms);
    }

    let metrics = label_metrics(&pairs, &latencies);
    print_label_metrics(&ai.model, items.len(), &metrics);
}
