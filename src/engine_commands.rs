//! `pulsar <command>` in the terminal: where the engine's commands come from.
//!
//! The engine has one registry of named commands that take arguments and print
//! a result: the MCP tool catalogue (`pulsar_mcp`, category `mcp.tools`). The
//! editor's crates and every enabled plugin register their tools there, and the
//! MCP server lists and calls them. The terminal is one more client of it: this
//! is the [`Host`] the shell's `pulsar` word hands its words to. The shell
//! (`pulsar_shell::internal`) turns `pulsar show performance` into a call of
//! `show_performance`.

use pulsar_mcp::{catalog, Content};
use pulsar_shell::{Host, HostRef, Reply, Tool};

/// The tool catalogue as the shell's host.
pub struct EngineCommands;

/// A shell's host for `pulsar ...`.
pub fn host() -> HostRef {
    HostRef(std::sync::Arc::new(EngineCommands))
}

impl Host for EngineCommands {
    fn tools(&self) -> Vec<Tool> {
        catalog::list()
            .into_iter()
            .map(|tool| Tool {
                name: tool.name,
                title: tool.title,
                description: tool.description,
                schema: tool.input_schema,
            })
            .collect()
    }

    fn call(&self, name: &str, arguments: &str) -> Option<Reply> {
        catalog::call(name, arguments).map(|result| Reply {
            text: result
                .content
                .iter()
                .map(|part| match part {
                    Content::Text(text) => text.clone(),
                    Content::Image { mime, base64 } => {
                        format!("[image {mime}, {} bytes of base64]", base64.len())
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
            structured: result.structured.clone(),
            is_error: result.is_error,
        })
    }
}
