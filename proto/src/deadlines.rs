//! How long each wait of the engine and the service may take (see "Deadlines" in PROTOCOL.md).
//! Each is one absolute budget: what a step does inside it counts against it, not on top. A wait
//! for the person has none. Each can be set in milliseconds in the environment.

use std::time::Duration;

/// One deadline: its default and the variable that sets another.
#[derive(Clone, Copy, Debug)]
pub struct Deadline {
    pub var: &'static str,
    pub default: Duration,
}

impl Deadline {
    const fn secs(var: &'static str, secs: u64) -> Deadline {
        Deadline {
            var,
            default: Duration::from_secs(secs),
        }
    }

    /// The default, or what `var` holds in milliseconds: from 1 to `MOST`. Anything else there
    /// (zero, not a number, more) is as if it were not set.
    pub fn get(self) -> Duration {
        self.read(std::env::var(self.var).ok().as_deref())
    }

    fn read(self, set: Option<&str>) -> Duration {
        set.and_then(|v| v.parse().ok())
            .map(Duration::from_millis)
            .filter(|set| !set.is_zero() && *set <= MOST)
            .unwrap_or(self.default)
    }
}

/// The longest any deadline can be set to: a longer one would be none.
pub const MOST: Duration = Duration::from_secs(60 * 60);

/// Declares every deadline, and `VARS`: the service passes those variables on to each engine it
/// starts, so one declared here is not left behind.
macro_rules! deadlines {
    ($($(#[$doc:meta])* $name:ident: $var:literal, $secs:literal;)*) => {
        $($(#[$doc])* pub const $name: Deadline = Deadline::secs($var, $secs);)*

        /// The variable of every deadline.
        pub const VARS: &[&str] = &[$($var),*];
    };
}

deadlines! {
    /// A model request: from its start to the first byte of the answer (connecting included).
    MODEL_FIRST_BYTE: "BATE_MODEL_CONNECT_MS", 30;
    /// A connector tool call without progress from the server.
    MCP_CALL: "BATE_MCP_CALL_MS", 30;
    /// Writing one message to a connector's or a plugin's pipe.
    PIPE_WRITE: "BATE_PIPE_WRITE_MS", 5;
    /// Writing the message that cancels a request.
    CANCEL_WRITE: "BATE_CANCEL_WRITE_MS", 2;
    /// How long a process group may take to end by itself before it is killed.
    KILL_GRACE: "BATE_KILL_GRACE_MS", 5;
    /// The service's answer to what it only has to store or look up: a kept copy, a model token,
    /// an approval question.
    ACK: "BATE_ACK_MS", 10;
    /// An ACP agent's answer to a change of its mode or settings, which a prompt waits for.
    AGENT_MODE: "BATE_ACP_MODE_MS", 10;
    /// A whole `call_tool`: loading the connectors, the call and the clean-up.
    CALL_TOOL: "BATE_CALL_TOOL_MS", 45;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let secs = [
            MODEL_FIRST_BYTE,
            MCP_CALL,
            PIPE_WRITE,
            CANCEL_WRITE,
            KILL_GRACE,
            ACK,
            AGENT_MODE,
            CALL_TOOL,
        ]
        .map(|d| d.default.as_secs());
        assert_eq!(secs, [30, 30, 5, 2, 5, 10, 10, 45]);
    }

    #[test]
    fn a_value_that_would_end_or_disable_a_wait_is_not_taken() {
        let ms = Duration::from_millis;
        assert_eq!(ACK.read(Some("250")), ms(250));
        assert_eq!(ACK.read(Some("3600000")), MOST);
        for unsafe_value in ["0", "", "-1", "5s", "3600001", "18446744073709551615"] {
            assert_eq!(ACK.read(Some(unsafe_value)), ACK.default, "{unsafe_value}");
        }
    }
}
