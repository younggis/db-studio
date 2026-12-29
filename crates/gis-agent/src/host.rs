//! Host-owned planning credentials never enter session state or event DTOs.
use super::{DbToolExecutor, ModelPlanDraft, PlanningRequest, RiskLevel};

#[derive(Clone, Copy, Default)]
pub enum ApprovalPolicy {
    #[default]
    Confirm,
    Temporary,
    All,
}

impl ApprovalPolicy {
    pub fn from_flags(all: bool, temporary: bool) -> Self {
        if all {
            Self::All
        } else if temporary {
            Self::Temporary
        } else {
            Self::Confirm
        }
    }

    pub(crate) fn allows(self, risk: RiskLevel) -> bool {
        matches!(risk, RiskLevel::L1)
            || matches!(self, Self::All)
            || matches!((self, risk), (Self::Temporary, RiskLevel::L2))
    }
}

/// Capabilities are borrowed for one invocation and never persisted in templates.
#[derive(Clone, Copy, Default)]
pub struct ExecutionHost<'a> {
    pub policy: ApprovalPolicy,
    pub database: Option<DbToolExecutor<'a>>,
}

impl ExecutionHost<'_> {
    pub fn files(all: bool, temporary: bool) -> Self {
        Self {
            policy: ApprovalPolicy::from_flags(all, temporary),
            database: None,
        }
    }

    pub fn supports(&self, tool: &str) -> bool {
        super::is_tool_implemented(tool) && (!requires_database(tool) || self.database.is_some())
    }
}

pub fn requires_database(tool: &str) -> bool {
    matches!(
        tool,
        "gis_import_database"
            | "gis_import_postgis"
            | "gis_export_database"
            | "gis_export_postgis"
            | "gis_import_sqlite"
    )
}

use storage_core::AiModelSettings;

pub trait PlanningHost {
    fn plan(
        &self,
        request: PlanningRequest,
    ) -> impl std::future::Future<Output = Result<ModelPlanDraft, String>> + Send;
}

pub struct ModelHost {
    settings: AiModelSettings,
    pub id: Option<String>,
}

impl ModelHost {
    pub fn embedded(
        settings: &AiModelSettings,
        requested: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let requested = requested.map(str::trim).filter(|id| !id.is_empty());
        let selected = requested.or_else(|| {
            settings
                .default_chat_id
                .as_deref()
                .filter(|s| !s.is_empty())
        });
        let profile = match selected {
            Some(id) if requested.is_some() || !settings.chat_models.is_empty() => Some(
                settings
                    .chat_models
                    .iter()
                    .find(|m| m.id == id && m.enabled)
                    .ok_or("所选 GIS 模型不存在或已停用")?,
            ),
            _ => settings.chat_models.iter().find(|m| m.enabled),
        };
        if profile.is_none() && !settings.chat_models.is_empty() {
            return Ok(None);
        }
        let mut config = AiModelSettings::default();
        let id = if let Some(m) = profile {
            config.base_url = m.base_url.clone();
            config.model = m.model.clone();
            config.api_key = m.api_key.clone();
            if config.api_key.trim().is_empty()
                && m.base_url.trim_end_matches('/') == settings.base_url.trim_end_matches('/')
                && m.model == settings.model
            {
                config.api_key = settings.api_key.clone();
            }
            config.timeout_ms = m.timeout_ms;
            config.temperature = m.temperature;
            config.max_output_tokens = m.max_output_tokens;
            Some(m.id.clone())
        } else {
            config.base_url = settings.base_url.clone();
            config.model = settings.model.clone();
            config.api_key = settings.api_key.clone();
            config.timeout_ms = settings.timeout_ms;
            config.temperature = settings.temperature;
            config.max_output_tokens = settings.max_output_tokens;
            None
        };
        if config.api_key.trim().is_empty() {
            if requested.is_some() {
                return Err("所选模型未配置 API Key".into());
            }
            return Ok(None);
        }
        if config.model.trim().is_empty() || config.base_url.trim().is_empty() {
            return Err("请检查模型名称与服务地址".into());
        }
        Ok(Some(Self {
            settings: config,
            id,
        }))
    }
}

impl ModelHost {
    /// Executes one ReAct reasoning turn using OpenAI-compatible Tool Calling
    /// (or plain chat completion when `tools` is empty in JSON ReAct fallback mode).
    pub async fn react_turn(
        &self,
        messages: &[ai_core::AgentChatMessage],
        tools: &[ai_core::ToolFunctionDef],
    ) -> Result<ai_core::AgentTurnResponse, ai_core::AiError> {
        let mut settings = self.settings.clone();
        settings.timeout_ms = settings.timeout_ms.max(180_000);
        ai_core::chat_completion_with_tools(&settings, messages, tools).await
    }
}

impl PlanningHost for ModelHost {
    async fn plan(&self, request: PlanningRequest) -> Result<ModelPlanDraft, String> {
        request.request(&self.settings).await
    }
}

pub fn check_gdal() -> Result<(), String> {
    gis_core::gdal_ffi::gdal(None)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_permission_never_grants_database_access() {
        let files = ExecutionHost::files(false, true);
        assert!(files.policy.allows(RiskLevel::L2));
        assert!(!files.policy.allows(RiskLevel::L3));
        assert!(!ExecutionHost::files(true, true).supports("gis_import_database"));
        let executor =
            |_: &str, _: &serde_json::Map<String, serde_json::Value>, _: &crate::AgentSession| {
                Ok(crate::DbToolResult::ok("test"))
            };
        let database = ExecutionHost {
            database: Some(&executor),
            ..files
        };
        let mut count = 0;
        for tool in crate::tool_registry() {
            assert!(database.supports(tool.name));
            if !files.supports(tool.name) {
                count += 1;
                assert!(!database.policy.allows(tool.risk));
            }
        }
        assert_eq!(count, 5);
    }

    #[test]
    fn host_respects_selection_and_isolates_keys() {
        let mut cfg = AiModelSettings::default();
        assert!(ModelHost::embedded(&cfg, None).unwrap().is_none());
        cfg.api_key = "legacy".into();
        cfg.chat_models = serde_json::from_value(serde_json::json!([
            {"id":"a","name":"A","model":"a","baseUrl":"https://a.invalid","apiKey":"a-key"},
            {"id":"b","name":"B","model":"b","baseUrl":"https://b.invalid","apiKey":"b-key"},
            {"id":"off","name":"Off","model":"off","baseUrl":"https://off.invalid","enabled":false},
            {"id":"blank","name":"Blank","model":"blank","baseUrl":"https://blank.invalid"}
        ]))
        .unwrap();
        cfg.default_chat_id = Some("b".into());
        assert_eq!(
            ModelHost::embedded(&cfg, None)
                .unwrap()
                .unwrap()
                .settings
                .api_key,
            "b-key"
        );
        assert_eq!(
            ModelHost::embedded(&cfg, Some("a"))
                .unwrap()
                .unwrap()
                .settings
                .api_key,
            "a-key"
        );
        for id in ["off", "blank", "missing"] {
            assert!(ModelHost::embedded(&cfg, Some(id)).is_err());
        }
    }
}
