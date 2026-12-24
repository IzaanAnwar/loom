//! The ops that take the page from one town state to the next, and `apply`, which plays them back: `apply(a,
//! diff(a, b)) == b` is the feed's whole promise.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::view::*;

type Fields = Map<String, Value>;

fn fields<T: Serialize>(v: &T) -> Fields {
    match serde_json::to_value(v) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// The fields of `new` that differ from `old`; a field `new` dropped is sent as null.
fn changed(old: &Fields, new: &Fields, skip: &[&str]) -> Fields {
    let mut out = Map::new();
    for (k, v) in new {
        if !skip.contains(&k.as_str()) && old.get(k) != Some(v) {
            out.insert(k.clone(), v.clone());
        }
    }
    for k in old.keys() {
        if !skip.contains(&k.as_str()) && !new.contains_key(k) {
            out.insert(k.clone(), Value::Null);
        }
    }
    out
}

fn patched<T: Serialize + DeserializeOwned>(v: &T, f: &Fields) -> Option<T> {
    let mut m = fields(v);
    for (k, x) in f {
        if x.is_null() {
            m.remove(k);
        } else {
            m.insert(k.clone(), x.clone());
        }
    }
    serde_json::from_value(Value::Object(m)).ok()
}

pub fn diff(old: &State, new: &State) -> Vec<Op> {
    let mut ops = Vec::new();
    for (id, d) in &new.districts {
        if old.districts.get(id) != Some(d) {
            ops.push(Op::Dist { d: d.clone() });
        }
    }
    for id in old.districts.keys().filter(|id| !new.districts.contains_key(*id)) {
        ops.push(Op::DistDel { id: id.clone() });
    }
    for (id, r) in &new.residents {
        match old.residents.get(id) {
            None => ops.push(Op::ResAdd { r: Box::new(r.clone()) }),
            Some(was) if was != r => {
                let f = changed(&fields(was), &fields(r), &["lot", "district"]);
                if !f.is_empty() {
                    ops.push(Op::ResPatch { id: id.clone(), f });
                }
                if was.lot != r.lot || was.district != r.district {
                    ops.push(Op::Lot {
                        id: id.clone(),
                        district: r.district.clone(),
                        x: r.lot.map(|l| l.x),
                        z: r.lot.map(|l| l.z),
                        pinned: r.lot.is_some_and(|l| l.pinned),
                    });
                }
            }
            Some(_) => {}
        }
    }
    for id in old.residents.keys().filter(|id| !new.residents.contains_key(*id)) {
        let why = if new.plaques.contains_key(id) { Gone::Retired } else { Gone::Gone };
        ops.push(Op::ResDel { id: id.clone(), why });
    }
    for (id, b) in &new.blocks {
        match old.blocks.get(id) {
            None => ops.push(Op::BlkAdd { b: Box::new(b.clone()) }),
            Some(was) if was != b => {
                ops.push(Op::BlkPatch { id: id.clone(), f: changed(&fields(was), &fields(b), &[]) });
            }
            Some(_) => {}
        }
    }
    for id in old.blocks.keys().filter(|id| !new.blocks.contains_key(*id)) {
        ops.push(Op::BlkDel { id: id.clone(), why: Ended::Resolved });
    }
    for (key, l) in &new.letters {
        if old.letters.get(key) != Some(l) {
            ops.push(Op::Mail { m: l.clone() });
        }
    }
    for (id, to) in old.letters.keys().filter(|k| !new.letters.contains_key(*k)) {
        ops.push(Op::MailDel { id: id.clone(), to: to.clone() });
    }
    for (id, p) in &new.plaques {
        if old.plaques.get(id) != Some(p) {
            ops.push(Op::Plaque { p: p.clone() });
        }
    }
    for id in old.plaques.keys().filter(|id| !new.plaques.contains_key(*id)) {
        ops.push(Op::PlaqueDel { id: id.clone() });
    }
    for (id, p) in &new.yard {
        if old.yard.get(id) != Some(p) {
            ops.push(Op::Yard { p: p.clone() });
        }
    }
    for id in old.yard.keys().filter(|id| !new.yard.contains_key(*id)) {
        ops.push(Op::YardDel { id: id.clone() });
    }
    if old.hall != new.hall {
        ops.push(Op::Hall { h: new.hall.clone() });
    }
    let s = changed(&fields(&old.summary), &fields(&new.summary), &[]);
    if !s.is_empty() {
        ops.push(Op::Sum { s });
    }
    ops
}

/// Plays `ops` onto `state`, as the page does.
pub fn apply(state: &mut State, ops: &[Op]) {
    for op in ops {
        match op {
            Op::Dist { d } => {
                state.districts.insert(d.id.clone(), d.clone());
            }
            Op::DistDel { id } => {
                state.districts.remove(id);
            }
            Op::ResAdd { r } => {
                state.residents.insert(r.id.clone(), (**r).clone());
            }
            Op::ResPatch { id, f } => {
                if let Some(r) = state.residents.get(id).and_then(|r| patched(r, f)) {
                    state.residents.insert(id.clone(), r);
                }
            }
            Op::ResDel { id, .. } => {
                state.residents.remove(id);
            }
            Op::Lot { id, district, x, z, pinned } => {
                if let Some(r) = state.residents.get_mut(id) {
                    r.district = district.clone();
                    r.lot = x.zip(*z).map(|(x, z)| Lot { x, z, pinned: *pinned });
                }
            }
            Op::BlkAdd { b } => {
                state.blocks.insert(b.id.clone(), (**b).clone());
            }
            Op::BlkPatch { id, f } => {
                if let Some(b) = state.blocks.get(id).and_then(|b| patched(b, f)) {
                    state.blocks.insert(id.clone(), b);
                }
            }
            Op::BlkDel { id, .. } => {
                state.blocks.remove(id);
            }
            Op::Mail { m } => {
                state.letters.insert((m.id.clone(), m.to.clone()), m.clone());
            }
            Op::MailDel { id, to } => {
                state.letters.remove(&(id.clone(), to.clone()));
            }
            Op::Plaque { p } => {
                state.plaques.insert(p.id.clone(), p.clone());
            }
            Op::PlaqueDel { id } => {
                state.plaques.remove(id);
            }
            Op::Yard { p } => {
                state.yard.insert(p.id.clone(), p.clone());
            }
            Op::YardDel { id } => {
                state.yard.remove(id);
            }
            Op::Hall { h } => state.hall = h.clone(),
            Op::Sum { s } => {
                if let Some(sum) = patched(&state.summary, s) {
                    state.summary = sum;
                }
            }
            Op::Cue { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Ts;

    fn resident(id: &str, status: Status) -> ResidentView {
        ResidentView {
            id: id.into(),
            kind: ResidentKind::Session,
            name: id.into(),
            full_name: id.into(),
            handle: id.into(),
            role: None,
            runtime: Some("claude".into()),
            parent: None,
            district: "loom".into(),
            lot: Some(Lot { x: 1.0, z: 2.0, pinned: false }),
            seat: None,
            status,
            since: None,
            action: Some("editing a.rs".into()),
            action_at: None,
            work: None,
            needs_you: Some(2),
            letters: None,
            block: None,
            look_seed: 7,
        }
    }

    fn state(rs: Vec<ResidentView>, need_you: u32) -> State {
        State {
            summary: Summary { homes: rs.len() as u32, need_you, ..Default::default() },
            residents: rs.into_iter().map(|r| (r.id.clone(), r)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn applying_the_diff_gives_the_new_state() {
        let a = state(vec![resident("kai", Status::Busy), resident("ren", Status::Idle)], 2);
        let mut kai = resident("kai", Status::Idle);
        kai.action = None;
        kai.needs_you = None;
        kai.lot = Some(Lot { x: 9.0, z: 2.0, pinned: true });
        let b = state(vec![kai, resident("sora", Status::Busy)], 0);
        let mut page = a.clone();
        let ops = diff(&a, &b);
        apply(&mut page, &ops);
        assert_eq!(page, b, "{ops:?}");
        assert!(ops.iter().any(|o| matches!(o, Op::Lot { pinned: true, .. })), "a moved home is a lot op");
        assert!(diff(&b, &b).is_empty(), "no change, no ops");
    }

    #[test]
    fn a_home_that_loses_its_lot_has_none_on_the_page() {
        let a = state(vec![resident("kai", Status::Busy)], 0);
        let mut kai = resident("kai", Status::Busy);
        kai.lot = None;
        let b = state(vec![kai], 0);
        let ops = diff(&a, &b);
        let lot = ops.iter().find(|o| matches!(o, Op::Lot { .. })).expect("a lot op");
        let wire = serde_json::to_value(lot).unwrap();
        assert!(wire["x"].is_null() && wire["z"].is_null(), "no lot is null on the wire, never (0,0): {wire}");
        let mut page = a.clone();
        apply(&mut page, &ops);
        assert_eq!(page, b);
    }

    #[test]
    fn a_dropped_count_is_sent_as_null() {
        let a = state(vec![resident("kai", Status::Busy)], 2);
        let mut kai = resident("kai", Status::Busy);
        kai.needs_you = None;
        let b = state(vec![kai], 0);
        let ops = diff(&a, &b);
        let patch = ops.iter().find_map(|o| match o {
            Op::ResPatch { f, .. } => Some(f.clone()),
            _ => None,
        });
        assert_eq!(patch.unwrap().get("needs_you"), Some(&Value::Null), "the page lowers the hand to nothing");
        let _ = Ts::from_unix_ms(0);
    }

    fn block(holder: Option<&str>) -> BlockView {
        BlockView {
            id: "disk".into(),
            kind: BlockKind::Disk,
            title: "Disk is low".into(),
            stops: vec!["kai".into()],
            holder: holder.map(str::to_string),
            caused_by: None,
            root: "disk".into(),
            since: Ts::from_unix_ms(0),
            severity: Severity::Stops,
            blast: Blast { residents: 1, stopped: 1, since: 0 },
            district: None,
            facts: vec![],
            clears: vec![],
        }
    }

    /// Every patch (`res~`, `blk~`, `sum`) sends a field its view dropped as null on the wire, and the page removes it.
    #[test]
    fn every_patch_sends_a_dropped_field_as_null() {
        let mut a = state(vec![resident("kai", Status::Busy)], 2);
        a.summary.disk_free_gb = Some(3.5);
        a.blocks.insert("disk".into(), block(Some("kai")));
        let mut b = a.clone();
        b.residents.get_mut("kai").unwrap().action = None;
        b.summary.disk_free_gb = None;
        b.blocks.insert("disk".into(), block(None));
        let ops = diff(&a, &b);
        let wire: Vec<Value> = ops.iter().map(|o| serde_json::to_value(o).unwrap()).collect();
        let find = |op: &str| wire.iter().find(|w| w["op"] == op).cloned().unwrap_or_else(|| panic!("{op}: {wire:?}"));
        assert!(find("res~")["f"]["action"].is_null() && find("res~")["f"].get("action").is_some());
        assert!(find("blk~")["f"].get("holder").is_some_and(Value::is_null), "{wire:?}");
        assert!(find("sum")["s"].get("disk_free_gb").is_some_and(Value::is_null), "{wire:?}");
        let mut page = a.clone();
        apply(&mut page, &ops);
        assert_eq!(page, b, "null removes the field");
    }
}
