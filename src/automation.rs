//! Opt-in, local-only MCP automation; all effects go through the window/session owner.
mod catalog;
mod control;
mod lease_handoff;
#[cfg(test)]
mod tests;
mod tools;
mod transport;

pub use transport::start;
pub use transport::{Config, Server, attach_stdio};

/// Export the same native schemas used by the live MCP transport.
pub(crate) fn schema() -> serde_json::Value {
    serde_json::json!({
        "tools": catalog::tools(),
        "headless_tools": catalog::tools().iter()
            .filter(|tool| tool["name"].as_str().is_some_and(catalog::state_supported))
            .collect::<Vec<_>>(),
    })
}

/// The input requests a fresh lease queues before its first action, drained the way
/// the App owner applies them. Test-only seam: `Core` admits without sockets.
#[cfg(test)]
pub(crate) fn admission_input_resets_for_test() -> Vec<crate::api::Command> {
    let (core, requests) = tests::client();
    let action = core.admit("ctrl-before-admission", "1", "2").unwrap();
    let mut commands = Vec::new();
    while let Ok(request) = requests.try_recv() {
        commands.push(request.command);
    }
    drop(action);
    commands
}
