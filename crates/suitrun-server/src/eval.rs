//! Gold-set eval for triage clustering + mocked labels (issue #11).
//!
//! Pure metrics; no DB, LLM, or network. Run:
//! `cargo test -p suitrun triage_gold_eval -- --nocapture`
//!
//! `gold_false_quarantine_rate` / `policy_enable_allowed` gate opt-in quarantine (#67).

use std::collections::BTreeMap;

use serde::Deserialize;
use suitrun_api_types::RawFailure;

use crate::labeling::Label;
#[cfg(test)]
use crate::triage::signature_from_raw;

/// Max gold false-quarantine rate allowed before enabling project quarantine policy.
pub const FALSE_QUARANTINE_POLICY_MAX: f64 = 0.25;

const GOLD_JSONL: &str = include_str!("../../../testdata/triage-gold/gold.jsonl");

/// False-quarantine rate on the committed gold set (share of product_bug mocked as flaky).
pub fn gold_false_quarantine_rate() -> f64 {
    let items = load_jsonl(GOLD_JSONL).expect("parse gold.jsonl");
    label_metrics(&items).false_quarantine_rate
}

pub fn policy_enable_allowed(false_quarantine_rate: f64) -> bool {
    false_quarantine_rate <= FALSE_QUARANTINE_POLICY_MAX
}

#[derive(Debug, Clone, Deserialize)]
struct GoldItem {
    #[cfg_attr(not(test), allow(dead_code))]
    id: String,
    #[cfg_attr(not(test), allow(dead_code))]
    cluster_key: String,
    #[cfg_attr(not(test), allow(dead_code))]
    raw_failure: RawFailure,
    label: Label,
    mock_label: Label,
}

#[derive(Debug, Clone, PartialEq)]
struct LabelMetrics {
    accuracy: f64,
    per_class: BTreeMap<Label, f64>,
    /// `mock_label == flaky` where `label == product_bug`, over product_bug items.
    false_quarantine_rate: f64,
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

fn label_metrics(items: &[GoldItem]) -> LabelMetrics {
    let mut correct = 0usize;
    let mut class_total: BTreeMap<Label, usize> = BTreeMap::new();
    let mut class_ok: BTreeMap<Label, usize> = BTreeMap::new();
    let mut product_bugs = 0usize;
    let mut false_quarantine = 0usize;
    for it in items {
        *class_total.entry(it.label).or_default() += 1;
        if it.mock_label == it.label {
            correct += 1;
            *class_ok.entry(it.label).or_default() += 1;
        }
        if it.label == Label::ProductBug {
            product_bugs += 1;
            if it.mock_label == Label::Flaky {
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
        accuracy: ratio(correct, items.len()),
        per_class,
        false_quarantine_rate: ratio(false_quarantine, product_bugs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    struct ClusterMetrics {
        purity: f64,
        signature_collision_rate: f64,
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

        let labels = label_metrics(&items);
        assert!(labels.accuracy > 0.5 && labels.accuracy < 1.0, "{labels:?}");
        assert!(
            labels.false_quarantine_rate > 0.0,
            "fixture should include one false quarantine"
        );
        assert!(
            policy_enable_allowed(labels.false_quarantine_rate),
            "gold false_quarantine_rate {:.3} must stay <= {} to enable quarantine policy",
            labels.false_quarantine_rate,
            FALSE_QUARANTINE_POLICY_MAX
        );

        eprintln!(
            "triage gold eval: n={} clusters purity={:.3} collision={:.3} label_acc={:.3} false_quarantine={:.3} per_class={:?}",
            items.len(),
            clusters.purity,
            clusters.signature_collision_rate,
            labels.accuracy,
            labels.false_quarantine_rate,
            labels.per_class
        );
    }

    #[test]
    fn policy_gate_rejects_high_false_quarantine() {
        assert!(policy_enable_allowed(0.0));
        assert!(policy_enable_allowed(FALSE_QUARANTINE_POLICY_MAX));
        assert!(!policy_enable_allowed(FALSE_QUARANTINE_POLICY_MAX + 0.01));
    }
}
