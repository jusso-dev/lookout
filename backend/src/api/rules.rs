//! `GET /api/v1/rules`: the defacement rules, for the severity overrides UI.

use serde::Serialize;

use super::extract::Json;
use crate::signals::{RULES, Severity, weight};

#[derive(Serialize)]
pub struct RuleInfo {
    id: &'static str,
    description: &'static str,
    default_severity: Severity,
}

#[derive(Serialize)]
pub struct Weight {
    severity: Severity,
    points: u32,
}

#[derive(Serialize)]
pub struct RuleList {
    items: Vec<RuleInfo>,
    /// Points each signal adds to a change's score.
    weights: Vec<Weight>,
}

pub async fn list() -> Json<RuleList> {
    Json(RuleList {
        items: RULES
            .iter()
            .map(|r| RuleInfo {
                id: r.id(),
                description: r.description(),
                default_severity: r.default_severity(),
            })
            .collect(),
        weights: Severity::ALL
            .into_iter()
            .skip(1)
            .map(|severity| Weight {
                severity,
                points: weight(severity),
            })
            .collect(),
    })
}
