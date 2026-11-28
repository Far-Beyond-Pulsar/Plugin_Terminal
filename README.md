# Plugin_Terminal
A plugin to add a terminal to the Pulsar engine!

<img width="1920" height="1080" alt="image" src="https://github.com/user-attachments/assets/e02bcb29-d5e1-4fe1-88ed-8c39510e8490" />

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
