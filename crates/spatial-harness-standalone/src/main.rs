//! Standalone Spatial Harness executable (`spatial-harness`).
//!
//! Runs independently of the DB Studio Next desktop GUI (`app-native`), exposing
//! the pure-Rust `gis-agent` controlled tool registry, risk metadata, and
//! runtime status. Mirrors `apps/gis-agent-standalone` on the Rust edition.

use gis_agent::{all_tool_descriptors, implemented_tool_descriptors, RiskLevel};

fn print_help() {
    println!(
        "Spatial Harness Standalone (Rust)\n\
         \n\
         USAGE:\n\
         \tspatial-harness [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \t--info          Show runtime summary and tool counts (default)\n\
         \t--list-tools    List all registered Spatial Harness tools\n\
         \t--json          Emit output as JSON\n\
         \t-h, --help      Print help information"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return;
    }

    let as_json = args.iter().any(|a| a == "--json");
    let list_tools = args.iter().any(|a| a == "--list-tools" || a == "tools");

    let all = all_tool_descriptors();
    let implemented = implemented_tool_descriptors();
    let l1 = implemented.iter().filter(|t| t.risk == RiskLevel::L1).count();
    let l2 = implemented.iter().filter(|t| t.risk == RiskLevel::L2).count();
    let l3 = implemented.iter().filter(|t| t.risk == RiskLevel::L3).count();

    if list_tools {
        if as_json {
            let out = serde_json::to_string_pretty(&implemented).unwrap_or_else(|_| "[]".into());
            println!("{out}");
        } else {
            for tool in &implemented {
                println!(
                    "[{}] {:<28} {:?}",
                    tool.risk.as_str(),
                    tool.name,
                    tool.category
                );
                println!("     {}", tool.description);
            }
        }
        return;
    }

    if as_json {
        let summary = serde_json::json!({
            "name": "spatial-harness-standalone",
            "version": env!("CARGO_PKG_VERSION"),
            "registeredTools": all.len(),
            "implementedTools": implemented.len(),
            "riskBreakdown": { "L1": l1, "L2": l2, "L3": l3 },
            "status": "ready"
        });
        println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
    } else {
        println!(
            "Spatial Harness Standalone v{}\n\
             Status: ready (decoupled from app-native)\n\
             Tools:  {} implemented / {} registered (L1: {}, L2: {}, L3: {})\n\
             \n\
             Tips:\n\
             \tspatial-harness --list-tools\n\
             \tspatial-harness --list-tools --json\n\
             \tspatial-harness --info --json\n\
             \n\
             Note: This binary is the standalone headless CLI runtime.\n\
                   Use DB Studio / DB Studio Next -> 更多 -> Spatial Harness for the GUI workspace.",
            env!("CARGO_PKG_VERSION"),
            implemented.len(),
            all.len(),
            l1,
            l2,
            l3
        );
        if args.is_empty() {
            println!("\nPress Enter to exit...");
            let mut buf = String::new();
            let _ = std::io::stdin().read_line(&mut buf);
        }
    }
}
