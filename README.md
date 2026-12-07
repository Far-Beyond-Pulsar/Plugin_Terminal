# Plugin_Terminal
A plugin to add a terminal to the Pulsar engine!

<img width="2054" height="1239" alt="image" src="https://github.com/user-attachments/assets/61028d3b-cabc-44a1-8872-dc0d3ed99b73" />

Opened from the status bar. Each command and its output is a block, typed in a
text field at the bottom; tabs sit in the window's titlebar. Commands run in
the plugin's own shell, and full-screen programs (vim, ssh, a REPL) run on a
character grid. `tty <program>` asks for the grid explicitly.

## The shell (`shell/`, crate `pulsar_shell`)

Pipes, `&&`, `||`, `;`, redirects, variables, `~` and wildcards, with common
commands built in. `ls` takes GNU's options (`ls --help`), except `-D` and
`--hyperlink=always`; `cd`, `pushd`, `popd` and `dirs` are built in too. The
other built-ins have only their common options, and `command <name>` runs the
system's program instead. `$(...)`, background jobs and PowerShell or bash
scripting are not supported.

## Building

It is a project plugin built as part of the
[Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native) workspace
(`plugins/vendor/terminal`), not on its own. From that workspace:

```
cargo run -p editor_terminal --example terminal_preview   # the window alone
cargo test -p pulsar_shell                                # the shell
cargo test -p editor_terminal_ui_tests                    # headless UI tests
cargo run --release -p pulsar_shell --example bench -- <dir made by bench.ps1>
```

The UI tests have a crate of their own because WGPUI's `test-support` draws on
every change instead of once a frame; as a dev dependency of the plugin it
would also be on in the preview.

## Engine commands: `pulsar <command>`

A command line whose first word is exactly `pulsar` is an engine command, never a
program (not even one called `pulsar` on the `PATH`). `pulsar show performance` runs
the engine's `show_performance` command; `pulsar` or `pulsar help` lists every
command with its subcommands, `pulsar help <command> [subcommand]` (or
`--help` after a command) shows the arguments. `pulsarfoo`, `./pulsar` and
`command pulsar` are not engine commands.

- **Where the commands come from.** The engine's one registry of named commands with
  arguments is the MCP tool catalogue (`pulsar_mcp`, `.agents/MCP.md`): the editor's
  crates and every enabled plugin register tools there with
  `McpToolRegistration` (a plugin from its root crate's `build`, `origin:
  p.origin()`), and the terminal is another client of it
  (`src/engine_commands.rs`). A tool named `show_performance` is the command `show`,
  subcommand `performance`; the first `_` splits command from subcommand, hyphens
  and underscores are the same, case is ignored. A new tool is a new command with no
  change here.
- **Arguments** follow the tool's schema: `--window-ms 100`, `--window-ms=100`,
  `window_ms=100`, `--flag` / `--no-flag` for a boolean, bare words for the required
  arguments in order, `--` to end options, JSON for a list or object. Quoting,
  escaping and `$VAR` are the shell's. It works in pipelines and redirects
  (`pulsar help | grep show`).
- **Status** (`$?`): 0 done, 1 the command reported an error, 2 bad arguments or
  an unknown subcommand, 127 no such command. Errors go to stderr.
- **Tab** completes `pulsar`, then commands, subcommands and `--options`.
- **`show performance`** prints, for every render runtime (level viewports, game
  preview), the frame rate and frame time measured over `--window-ms` (default 500),
  CPU time per frame, GPU time, GPU memory and the renderer's named frame stats
  (draw calls, vertices, instances, pass stats). A value the renderer does not report
  prints `n/a`.
- **Real shells on the grid.** In a program on the character grid (`tty pwsh`,
  `bash`), the terminal follows the plain typing at the prompt; when Enter ends a
  line that starts with the word `pulsar` it cancels the shell's line (Ctrl+C), runs
  the line here, draws the output and sends Enter so the shell shows its prompt.
  A line edited with arrows, Tab or history cannot be followed and goes to the
  shell as typed. The shell's own line editor is not told, so this is
  best effort (see "Not verified"). Code: `shell/src/typed.rs`, `src/terminal_core.rs`.
- **Code:** `shell/src/internal.rs` (words to a command, arguments, help,
  completion; no engine knowledge: it talks to a `Host`), `shell/src/exec.rs`
  (the dispatch), `shell/src/complete.rs`, `src/engine_commands.rs` (the host),
  `crates/editor/ui_mcp/src/performance.rs` (`show_performance`). Tests:
  `cargo test -p pulsar_shell`.
- **Not verified.** The grid interception on Windows (ConPTY keeps its own copy of
  the screen, so drawing over it may differ from a Unix pty) and a live
  `show performance` against a running viewport were not run; the unit tests use a
  fake host. The tool's own tests compile but their binary does not link in a debug
  build (the editor's LNK1189 limit).

## Structured output: JSON, highlighted

A command's result is text. When that text is JSON (an object or a list), or you
ask for it, the terminal shows it indented and coloured with the code editor's
own syntax highlighter and the theme in use (`ui::highlighter::highlight_text`,
the same grammar and syntax colours as the code editor; no highlighter of its
own). `shell/src/format.rs` holds the formats; `src/engine_highlight.rs` is the
theme bridge.

- `pulsar <command>`: text that is a JSON object or list is detected and shown
  highlighted; anything else (including a bare number or word) is plain.
- `pulsar <command> --json`: show the command's JSON form (an MCP tool's
  structured content, else its text when that is JSON); an error (status 1) when
  there is none. `--format json|plain` is the same by name; `--format plain` shows
  the text exactly as the command printed it. A command with an argument called
  `json` or `format` keeps it. More formats (TOML, YAML) are one `Format` variant
  each: name, highlighter language, detection and pretty printer.
- **Colour is only for a reader.** The last stage of a pipeline whose output is
  not redirected is coloured. `pulsar show performance --json | grep fps`,
  `... > file`, a command that captures the output, a line run for a real shell on
  the character grid, and a shell with no UI all get plain text with no escape
  codes (JSON is still indented, so `grep` sees lines).
- The block's copy button copies plain text: colours are style runs next to the
  text, never characters in it.
- Try it: `pulsar show performance --json`, or `pulsar tasks list --limit 3`.
