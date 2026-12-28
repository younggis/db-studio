pub mod chart;
pub mod db;
pub mod fs;
pub mod general_ext;
pub mod gis;
pub mod gis_geom;
pub mod gis_governance;
pub mod gis_pool;
pub mod gis_pool_advanced;
pub mod report;
pub mod table;
pub mod verify;
pub mod word;

use harness_core::HarnessError;

use crate::artifacts::ArtifactPackageTool;
use crate::batch::BatchRunTool;
use crate::registry::ToolRegistry;
use crate::tools::chart::VizChartTool;
use crate::tools::report::DocCreateHtmlTool;
use crate::tools::table::profile::TableProfileTool;
use crate::tools::table::read::TableReadTool;
use crate::tools::verify::VerifyAssertTool;
use crate::tools::word::DocCreateWordTool;

/// Registers the P1a offline core toolset:
/// #10 table_read, #11 table_profile, #29 verify_assert, #25 doc_create_html, #27 artifact_package
/// (plus builtin query tools #01 tool_search, #02 tool_describe, #03 tool_capabilities, #30 artifact_list).
pub fn register_p1a_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    registry.register(TableReadTool)?;
    registry.register(TableProfileTool)?;
    registry.register(VerifyAssertTool)?;
    registry.register(DocCreateHtmlTool)?;
    registry.register(ArtifactPackageTool)?;
    Ok(())
}

/// Registers the complete Spatial Harness V2 toolset across P1a, P1b, P2, P3, and P4.
pub fn register_all_tools(registry: &mut ToolRegistry) -> Result<(), HarnessError> {
    register_p1a_tools(registry)?;
    fs::register_fs_tools(registry)?;
    table::register_table_extended_tools(registry)?;
    db::register_db_tools(registry)?;
    gis::register_gis_v2_tools(registry)?;
    gis_governance::register_gis_governance_tools(registry)?;
    registry.register(DocCreateWordTool)?;
    registry.register(VizChartTool)?;
    registry.register(BatchRunTool)?;
    gis_pool::register_gis_pool_base_tools(registry)?;
    gis_pool_advanced::register_gis_pool_advanced_tools(registry)?;
    general_ext::register_general_ext_tools(registry)?;
    Ok(())
}
