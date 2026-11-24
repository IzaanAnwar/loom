//! WI-4: KPIs. Grouping by person is refused.

use clap::Args;

use crate::cli::app::{App, Out};
use crate::error::Result;
use crate::kpi::{self, KpiBy, KpiReport};

#[derive(Debug, Args)]
pub struct KpiArgs {
    /// `v3`: the v3 targets re-measured over --days, each with its source query (CER-490).
    #[arg(value_parser = ["v3"])]
    pub what: Option<String>,
    #[arg(long, default_value_t = 7)]
    pub days: u32,
    #[arg(long, default_value = "30d")]
    pub window: String,
    /// repo, area, agent_type or week. Never a person.
    #[arg(long, value_parser = parse_by)]
    pub by: Option<KpiBy>,
}

fn parse_by(s: &str) -> std::result::Result<KpiBy, String> {
    KpiBy::parse(s).map_err(|e| e.message)
}

pub fn run(app: &mut App, args: KpiArgs) -> Result<Out> {
    if args.what.as_deref() == Some("v3") {
        let (owner, now) = (app.cfg.me.id.clone(), app.clock.now());
        let v = kpi::v3::measure(app.db.path(), &owner, now, args.days)?;
        let mut lines = vec![format!("v3 targets over the last {} days (since {})", v.days, v.since)];
        for t in &v.targets {
            let value = match (t.value, &t.note) {
                (Some(x), _) => format!("{x:.2} {}", t.unit),
                (None, Some(n)) => n.clone(),
                (None, None) => "-".into(),
            };
            lines.push(format!("  {:<44} {value} (goal {})", t.target, t.goal));
        }
        let views: Vec<String> = v.page_views.iter().map(|(p, n)| format!("{p} {n}")).collect();
        lines.push(format!(
            "  board page views: {}",
            if views.is_empty() { "none recorded".into() } else { views.join(", ") }
        ));
        return Out::new(&v, lines.join("\n"));
    }
    let report = app.read(|r, ctx| kpi::report(r, ctx.cfg, ctx.now, &args.window, args.by))?;
    Out::new(&report, text(&report))
}

fn text(r: &KpiReport) -> String {
    let mut out = format!("KPIs over {} (since {}), {} releases recorded\n", r.window, r.since, r.releases);
    for k in &r.kpis {
        let shown = |v: &kpi::KpiValue| match v.value {
            Some(x) => format!("{} (n={})", human(x, k.unit), v.n),
            None => format!("- (n={})", v.n),
        };
        match &k.reason {
            Some(why) => out.push_str(&format!("  {:<44} {why}\n", k.label)),
            None => out.push_str(&format!("  {:<44} {}\n", k.label, shown(&k.total))),
        }
        for g in &k.groups {
            out.push_str(&format!("      {:<40} {}\n", g.key, shown(g)));
        }
    }
    out
}

fn human(x: f64, unit: kpi::Unit) -> String {
    match unit {
        kpi::Unit::Seconds if x >= 86_400.0 => format!("{:.1}d", x / 86_400.0),
        kpi::Unit::Seconds if x >= 3600.0 => format!("{:.1}h", x / 3600.0),
        kpi::Unit::Seconds if x >= 60.0 => format!("{:.0}m", x / 60.0),
        kpi::Unit::Seconds => format!("{x:.0}s"),
        kpi::Unit::Ratio => format!("{}%", grouped(x * 100.0)),
        kpi::Unit::Tokens if x >= 1e6 => format!("{:.1}M tokens", x / 1e6),
        kpi::Unit::Tokens if x >= 1e3 => format!("{:.1}k tokens", x / 1e3),
        kpi::Unit::Tokens => format!("{} tokens", grouped(x)),
        kpi::Unit::Count => grouped(x),
        kpi::Unit::PerItem => format!("{:.2} per item", if x.abs() < 0.005 { 0.0 } else { x }),
        kpi::Unit::PerWeek => format!("{:.2} a week", if x.abs() < 0.005 { 0.0 } else { x }),
    }
}

/// A whole number with thousands grouped, never "-0".
fn grouped(x: f64) -> String {
    let n = x.round() as i64;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_with_units_and_grouping() {
        assert_eq!(human(6_840_402.0, kpi::Unit::Tokens), "6.8M tokens");
        assert_eq!(human(-0.0, kpi::Unit::Count), "0");
        assert_eq!(human(12_345.0, kpi::Unit::Count), "12,345");
        assert_eq!(human(-0.0, kpi::Unit::Ratio), "0%");
        assert_eq!(human(0.5, kpi::Unit::PerWeek), "0.50 a week");
    }
}
