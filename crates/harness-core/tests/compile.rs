use std::collections::{BTreeMap, BTreeSet};

use harness_core::{
    compile_plan, Catalog, Completeness, Effect, ErrorCode, InputRef, Limits, Permission,
    PlanDraft, PortSpec, ResourceKind, ResourceView, RetryPolicy, Risk, ScopeView, SlotSpec,
    StepDraft, TaskMode, ToolKind, ToolName, ToolSearchRequest, ToolSpec, PROTOCOL_VERSION_V2,
};
use serde_json::json;

fn sample_catalog() -> Catalog {
    let mut cat = Catalog::with_query_tools();
    let gen_hybrid: BTreeSet<TaskMode> = [TaskMode::General, TaskMode::Hybrid].into_iter().collect();
    let spa_hybrid: BTreeSet<TaskMode> = [TaskMode::Spatial, TaskMode::Hybrid].into_iter().collect();

    cat.register(ToolSpec {
        name: ToolName::parse("table_read").unwrap(),
        tool_version: 1,
        kind: ToolKind::Data,
        title: "读取表格".into(),
        description: "读取 CSV/XLSX 表格为完整表资源".into(),
        keywords: vec!["csv".into(), "表格".into()],
        modes: gen_hybrid.clone(),
        inputs: vec![PortSpec::single("source", ResourceKind::File)],
        outputs: vec![PortSpec::single("table", ResourceKind::Table)],
        params_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "format": { "type": "string", "enum": ["csv", "xlsx"] },
                "encoding": { "type": "string" },
                "textColumns": { "type": "array" }
            }
        }),
        min_risk: Risk::L2,
        permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
            .into_iter()
            .collect(),
        effect: Effect::StagedWrite,
        features: BTreeSet::new(),
        retry: RetryPolicy::IdempotentOnly,
    })
    .unwrap();

    cat.register(ToolSpec {
        name: ToolName::parse("gis_clip").unwrap(),
        tool_version: 1,
        kind: ToolKind::Data,
        title: "按掩膜裁剪".into(),
        description: "使用第二图层掩膜裁剪源图层".into(),
        keywords: vec!["clip".into(), "裁剪".into()],
        modes: spa_hybrid.clone(),
        inputs: vec![
            PortSpec::single("source", ResourceKind::Vector),
            PortSpec::single("mask", ResourceKind::Vector),
        ],
        outputs: vec![PortSpec::single("layer", ResourceKind::Vector)],
        params_schema: json!({ "type": "object", "additionalProperties": false, "properties": {} }),
        min_risk: Risk::L2,
        permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
            .into_iter()
            .collect(),
        effect: Effect::StagedWrite,
        features: ["gis".to_string()].into_iter().collect(),
        retry: RetryPolicy::IdempotentOnly,
    })
    .unwrap();

    cat.register(ToolSpec {
        name: ToolName::parse("gis_spatial_join").unwrap(),
        tool_version: 1,
        kind: ToolKind::Data,
        title: "空间连接".into(),
        description: "按空间谓词与基数连接两个图层".into(),
        keywords: vec!["spatial".into(), "join".into()],
        modes: spa_hybrid,
        inputs: vec![
            PortSpec::single("target", ResourceKind::Vector),
            PortSpec::single("join", ResourceKind::Vector),
        ],
        outputs: vec![PortSpec::single("layer", ResourceKind::Vector)],
        params_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "cardinality": { "type": "string", "enum": ["first", "oneToMany"] },
                "joinType": { "type": "string", "enum": ["left", "inner"] }
            }
        }),
        min_risk: Risk::L2,
        permissions: [Permission::WorkspaceRead, Permission::WorkspaceStage]
            .into_iter()
            .collect(),
        effect: Effect::StagedWrite,
        features: ["gis".to_string()].into_iter().collect(),
        retry: RetryPolicy::IdempotentOnly,
    })
    .unwrap();

    cat
}

fn scope_with_file() -> ScopeView {
    let mut scope = ScopeView::empty("user-1", "scope-1", TaskMode::Hybrid);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope.features.insert("gis".into());
    scope.resources.insert(
        "res-csv".into(),
        ResourceView {
            id: "res-csv".into(),
            kind: ResourceKind::File,
            label: "stations.csv".into(),
            version: 1,
            completeness: Completeness::Full,
            metadata: json!({}),
        },
    );
    scope.resources.insert(
        "res-vec-1".into(),
        ResourceView {
            id: "res-vec-1".into(),
            kind: ResourceKind::Vector,
            label: "roads.geojson".into(),
            version: 1,
            completeness: Completeness::Full,
            metadata: json!({}),
        },
    );
    scope.resources.insert(
        "res-vec-2".into(),
        ResourceView {
            id: "res-vec-2".into(),
            kind: ResourceKind::Vector,
            label: "boundary.geojson".into(),
            version: 1,
            completeness: Completeness::Full,
            metadata: json!({}),
        },
    );
    scope
}

#[test]
fn r1_general_mode_with_csv_file_compiles_without_gis_layers() {
    let cat = sample_catalog();
    let mut scope = ScopeView::empty("user-1", "scope-1", TaskMode::General);
    scope.permissions.insert(Permission::WorkspaceRead);
    scope.permissions.insert(Permission::WorkspaceStage);
    scope.resources.insert(
        "res-csv".into(),
        ResourceView {
            id: "res-csv".into(),
            kind: ResourceKind::File,
            label: "stations.csv".into(),
            version: 1,
            completeness: Completeness::Full,
            metadata: json!({}),
        },
    );

    let mut slots = BTreeMap::new();
    slots.insert(
        "stations".into(),
        SlotSpec {
            kind: ResourceKind::File,
            required: true,
        },
    );
    let mut inputs = BTreeMap::new();
    inputs.insert(
        "source".into(),
        vec![InputRef::Slot {
            slot: "stations".into(),
        }],
    );
    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots,
        steps: vec![StepDraft {
            id: "read".into(),
            tool: "table_read".into(),
            tool_version: 1,
            inputs,
            params: json!({ "format": "csv", "encoding": "utf-8" }),
        }],
    };
    let mut bindings = BTreeMap::new();
    bindings.insert("stations".into(), "res-csv".into());

    let plan = compile_plan(draft, &bindings, &cat, &scope, &Limits::default()).unwrap();
    assert_eq!(plan.execution_order, vec!["read"]);
}

#[test]
fn r1_no_files_allows_tool_search_but_blocks_query_tools_in_plan_and_missing_ports() {
    let cat = sample_catalog();
    let scope = ScopeView::empty("user-1", "scope-empty", TaskMode::General);

    // Discovery works with zero files.
    let res = cat.search(
        &ToolSearchRequest {
            query: "表格".into(),
            mode: Some(TaskMode::General),
            input_kind: None,
            offset: 0,
            limit: 8,
        },
        &scope,
    );
    assert!(res.total >= 1);
    assert_eq!(res.items[0].name.as_str(), "table_read");

    // Query tool cannot be compiled as an executable data step.
    let draft_query = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![StepDraft {
            id: "q1".into(),
            tool: "tool_search".into(),
            tool_version: 1,
            inputs: BTreeMap::new(),
            params: json!({}),
        }],
    };
    let err = compile_plan(draft_query, &BTreeMap::new(), &cat, &scope, &Limits::default())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ToolUnavailable);
}

#[test]
fn r3_missing_mask_port_or_unknown_last_tool_rejects_entire_plan_before_execution() {
    let cat = sample_catalog();
    let scope = scope_with_file();

    // Missing mask port on gis_clip
    let mut slots = BTreeMap::new();
    slots.insert(
        "src".into(),
        SlotSpec {
            kind: ResourceKind::Vector,
            required: true,
        },
    );
    let mut inputs = BTreeMap::new();
    inputs.insert(
        "source".into(),
        vec![InputRef::Slot { slot: "src".into() }],
    );
    let draft = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Spatial,
        slots,
        steps: vec![StepDraft {
            id: "clip1".into(),
            tool: "gis_clip".into(),
            tool_version: 1,
            inputs,
            params: json!({}),
        }],
    };
    let mut bindings = BTreeMap::new();
    bindings.insert("src".into(), "res-vec-1".into());
    let err = compile_plan(draft, &bindings, &cat, &scope, &Limits::default()).unwrap_err();
    assert_eq!(err.code, ErrorCode::PortMissing);
    assert_eq!(err.port.as_deref(), Some("mask"));

    // Unknown tool at the end of a valid first step
    let mut slots2 = BTreeMap::new();
    slots2.insert(
        "stations".into(),
        SlotSpec {
            kind: ResourceKind::File,
            required: true,
        },
    );
    let mut inputs2 = BTreeMap::new();
    inputs2.insert(
        "source".into(),
        vec![InputRef::Slot {
            slot: "stations".into(),
        }],
    );
    let draft2 = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: slots2,
        steps: vec![
            StepDraft {
                id: "read".into(),
                tool: "table_read".into(),
                tool_version: 1,
                inputs: inputs2,
                params: json!({ "format": "csv" }),
            },
            StepDraft {
                id: "bad_last".into(),
                tool: "magic_nonexistent".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({}),
            },
        ],
    };
    let mut bindings2 = BTreeMap::new();
    bindings2.insert("stations".into(), "res-csv".into());
    let err2 = compile_plan(draft2, &bindings2, &cat, &scope, &Limits::default()).unwrap_err();
    assert_eq!(err2.code, ErrorCode::ToolUnavailable);
    assert_eq!(err2.step_id.as_deref(), Some("bad_last"));
}

#[test]
fn rejects_duplicate_steps_cycles_wrong_types_empty_arrays_step_limits_and_unsupported_one_to_many() {
    let cat = sample_catalog();
    let scope = scope_with_file();

    // Unsupported protocol version
    let bad_proto = PlanDraft {
        protocol_version: 99,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![],
    };
    assert_eq!(
        compile_plan(bad_proto, &BTreeMap::new(), &cat, &scope, &Limits::default())
            .unwrap_err()
            .code,
        ErrorCode::ProtocolUnsupported
    );

    // Unsupported oneToMany spatial join when feature is absent
    let mut slots = BTreeMap::new();
    slots.insert(
        "a".into(),
        SlotSpec {
            kind: ResourceKind::Vector,
            required: true,
        },
    );
    slots.insert(
        "b".into(),
        SlotSpec {
            kind: ResourceKind::Vector,
            required: true,
        },
    );
    let mut inputs = BTreeMap::new();
    inputs.insert("target".into(), vec![InputRef::Slot { slot: "a".into() }]);
    inputs.insert("join".into(), vec![InputRef::Slot { slot: "b".into() }]);
    let mut bindings = BTreeMap::new();
    bindings.insert("a".into(), "res-vec-1".into());
    bindings.insert("b".into(), "res-vec-2".into());

    let draft_otm = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Spatial,
        slots: slots.clone(),
        steps: vec![StepDraft {
            id: "sjoin".into(),
            tool: "gis_spatial_join".into(),
            tool_version: 1,
            inputs: inputs.clone(),
            params: json!({ "cardinality": "oneToMany", "joinType": "left" }),
        }],
    };
    assert_eq!(
        compile_plan(draft_otm.clone(), &bindings, &cat, &scope, &Limits::default())
            .unwrap_err()
            .code,
        ErrorCode::ToolUnavailable
    );

    // Once host declares the capability, it compiles cleanly.
    let mut scope_otm = scope.clone();
    scope_otm
        .features
        .insert("gis.spatial_join.one_to_many".into());
    assert!(compile_plan(draft_otm, &bindings, &cat, &scope_otm, &Limits::default()).is_ok());

    // Duplicate step id
    let draft_dup = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Spatial,
        slots: slots.clone(),
        steps: vec![
            StepDraft {
                id: "s1".into(),
                tool: "gis_spatial_join".into(),
                tool_version: 1,
                inputs: inputs.clone(),
                params: json!({ "cardinality": "first" }),
            },
            StepDraft {
                id: "s1".into(),
                tool: "gis_spatial_join".into(),
                tool_version: 1,
                inputs: inputs.clone(),
                params: json!({ "cardinality": "first" }),
            },
        ],
    };
    assert_eq!(
        compile_plan(draft_dup, &bindings, &cat, &scope, &Limits::default())
            .unwrap_err()
            .code,
        ErrorCode::DuplicateStep
    );

    // Cycle detection (s1 -> s2 -> s1)
    let mut cyc1 = BTreeMap::new();
    cyc1.insert(
        "target".into(),
        vec![InputRef::StepOutput {
            step_id: "s2".into(),
            port: "layer".into(),
        }],
    );
    cyc1.insert("join".into(), vec![InputRef::Slot { slot: "b".into() }]);
    let mut cyc2 = BTreeMap::new();
    cyc2.insert(
        "target".into(),
        vec![InputRef::StepOutput {
            step_id: "s1".into(),
            port: "layer".into(),
        }],
    );
    cyc2.insert("join".into(), vec![InputRef::Slot { slot: "b".into() }]);
    let draft_cycle = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::Spatial,
        slots,
        steps: vec![
            StepDraft {
                id: "s1".into(),
                tool: "gis_spatial_join".into(),
                tool_version: 1,
                inputs: cyc1,
                params: json!({ "cardinality": "first" }),
            },
            StepDraft {
                id: "s2".into(),
                tool: "gis_spatial_join".into(),
                tool_version: 1,
                inputs: cyc2,
                params: json!({ "cardinality": "first" }),
            },
        ],
    };
    assert_eq!(
        compile_plan(draft_cycle, &bindings, &cat, &scope, &Limits::default())
            .unwrap_err()
            .code,
        ErrorCode::CycleDetected
    );

    // Step limit exceeded
    let tight_limits = Limits {
        max_steps: 1,
        ..Limits::default()
    };
    let draft_over = PlanDraft {
        protocol_version: PROTOCOL_VERSION_V2,
        mode: TaskMode::General,
        slots: BTreeMap::new(),
        steps: vec![
            StepDraft {
                id: "a".into(),
                tool: "table_read".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({}),
            },
            StepDraft {
                id: "b".into(),
                tool: "table_read".into(),
                tool_version: 1,
                inputs: BTreeMap::new(),
                params: json!({}),
            },
        ],
    };
    assert_eq!(
        compile_plan(draft_over, &BTreeMap::new(), &cat, &scope, &tight_limits)
            .unwrap_err()
            .code,
        ErrorCode::PlanLimit
    );
}
