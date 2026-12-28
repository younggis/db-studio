use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::resource::ResourceView;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskMode {
    Spatial,
    General,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Risk {
    L1,
    L2,
    L3,
}

impl Risk {
    pub fn max_of(self, other: Self) -> Self {
        if self >= other { self } else { other }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "workspace.read")]
    WorkspaceRead,
    #[serde(rename = "workspace.stage")]
    WorkspaceStage,
    #[serde(rename = "export.write")]
    ExportWrite,
    #[serde(rename = "db.read")]
    DbRead,
    #[serde(rename = "db.write")]
    DbWrite,
    #[serde(rename = "network.egress")]
    NetworkEgress,
    #[serde(rename = "process.execute")]
    ProcessExecute,
    #[serde(rename = "browser.control")]
    BrowserControl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Effect {
    Read,
    StagedWrite,
    ExternalWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetryPolicy {
    Never,
    IdempotentOnly,
    ManualReview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalPolicyV2 {
    ConfirmAllWrites,
    ApproveStagedPlanOnce,
}

impl Default for ApprovalPolicyV2 {
    fn default() -> Self {
        Self::ConfirmAllWrites
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_steps: usize,
    pub max_active_steps: usize,
    pub max_concurrent_runs: usize,
    pub max_batch_items: usize,
    pub max_output_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_steps: 8,
            max_active_steps: 1,
            max_concurrent_runs: 2,
            max_batch_items: 100,
            max_output_bytes: 512 * 1024 * 1024,
        }
    }
}

/// Credential-free view of the caller's authorized scope, resources, and host features.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeView {
    pub owner: String,
    pub scope_id: String,
    pub max_mode: TaskMode,
    pub grant_version: u64,
    pub permissions: BTreeSet<Permission>,
    pub features: BTreeSet<String>,
    pub resources: BTreeMap<String, ResourceView>,
    #[serde(default)]
    pub approval_policy: ApprovalPolicyV2,
}

impl ScopeView {
    pub fn empty(owner: impl Into<String>, scope_id: impl Into<String>, max_mode: TaskMode) -> Self {
        Self {
            owner: owner.into(),
            scope_id: scope_id.into(),
            max_mode,
            grant_version: 1,
            permissions: BTreeSet::new(),
            features: BTreeSet::new(),
            resources: BTreeMap::new(),
            approval_policy: ApprovalPolicyV2::default(),
        }
    }

    pub fn allows_mode(&self, requested: TaskMode) -> bool {
        match self.max_mode {
            TaskMode::Hybrid => true,
            TaskMode::Spatial => requested == TaskMode::Spatial,
            TaskMode::General => requested == TaskMode::General,
        }
    }
}
