//! Gold-set eval for triage clustering + mocked labels (issue #11).
//!
//! Pure metrics; no DB, LLM, or network. Run:
//! `cargo test -p suitrun triage_gold_eval -- --nocapture`
//!
//! Live model benchmark (issue #66), opt-in / ignored by default:
//! `SUITRUN_AI_MODEL=<id> cargo test -p suitrun triage_gold_eval_live -- --ignored --nocapture`

use std::collections::BTreeMap;
use std::time::Instant;

use serde::Deserialize;
use serde_json::json;
use suitrun_api_types::RawFailure;

use crate::config::AiConfig;
use crate::labeling::{self, Label, LabelSuggestion};
use crate::triage::{self, signature_from_raw};

#[derive(Debug, Clone, Deserialize)]
struct GoldItem {
    id: String,
    /// Expected cluster bucket (same key ⇒ same signature after normalize).
    cluster_key: String,
    raw_failure: RawFailure,
    /// Human ground truth.
    label: Label,
    /// Deterministic stand-in for a model prediction (CI; no LLM).
    mock_label: Label,
}

#[derive(Debug, Clone, PartialEq)]
struct ClusterMetrics {
    /// Weighted average of majority-`cluster_key` share per signature.
    purity: f64,
    /// Signatures that mix more than one `cluster_key`, over all non-empty signatures.
    signature_collision_rate: f64,
}

#[derive(Debug, Clone, PartialEq)]
struct LabelMetrics {
    accuracy: f64,
    per_class: BTreeMap<Label, f64>,
    /// Predicted `flaky` where truth is `product_bug`, over product_bug items with a prediction.
    false_quarantine_rate: f64,
    /// Share of items with no usable label (HTTP / JSON / validate failure).
    invalid_json_rate: f64,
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
        Some(sorted[idx.min(sorted.len() - 1)])
    }
}

fn ratio(num: usize, den: usize) -> f64 {
    if den == 0 {
        0.0
    } else {
        num as f64 / den as f64
    }
}

fn load_jsonl(text: &str) -> Result<Vec<GoldItem>, String> {
    text.lines()
        .enumerate()
        .map(|(i, line)| (i, line.trim()))
        .filter(|(_, line)| !line.is_empty())
        .map(|(i, line)| {
            serde_json::from_str(line).map_err(|e| format!("gold.jsonl line {}: {e}", i + 1))
        })
        .collect()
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

/// `pred = None` means invalid / unusable model output for that item.
fn label_metrics(truth_and_pred: &[(Label, Option<Label>)], latency_ms: &[u64]) -> LabelMetrics {
    let mut correct = 0usize;
    let mut class_total: BTreeMap<Label, usize> = BTreeMap::new();
    let mut class_ok: BTreeMap<Label, usize> = BTreeMap::new();
    let mut product_bugs = 0usize;
    let mut false_quarantine = 0usize;
    let mut invalid = 0usize;
    for &(truth, pred) in truth_and_pred {
        *class_total.entry(truth).or_default() += 1;
        match pred {
            Some(p) if p == truth => {
                correct += 1;
                *class_ok.entry(truth).or_default() += 1;
            }
            Some(_) => {}
            None => invalid += 1,
        }
        if truth == Label::ProductBug {
            product_bugs += 1;
            if pred == Some(Label::Flaky) {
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
        accuracy: ratio(correct, truth_and_pred.len()),
        per_class,
        false_quarantine_rate: ratio(false_quarantine, product_bugs),
        invalid_json_rate: ratio(invalid, truth_and_pred.len()),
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
        "accuracy={:.3} false_quarantine={:.3} invalid_json={:.3} latency_ms_p50={p50} latency_ms_p95={p95}",
        m.accuracy, m.false_quarantine_rate, m.invalid_json_rate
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
    let items = load_jsonl(GOLD_JSONL).expect("parse gold.jsonl");
    assert!(
        items.len() >= 10,
        "expected at least 10 gold items, got {}",
        items.len()
    );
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
        .map(|it| (it.label, Some(it.mock_label)))
        .collect();
    let labels = label_metrics(&pairs, &[]);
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

    eprintln!(
        "triage gold eval: n={} clusters purity={:.3} collision={:.3}",
        items.len(),
        clusters.purity,
        clusters.signature_collision_rate,
    );
    print_label_metrics("mock_label", items.len(), &labels);
}

fn gold_user_prompt(signature: &str, representative: &str) -> String {
    format!(
        "signature: {signature}\ncluster_size: 1\nflake_stats: {{}}\nrepresentative:\n{representative}\n"
    )
}

/// One live label attempt with the production retry-on-validate path.
async fn predict_one(
    http: &reqwest::Client,
    ai: &AiConfig,
    user: &str,
    failure_text: &str,
) -> (Option<Label>, u64) {
    let started = Instant::now();
    let mut retried = false;
    let pred = loop {
        match labeling::chat_json::<LabelSuggestion>(http, ai, labeling::LABEL_SYSTEM, json!(user))
            .await
        {
            Ok((suggestion, _)) => match labeling::validate_suggestion(&suggestion, failure_text) {
                Ok(()) => break Some(suggestion.label),
                Err(e) if !retried => {
                    eprintln!("validate retry: {e}");
                    retried = true;
                    continue;
                }
                Err(e) => {
                    eprintln!("validate failed: {e}");
                    break None;
                }
            },
            Err(e) => {
                eprintln!("adapter error: {e}");
                break None;
            }
        }
    };
    (pred, started.elapsed().as_millis() as u64)
}

#[tokio::test]
#[ignore = "set SUITRUN_AI_MODEL and run with --ignored; needs a live OpenAI-compatible endpoint"]
async fn triage_gold_eval_live() {
    let model = std::env::var(LIVE_MODEL_ENV).unwrap_or_default();
    let model = model.trim();
    assert!(
        !model.is_empty(),
        "{LIVE_MODEL_ENV} must name the model to benchmark"
    );

    let base_url = std::env::var("SUITRUN_AI_BASE_URL")
        .ok()
        .map(|u| u.trim().trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| AiConfig::default().base_url);
    let timeout = std::env::var("SUITRUN_AI_TIMEOUT_SECS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(|secs| std::time::Duration::from_secs(secs.max(1)))
        .unwrap_or_else(|| AiConfig::default().timeout);
    let api_key = std::env::var("SUITRUN_AI_API_KEY")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty());
    let ai = AiConfig {
        enabled: true,
        base_url,
        model: model.to_string(),
        timeout,
        api_key,
        ..AiConfig::default()
    };

    let items = load_jsonl(GOLD_JSONL).expect("parse gold.jsonl");
    crate::tls::ensure_crypto_provider();
    let http = reqwest::Client::new();
    let mut pairs = Vec::with_capacity(items.len());
    let mut latencies = Vec::with_capacity(items.len());

    for it in &items {
        let signature = signature_from_raw(&it.raw_failure)
            .unwrap_or_else(|| panic!("gold item {} has no signature", it.id));
        let representative = triage::representative_text(&it.raw_failure);
        let user = gold_user_prompt(&signature, &representative);
        let (pred, ms) = predict_one(&http, &ai, &user, &representative).await;
        eprintln!(
            "item={} truth={:?} pred={:?} latency_ms={ms}",
            it.id, it.label, pred
        );
        pairs.push((it.label, pred));
        latencies.push(ms);
    }

    let metrics = label_metrics(&pairs, &latencies);
    print_label_metrics(model, items.len(), &metrics);
}
