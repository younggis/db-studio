//! Pure protocol, catalog, plan compiler, policy, and state machine for Spatial Harness V2.
//! Zero filesystem, GDAL, database, network, or UI dependencies.

pub mod catalog;
pub mod error;
pub mod event;
pub mod plan;
pub mod policy;
pub mod resource;
pub mod run;

pub use catalog::{
    Catalog, ToolAvailability, ToolDescribeResponse, ToolKind, ToolName, ToolSearchRequest,
    ToolSearchResponse, ToolSpec, ToolSummary,
};
pub use error::{ErrorCode, HarnessError, PROTOCOL_VERSION_V2};
pub use event::{CapabilitiesResponse, CommandEnvelope, CommandReceipt, EventType, HarnessEvent};
pub use plan::{compile_plan, BoundCall, PlanDraft, SlotSpec, StepDraft, ValidatedPlan, ValidatedStep};
pub use policy::{ApprovalPolicyV2, Effect, Limits, Permission, RetryPolicy, Risk, ScopeView, TaskMode};
pub use resource::{Completeness, InputRef, PortSpec, ResourceKind, ResourceView};
pub use run::{transition, Action, Checkpoint, Command, PendingControl, RunState, RunStatus, StepStatus, Transition};
