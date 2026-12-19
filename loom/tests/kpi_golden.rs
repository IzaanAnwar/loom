//! Golden KPIs from a seeded dataset (`fixtures/kpi/seed.json`). Expected values were worked out by hand
//! (see the asserts); the golden files pin the whole report. `LOOM_BLESS=1` rewrites the golden files.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use loom::config::Config;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::kpi::{Dataset, KpiBy, KpiReport, compute};

fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(rel)
}

fn report(by: Option<KpiBy>) -> KpiReport {
    let seed: Value = serde_json::from_str(&std::fs::read_to_string(fixture("kpi/seed.json")).unwrap()).unwrap();
    let data: Dataset = serde_json::from_value(seed["data"].clone()).unwrap();
    let now = seed["now"].as_str().unwrap().parse().unwrap();
    let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
    compute(&data, &cfg, now, "30d", Duration::from_secs(30 * 86_400), by)
}

fn golden(rel: &str, got: &KpiReport) {
    let path = fixture(rel);
    let got = serde_json::to_value(got).unwrap();
    if std::env::var_os("LOOM_BLESS").is_some() {
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
    }
    let want: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(got, want, "{rel} differs; rerun with LOOM_BLESS=1 after checking the change");
}

fn total(r: &KpiReport, id: &str) -> (Option<f64>, Option<f64>, u32) {
    let k = r.kpis.iter().find(|k| k.id == id).unwrap_or_else(|| panic!("no KPI {id}"));
    (k.total.value, k.total.p90, k.total.n)
}

#[test]
fn every_v0_kpi_matches_the_hand_worked_values() {
    let r = report(None);
    let h = 3600.0;
    assert_eq!(total(&r, "lead_time_merged"), (Some(67.0 * h), Some(78.0 * h), 2));
    assert_eq!(total(&r, "lead_time_done"), (Some(76.5 * h), Some(81.0 * h), 2));
    assert_eq!(total(&r, "cycle_todo"), (Some(h), Some(24.0 * h), 3));
    assert_eq!(total(&r, "cycle_in_progress"), (Some(35.5 * h), Some(49.0 * h), 4));
    assert_eq!(total(&r, "cycle_in_review"), (Some(24.0 * h), Some(33.0 * h), 3));
    assert_eq!(total(&r, "review_wait"), (Some(2.0 * h), Some(27.0 * h), 4));
    assert_eq!(total(&r, "ci_duration"), (Some(720.0), Some(1800.0), 3));
    assert_eq!(total(&r, "reopened"), (Some(1.0), None, 1));
    assert_eq!(total(&r, "e2e_failures"), (Some(0.667), None, 3));
    assert!(r.kpis.iter().all(|k| k.id != "first_pass_acceptance"), "GitHub rounds aren't review quality (ITEM-222)");
    assert_eq!(total(&r, "retry_rate"), (Some(0.286), None, 7));
    assert_eq!(total(&r, "escalations_per_run"), (Some(0.25), None, 8), "sessions ask too (ITEM-490)");
    assert_eq!(total(&r, "runs_lost").0, Some(1.0));
    assert_eq!(total(&r, "runs_killed").0, Some(1.0));
    assert_eq!(total(&r, "runs_interrupted").0.map(f64::to_bits), Some(0.0f64.to_bits()), "0, not -0");
    assert_eq!(total(&r, "decisions_open").0, Some(2.0));
    assert_eq!(total(&r, "decision_answer_time"), (Some(2.0 * h), Some(2.0 * h), 1));
    assert_eq!(total(&r, "decision_oldest_wait").0, Some(26.0 * h));
    assert_eq!(total(&r, "gates_waiting").0, Some(1.0));
    assert_eq!(total(&r, "owner_review_queue").0, Some(1.0), "the seed's PR awaiting the owner is the owner's own");
    assert_eq!(total(&r, "tokens_per_run"), (Some(75_000.0), Some(120_000.0), 5));
    assert_eq!(total(&r, "tokens_per_merged_item"), (Some(195_000.0), None, 2));
    for id in ["lead_time_prod", "releases_per_week", "change_failure_rate"] {
        let k = r.kpis.iter().find(|k| k.id == id).unwrap();
        assert!(!k.shown && k.total.value.is_none(), "{id} must wait for releases");
        assert!(k.reason.as_deref().unwrap().contains("(1 so far)"));
    }
}

#[test]
fn groups_split_by_repo_agent_type_area_and_week() {
    let r = report(Some(KpiBy::Repo));
    let lead = r.kpis.iter().find(|k| k.id == "lead_time_merged").unwrap();
    let keys: Vec<_> = lead.groups.iter().map(|g| (g.key.as_str(), g.value)).collect();
    assert_eq!(keys, vec![("acme-app", Some(280_800.0)), ("acme-cert-manager", Some(201_600.0))]);
    let wait = r.kpis.iter().find(|k| k.id == "owner_review_queue").unwrap();
    assert_eq!(wait.groups.iter().map(|g| g.value).sum::<Option<f64>>(), Some(1.0));

    let r = report(Some(KpiBy::AgentType));
    let retry = r.kpis.iter().find(|k| k.id == "retry_rate").unwrap();
    let keys: Vec<_> = retry.groups.iter().map(|g| (g.key.as_str(), g.value, g.n)).collect();
    assert_eq!(keys, vec![("builder", Some(0.333), 6), ("reviewer", Some(0.0), 1)]);

    let r = report(Some(KpiBy::Week));
    let merged = r.kpis.iter().find(|k| k.id == "e2e_failures").unwrap();
    let weeks: Vec<_> = merged.groups.iter().map(|g| (g.key.as_str(), g.n)).collect();
    assert_eq!(weeks, vec![("2026-W44", 2), ("2026-W45", 1)]);
}

#[test]
fn golden_reports() {
    golden("cli/kpi.json", &report(Some(KpiBy::Repo)));
    golden("kpi/report-all.json", &report(None));
    golden("kpi/report-area.json", &report(Some(KpiBy::Area)));
    golden("kpi/report-agent-type.json", &report(Some(KpiBy::AgentType)));
    golden("kpi/report-week.json", &report(Some(KpiBy::Week)));
}
