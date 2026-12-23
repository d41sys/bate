//! What the service and the engine both ask of the program that connects Claude Code over ACP.

/// Its name.
pub const ADAPTER: &str = "claude-agent-acp";
/// The oldest one whose Claude Agent SDK hands a session's settings and tool servers, and with
/// them the bridge's token and the connectors' secrets, over its input and not on its command
/// line (SDK 0.3.326).
const LEAST_ADAPTER: [u32; 3] = [0, 108, 0];

/// The number at the start of what a program's `--version` says: `0.109.1`,
/// `2.1.211 (Claude Code)`. A pre-release counts as its release's number.
pub fn version(said: &[u8]) -> Option<[u32; 3]> {
    let said = std::str::from_utf8(said).ok()?;
    let number = said.split_whitespace().next()?.split('-').next()?;
    let mut parts = number.split('.');
    let mut next = || parts.next()?.parse().ok();
    Some([next()?, next()?, next()?])
}

/// Whether a `claude-agent-acp` of `version` may be run.
pub fn adapter_is_current(version: [u32; 3]) -> bool {
    version >= LEAST_ADAPTER
}
