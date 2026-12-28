//! In-process host ports injected at runtime startup.
//! Ports are never serialized into plans, events, or templates.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use harness_core::{HarnessError, PlanDraft, ScopeView, ToolSummary};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanningContext {
    pub prompt: String,
    pub scope: ScopeView,
    pub available_tools: Vec<ToolSummary>,
    pub prior_errors: Vec<String>,
}

pub trait PlannerPort: Send + Sync {
    fn propose(&self, ctx: &PlanningContext) -> Result<PlanDraft, HarnessError>;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbColumnInfo {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub is_primary_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbTableDescription {
    pub connection_id: String,
    pub schema: Option<String>,
    pub table: String,
    pub columns: Vec<DbColumnInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbStructuredQuery {
    pub connection_id: String,
    pub schema: Option<String>,
    pub table: String,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub filters: Vec<DbFilterClause>,
    #[serde(default)]
    pub order_by: Vec<DbOrderClause>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbFilterClause {
    pub column: String,
    pub op: String, // eq, ne, gt, gte, lt, lte, isNull, isNotNull
    #[serde(default)]
    pub value: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbOrderClause {
    pub column: String,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbQueryBatch {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub truncated: bool,
    pub total_known: Option<u64>,
    pub snapshot_consistent: bool,
}

pub trait DatabasePort: Send + Sync {
    fn supports_streaming(&self, connection_id: &str) -> bool;

    fn describe_table(
        &self,
        owner: &str,
        connection_id: &str,
        schema: Option<&str>,
        table: &str,
    ) -> Result<DbTableDescription, HarnessError>;

    fn preview_query(
        &self,
        owner: &str,
        query: &DbStructuredQuery,
        max_rows: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<DbQueryBatch, HarnessError>;

    fn stream_query(
        &self,
        owner: &str,
        query: &DbStructuredQuery,
        cancel: Arc<AtomicBool>,
        on_batch: &mut dyn FnMut(&[String], &[Vec<Value>]) -> Result<(), HarnessError>,
    ) -> Result<u64, HarnessError>;
}

pub trait Clock: Send + Sync {
    fn now_rfc3339(&self) -> String;
}

#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_rfc3339(&self) -> String {
        chrono::Utc::now().to_rfc3339()
    }
}

#[derive(Debug, Clone)]
pub struct FixedClock(pub String);

impl Clock for FixedClock {
    fn now_rfc3339(&self) -> String {
        self.0.clone()
    }
}
