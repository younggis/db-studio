pub mod compare;
pub mod csv_util;
pub mod join;
pub mod profile;
pub mod query;
pub mod read;
pub mod xlsx;

use harness_core::HarnessError;

use crate::registry::ToolRegistry;
use crate::tools::table::compare::TableCompareTool;
use crate::tools::table::join::TableJoinTool;
use crate::tools::table::query::TableQueryTool;

pub fn register_table_extended_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    registry.register(TableQueryTool)?;
    registry.register(TableJoinTool)?;
    registry.register(TableCompareTool)?;
    #[cfg(feature = "xlsx")]
    registry.register(crate::tools::table::xlsx::TableWriteExcelTool)?;
    Ok(())
}
