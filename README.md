# Terminal

A terminal inside the Pulsar editor. Run shell commands and full-screen programs, and ask the running engine questions with `pulsar <command>`.

<img width="2054" height="1239" alt="image" src="https://github.com/user-attachments/assets/61028d3b-cabc-44a1-8872-dc0d3ed99b73" />

## Getting started

1. Open your project in the Pulsar editor.
2. Click the terminal button in the status bar.
3. Type a command in the field at the bottom.

## What you need

- [Pulsar-Native](https://github.com/Far-Beyond-Pulsar/Pulsar-Native). The plugin comes with its source (`plugins/vendor/terminal`), so there is nothing else to download. It is on by default. To turn it off for a project, add `"pulsar.terminal" = false` under `[plugins]` in the project's `Pulsar.toml`.
- Programs you run, such as vim or ssh, must be installed on your machine.

## Using it

Opened from the status bar. Each command and its output is a block, typed in a
text field at the bottom; tabs sit in the window's titlebar. Commands run in
the plugin's own shell, and full-screen programs (vim, ssh, a REPL) run on a
character grid. `tty <program>` asks for the grid explicitly.

## The shell

Pipes, `&&`, `||`, `;`, redirects, variables, `~` and wildcards, with common
commands built in. `ls` takes GNU's options (`ls --help`), except `-D` and
`--hyperlink=always`; `cd`, `pushd`, `popd` and `dirs` are built in too. The
other built-ins have only their common options, and `command <name>` runs the
system's program instead. `$(...)`, background jobs and PowerShell or bash
scripting are not supported.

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

## Structured output: tables by default, `--json` on request

Without a flag an engine command prints what a shell command prints: text. A
structured result (an object or a list, the command's JSON) is laid out as
aligned text; anything else is printed as the command wrote it. JSON is never
the default (there is no exception).

- **A list of records is a table**: a header row, one record per line, the
  union of the keys as columns in the order they first appear, numbers
  right-aligned (with their heading), a missing value as `-`. A cell wider than 40
  columns ends in `…`; `--wide` (or `--no-trunc`) keeps cells whole. Widths count
  what a monospace font draws (wide characters take two columns).
- **One record is `key  value` rows**, aligned. A nested record is an indented
  block under its name, a nested list of records is a table under a
  `name (count)` heading, a list of plain values is one comma-separated line, an
  empty one is `-`.
- **Colour is for a reader**, from the theme in use: headings dim and bold, field
  names and numbers as the code editor colours a property and a number, booleans,
  status words (`Running` green, `Paused` yellow, `Failed` red). The last stage of
  a pipeline that is not redirected is coloured. A pipe, a redirect, a line run for
  a real shell on the character grid and a shell with no UI get the same columns
  with no escape codes, so `pulsar show performance | grep Level` and `awk` see one
  record per line. The block's copy button copies the plain text.
- **Every command takes the output flags, with no code of its own** (the
  dispatcher strips them before the command's arguments): `--json`, `--format
  table|json|plain`, `--wide`, `--no-trunc`. A command with an argument of the same
  name keeps it. `--json` prints the command's JSON form (an MCP tool's structured
  content, else its text when that is JSON, else `{"text": ...}`) indented and
  highlighted with the code editor's own syntax highlighter and theme
  (`ui::highlighter::highlight_text`); piped it is the same JSON without colour.
  `--format plain` is the text exactly as the command printed it.
- **Code:** `shell/src/table.rs` (the layout), `shell/src/format.rs` (what to show,
  JSON, `Want`, colour), `src/engine_highlight.rs` (the theme bridge). A new
  format is one `Format` variant (name, highlighter language, detection, pretty
  printer).

`pulsar show performance` is the example (plain text of the table, as a unit-test
fixture prints it; `shell/tests/shell.rs`):

```
window_ms  500
warnings   -

runtimes (2)
id  label           state    frames    fps  frame_ms  cpu_ms  gpu_ms  gpu_memory_mb
 1  Level viewport  Running    5120  59.87      16.7    2.41    9.12         1843.5
 2  Game preview    Paused       88      0         -       -       -              -

stats (3)
runtime         stat          value
Level viewport  draw_calls     1204
Level viewport  vertices    8123456
Level viewport  instances       330
```

Try it: `pulsar show performance`, `pulsar show performance --json`,
`pulsar show performance | grep Level`, `pulsar tasks list --wide`.

## Help, usage and errors are styled the same way

`pulsar`, `pulsar help`, `pulsar help <command> [subcommand]`,
`pulsar <command> --help` (or `-h`), the usage line under a bad argument, and the
unknown-command and unknown-subcommand messages are built as lines of roles
(`shell/src/internal/pages.rs`, layout helpers in `shell/src/help.rs`), the same
way the tables are, and painted from the theme:

- Section headings (Usage, Output options, Commands, Examples, Exit status) are
  bold. Command and subcommand names use the syntax colour of a function (a
  keyword if the theme has none). Options and flags (`--json`, `--wide`) have their
  own colour (the attribute colour). Placeholders (`<name>`, `[opt]`) use the type
  colour; descriptions are normal text and notes are muted. Examples are code with
  the commands and options coloured.
- Errors are in the error colour on stderr with the offending word (in backticks)
  emphasised, and they suggest near spellings: `pulsar shw` says
  ``unknown command `shw`, did you mean `show`?``. Status words are in the exit
  status table (0 done, 1 the command failed, 2 bad arguments, 127 unknown command).
- Layout: the name column is aligned, subcommands are indented under their
  command, and descriptions wrap at the terminal width (a narrow terminal puts the
  description under the name).
- Colour follows the same rule as the tables: only a reader at the end of a
  pipeline that is not redirected sees it (stdout and stderr separately, so
  `2> file` is plain). A pipe, a redirect, the character grid and a shell with no
  highlighter get the same aligned text with no escape codes, and the copy button
  copies plain text. The shell's own `help` builtin is separate text and is not
  styled.

The plain text of `pulsar help` (the engine's commands vary):

```
Usage
  pulsar <command> [subcommand] [arguments]
  pulsar help [<command> [subcommand]]

Output options (every command)
  --json              The result as JSON, highlighted.
  --format <name>     table (the default for structured results), json or plain;
                      plain is the text as the command printed it.
  --wide  --no-trunc  Keep table cells whole.

Commands
  show
    performance  Show performance

Examples
  pulsar show performance
  pulsar show performance --json
  pulsar help show

Exit status
  0    done
  1    the command failed
  2    bad arguments or an unknown subcommand
  127  no such command
```

## For developers

Pulsar-Native vendors this repository as a git submodule at `plugins/vendor/terminal`. It builds only inside a Pulsar-Native checkout. The shell is the crate `pulsar_shell` in `shell/`.

### Building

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
