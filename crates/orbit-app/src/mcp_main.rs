#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod mcp;

fn main() -> Result<(), String> {
    // Linux comm is limited to 15 bytes, which would otherwise hide the MCP suffix.
    #[cfg(target_os = "linux")]
    if let Err(error) = std::fs::write("/proc/self/comm", "Orbit MCP") {
        eprintln!("Could not set the short MCP process name: {error}");
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag, path] if flag == "--data-dir" && !path.is_empty() => mcp::run(path.into()),
        _ => Err("Expected --data-dir <Presenter Orbit profile>.".into()),
    }
}
