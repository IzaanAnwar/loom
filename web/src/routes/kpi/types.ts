// The shapes of `GET /api/kpi` (loom/src/kpi/mod.rs; fixture loom/fixtures/cli/kpi.json).

export type KpiBy = 'repo' | 'area' | 'agent_type' | 'week';
export type KpiClass = 'delivery' | 'quality' | 'agent' | 'human_load' | 'economics';
export type Unit = 'seconds' | 'count' | 'ratio' | 'per_item' | 'tokens' | 'per_week';
export type Stat = 'median' | 'mean' | 'count' | 'max' | 'per_week';

export interface KpiValue {
  key: string;
  value: number | null;
  p90: number | null;
  n: number;
}

export interface Kpi {
  id: string;
  class: KpiClass;
  label: string;
  unit: Unit;
  stat: Stat;
  shown: boolean;
  reason: string | null;
  total: KpiValue;
  groups: KpiValue[];
}

export interface KpiReport {
  at: string;
  window: string;
  since: string;
  by: KpiBy | null;
  releases: number;
  kpis: Kpi[];
}
