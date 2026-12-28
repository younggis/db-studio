use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::catalog::{Catalog, ToolKind, ToolName};
use crate::error::{ErrorCode, HarnessError, PROTOCOL_VERSION_V2};
use crate::policy::{Effect, Limits, Risk, ScopeView, TaskMode};
use crate::resource::{Completeness, InputRef, ResourceKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SlotSpec {
    pub kind: ResourceKind,
    #[serde(default = "default_true")]
    pub required: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StepDraft {
    pub id: String,
    pub tool: String,
    pub tool_version: u32,
    #[serde(default)]
    pub inputs: BTreeMap<String, Vec<InputRef>>,
    #[serde(default = "default_empty_object")]
    pub params: Value,
}

fn default_empty_object() -> Value {
    Value::Object(Map::new())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanDraft {
    pub protocol_version: u32,
    pub mode: TaskMode,
    #[serde(default)]
    pub slots: BTreeMap<String, SlotSpec>,
    pub steps: Vec<StepDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundCall {
    pub step_id: String,
    pub tool: ToolName,
    pub tool_version: u32,
    pub inputs: BTreeMap<String, Vec<InputRef>>,
    pub params: Value,
    pub effective_risk: Risk,
    pub effect: Effect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedStep {
    pub call: BoundCall,
    pub dependencies: Vec<String>,
    pub output_kinds: BTreeMap<String, BTreeSet<ResourceKind>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedPlan {
    pub protocol_version: u32,
    pub plan_version: u64,
    pub mode: TaskMode,
    pub slots: BTreeMap<String, SlotSpec>,
    pub slot_bindings: BTreeMap<String, String>,
    pub steps: Vec<ValidatedStep>,
    pub execution_order: Vec<String>,
}

pub fn compile_plan(
    draft: PlanDraft,
    bindings: &BTreeMap<String, String>,
    catalog: &Catalog,
    scope: &ScopeView,
    limits: &Limits,
) -> Result<ValidatedPlan, HarnessError> {
    if draft.protocol_version != PROTOCOL_VERSION_V2 {
        return Err(HarnessError::new(
            ErrorCode::ProtocolUnsupported,
            format!(
                "Unsupported protocolVersion {}; expected {}",
                draft.protocol_version, PROTOCOL_VERSION_V2
            ),
        ));
    }

    if !scope.allows_mode(draft.mode) {
        return Err(HarnessError::new(
            ErrorCode::ScopeDenied,
            format!(
                "Requested mode {:?} exceeds scope maxMode {:?}",
                draft.mode, scope.max_mode
            ),
        ));
    }

    if draft.steps.is_empty() {
        return Err(HarnessError::new(
            ErrorCode::InvalidParams,
            "Plan must contain at least one step",
        ));
    }

    if draft.steps.len() > limits.max_steps {
        return Err(HarnessError::new(
            ErrorCode::PlanLimit,
            format!(
                "Plan has {} steps, exceeding limit of {}",
                draft.steps.len(),
                limits.max_steps
            ),
        ));
    }

    // Validate slot bindings against scope resources.
    let mut slot_resource_kinds: BTreeMap<String, (ResourceKind, Completeness)> = BTreeMap::new();
    for (slot_name, slot_spec) in &draft.slots {
        match bindings.get(slot_name) {
            Some(resource_id) => {
                let res = scope.resources.get(resource_id).ok_or_else(|| {
                    HarnessError::new(
                        ErrorCode::ScopeDenied,
                        format!(
                            "Bound resource '{}' for slot '{}' is not in authorized scope",
                            resource_id, slot_name
                        ),
                    )
                })?;
                if res.kind != slot_spec.kind {
                    return Err(HarnessError::new(
                        ErrorCode::TypeMismatch,
                        format!(
                            "Slot '{}' expects kind {:?} but bound resource '{}' has kind {:?}",
                            slot_name, slot_spec.kind, resource_id, res.kind
                        ),
                    ));
                }
                slot_resource_kinds.insert(slot_name.clone(), (res.kind, res.completeness));
            }
            None if slot_spec.required => {
                return Err(HarnessError::new(
                    ErrorCode::PortMissing,
                    format!("Required input slot '{}' is not bound", slot_name),
                )
                .with_port(slot_name.clone()));
            }
            None => {}
        }
    }

    // First pass: check duplicate step IDs, resolve tools, and record output port types.
    let mut step_index_by_id: BTreeMap<String, usize> = BTreeMap::new();
    let mut resolved_specs = Vec::with_capacity(draft.steps.len());

    for (idx, step) in draft.steps.iter().enumerate() {
        if step.id.trim().is_empty() {
            return Err(HarnessError::new(
                ErrorCode::InvalidParams,
                "Step id cannot be empty",
            ));
        }
        if step_index_by_id.insert(step.id.clone(), idx).is_some() {
            return Err(HarnessError::new(
                ErrorCode::DuplicateStep,
                format!("Duplicate step id '{}'", step.id),
            )
            .with_step(step.id.clone()));
        }

        let tool_name = ToolName::parse(&step.tool).map_err(|e| e.with_step(step.id.clone()))?;
        let spec = catalog
            .resolve(&tool_name, step.tool_version, scope, draft.mode)
            .map_err(|e| e.with_step(step.id.clone()))?;

        if spec.kind == ToolKind::Query {
            return Err(HarnessError::new(
                ErrorCode::ToolUnavailable,
                format!(
                    "Query interface '{}' cannot be compiled into an executable plan step",
                    tool_name
                ),
            )
            .with_step(step.id.clone()));
        }

        // Validate params against basic JSON schema rules (object + required + additionalProperties:false).
        validate_params_against_schema(&step.params, &spec.params_schema)
            .map_err(|e| e.with_step(step.id.clone()))?;

        // Check capability-gated parameter values (e.g. oneToMany spatial join requires capability).
        check_param_capabilities(&step.id, &tool_name, &step.params, scope)?;

        resolved_specs.push(spec);
    }

    // Second pass: validate ports, references, types, completeness, and build DAG edges.
    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut validated_steps: Vec<ValidatedStep> = Vec::with_capacity(draft.steps.len());

    for (idx, step) in draft.steps.iter().enumerate() {
        let spec = resolved_specs[idx];
        in_degree.entry(step.id.clone()).or_insert(0);

        let allowed_ports: BTreeSet<&str> = spec.inputs.iter().map(|p| p.name.as_str()).collect();
        for provided_port in step.inputs.keys() {
            if !allowed_ports.contains(provided_port.as_str()) {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!(
                        "Unknown input port '{}' for tool '{}'",
                        provided_port, spec.name
                    ),
                )
                .with_step(step.id.clone())
                .with_port(provided_port.clone()));
            }
        }

        let mut step_deps = BTreeSet::new();
        for port_spec in &spec.inputs {
            let refs = step
                .inputs
                .get(&port_spec.name)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);

            if refs.len() < port_spec.min {
                return Err(HarnessError::new(
                    ErrorCode::PortMissing,
                    format!(
                        "Port '{}' on step '{}' requires at least {} input(s), got {}",
                        port_spec.name,
                        step.id,
                        port_spec.min,
                        refs.len()
                    ),
                )
                .with_step(step.id.clone())
                .with_port(port_spec.name.clone()));
            }
            if refs.len() > port_spec.max {
                return Err(HarnessError::new(
                    ErrorCode::InvalidParams,
                    format!(
                        "Port '{}' on step '{}' accepts at most {} input(s), got {}",
                        port_spec.name,
                        step.id,
                        port_spec.max,
                        refs.len()
                    ),
                )
                .with_step(step.id.clone())
                .with_port(port_spec.name.clone()));
            }

            for input_ref in refs {
                match input_ref {
                    InputRef::Slot { slot } => {
                        if !draft.slots.contains_key(slot) {
                            return Err(HarnessError::new(
                                ErrorCode::DanglingRef,
                                format!(
                                    "Step '{}' references undeclared slot '{}'",
                                    step.id, slot
                                ),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone()));
                        }
                        let (kind, completeness) = slot_resource_kinds.get(slot).ok_or_else(|| {
                            HarnessError::new(
                                ErrorCode::PortMissing,
                                format!("Slot '{}' referenced by step '{}' is unbound", slot, step.id),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone())
                        })?;
                        if !port_spec.kinds.contains(kind) {
                            return Err(HarnessError::new(
                                ErrorCode::TypeMismatch,
                                format!(
                                    "Port '{}' expects one of {:?}, got {:?}",
                                    port_spec.name, port_spec.kinds, kind
                                ),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone()));
                        }
                        if port_spec.requires_complete && *completeness != Completeness::Full {
                            return Err(HarnessError::new(
                                ErrorCode::IncompleteInput,
                                format!(
                                    "Port '{}' requires complete input, but slot '{}' is {:?}",
                                    port_spec.name, slot, completeness
                                ),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone()));
                        }
                    }
                    InputRef::StepOutput {
                        step_id: upstream_id,
                        port: upstream_port,
                    } => {
                        if upstream_id == &step.id {
                            return Err(HarnessError::new(
                                ErrorCode::CycleDetected,
                                format!("Step '{}' cannot reference its own output", step.id),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone()));
                        }
                        let upstream_idx = *step_index_by_id.get(upstream_id).ok_or_else(|| {
                            HarnessError::new(
                                ErrorCode::DanglingRef,
                                format!(
                                    "Step '{}' references unknown upstream step '{}'",
                                    step.id, upstream_id
                                ),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone())
                        })?;
                        let upstream_spec = resolved_specs[upstream_idx];
                        let out_port = upstream_spec
                            .outputs
                            .iter()
                            .find(|p| p.name == *upstream_port)
                            .ok_or_else(|| {
                                HarnessError::new(
                                    ErrorCode::DanglingRef,
                                    format!(
                                        "Upstream step '{}' (tool '{}') has no output port '{}'",
                                        upstream_id, upstream_spec.name, upstream_port
                                    ),
                                )
                                .with_step(step.id.clone())
                                .with_port(port_spec.name.clone())
                            })?;
                        let compatible = out_port
                            .kinds
                            .iter()
                            .any(|k| port_spec.kinds.contains(k));
                        if !compatible {
                            return Err(HarnessError::new(
                                ErrorCode::TypeMismatch,
                                format!(
                                    "Upstream port '{}.{}' produces {:?}, incompatible with port '{}' ({:?})",
                                    upstream_id, upstream_port, out_port.kinds, port_spec.name, port_spec.kinds
                                ),
                            )
                            .with_step(step.id.clone())
                            .with_port(port_spec.name.clone()));
                        }
                        if step_deps.insert(upstream_id.clone()) {
                            *in_degree.entry(step.id.clone()).or_insert(0) += 1;
                            dependents
                                .entry(upstream_id.clone())
                                .or_default()
                                .push(step.id.clone());
                        }
                    }
                }
            }
        }

        let effective_risk = compute_effective_risk(spec.min_risk, &step.params);
        let output_kinds = spec
            .outputs
            .iter()
            .map(|p| (p.name.clone(), p.kinds.clone()))
            .collect();

        validated_steps.push(ValidatedStep {
            call: BoundCall {
                step_id: step.id.clone(),
                tool: spec.name.clone(),
                tool_version: spec.tool_version,
                inputs: step.inputs.clone(),
                params: step.params.clone(),
                effective_risk,
                effect: spec.effect,
            },
            dependencies: step_deps.into_iter().collect(),
            output_kinds,
        });
    }

    // Deterministic Kahn topological sort preserving draft order among ready nodes.
    let mut ready: VecDeque<String> = VecDeque::new();
    for step in &draft.steps {
        if in_degree.get(&step.id).copied().unwrap_or(0) == 0 {
            ready.push_back(step.id.clone());
        }
    }

    let mut execution_order = Vec::with_capacity(draft.steps.len());
    while let Some(current) = ready.pop_front() {
        execution_order.push(current.clone());
        if let Some(children) = dependents.get(&current) {
            let mut newly_ready = Vec::new();
            for child in children {
                let deg = in_degree.get_mut(child).expect("child in in_degree");
                *deg -= 1;
                if *deg == 0 {
                    newly_ready.push(child.clone());
                }
            }
            // Keep deterministic order by original draft index.
            newly_ready.sort_by_key(|id| step_index_by_id[id]);
            for id in newly_ready {
                ready.push_back(id);
            }
        }
    }

    if execution_order.len() != draft.steps.len() {
        return Err(HarnessError::new(
            ErrorCode::CycleDetected,
            "Plan contains a dependency cycle",
        ));
    }

    Ok(ValidatedPlan {
        protocol_version: PROTOCOL_VERSION_V2,
        plan_version: 1,
        mode: draft.mode,
        slots: draft.slots,
        slot_bindings: bindings.clone(),
        steps: validated_steps,
        execution_order,
    })
}

fn compute_effective_risk(min_risk: Risk, params: &Value) -> Risk {
    // Model cannot downgrade risk; params requesting external export or overwrite escalate to L3.
    let mut risk = min_risk;
    if let Some(obj) = params.as_object() {
        if obj.get("overwrite").and_then(Value::as_bool) == Some(true)
            || obj.get("externalTarget").is_some()
        {
            risk = risk.max_of(Risk::L3);
        }
    }
    risk
}

fn check_param_capabilities(
    step_id: &str,
    tool_name: &ToolName,
    params: &Value,
    scope: &ScopeView,
) -> Result<(), HarnessError> {
    if tool_name.as_str() == "gis_spatial_join" {
        if let Some(card) = params.get("cardinality").and_then(Value::as_str) {
            if card == "oneToMany" && !scope.features.contains("gis.spatial_join.one_to_many") {
                return Err(HarnessError::new(
                    ErrorCode::ToolUnavailable,
                    "Host does not support spatial join cardinality 'oneToMany'",
                )
                .with_step(step_id.to_string()));
            }
        }
    }
    Ok(())
}

fn validate_params_against_schema(params: &Value, schema: &Value) -> Result<(), HarnessError> {
    let obj = params.as_object().ok_or_else(|| {
        HarnessError::new(ErrorCode::InvalidParams, "Step params must be a JSON object")
    })?;

    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for req in required {
            if let Some(key) = req.as_str() {
                if !obj.contains_key(key) {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Missing required parameter '{key}'"),
                    ));
                }
            }
        }
    }

    let allow_additional = schema
        .get("additionalProperties")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !allow_additional {
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for key in obj.keys() {
                if !props.contains_key(key) {
                    return Err(HarnessError::new(
                        ErrorCode::InvalidParams,
                        format!("Unknown parameter '{key}'"),
                    ));
                }
            }
        }
    }

    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (key, val) in obj {
            if let Some(prop_schema) = props.get(key) {
                if let Some(enum_vals) = prop_schema.get("enum").and_then(Value::as_array) {
                    if !enum_vals.contains(val) {
                        return Err(HarnessError::new(
                            ErrorCode::InvalidParams,
                            format!("Parameter '{key}' has invalid value {val}"),
                        ));
                    }
                }
                if let Some(expected_type) = prop_schema.get("type").and_then(Value::as_str) {
                    let ok = match expected_type {
                        "string" => val.is_string(),
                        "integer" => val.is_i64() || val.is_u64(),
                        "number" => val.is_number(),
                        "boolean" => val.is_boolean(),
                        "array" => val.is_array(),
                        "object" => val.is_object(),
                        _ => true,
                    };
                    if !ok {
                        return Err(HarnessError::new(
                            ErrorCode::InvalidParams,
                            format!("Parameter '{key}' expected type '{expected_type}'"),
                        ));
                    }
                }
            }
        }
    }

    Ok(())
}
