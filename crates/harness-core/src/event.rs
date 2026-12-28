use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::ToolSummary;
use crate::error::HarnessError;
use crate::policy::{Limits, TaskMode};
use crate::run::{Command, RunStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventType {
    RunPrepared,
    StepStarted,
    Progress,
    ApprovalRequested,
    ArtifactCommitted,
    VerificationCompleted,
    RunStateChanged,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessEvent {
    pub protocol_version: u32,
    pub run_id: String,
    pub revision: u64,
    pub seq: u64,
    #[serde(rename = "type")]
    pub event_type: EventType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandEnvelope {
    pub protocol_version: u32,
    pub run_id: String,
    pub expected_revision: u64,
    pub command_id: String,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandReceipt {
    pub protocol_version: u32,
    pub run_id: String,
    pub command_id: String,
    pub accepted: bool,
    pub revision: u64,
    pub state: RunStatus,
    pub last_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<HarnessError>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesResponse {
    pub protocol_version: u32,
    pub runtime_version: String,
    pub catalog_revision: u64,
    pub modes: BTreeSet<TaskMode>,
    pub features: BTreeSet<String>,
    pub limits: Limits,
    pub control_commands: Vec<String>,
    pub tools: Vec<ToolSummary>,
    #[serde(default)]
    pub unavailable_reasons: Vec<String>,
}
