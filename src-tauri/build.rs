// Resolve the public schemas once per build. Each stdio process can serve them
// directly without constructing or retaining two large JSON trees at startup.
#[cfg(feature = "native-mcp-handoff")]
fn prepare_mcp() {
    use serde_json::Value;
    use std::{env, fs, path::PathBuf};
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Only variable names are public build inputs. Never inspect the builder's
    // environment for credentials or embed provider configuration in stdio.
    let providers = "../bridge/openskydive_bridge/providers.json";
    println!("cargo:rerun-if-changed={providers}");
    let providers: Vec<Value> = serde_json::from_slice(&fs::read(providers).unwrap()).unwrap();
    let names: Vec<_> = providers
        .iter()
        .filter_map(|p| match &p["keyVariable"] {
            Value::Null => None,
            Value::String(name) => Some(name),
            _ => panic!("invalid provider key variable"),
        })
        .collect();
    fs::write(out.join("mcp-variables.rs"), format!("&{names:?}")).unwrap();
    let contract = |name: &str| -> Value {
        let path = format!("../protocol/mcp-{name}.json");
        println!("cargo:rerun-if-changed={path}");
        serde_json::from_slice(&fs::read(path).unwrap()).expect("invalid MCP schema")
    };
    let mut drive = contract("drive");
    let handoff = contract("handoff");
    for (name, schema) in [("drive", &drive), ("handoff", &handoff)] {
        let instructions = schema["instructions"].as_str().expect("missing MCP instructions");
        fs::write(out.join(format!("mcp-{name}.txt")), instructions).unwrap();
    }
    let actions = drive["tools"].as_array_mut().unwrap();
    let act = actions
        .iter_mut()
        .find(|tool| tool["name"] == "act")
        .expect("missing act tool");
    act["inputSchema"]["properties"]["action"] = contract("action");
    let tools = handoff["tools"].as_array().unwrap();
    for (name, subset) in [
        ("drive", actions.iter().collect::<Vec<_>>()),
        ("handoff", tools.iter().collect()),
        (
            "shared",
            tools
                .iter()
                .filter(|t| matches!(t["name"].as_str(), Some("task_status" | "stop")))
                .collect(),
        ),
    ] {
        assert!(!subset.is_empty());
        let list = subset.into_iter().map(Value::to_string).collect::<Vec<_>>().join(",");
        fs::write(out.join(format!("mcp-{name}.items")), list).unwrap();
    }
}

fn main() {
    #[cfg(feature = "native-mcp-handoff")]
    prepare_mcp();
    // A client with explicit profile paths can run without the shell.
    // Only the standalone binary uses the MSVC delay import helper.
    #[cfg(feature = "mcp-launcher")]
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=vayun-mcp=delayimp.lib");
        println!("cargo:rustc-link-arg-bin=vayun-mcp=/DELAYLOAD:shell32.dll");
        println!("cargo:rustc-link-arg-bin=vayun-mcp=/DELAYLOAD:combase.dll");
        println!("cargo:rustc-link-arg-bin=vayun-mcp=/DELAYLOAD:userenv.dll");
    }
    // include_image! embeds these at compile time without telling cargo to watch them.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}
