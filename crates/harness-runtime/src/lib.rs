//! Spatial Harness V2 execution runtime: workspace security, SQLite persistence,
//! step runner, staged artifacts, host ports, and built-in tools.

pub mod artifacts;
pub mod batch;
pub mod planner;
pub mod ports;
pub mod registry;
pub mod service;
pub mod store;
pub mod tools;
pub mod workspace;
pub mod zip_util;

pub use ports::{Clock, DatabasePort, FixedClock, PlannerPort, PlanningContext, SystemClock};
pub use registry::{
    PreparedCall, PreflightContext, StagedOutcome, StagedOutput, StepContext, ToolExecutor,
    ToolRegistry,
};
pub use service::HarnessService;
pub use store::{RunSnapshot, SqliteRunStore, StepSnapshot};
pub use workspace::{Grant, ResourceBinding, VerifiedReader, Workspace};
