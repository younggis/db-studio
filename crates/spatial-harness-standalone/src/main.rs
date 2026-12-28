//! Standalone Spatial Harness. No desktop runtime, database credentials or Node required.
mod config;
mod runtime;
mod v2;
use gis_agent::{
    host::{check_gdal, ExecutionHost, ModelHost, PlanningHost},
    tool_registry, AgentSession, PipelineTemplate, PlanStepStatus, RiskLevel,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, IsTerminal},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Spatial Harness
  spatial-harness [--info | --list-tools | doctor | config test] [--json]
  spatial-harness jobs | status ID | preview ID [HANDLE [10|100|500]] | pause ID | cancel ID | forget ID REVISION
  spatial-harness resume ID REVISION [--approve CHECKPOINT | --reject CHECKPOINT] [--step]
  spatial-harness (run | prepare) --input FILE [--input FILE ...]
      (--tool NAME | --rules TEXT | --prompt TEXT | --template FILE)
      [--args JSON] [--approve-temp] [--json]
--rules uses the local planner. --prompt requires a configured model.
--args is a JSON object for --tool. L3 operations require interactive approval.
prepare saves a paused job. --approve-temp applies to run only.
Exit codes: 0 success, 1 execution error, 2 input/configuration error, 3 approval required.";

type Reply = Result<(u8, Value), String>;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let json_mode = args.iter().any(|v| v == "--json");
    args.retain(|v| v != "--json");
    if args.iter().any(|v| v == "--help" || v == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let (code, data) = dispatch(&args, json_mode)
        .await
        .unwrap_or_else(|message| (2, json!({"status":"error","message":message})));
    if json_mode {
        println!("{data}");
    } else if let Some(tools) = data.as_array() {
        for t in tools {
            println!(
                "[{}] {}  {}",
                t["risk"].as_str().unwrap_or_default(),
                t["name"].as_str().unwrap_or_default(),
                t["description"].as_str().unwrap_or_default()
            );
        }
    } else {
        println!("{data:#}");
    }
    ExitCode::from(code)
}

async fn dispatch(args: &[String], json_mode: bool) -> Reply {
    let tokens: Vec<_> = args.iter().map(String::as_str).collect();
    let tools = tool_registry();
    match tokens.as_slice() {
        [] | ["--info"] => {
            let count = |level| tools.iter().filter(|t| t.risk == level).count();
            Ok((
                0,
                json!({"name":"spatial-harness-standalone","version":env!("CARGO_PKG_VERSION"),
                "registeredTools":tools.len(),"implementedTools":tools.len(),"status":"ready",
                "riskBreakdown":{"L1":count(RiskLevel::L1),"L2":count(RiskLevel::L2),"L3":count(RiskLevel::L3)}}),
            ))
        }
        ["--list-tools"] | ["tools"] => Ok((0, json!(tools))),
        ["doctor"] => {
            let settings = config::load();
            let gdal = check_gdal();
            let ready = gdal.is_ok() && settings.is_ok();
            Ok((
                if ready { 0 } else { 2 },
                json!({"status":if ready{"ready"}else{"limited"},
                "overlayVersion":1,
                "temporaryTools":tools.iter().filter(|t|t.risk==RiskLevel::L2 && ExecutionHost::default().supports(t.name)).map(|t|t.name).collect::<Vec<_>>(),
                "gdalAvailable":gdal.is_ok(),"gdalError":gdal.err(),"databaseExecutor":false,
                "unavailableTools":tools.iter().filter(|t| !ExecutionHost::default().supports(t.name)).map(|t| t.name).collect::<Vec<_>>(),
                "modelConfigured":settings.as_ref().is_ok_and(|s|!s.api_key.is_empty()),
                "configError":settings.err(),"tools":tools.len()}),
            ))
        }
        ["config", "test"] => {
            let settings = config::load()?;
            if settings.api_key.is_empty() {
                return Err("MODEL_NOT_CONFIGURED".into());
            }
            ai_core::test_chat_connection(&settings)
                .await
                .map_err(|_| "模型连接测试失败，请检查地址、模型名称与凭证")?;
            Ok((0, json!({"status":"connected","model":settings.model})))
        }
        ["v2", rest @ ..] => v2::dispatch(rest, json_mode),
        ["run", rest @ ..] => run(rest, json_mode, false).await,
        ["prepare", rest @ ..] => run(rest, json_mode, true).await,
        ["jobs" | "status" | "preview" | "forget" | "resume" | "pause" | "cancel", ..] => {
            runtime::command(&tokens, json_mode)
        }
        _ => Err("未知命令，请查看 --help".into()),
    }
}

async fn run(args: &[&str], json_mode: bool, durable: bool) -> Reply {
    let mut it = args.iter().copied();
    let mut files = Vec::new();
    let mut mode = None;
    let mut params = None;
    let mut approve_temp = false;
    while let Some(key) = it.next() {
        if key == "--approve-temp" {
            approve_temp = true;
            continue;
        }
        let value = it
            .next()
            .filter(|x| !x.trim().is_empty() && !x.starts_with("--"))
            .ok_or("参数缺少值")?;
        match key {
            "--input" => files.push(value),
            "--tool" | "--rules" | "--prompt" | "--template" if mode.is_none() => {
                mode = Some((key, value))
            }
            "--args" if params.is_none() => params = Some(value),
            _ => return Err("未知参数或重复指定执行模式".into()),
        }
    }
    let (kind, value) = mode.ok_or("请指定一种执行模式")?;
    if files.is_empty() || files.iter().any(|p| !Path::new(p).is_file()) {
        return Err("请用 --input 指定存在的输入文件".into());
    }
    if params.is_some() && kind != "--tool" {
        return Err("--args 仅用于 --tool".into());
    }
    if durable && approve_temp {
        return Err("持久任务需按检查点审批".into());
    }
    let mut session = AgentSession::new();
    let workspace = std::path::PathBuf::from(&session.temp_dir);
    if durable {
        let dir = runtime::root()?.join(&session.id);
        fs::create_dir(&dir).map_err(|e| e.to_string())?;
        session.temp_dir = dir.to_str().ok_or("工作目录路径无法编码")?.to_owned();
    }
    let result = async {
        for file in files {
            let path = Path::new(file);
            let input = if durable {
                std::path::absolute(path).map_err(|e| e.to_string())?
            } else {
                path.to_path_buf()
            };
            session.register_file(
                input.to_str().ok_or("输入路径无法编码")?,
                path.file_name().unwrap_or_default().to_string_lossy(),
            );
        }
        let inputs = if durable {
            Some(runtime::fingerprint(&session)?)
        } else {
            None
        };
        match kind {
            "--rules" => session.start_plan(value, "L1")?,
            "--tool" => {
                session.run_single_tool(value, "L1")?;
                if params.is_none()
                    && session.handles.len() == 2
                    && matches!(
                        value,
                        "gis_clip" | "gis_intersect" | "gis_difference" | "gis_spatial_join"
                    )
                {
                    let step = &mut session.plan[0];
                    step.input_handles = vec!["L1".into(), "L2".into()];
                    step.args.insert("sourceHandle".into(), json!("L1"));
                    step.args.insert("maskHandle".into(), json!("L2"));
                    step.args.insert("overlayVersion".into(), json!(1));
                }
                if let Some(raw) = params {
                    let obj: serde_json::Map<String, Value> =
                        serde_json::from_str(raw).map_err(|_| "--args 需要 JSON 对象")?;
                    if obj.get("sourceHandle").is_some_and(|v| v != "L1")
                        || obj.contains_key("outputHandle")
                    {
                        return Err("请将主输入列为第一个文件，临时输出由运行时分配".into());
                    }
                    session.plan[0].args.extend(obj);
                }
            }
            "--template" => {
                let tpl: PipelineTemplate =
                    serde_json::from_slice(&fs::read(value).map_err(|e| e.to_string())?)
                        .map_err(|_| "无法解析 PipelineTemplate")?;
                // Never silently substitute the first file for a missing overlay.
                for step in &tpl.steps {
                    if step.args.get("overlayVersion").is_some()
                        && step
                            .input_handles
                            .iter()
                            .any(|h| h.starts_with('L') && !session.handles.contains_key(h))
                    {
                        return Err("缺少双图层模板输入".into());
                    }
                }
                let id = tpl.id.clone();
                session.templates.push(tpl);
                session.run_template(&id)?;
            }
            "--prompt" => {
                let host =
                    ModelHost::embedded(&config::load()?, None)?.ok_or("MODEL_NOT_CONFIGURED")?;
                session.begin_run(value)?;
                let id = session.run_id.clone().ok_or("运行未初始化")?;
                let draft = host
                    .plan(session.planning_request(value))
                    .await
                    .map_err(|_| "模型请求或计划解析失败，未执行工具")?;
                session.accept_model_plan(&id, draft)?;
            }
            _ => unreachable!(),
        }
        if let Some(inputs) = inputs {
            validate_plan(&session)?;
            return runtime::prepare(&session, inputs);
        }
        execute(
            &mut session,
            approve_temp,
            !json_mode && io::stdin().is_terminal(),
        )
    }
    .await;
    // Only remove an empty, session-owned directory. Materialized results remain accessible.
    let _ = fs::remove_dir(workspace);
    if durable && result.is_err() {
        let _ = fs::remove_dir(&session.temp_dir);
    }
    result
}

fn validate_plan(s: &AgentSession) -> Result<(), String> {
    let host = ExecutionHost::default();
    if let Some(step) = s.plan.iter().find(|s| !host.supports(&s.tool_name)) {
        return Err(format!(
            "独立版未提供数据库执行器，计划未执行：{}",
            step.tool_name
        ));
    }
    Ok(())
}

fn execute(s: &mut AgentSession, approve_temp: bool, interactive: bool) -> Reply {
    let id = s.run_id.clone().ok_or("运行未初始化")?;
    let host = ExecutionHost::files(false, approve_temp);
    validate_plan(s)?;
    let (code, status) = loop {
        s.advance(host);
        let Some(cp) = s.checkpoints.first() else {
            break if s.plan_all_completed() {
                (0, "completed")
            } else {
                (1, "failed")
            };
        };
        let cp_id = cp.id.clone();
        {
            if !interactive {
                break (3, "waiting_approval");
            }
            let step = s.plan.iter().find(|p| p.step_id == cp.step_id);
            eprintln!(
                "[{}] {} {} {:?}，输入 yes 执行，其余取消",
                cp.risk.as_str(),
                cp.tool_name,
                cp.summary,
                step.map(|p| &p.args)
            );
            let mut answer = String::new();
            io::stdin()
                .read_line(&mut answer)
                .map_err(|e| e.to_string())?;
            if answer.trim() != "yes" {
                s.abort_run("用户取消");
                break (1, "aborted");
            }
        }
        s.resolve_checkpoint_by_id(&id, &cp_id, true)?;
    };
    Ok((code, report(s, status)))
}

fn report(s: &AgentSession, status: &str) -> Value {
    let outputs: Vec<_> = s
        .plan
        .iter()
        .filter(|p| p.status == PlanStepStatus::Completed)
        .filter_map(|p| s.handles.get(p.output_handle.as_ref()?))
        .filter(|h| Path::new(&h.path).is_file())
        .collect();
    json!({"runId":s.run_id,"status":status,"steps":s.plan,"checkpoints":s.checkpoints,
        "outputs":outputs,"planNote":s.last_plan_note,"logs":s.logs})
}
