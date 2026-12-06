//! Gold-set eval for triage clustering + mocked labels (issue #11).
//!
//! Pure metrics; no DB, LLM, or network. Run:
//! `cargo test -p suitrun triage_gold_eval -- --nocapture`

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use suitrun_api_types::RawFailure;

use crate::labeling::Label;
use crate::triage::signature_from_raw;

/// One human-labeled failure for clustering + label metrics.
#[derive(Debug, Clone, Deserialize)]
pub struct GoldItem {
    pub id: String,
    /// Expected cluster bucket (same key ⇒ same signature after normalize).
    pub cluster_key: String,
    pub raw_failure: RawFailure,
    #[serde(default)]
    pub log_snippet: Option<String>,
    #[serde(default)]
    pub history: Vec<GoldHistory>,
    /// Human ground truth.
    pub label: Label,
    /// Deterministic stand-in for a model prediction (CI; no LLM).
    pub mock_label: Label,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GoldHistory {
    pub status: String,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClusterMetrics {
    /// Weighted average of majority-`cluster_key` share per signature.
    pub purity: f64,
    /// Signatures that mix more than one `cluster_key`, over all non-empty signatures.
    pub signature_collision_rate: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LabelMetrics {
    pub accuracy: f64,
    pub per_class: BTreeMap<&'static str, f64>,
    /// `mock_label == flaky` where `label == product_bug`, over product_bug items.
    pub false_quarantine_rate: f64,
}

pub fn load_jsonl(text: &str) -> Result<Vec<GoldItem>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let item: GoldItem =
            serde_json::from_str(line).map_err(|e| format!("gold.jsonl line {}: {e}", i + 1))?;
        out.push(item);
    }
    if out.is_empty() {
        return Err("gold set is empty".into());
    }
    Ok(out)
}

pub fn load_jsonl_path(path: &Path) -> Result<Vec<GoldItem>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    load_jsonl(&text)
}

/// Signature per item; items without a fingerprint are skipped by callers that need one.
pub fn signatures(items: &[GoldItem]) -> Vec<(usize, String)> {
    items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| signature_from_raw(&it.raw_failure).map(|s| (i, s)))
        .collect()
}

pub fn cluster_metrics(items: &[GoldItem], sigs: &[(usize, String)]) -> ClusterMetrics {
    let mut by_sig: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for &(i, ref sig) in sigs {
        *by_sig
            .entry(sig.as_str())
            .or_default()
            .entry(items[i].cluster_key.as_str())
            .or_default() += 1;
    }
    if by_sig.is_empty() {
        return ClusterMetrics {
            purity: 0.0,
            signature_collision_rate: 0.0,
        };
    }
    let mut weighted = 0.0;
    let mut total = 0usize;
    let mut mixed = 0usize;
    for keys in by_sig.values() {
        let size: usize = keys.values().sum();
        let majority = keys.values().copied().max().unwrap_or(0);
        weighted += majority as f64;
        total += size;
        if keys.len() > 1 {
            mixed += 1;
        }
    }
    ClusterMetrics {
        purity: if total == 0 {
            0.0
        } else {
            weighted / total as f64
        },
        signature_collision_rate: mixed as f64 / by_sig.len() as f64,
    }
}

pub fn label_metrics(items: &[GoldItem]) -> LabelMetrics {
    let n = items.len().max(1) as f64;
    let correct = items.iter().filter(|it| it.mock_label == it.label).count();
    let mut per_class = BTreeMap::new();
    for class in [
        Label::ProductBug,
        Label::AutomationIssue,
        Label::Environment,
        Label::Flaky,
    ] {
        let subset: Vec<_> = items.iter().filter(|it| it.label == class).collect();
        let acc = if subset.is_empty() {
            0.0
        } else {
            subset.iter().filter(|it| it.mock_label == it.label).count() as f64
                / subset.len() as f64
        };
        per_class.insert(label_name(class), acc);
    }
    let product_bugs: Vec<_> = items
        .iter()
        .filter(|it| it.label == Label::ProductBug)
        .collect();
    let fq = if product_bugs.is_empty() {
        0.0
    } else {
        product_bugs
            .iter()
            .filter(|it| it.mock_label == Label::Flaky)
            .count() as f64
            / product_bugs.len() as f64
    };
    LabelMetrics {
        accuracy: correct as f64 / n,
        per_class,
        false_quarantine_rate: fq,
    }
}

fn label_name(l: Label) -> &'static str {
    match l {
        Label::ProductBug => "product_bug",
        Label::AutomationIssue => "automation_issue",
        Label::Environment => "environment",
        Label::Flaky => "flaky",
    }
}

/// Assert same `cluster_key` ⇒ same signature, and distinct keys do not collide.
pub fn assert_deterministic_clusters(items: &[GoldItem], sigs: &[(usize, String)]) {
    let mut key_to_sig: BTreeMap<&str, &str> = BTreeMap::new();
    for &(i, ref sig) in sigs {
        let key = items[i].cluster_key.as_str();
        if let Some(prev) = key_to_sig.insert(key, sig.as_str()) {
            assert_eq!(
                prev, sig,
                "cluster_key {key} has split signatures ({prev} vs {sig})"
            );
        }
    }
    let mut sig_to_key: BTreeMap<&str, &str> = BTreeMap::new();
    for (key, sig) in &key_to_sig {
        if let Some(other) = sig_to_key.insert(sig, key) {
            panic!("signature collision: {sig} maps to {other} and {key}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLD_JSONL: &str = include_str!("../../../testdata/triage-gold/gold.jsonl");

    #[test]
    fn triage_gold_eval() {
        let items = load_jsonl(GOLD_JSONL).expect("parse gold.jsonl");
        assert!(
            items.len() >= 10,
            "expected at least 10 gold items, got {}",
            items.len()
        );
        let sigs = signatures(&items);
        assert_eq!(sigs.len(), items.len(), "every gold item needs a signature");

        assert_deterministic_clusters(&items, &sigs);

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
}
