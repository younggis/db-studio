//! Tool executor trait, execution context, and runtime tool registry.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use harness_core::{
    BoundCall, Catalog, Completeness, ErrorCode, HarnessError, ResourceKind, ResourceView,
    ToolName, ToolSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ports::DatabasePort;
use crate::workspace::{Grant, ResourceBinding};

#[derive(Clone)]
pub struct PreflightContext<'a> {
    pub run_id: &'a str,
    pub owner: &'a str,
    pub grant: &'a Grant,
    pub inputs: &'a BTreeMap<String, Vec<ResourceBinding>>,
    pub max_output_bytes: u64,
    pub database: Option<&'a dyn DatabasePort>,
}

#[derive(Debug, Clone)]
pub struct PreparedCall {
    pub call: BoundCall,
    pub input_bindings: BTreeMap<String, Vec<ResourceBinding>>,
    pub input_digest: String,
    pub summary: String,
    pub estimated_output_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedOutput {
    pub port: String,
    pub kind: ResourceKind,
    pub label: String,
    pub relative_path: String,
    pub completeness: Completeness,
    pub metadata: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedOutcome {
    pub outputs: Vec<StagedOutput>,
    pub summary: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub diagnostics: Value,
    #[serde(default)]
    pub verification_passed: Option<bool>,
}

pub struct StepContext<'a> {
    pub run_id: &'a str,
    pub step_id: &'a str,
    pub owner: &'a str,
    pub grant: &'a Grant,
    pub staging_dir: &'a Path,
    pub max_output_bytes: u64,
    pub cancel: Arc<AtomicBool>,
    pub database: Option<&'a dyn DatabasePort>,
    pub all_run_resources: &'a BTreeMap<String, (ResourceView, ResourceBinding)>,
    written_bytes: u64,
}

impl<'a> StepContext<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        run_id: &'a str,
        step_id: &'a str,
        owner: &'a str,
        grant: &'a Grant,
        staging_dir: &'a Path,
        max_output_bytes: u64,
        cancel: Arc<AtomicBool>,
        database: Option<&'a dyn DatabasePort>,
        all_run_resources: &'a BTreeMap<String, (ResourceView, ResourceBinding)>,
    ) -> Self {
        Self {
            run_id,
            step_id,
            owner,
            grant,
            staging_dir,
            max_output_bytes,
            cancel,
            database,
            all_run_resources,
            written_bytes: 0,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn check_cancelled(&self) -> Result<(), HarnessError> {
        if self.is_cancelled() {
            return Err(HarnessError::new(
                ErrorCode::InvalidTransition,
                "Step execution cancelled",
            )
            .with_step(self.step_id.to_string()));
        }
        Ok(())
    }

    /// Allocates a safe file path inside the step's staging directory.
    pub fn stage_path(&self, filename: &str) -> Result<PathBuf, HarnessError> {
        if filename.is_empty()
            || filename.contains('/')
            || filename.contains('\\')
            || filename.contains("..")
            || filename.contains('\0')
        {
            return Err(HarnessError::new(
                ErrorCode::ScopeDenied,
                format!("Invalid staged filename '{filename}'"),
            ));
        }
        Ok(self.staging_dir.join(filename))
    }

    pub fn write_staged_bytes(&mut self, filename: &str, bytes: &[u8]) -> Result<PathBuf, HarnessError> {
        self.written_bytes = self.written_bytes.saturating_add(bytes.len() as u64);
        if self.written_bytes > self.max_output_bytes {
            return Err(HarnessError::new(
                ErrorCode::BudgetExceeded,
                format!(
                    "Staged output exceeds budget of {} bytes",
                    self.max_output_bytes
                ),
            )
            .with_step(self.step_id.to_string()));
        }
        let path = self.stage_path(filename)?;
        std::fs::write(&path, bytes).map_err(|e| {
            HarnessError::new(
                ErrorCode::InternalError,
                format!("Failed to write staged file '{}': {e}", filename),
            )
        })?;
        Ok(path)
    }

    pub fn record_written_bytes(&mut self, n: u64) -> Result<(), HarnessError> {
        self.written_bytes = self.written_bytes.saturating_add(n);
        if self.written_bytes > self.max_output_bytes {
            return Err(HarnessError::new(
                ErrorCode::BudgetExceeded,
                format!(
                    "Staged output exceeds budget of {} bytes",
                    self.max_output_bytes
                ),
            )
            .with_step(self.step_id.to_string()));
        }
        Ok(())
    }
}

pub trait ToolExecutor: Send + Sync {
    fn spec(&self) -> ToolSpec;

    fn prepare(
        &self,
        call: &BoundCall,
        ctx: &PreflightContext<'_>,
    ) -> Result<PreparedCall, HarnessError> {
        Ok(PreparedCall {
            call: call.clone(),
            input_bindings: ctx.inputs.clone(),
            input_digest: compute_inputs_digest(ctx.inputs),
            summary: format!("Execute {} (v{})", call.tool, call.tool_version),
            estimated_output_bytes: 0,
        })
    }

    fn execute(
        &self,
        call: PreparedCall,
        ctx: &mut StepContext<'_>,
    ) -> Result<StagedOutcome, HarnessError>;
}

pub fn compute_inputs_digest(inputs: &BTreeMap<String, Vec<ResourceBinding>>) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for (port, list) in inputs {
        hasher.update(port.as_bytes());
        hasher.update(b"=");
        for b in list {
            hasher.update(b.resource_id.as_bytes());
            hasher.update(b":");
            hasher.update(b.fingerprint.as_bytes());
            hasher.update(b",");
        }
        hasher.update(b";");
    }
    format!("{:x}", hasher.finalize())
}

pub struct ToolRegistry {
    catalog: Catalog,
    executors: BTreeMap<(ToolName, u32), Arc<dyn ToolExecutor>>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            catalog: Catalog::with_query_tools(),
            executors: BTreeMap::new(),
        }
    }

    pub fn register<E: ToolExecutor + 'static>(&mut self, executor: E) -> Result<(), HarnessError> {
        self.register_arc(Arc::new(executor))
    }

    pub fn register_arc(&mut self, executor: Arc<dyn ToolExecutor>) -> Result<(), HarnessError> {
        let spec = executor.spec();
        let key = (spec.name.clone(), spec.tool_version);
        self.catalog.register(spec)?;
        self.executors.insert(key, executor);
        Ok(())
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn get(&self, name: &ToolName, version: u32) -> Option<Arc<dyn ToolExecutor>> {
        self.executors.get(&(name.clone(), version)).cloned()
    }
}
