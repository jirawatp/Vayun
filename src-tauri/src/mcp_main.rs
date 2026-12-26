//! Stdio entry point for clients that only need the native MCP connection.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::exit(vayun_lib::mcp_mode::launch(&args).unwrap_or(2));
}
