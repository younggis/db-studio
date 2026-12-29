//! Controlled WhiteboxTools (MIT, Rust) backend adapter for Spatial Harness.
//!
//! Exposes 440+ hydrology, terrain, geomorphometry, LiDAR, and remote-sensing
//! operators via two high-cohesion ReAct meta-tools:
//! - `gis_whitebox_search` (L1): on-demand tool discovery (`--listtools` / `--toolparameters`)
//! - `gis_whitebox_run` (L2): sandboxed execution with handle resolution (`L*`/`T*`) and temp registration.
//!
//! WhiteboxTools is completely optional: when `whitebox_tools(.exe)` is not bundled
//! or on `PATH`, the adapter degrades gracefully with an actionable installation hint.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value};

use crate::{AgentSession, PlanStep};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhiteboxToolInfo {
    pub name: String,
    pub description: String,
}

fn binary_names() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["whitebox_tools.exe", "whitebox_tools"]
    }
    #[cfg(not(windows))]
    {
        &["whitebox_tools"]
    }
}

fn push_candidate_dirs(dirs: &mut Vec<PathBuf>, base: &Path) {
    let mut cur = Some(base);
    for _ in 0..6 {
        let Some(anc) = cur else { break };
        dirs.push(anc.join("whitebox"));
        dirs.push(anc.join("whitebox").join("WBT"));
        dirs.push(anc.join("resources").join("whitebox"));
        dirs.push(anc.join("apps").join("desktop").join("resources").join("whitebox"));
        cur = anc.parent();
    }
}

/// Auto-discovers an installed or bundled `whitebox_tools` executable.
pub fn find_whitebox_binary() -> Option<PathBuf> {
    for env_key in ["DBSTUDIO_WHITEBOX_BIN", "WHITEBOX_TOOLS_BIN"] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_file() {
                    return Some(p);
                }
                if p.is_dir() {
                    for name in binary_names() {
                        let cand = p.join(name);
                        if cand.is_file() {
                            return Some(cand);
                        }
                    }
                }
            }
        }
    }

    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            push_candidate_dirs(&mut dirs, parent);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_candidate_dirs(&mut dirs, &cwd);
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for part in std::env::split_paths(&path_var) {
            dirs.push(part);
        }
    }

    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        for name in binary_names() {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn missing_binary_hint() -> String {
    "未检测到 WhiteboxTools 可执行程序（whitebox_tools.exe）。\
     如需使用 440+ 水文/地形/LiDAR/遥感专业算子，请从 https://www.whiteboxgeo.com/download-whiteboxtools/ 下载 MIT 开源版，\
     将 whitebox_tools.exe 放入程序同级 whitebox/ 目录（或 apps/desktop/resources/whitebox/），\
     或设置环境变量 DBSTUDIO_WHITEBOX_BIN 指向 whitebox_tools.exe 后重试。"
        .to_string()
}

/// Strict whitelist validation for Whitebox tool names to prevent flag/command injection.
pub fn validate_tool_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return Err("Whitebox 工具名不能为空且长度不得超过 80 字符。".into());
    }
    let mut chars = trimmed.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_alphabetic() {
        return Err(format!("非法 Whitebox 工具名 `{trimmed}`：必须以英文字母开头。"));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "非法 Whitebox 工具名 `{trimmed}`：只允许英文字母、数字和下划线。"
        ));
    }
    Ok(trimmed.to_string())
}

/// Strict validation for CLI flag names (e.g. `dem`, `input`, `output`, `threshold`).
pub fn validate_flag_name(raw: &str) -> Result<String, String> {
    let cleaned = raw.trim().trim_start_matches('-');
    if cleaned.is_empty() || cleaned.len() > 64 {
        return Err(format!("非法 Whitebox 参数名 `{raw}`。"));
    }
    if !cleaned
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "非法 Whitebox 参数名 `{raw}`：只允许字母、数字、下划线或连字符。"
        ));
    }
    Ok(cleaned.to_string())
}

/// Parses `whitebox_tools --listtools` stdout lines (`ToolName: Description`).
pub fn parse_listtools_output(stdout: &str) -> Vec<WhiteboxToolInfo> {
    let mut tools = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("All ")
            || trimmed.starts_with("Available Tools")
            || trimmed.starts_with("===")
        {
            continue;
        }
        if let Some((name, desc)) = trimmed.split_once(':') {
            let name = name.trim();
            let desc = desc.trim();
            if !name.is_empty()
                && !name.contains(' ')
                && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            {
                tools.push(WhiteboxToolInfo {
                    name: name.to_string(),
                    description: desc.to_string(),
                });
            }
        }
    }
    tools
}

fn infer_output_ext(tool_name: &str, explicit_ext: Option<&str>) -> String {
    if let Some(ext) = explicit_ext {
        let cleaned = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        if matches!(
            cleaned.as_str(),
            "tif" | "tiff" | "shp" | "geojson" | "gpkg" | "las" | "laz" | "html" | "txt" | "csv"
        ) {
            return cleaned;
        }
    }
    let lower = tool_name.to_ascii_lowercase();
    if lower.contains("vector")
        || lower.contains("polygon")
        || lower.contains("polyline")
        || lower.contains("streams_to_vector")
        || lower.contains("raster_to_vector")
        || lower.contains("contours")
    {
        "shp".to_string()
    } else if lower.contains("lidar") && !lower.contains("grid") && !lower.contains("dem") && !lower.contains("tin") {
        "las".to_string()
    } else if lower.contains("report") || lower.contains("histogram") || lower.contains("hypsometric") {
        "html".to_string()
    } else {
        "tif".to_string()
    }
}

fn create_hidden_command(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// L1 tool: `gis_whitebox_search` — search WhiteboxTools catalog and inspect tool parameters.
pub fn run_whitebox_search(step: &PlanStep) -> Result<(String, Vec<String>), String> {
    let bin = find_whitebox_binary().ok_or_else(missing_binary_hint)?;
    let exact_tool = step
        .args
        .get("toolName")
        .or_else(|| step.args.get("tool"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(tool_raw) = exact_tool {
        let tool_name = validate_tool_name(tool_raw)?;
        let out = create_hidden_command(&bin)
            .arg(format!("--toolparameters={tool_name}"))
            .output()
            .map_err(|e| format!("调用 whitebox_tools 失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !out.status.success() || stdout.is_empty() {
            return Err(format!(
                "查询 Whitebox 工具 `{tool_name}` 参数失败：{}",
                if stderr.is_empty() { stdout } else { stderr }
            ));
        }
        let clipped: String = stdout.chars().take(2400).collect();
        return Ok((
            format!("Whitebox 工具 `{tool_name}` 参数定义：\n{clipped}"),
            Vec::new(),
        ));
    }

    let keyword = step
        .args
        .get("keyword")
        .or_else(|| step.args.get("query"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let limit = step
        .args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(15)
        .clamp(1, 40) as usize;

    let out = create_hidden_command(&bin)
        .arg("--listtools")
        .output()
        .map_err(|e| format!("调用 whitebox_tools --listtools 失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let all_tools = parse_listtools_output(&stdout);
    let kw_terms: Vec<String> = keyword
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let tools: Vec<WhiteboxToolInfo> = if kw_terms.is_empty() {
        all_tools
    } else {
        all_tools
            .into_iter()
            .filter(|t| {
                let hay = format!("{} {}", t.name, t.description).to_ascii_lowercase();
                kw_terms.iter().all(|term| hay.contains(term))
            })
            .collect()
    };
    if tools.is_empty() {
        return Ok((
            format!(
                "未找到匹配关键词「{keyword}」的 WhiteboxTools 算子（可尝试英文关键词如 slope / watershed / breach / flow / lidar / curvature）。"
            ),
            Vec::new(),
        ));
    }

    let total = tools.len();
    let lines: Vec<String> = tools
        .iter()
        .take(limit)
        .map(|t| format!("- {}: {}", t.name, t.description))
        .collect();
    let mut summary = format!(
        "匹配到 {total} 个 WhiteboxTools 算子（展示前 {} 个）：\n{}",
        lines.len(),
        lines.join("\n")
    );

    // If narrowed down to 1-2 tools, automatically include parameter schema for the top match
    // so the ReAct agent saves a round-trip.
    if total <= 2 {
        if let Some(first) = tools.first() {
            if let Ok(p_out) = create_hidden_command(&bin)
                .arg(format!("--toolparameters={}", first.name))
                .output()
            {
                let p_txt = String::from_utf8_lossy(&p_out.stdout).trim().to_string();
                if !p_txt.is_empty() {
                    let brief: String = p_txt.chars().take(1200).collect();
                    summary.push_str(&format!("\n\n首选算子 `{}` 参数：\n{brief}", first.name));
                }
            }
        }
    }

    Ok((summary, Vec::new()))
}

/// Resolves Whitebox parameters: maps workspace handle IDs (`L1`, `T1`) to local file paths,
/// and enforces output sandboxing inside `session.temp_dir`.
pub fn build_whitebox_args(
    session: &AgentSession,
    tool_name: &str,
    raw_params: &Map<String, Value>,
    out_path: &Path,
) -> Result<Vec<String>, String> {
    let mut cli_args: Vec<String> = vec![
        format!("--wd={}", session.temp_dir),
        format!("--run={tool_name}"),
    ];
    let mut has_output_flag = false;

    for (k, v) in raw_params {
        let flag = validate_flag_name(k)?;
        let lower_flag = flag.to_ascii_lowercase();
        // Force any output parameter into the sandboxed temp output path (L2 boundary).
        if lower_flag == "output" || lower_flag == "o" || lower_flag == "out" {
            has_output_flag = true;
            cli_args.push(format!("--output={}", out_path.display()));
            continue;
        }
        match v {
            Value::Null => {}
            Value::Bool(b) => {
                if *b {
                    cli_args.push(format!("--{flag}"));
                }
            }
            Value::Number(n) => {
                cli_args.push(format!("--{flag}={n}"));
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    continue;
                }
                // Resolve workspace handle IDs (L1 / T1) to real file paths automatically.
                if let Some(handle) = session.handles.get(trimmed) {
                    if handle.path.starts_with("db://") {
                        return Err(format!(
                            "WhiteboxTools 仅处理本地栅格/矢量文件，句柄 `{trimmed}` 为数据库表，请先导出或查询为临时图层。"
                        ));
                    }
                    cli_args.push(format!("--{flag}={}", handle.path));
                } else {
                    if trimmed.contains("..") && (trimmed.contains('/') || trimmed.contains('\\')) {
                        return Err(format!("参数 `--{flag}` 包含非法路径穿越片段 `..`。"));
                    }
                    cli_args.push(format!("--{flag}={trimmed}"));
                }
            }
            Value::Array(arr) => {
                let mut resolved = Vec::new();
                for item in arr {
                    if let Some(s) = item.as_str() {
                        let t = s.trim();
                        if let Some(h) = session.handles.get(t) {
                            resolved.push(h.path.clone());
                        } else {
                            resolved.push(t.to_string());
                        }
                    } else {
                        resolved.push(item.to_string());
                    }
                }
                cli_args.push(format!("--{flag}={}", resolved.join(";")));
            }
            Value::Object(_) => {
                return Err(format!("Whitebox 参数 `--{flag}` 不支持嵌套 JSON 对象。"));
            }
        }
    }

    if !has_output_flag {
        cli_args.push(format!("--output={}", out_path.display()));
    }
    cli_args.push("-v".to_string());
    Ok(cli_args)
}

/// L2 tool: `gis_whitebox_run` — execute a WhiteboxTools operator in the session temp sandbox.
pub fn run_whitebox_tool(
    session: &mut AgentSession,
    step: &PlanStep,
) -> Result<(String, Vec<String>), String> {
    let bin = find_whitebox_binary().ok_or_else(missing_binary_hint)?;
    let tool_raw = step
        .args
        .get("toolName")
        .or_else(|| step.args.get("tool"))
        .and_then(|v| v.as_str())
        .ok_or("缺少必填参数 `toolName`（请先通过 gis_whitebox_search 确认算子名称）")?;
    let tool_name = validate_tool_name(tool_raw)?;

    let out_id = step.output_handle.clone().ok_or("缺少输出句柄")?;
    let _ = std::fs::create_dir_all(&session.temp_dir);
    let ext = infer_output_ext(
        &tool_name,
        step.args.get("outputExt").and_then(|v| v.as_str()),
    );
    let out_path = PathBuf::from(&session.temp_dir).join(format!("{out_id}.{ext}"));
    let _ = std::fs::remove_file(&out_path);

    let mut params = step
        .args
        .get("params")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    // Convenience fallback: if caller passed `sourceHandle` at top level and params has no input/dem, map it.
    if let Some(src) = step.args.get("sourceHandle").and_then(|v| v.as_str()) {
        let has_input = params.keys().any(|k| {
            let l = k.to_ascii_lowercase();
            l == "input" || l == "i" || l == "dem" || l == "inputs"
        });
        if !has_input {
            let key = if tool_name.to_ascii_lowercase().contains("breach")
                || tool_name.to_ascii_lowercase().contains("fill")
                || tool_name.to_ascii_lowercase().contains("slope")
                || tool_name.to_ascii_lowercase().contains("aspect")
                || tool_name.to_ascii_lowercase().contains("hillshade")
                || tool_name.to_ascii_lowercase().contains("flow")
                || tool_name.to_ascii_lowercase().contains("watershed")
            {
                "dem"
            } else {
                "input"
            };
            params.insert(key.to_string(), Value::String(src.to_string()));
        }
    }

    let cli_args = build_whitebox_args(session, &tool_name, &params, &out_path)?;
    let out = create_hidden_command(&bin)
        .args(&cli_args)
        .output()
        .map_err(|e| format!("启动 whitebox_tools 执行 `{tool_name}` 失败：{e}"))?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();

    if !out.status.success() {
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("退出码 {:?}", out.status.code())
        };
        let clipped: String = detail.chars().take(1200).collect();
        return Err(format!(
            "WhiteboxTools `{tool_name}` 执行失败：{clipped}（可调用 gis_whitebox_search(toolName=\"{tool_name}\") 核对准确参数名）"
        ));
    }

    if out_path.exists() {
        let label = format!("Whitebox · {tool_name}");
        let handle = session.register_temp_handle(&out_id, out_path.display().to_string(), label);
        let detail = if let Some(fc) = handle.feature_count {
            format!("Whitebox `{tool_name}` 执行完成 → {out_id}（{fc} 要素）")
        } else {
            format!("Whitebox `{tool_name}` 执行完成 → {out_id}（{}）", out_path.file_name().and_then(|s| s.to_str()).unwrap_or("output"))
        };
        Ok((detail, Vec::new()))
    } else {
        let tail: String = stdout.chars().rev().take(400).collect::<String>().chars().rev().collect();
        Ok((
            format!("Whitebox `{tool_name}` 执行完成：{tail}"),
            vec!["该算子未在预期路径生成图层文件，请查看输出摘要。".into()],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_tool_name_and_blocks_injection() {
        assert_eq!(validate_tool_name("BreachDepressions").unwrap(), "BreachDepressions");
        assert_eq!(validate_tool_name("d8_flow_accumulation").unwrap(), "d8_flow_accumulation");
        assert!(validate_tool_name("").is_err());
        assert!(validate_tool_name("--help").is_err());
        assert!(validate_tool_name("Slope && calc").is_err());
        assert!(validate_tool_name("../evil").is_err());
    }

    #[test]
    fn parses_listtools_output_and_filters_keywords() {
        let sample = "\
All 448 Available Tools:
BreachDepressions: Breaches all of the depressions in a DEM.
D8FlowAccumulation: Calculates a D8 flow accumulation raster from an input DEM.
Slope: Calculates a slope raster from an input DEM.
";
        let tools = parse_listtools_output(sample);
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0].name, "BreachDepressions");
        assert_eq!(tools[1].name, "D8FlowAccumulation");
        assert_eq!(tools[2].name, "Slope");
    }

    #[test]
    fn resolves_handle_args_and_forces_temp_sandbox_output() {
        let mut session = AgentSession::new();
        session.handles.insert(
            "L1".into(),
            crate::LayerHandle {
                id: "L1".into(),
                path: r"F:\data\dem.tif".into(),
                label: "dem.tif".into(),
                is_temp: false,
                geometry_type: None,
                feature_count: None,
                crs: Some("EPSG:32648".into()),
            },
        );
        let out_path = PathBuf::from(&session.temp_dir).join("T1.tif");
        let params: Map<String, Value> = serde_json::from_value(json!({
            "dem": "L1",
            "output": "C:\\Windows\\System32\\pwned.tif",
            "flat_increment": 0.001,
            "fill_pits": true
        }))
        .unwrap();
        let args = build_whitebox_args(&session, "BreachDepressions", &params, &out_path).unwrap();
        assert!(args.iter().any(|a| a == r"--dem=F:\data\dem.tif"), "args={args:?}");
        assert!(
            args.iter().any(|a| a == &format!("--output={}", out_path.display())),
            "must sandbox output to temp_dir: {args:?}"
        );
        assert!(!args.iter().any(|a| a.contains("System32")), "must ignore attacker output path");
        assert!(args.iter().any(|a| a == "--flat_increment=0.001"));
        assert!(args.iter().any(|a| a == "--fill_pits"));
    }

    #[test]
    fn real_bundled_whitebox_search_and_toolparameters_work() {
        let Some(bin) = find_whitebox_binary() else {
            return;
        };
        assert!(bin.is_file(), "discovered binary must exist: {}", bin.display());
        let step_search = PlanStep {
            step_id: "s1".into(),
            title: "检索填洼算子".into(),
            tool_name: "gis_whitebox_search".into(),
            risk: crate::RiskLevel::L1,
            status: crate::PlanStepStatus::Pending,
            args: serde_json::from_value(json!({"keyword": "breach", "limit": 10})).unwrap(),
            input_handles: Vec::new(),
            output_handle: None,
            depends_on: Vec::new(),
            duration_ms: None,
            summary: None,
            warnings: Vec::new(),
            percent: None,
            iteration: 0,
            thought: None,
            recovered: false,
        };
        let (summary, _) = run_whitebox_search(&step_search).expect("search breach");
        assert!(summary.contains("BreachDepressions"), "summary={summary}");

        let step_params = PlanStep {
            args: serde_json::from_value(json!({"toolName": "BreachDepressions"})).unwrap(),
            ..step_search
        };
        let (param_summary, _) = run_whitebox_search(&step_params).expect("toolparameters");
        assert!(param_summary.contains("--dem"), "param_summary={param_summary}");
    }
}
