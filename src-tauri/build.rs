// Resolve the public schemas once per build. Each stdio process can serve them
// directly without constructing or retaining two large JSON trees at startup.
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

/// Windows loads these for `vayun.exe` when a function of theirs is first
/// called. The desktop driver is the same program and calls none of them before
/// its first list or picture, most of them never.
/// ws2_32 stays out: finding `WSAGetLastError` late could change the error.
const LATER: [&str; 13] = [
    "comctl32",
    "coremessaging",
    "crypt32",
    "d3d11",
    "imm32",
    "ktmw32",
    "msimg32",
    "propsys",
    "shell32",
    "shlwapi",
    "userenv",
    "version",
    "winhttp",
];

/// What the desktop driver needs to stop, to let go of a key or button or to
/// see the lock screen, and the app for its windows. `src/libraries.rs` loads
/// these at the start of both. `--mcp` runs without them, which only works if
/// none of the libraries that do load at its start asks for one.
const SCREEN: [&str; 11] = [
    "api-ms-win-core-winrt-error-l1-1-0",
    "api-ms-win-core-winrt-l1-1-0",
    "bcrypt",
    "combase",
    "dwmapi",
    "gdi32",
    "ole32",
    "oleaut32",
    "powrprof",
    "user32",
    "wtsapi32",
];

fn delay(program: &str, libraries: &[&str]) {
    println!("cargo:rustc-link-arg-bin={program}=delayimp.lib");
    for library in libraries {
        println!("cargo:rustc-link-arg-bin={program}=/DELAYLOAD:{library}.dll");
    }
}

fn main() {
    prepare_mcp();
    println!("cargo:rustc-env=VAYUN_SCREEN_LIBRARIES={}", SCREEN.join(" "));
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        delay("vayun", &[&LATER[..], &SCREEN].concat());
        // A client with explicit profile paths can run without the shell.
        #[cfg(feature = "mcp-launcher")]
        delay("vayun-mcp", &["shell32", "combase", "ole32", "userenv"]);
    }
    // include_image! embeds these at compile time without telling cargo to watch them.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}
