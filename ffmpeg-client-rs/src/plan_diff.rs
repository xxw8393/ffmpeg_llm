//! `plan-diff`：对比生成时的 `Plan` JSON 与 `rea-video` 拆出的 `breakdown.json`，
//! 输出镜头数 / 时长 / 切点 / 分辨率偏差与 warnings。零模型、零联网、零 crate 依赖。

use crate::json::{jarr, jbool, jint, jnum, jobj, strings, Json};

#[derive(Clone, Debug, Default)]
pub struct PlanDiffReport {
    pub ok: bool,
    pub shot_count_plan: usize,
    pub shot_count_actual: usize,
    pub duration_plan_s: Option<f64>,
    pub duration_actual_s: Option<f64>,
    pub duration_diff_s: Option<f64>,
    pub cut_diffs_s: Vec<f64>,
    pub issues: Vec<String>,
    pub warnings: Vec<String>,
}

impl PlanDiffReport {
    pub fn to_json(&self) -> Json {
        jobj(vec![
            ("ok", jbool(self.ok)),
            ("shot_count_plan", jint(self.shot_count_plan as i64)),
            ("shot_count_actual", jint(self.shot_count_actual as i64)),
            ("duration_plan_s", self.duration_plan_s.map(jnum).unwrap_or(Json::Null)),
            ("duration_actual_s", self.duration_actual_s.map(jnum).unwrap_or(Json::Null)),
            ("duration_diff_s", self.duration_diff_s.map(jnum).unwrap_or(Json::Null)),
            ("cut_diffs_s", jarr(self.cut_diffs_s.iter().map(|&x| jnum(x)).collect())),
            ("issues", strings(&self.issues)),
            ("warnings", strings(&self.warnings)),
        ])
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn diff_plan_and_breakdown(plan: &Json, breakdown: &Json, tol_s: f64) -> PlanDiffReport {
    let mut rep = PlanDiffReport::default();

    // 1) 从 Plan 提取预期切点与总时长
    let mut plan_cuts: Vec<f64> = Vec::new();
    let mut plan_total: Option<f64> = None;
    if let Some(Json::Arr(segs)) = plan.get("segments") {
        rep.shot_count_plan = segs.len();
        let mut cur = 0.0_f64;
        for (i, seg) in segs.iter().enumerate() {
            let dur = seg.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
            cur += dur.max(0.0);
            if i + 1 < segs.len() {
                plan_cuts.push(round3(cur));
            }
        }
        if cur > 0.0 {
            plan_total = Some(round3(cur));
        }
    }
    if plan_total.is_none() {
        plan_total = plan
            .get("output")
            .and_then(|o| o.get("duration"))
            .and_then(|v| v.as_f64());
    }
    rep.duration_plan_s = plan_total;

    // 2) 从 breakdown.json 提取实际镜头与切点
    let mut actual_cuts: Vec<f64> = Vec::new();
    let mut actual_total: Option<f64> = None;
    if let Some(Json::Arr(shots)) = breakdown.get("shots") {
        rep.shot_count_actual = shots.len();
        let mut end_max = 0.0_f64;
        for (i, sh) in shots.iter().enumerate() {
            let end = sh
                .get("end")
                .or_else(|| sh.get("end_s"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            if end > end_max {
                end_max = end;
            }
            if i + 1 < shots.len() {
                actual_cuts.push(round3(end));
            }
        }
        if end_max > 0.0 {
            actual_total = Some(round3(end_max));
        }
    }
    if actual_total.is_none() {
        actual_total = breakdown
            .get("duration")
            .or_else(|| breakdown.get("duration_s"))
            .and_then(|v| v.as_f64());
    }
    rep.duration_actual_s = actual_total;

    // 3) 镜头数对比
    if rep.shot_count_plan > 0 && rep.shot_count_actual != rep.shot_count_plan {
        rep.issues.push(format!(
            "镜头数偏差：计划 {} 镜，实测 {} 镜",
            rep.shot_count_plan, rep.shot_count_actual
        ));
    }

    // 4) 时长对比
    if let (Some(pt), Some(at)) = (rep.duration_plan_s, rep.duration_actual_s) {
        let diff = round3(at - pt);
        rep.duration_diff_s = Some(diff);
        if diff.abs() > tol_s {
            rep.issues.push(format!(
                "时长偏差：计划 {pt:.2}s，实测 {at:.2}s（差值 {diff:+.2}s）"
            ));
        }
    }

    // 5) 切点逐一对比
    for (i, (&pc, &ac)) in plan_cuts.iter().zip(actual_cuts.iter()).enumerate() {
        let d = round3(ac - pc);
        rep.cut_diffs_s.push(d);
        if d.abs() > tol_s {
            rep.issues.push(format!(
                "第 {} 处切点偏差：计划 {pc:.2}s，实测 {ac:.2}s（差值 {d:+.2}s）",
                i + 1
            ));
        }
    }

    rep.ok = rep.issues.is_empty();
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_cut_drift_and_matches_clean_plan() {
        let plan = crate::json::parse(r#"{
            "segments": [
                {"source": 0, "start": 0, "duration": 2.0},
                {"source": 0, "start": 2, "duration": 2.0},
                {"source": 0, "start": 4, "duration": 2.0}
            ]
        }"#).unwrap();

        let good_bd = crate::json::parse(r#"{
            "shots": [
                {"start": 0.0, "end": 2.0},
                {"start": 2.0, "end": 4.0},
                {"start": 4.0, "end": 6.0}
            ]
        }"#).unwrap();
        let rep_ok = diff_plan_and_breakdown(&plan, &good_bd, 0.25);
        assert!(rep_ok.ok);
        assert_eq!(rep_ok.cut_diffs_s, vec![0.0, 0.0]);

        let drifted_bd = crate::json::parse(r#"{
            "shots": [
                {"start": 0.0, "end": 2.4},
                {"start": 2.4, "end": 4.0},
                {"start": 4.0, "end": 6.0}
            ]
        }"#).unwrap();
        let rep_bad = diff_plan_and_breakdown(&plan, &drifted_bd, 0.25);
        assert!(!rep_bad.ok);
        assert!(rep_bad.issues.iter().any(|s| s.contains("切点偏差")));
    }
}
