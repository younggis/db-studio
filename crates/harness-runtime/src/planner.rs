//! PlannerPort implementations: fixed template planner and deterministic local planner.

use std::collections::BTreeMap;

use harness_core::{
    ErrorCode, HarnessError, InputRef, PlanDraft, ResourceKind, SlotSpec, StepDraft, TaskMode,
    PROTOCOL_VERSION_V2,
};
use serde_json::json;

use crate::ports::{PlannerPort, PlanningContext};

/// Fixed deterministic planner for offline general CSV QA workflow (Plan §7.1).
pub struct StationsQaTemplatePlanner;

impl PlannerPort for StationsQaTemplatePlanner {
    fn propose(&self, ctx: &PlanningContext) -> Result<PlanDraft, HarnessError> {
        if !ctx.scope.allows_mode(TaskMode::General) {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                "Scope does not allow General mode",
            ));
        }

        let mut slots = BTreeMap::new();
        slots.insert(
            "stations".to_string(),
            SlotSpec {
                kind: ResourceKind::File,
                required: true,
            },
        );

        let steps = vec![
            StepDraft {
                id: "read".into(),
                tool: "table_read".into(),
                tool_version: 1,
                inputs: BTreeMap::from([(
                    "source".into(),
                    vec![InputRef::Slot {
                        slot: "stations".into(),
                    }],
                )]),
                params: json!({
                    "format": "csv",
                    "encoding": "utf-8",
                    "textColumns": ["station_id"]
                }),
            },
            StepDraft {
                id: "profile".into(),
                tool: "table_profile".into(),
                tool_version: 1,
                inputs: BTreeMap::from([(
                    "table".into(),
                    vec![InputRef::StepOutput {
                        step_id: "read".into(),
                        port: "table".into(),
                    }],
                )]),
                params: json!({
                    "fields": ["station_id", "city"]
                }),
            },
            StepDraft {
                id: "check".into(),
                tool: "verify_assert".into(),
                tool_version: 1,
                inputs: BTreeMap::from([(
                    "profile".into(),
                    vec![InputRef::StepOutput {
                        step_id: "profile".into(),
                        port: "profile".into(),
                    }],
                )]),
                params: json!({
                    "checks": [
                        { "metric": "rowCount", "op": "gt", "value": 0, "severity": "error" },
                        { "metric": "missing", "field": "city", "op": "eq", "value": 0, "severity": "warning" }
                    ]
                }),
            },
            StepDraft {
                id: "report".into(),
                tool: "doc_create_html".into(),
                tool_version: 1,
                inputs: BTreeMap::from([
                    (
                        "profile".into(),
                        vec![InputRef::StepOutput {
                            step_id: "profile".into(),
                            port: "profile".into(),
                        }],
                    ),
                    (
                        "checks".into(),
                        vec![InputRef::StepOutput {
                            step_id: "check".into(),
                            port: "verification".into(),
                        }],
                    ),
                ]),
                params: json!({ "title": "站点台账质检" }),
            },
            StepDraft {
                id: "deliver".into(),
                tool: "artifact_package".into(),
                tool_version: 1,
                inputs: BTreeMap::from([(
                    "items".into(),
                    vec![
                        InputRef::StepOutput {
                            step_id: "report".into(),
                            port: "report".into(),
                        },
                        InputRef::StepOutput {
                            step_id: "check".into(),
                            port: "verification".into(),
                        },
                    ],
                )]),
                params: json!({ "format": "zip" }),
            },
        ];

        Ok(PlanDraft {
            protocol_version: PROTOCOL_VERSION_V2,
            mode: TaskMode::General,
            slots,
            steps,
        })
    }
}
