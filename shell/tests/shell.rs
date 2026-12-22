//! The shell as the terminal uses it.

// Temporary files on the local disk, as the shell sees them.
#![allow(clippy::disallowed_methods)]

use std::sync::{Arc, Mutex};

use pulsar_shell::{parse, Job, Output, Shell, Stream};

#[derive(Default)]
struct Captured {
    out: Mutex<Vec<u8>>,
    err: Mutex<Vec<u8>>,
}

impl Output for Captured {
    fn write(&self, stream: Stream, bytes: &[u8]) {
        match stream {
            Stream::Stdout => self.out.lock().unwrap().extend_from_slice(bytes),
            Stream::Stderr => self.err.lock().unwrap().extend_from_slice(bytes),
        }
    }
}

fn run(shell: &mut Shell, line: &str) -> (i32, String, String) {
    let captured = Arc::new(Captured::default());
    let output: Arc<dyn Output> = captured.clone();
    let status = shell.run(&parse(line).unwrap(), &Job::new(), &output);
    let text = |bytes: &Mutex<Vec<u8>>| String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    (status, text(&captured.out), text(&captured.err))
}

fn shell() -> (tempfile::TempDir, Shell) {
    let dir = tempfile::tempdir().unwrap();
    let shell = Shell::new(dir.path().to_path_buf());
    (dir, shell)
}

#[test]
fn variables_status_and_lists() {
    let (_dir, mut shell) = shell();
    assert_eq!(
        run(&mut shell, "x='a b'; echo \"$x\" $missing end").1,
        "a b end\n"
    );
    assert_eq!(
        run(&mut shell, "false && echo no; false || echo yes").1,
        "yes\n"
    );
    assert_eq!(run(&mut shell, "false; echo $?").1, "1\n");
}

#[test]
fn pipelines_and_redirects() {
    let (_dir, mut shell) = shell();
    run(&mut shell, "echo one > f; echo two >> f; echo three >> f");
    assert_eq!(run(&mut shell, "cat f | grep t | head -n 1").1, "two\n");
    assert_eq!(run(&mut shell, "grep -c o < f").1, "2\n");
    assert_eq!(run(&mut shell, "tail -1 f").1, "three\n");
    let (status, out, err) = run(&mut shell, "cat nothing 2>&1 | wc -l");
    assert_eq!((status, out.as_str(), err.as_str()), (0, "1\n", ""));
}

#[test]
fn a_closed_pipe_ends_the_writer() {
    let (dir, mut shell) = shell();
    std::fs::write(dir.path().join("big"), "line\n".repeat(200_000)).unwrap();
    let (status, out, err) = run(&mut shell, "cat big | head -n 2");
    assert_eq!(
        (status, out.as_str(), err.as_str()),
        (0, "line\nline\n", "")
    );
}

#[test]
fn files_directories_and_wildcards() {
    let (dir, mut shell) = shell();
    run(
        &mut shell,
        "mkdir -p a/b; touch a/b/x.rs a/b/y.rs a/b/z.txt",
    );
    assert_eq!(run(&mut shell, "echo a/*/*.rs").1, "a/b/x.rs a/b/y.rs\n");
    assert_eq!(run(&mut shell, "echo '*.rs' *.none").1, "*.rs *.none\n");
    assert_eq!(run(&mut shell, "cd a/b && cd .. && cd -").0, 0);
    assert_eq!(shell.cwd.file_name().unwrap(), "b");
    run(&mut shell, "cd ..; cp -r b c; mv c d; rm -r b");
    assert!(dir.path().join("a/d/z.txt").exists());
    assert!(!dir.path().join("a/b").exists());
}

#[test]
fn destructive_commands_refuse_dangerous_targets() {
    let (dir, mut shell) = shell();
    run(&mut shell, "mkdir -p keep/inner; cd keep/inner");
    assert_ne!(run(&mut shell, "rm -rf ..").0, 0);
    assert_ne!(run(&mut shell, "cp -r .. copy").0, 0);
    run(&mut shell, "cd ../..; echo data > file");
    assert_ne!(run(&mut shell, "cp file file").0, 0);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("file")).unwrap(),
        "data\n"
    );
    assert_ne!(run(&mut shell, "rm keep").0, 0);
    assert!(dir.path().join("keep/inner").exists());
}

#[test]
fn external_programs_and_missing_ones() {
    let (_dir, mut shell) = shell();
    // cargo is on the PATH of every test run.
    let (status, out, _) = run(&mut shell, "cargo --version | grep -c cargo");
    assert_eq!((status, out.as_str()), (0, "1\n"));
    let (status, _, err) = run(&mut shell, "definitely-not-a-program");
    assert_eq!(status, 127);
    assert!(err.contains("command not found"));
}

#[test]
fn cancel_stops_a_running_command() {
    let (_dir, mut shell) = shell();
    let job = Job::new();
    let canceller = job.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        canceller.cancel();
    });
    let output: Arc<dyn Output> = Arc::new(Captured::default());
    let started = std::time::Instant::now();
    let status = shell.run(&parse("sleep 30; echo no").unwrap(), &job, &output);
    thread.join().unwrap();
    assert_eq!(status, 130);
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

// ---- `pulsar <command>`: the engine's commands ----------------------------

mod pulsar {
    use super::*;
    use pulsar_shell::{Host, HostRef, Reply, Tool};

    struct Engine {
        calls: Mutex<Vec<(String, String)>>,
    }

    impl Host for Engine {
        fn tools(&self) -> Vec<Tool> {
            vec![
                Tool {
                    name: "show_performance".into(),
                    title: "Show performance".into(),
                    description: "Frame time".into(),
                    schema: serde_json::json!({"type":"object","properties":{
                        "window_ms":{"type":"integer"}}}),
                },
                Tool {
                    name: "show_memory".into(),
                    title: "Show memory".into(),
                    description: "Memory".into(),
                    schema: serde_json::json!({"type":"object","properties":{}}),
                },
                Tool {
                    name: "echo_text".into(),
                    title: "Echo".into(),
                    description: "Echo text".into(),
                    schema: serde_json::json!({"type":"object","properties":{
                        "text":{"type":"string"}},"required":["text"]}),
                },
            ]
        }

        fn call(&self, name: &str, arguments: &str) -> Option<Reply> {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_owned(), arguments.to_owned()));
            let value: serde_json::Value = serde_json::from_str(arguments).unwrap();
            Some(Reply {
                text: match name {
                    "echo_text" => format!("{}\n", value["text"].as_str().unwrap()),
                    _ => format!("{name} done\n"),
                },
                is_error: false,
                structured: None,
            })
        }
    }

    fn with_engine() -> (tempfile::TempDir, Shell, Arc<Engine>) {
        let (dir, mut shell) = shell();
        let engine = Arc::new(Engine {
            calls: Mutex::new(Vec::new()),
        });
        shell.internal = Some(HostRef(engine.clone()));
        (dir, shell, engine)
    }

    #[test]
    fn runs_the_engine_command_with_its_words() {
        let (_dir, mut shell, engine) = with_engine();
        let (status, out, err) = run(&mut shell, "pulsar show performance");
        assert_eq!(
            (status, out.as_str(), err.as_str()),
            (0, "show_performance done\n", "")
        );
        assert_eq!(engine.calls.lock().unwrap()[0].1, "{}");
        let (status, out, _) = run(
            &mut shell,
            "pulsar show performance --window-ms 100; echo $?",
        );
        assert_eq!(status, 0);
        assert_eq!(out, "show_performance done\n0\n");
        assert_eq!(engine.calls.lock().unwrap()[1].1, r#"{"window_ms":100}"#);
    }

    #[test]
    fn quoting_and_variables_follow_the_shell() {
        let (_dir, mut shell, engine) = with_engine();
        let (_, out, _) = run(&mut shell, r#"pulsar echo text "two  words" "#);
        assert_eq!(out, "two  words\n");
        let (_, out, _) = run(&mut shell, "pulsar echo text 'a $b'");
        assert_eq!(out, "a $b\n");
        let (_, out, _) = run(&mut shell, "x='from var'; pulsar echo text \"$x\"");
        assert_eq!(out, "from var\n");
        // The command word may itself be quoted.
        let (status, out, _) = run(&mut shell, "'pulsar' show memory");
        assert_eq!((status, out.as_str()), (0, "show_memory done\n"));
        assert_eq!(engine.calls.lock().unwrap().len(), 4);
    }

    #[test]
    fn status_is_set_and_the_error_goes_to_stderr() {
        let (_dir, mut shell, engine) = with_engine();
        let (status, out, err) = run(&mut shell, "pulsar nonsense");
        assert_eq!(status, 127);
        assert!(out.is_empty());
        assert!(err.contains("unknown command `nonsense`"), "{err}");
        let (status, _, err) = run(&mut shell, "pulsar show performance --window-ms x");
        assert_eq!(status, 2);
        assert!(err.contains("whole number"), "{err}");
        let (status, _, _) = run(&mut shell, "pulsar show nothing");
        assert_eq!(status, 2);
        assert_eq!(run(&mut shell, "pulsar nonsense || echo $?").1, "127\n");
        assert_eq!(
            run(&mut shell, "pulsar show memory && echo ok").1,
            "show_memory done\nok\n"
        );
        assert_eq!(
            engine.calls.lock().unwrap().len(),
            1,
            "only the good line ran"
        );
    }

    #[test]
    fn bare_and_help_list_the_commands() {
        let (_dir, mut shell, _) = with_engine();
        for line in ["pulsar", "pulsar help"] {
            let (status, out, _) = run(&mut shell, line);
            assert_eq!(status, 0);
            assert!(out.contains("\n  show\n    memory"), "{out}");
            assert!(out.contains("  performance"), "{out}");
        }
    }

    #[test]
    fn works_in_a_pipeline_and_a_redirect() {
        let (_dir, mut shell, _) = with_engine();
        assert_eq!(
            run(&mut shell, "pulsar show performance | grep -c done").1,
            "1\n"
        );
        run(&mut shell, "pulsar show memory > out.txt");
        assert_eq!(run(&mut shell, "cat out.txt").1, "show_memory done\n");
    }

    #[test]
    fn only_the_word_pulsar_is_an_engine_command() {
        let (_dir, mut shell, engine) = with_engine();
        // `command pulsar` runs a program of that name, and a test run has
        // the build's own `pulsar` on the PATH.
        assert_eq!(run(&mut shell, "export PATH=").0, 0);
        for line in [
            "pulsarfoo show memory",
            "./pulsar show memory",
            "command pulsar help",
        ] {
            let (status, out, err) = run(&mut shell, line);
            assert_eq!(status, 127, "{line}: {err}");
            assert!(out.is_empty(), "{line}");
            assert!(
                err.contains("not found") || err.contains("No such") || err.contains("cannot find"),
                "{line}: {err}"
            );
        }
        // Naming it in an argument is just text.
        assert_eq!(
            run(&mut shell, "echo pulsar show memory").1,
            "pulsar show memory\n"
        );
        assert!(engine.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn without_a_host_the_word_is_still_not_a_program() {
        let (_dir, mut shell) = shell();
        let (status, _, err) = run(&mut shell, "pulsar show performance");
        assert_eq!(status, 1);
        assert!(err.contains("not available"), "{err}");
    }

    #[test]
    fn tab_completes_commands_and_subcommands() {
        use pulsar_shell::complete::complete;
        let (_dir, shell, _) = with_engine();
        let at = |line: &str| {
            let completion = complete(&shell, line);
            (completion.start, completion.candidates)
        };
        assert!(at("pul").1.contains(&"pulsar".to_string()));
        assert_eq!(
            at("pulsar "),
            (7, vec!["echo".into(), "help".into(), "show".into()])
        );
        assert_eq!(at("pulsar sh"), (7, vec!["show".into()]));
        assert_eq!(
            at("pulsar show "),
            (12, vec!["memory".into(), "performance".into()])
        );
        assert_eq!(at("pulsar show perf").1, ["performance"]);
        assert_eq!(at("true; pulsar show m").1, ["memory"]);
        assert_eq!(at("pulsar 'show' pe").1, ["performance"]);
        assert_eq!(
            at("pulsar show performance --").1,
            ["--help", "--window-ms"]
        );
        // After `pulsar` it is never a path, with a host or without one.
        std::fs::write(shell.cwd.join("show_me.txt"), "").unwrap();
        assert!(at("pulsar show_").1.is_empty());
        let (_dir, bare) = super::shell();
        assert!(complete(&bare, "pulsar sh").candidates.is_empty());
        // Another program's words still complete as paths.
        assert_eq!(at("cat show_").1, ["show_me.txt"]);
    }
}

// ---- structured output ------------------------------------------------------

mod structured {
    use super::*;
    use pulsar_shell::table::Role;
    use pulsar_shell::{Format, Highlighter, HighlighterRef, Host, HostRef, Reply, Span, Tool};

    /// The plain text of `pulsar show performance` as the engine's tool returns it.
    pub const PERFORMANCE: &str = r#"{
      "window_ms": 500,
      "runtimes": [
        {"id": 1, "label": "Level viewport", "state": "Running", "frames": 5120,
         "fps": 59.87, "frame_ms": 16.7, "cpu_ms": 2.41, "gpu_ms": 9.12, "gpu_memory_mb": 1843.5},
        {"id": 2, "label": "Game preview", "state": "Paused", "frames": 88,
         "fps": 0, "frame_ms": null, "cpu_ms": null, "gpu_ms": null, "gpu_memory_mb": null}
      ],
      "stats": [
        {"runtime": "Level viewport", "stat": "draw_calls", "value": 1204},
        {"runtime": "Level viewport", "stat": "vertices", "value": 8123456},
        {"runtime": "Level viewport", "stat": "instances", "value": 330}
      ],
      "warnings": []
    }"#;

    struct Engine;

    impl Host for Engine {
        fn tools(&self) -> Vec<Tool> {
            let tool = |name: &str, schema: serde_json::Value| Tool {
                name: name.into(),
                title: name.into(),
                description: name.into(),
                schema,
            };
            vec![
                tool(
                    "show_performance",
                    serde_json::json!({"type":"object","properties":{}}),
                ),
                tool(
                    "show_text",
                    serde_json::json!({"type":"object","properties":{}}),
                ),
                tool(
                    "show_wide",
                    serde_json::json!({"type":"object","properties":{}}),
                ),
                tool(
                    "show_flag",
                    serde_json::json!({"type":"object","properties":{"wide":{"type":"boolean"}}}),
                ),
            ]
        }

        fn call(&self, name: &str, arguments: &str) -> Option<Reply> {
            Some(match name {
                "show_performance" => Reply {
                    text: "Rates are measured over 500 ms".into(),
                    structured: Some(PERFORMANCE.into()),
                    is_error: false,
                },
                "show_wide" => Reply {
                    text: format!(r#"[{{"v":"{}"}}]"#, "x".repeat(60)),
                    structured: None,
                    is_error: false,
                },
                "show_flag" => Reply {
                    text: arguments.into(),
                    structured: None,
                    is_error: false,
                },
                _ => Reply {
                    text: "fps 60\n".into(),
                    structured: None,
                    is_error: false,
                },
            })
        }
    }

    /// Colours digits red in JSON, numbers blue and headings white in tables.
    struct Theme;

    impl Highlighter for Theme {
        fn spans(&self, _: Format, text: &str) -> Vec<Span> {
            text.char_indices()
                .filter(|(_, c)| c.is_ascii_digit())
                .map(|(at, _)| Span::new(at..at + 1, (255, 0, 0)))
                .collect()
        }

        fn role_color(&self, role: Role) -> Option<(u8, u8, u8)> {
            match role {
                Role::Number => Some((0, 0, 255)),
                Role::Header => Some((255, 255, 255)),
                Role::Ok => Some((0, 255, 0)),
                Role::Command => Some((1, 2, 3)),
                Role::Option => Some((4, 5, 6)),
                Role::Placeholder => Some((7, 8, 9)),
                Role::Err => Some((200, 0, 0)),
                Role::Emphasis => Some((250, 250, 0)),
                _ => None,
            }
        }
    }

    fn engine(color: bool) -> (tempfile::TempDir, Shell) {
        let (dir, mut shell) = shell();
        shell.internal = Some(HostRef(Arc::new(Engine)));
        if color {
            shell.highlighter = Some(HighlighterRef(Arc::new(Theme)));
        }
        (dir, shell)
    }

    /// What `pulsar show performance` prints when piped (also what a reader sees
    /// without the colours).
    const TABLE: &str = "\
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
";

    #[test]
    fn show_performance_is_a_table_by_default() {
        let (_dir, mut shell) = engine(false);
        let (status, out, _) = run(&mut shell, "pulsar show performance");
        assert_eq!(status, 0);
        assert_eq!(out, TABLE);
        assert!(!out.contains('\x1b') && !out.contains('{'));
    }

    #[test]
    fn a_pipe_or_redirect_gets_the_same_columns_without_colour() {
        let (_dir, mut shell) = engine(true);
        assert_eq!(run(&mut shell, "pulsar show performance | cat").1, TABLE);
        assert_eq!(
            run(&mut shell, "pulsar show performance | grep -c Level").1,
            "4\n"
        );
        run(&mut shell, "pulsar show performance > out.txt");
        assert_eq!(run(&mut shell, "cat out.txt").1, TABLE);
        // One record per line: a row is found whole.
        let row = run(&mut shell, "pulsar show performance | grep Paused").1;
        assert!(row.starts_with(" 2  Game preview"), "{row:?}");
    }

    #[test]
    fn a_reader_gets_the_theme_colours() {
        let (_dir, mut shell) = engine(true);
        let (_, out, _) = run(&mut shell, "pulsar show performance");
        assert!(
            out.contains("\x1b[1m\x1b[38;2;255;255;255mlabel\x1b[0m"),
            "{out:?}"
        );
        assert!(out.contains("\x1b[38;2;0;255;0mRunning\x1b[0m"), "{out:?}");
        assert!(out.contains("\x1b[38;2;0;0;255m59.87\x1b[0m"), "{out:?}");
        // The same text under the colours.
        let plain: String = {
            let mut text = String::new();
            let mut chars = out.chars();
            while let Some(c) = chars.next() {
                if c == '\x1b' {
                    for c in chars.by_ref() {
                        if c == 'm' {
                            break;
                        }
                    }
                } else {
                    text.push(c);
                }
            }
            text
        };
        assert_eq!(plain, TABLE);
    }

    #[test]
    fn json_is_pretty_and_highlighted_only_when_asked_and_read() {
        let (_dir, mut shell) = engine(true);
        let (_, out, _) = run(&mut shell, "pulsar show performance --json");
        assert!(out.starts_with("{\n  \"window_ms\": "), "{out:?}");
        assert!(out.contains("\x1b[38;2;255;0;0m5\x1b[39m"), "{out:?}");
        let piped = run(&mut shell, "pulsar show performance --json | cat").1;
        assert!(
            !piped.contains('\x1b') && piped.contains("\"runtimes\": ["),
            "{piped:?}"
        );
        let by_name = run(&mut shell, "pulsar show performance --format=json | cat").1;
        assert_eq!(by_name, piped);
    }

    #[test]
    fn every_command_takes_the_output_flags() {
        let (_dir, mut shell) = engine(false);
        for command in ["show performance", "show text", "show wide", "show flag"] {
            for flags in [
                "--json",
                "--format json",
                "--format=table",
                "--format plain",
                "--wide",
                "--no-trunc",
            ] {
                let (status, _, err) = run(&mut shell, &format!("pulsar {command} {flags}"));
                assert_eq!(status, 0, "{command} {flags}: {err}");
            }
        }
        // A command with no JSON form still has one.
        let out = run(&mut shell, "pulsar show text --json").1;
        assert_eq!(out, "{\n  \"text\": \"fps 60\"\n}\n");
        // Plain text results stay as printed, whatever the table default.
        assert_eq!(run(&mut shell, "pulsar show text").1, "fps 60\n");
        assert_eq!(
            run(&mut shell, "pulsar show text --format table").1,
            "fps 60\n"
        );
        // An unknown format is a usage error.
        let (status, _, err) = run(&mut shell, "pulsar show text --format yaml");
        assert_eq!(status, 2);
        assert!(err.contains("table, json, plain"), "{err}");
        // A command's own argument of the same name wins.
        let out = run(&mut shell, "pulsar show flag --wide").1;
        assert_eq!(out, "wide  true\n");
    }

    #[test]
    fn cells_are_cut_unless_wide() {
        let (_dir, mut shell) = engine(false);
        let cut = run(&mut shell, "pulsar show wide").1;
        assert!(cut.lines().nth(1).unwrap().ends_with('…'), "{cut}");
        for flag in ["--wide", "--no-trunc"] {
            let whole = run(&mut shell, &format!("pulsar show wide {flag}")).1;
            assert_eq!(whole.lines().nth(1).unwrap(), "x".repeat(60));
        }
    }

    /// The text without the colour codes.
    fn stripped(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn the_help_page_is_styled_for_a_reader() {
        let (_dir, mut shell) = engine(true);
        let (status, out, _) = run(&mut shell, "pulsar help");
        assert_eq!(status, 0);
        // Section headings are bold, commands and options have their colours,
        // placeholders theirs.
        assert!(
            out.contains("\x1b[1m\x1b[38;2;255;255;255mUsage\x1b[0m"),
            "{out:?}"
        );
        assert!(
            out.contains("\x1b[38;2;1;2;3mperformance\x1b[0m"),
            "{out:?}"
        );
        assert!(out.contains("\x1b[38;2;4;5;6m--json\x1b[0m"), "{out:?}");
        assert!(
            out.contains("\x1b[38;2;7;8;9m<command> [subcommand] [arguments]\x1b[0m"),
            "{out:?}"
        );
        // The same page as without a theme: aligned text, nothing else.
        let (_dir, mut bare) = engine(false);
        let plain = run(&mut bare, "pulsar help").1;
        assert!(!plain.contains('\x1b'));
        assert_eq!(stripped(&out), plain);
        assert!(plain.contains("\n  show\n    flag"), "{plain}");
        assert!(
            plain.contains("\n    performance  show_performance"),
            "{plain}"
        );
    }

    #[test]
    fn help_is_plain_in_a_pipe_a_redirect_and_for_every_spelling() {
        let (_dir, mut shell) = engine(true);
        let plain = stripped(&run(&mut shell, "pulsar help").1);
        for line in [
            "pulsar help | cat",
            "pulsar --help | cat",
            "pulsar | cat",
            "pulsar -h | cat",
        ] {
            assert_eq!(run(&mut shell, line).1, plain, "{line}");
        }
        run(&mut shell, "pulsar help > page.txt");
        assert_eq!(run(&mut shell, "cat page.txt").1, plain);
        for line in [
            "pulsar help show performance",
            "pulsar show performance --help",
            "pulsar show performance -h",
        ] {
            let styled = run(&mut shell, line).1;
            assert!(styled.contains("\x1b[38;2;1;2;3m"), "{line}: {styled:?}");
            assert!(
                styled.contains("\x1b[38;2;4;5;6m--json"),
                "{line}: {styled:?}"
            );
            let page = stripped(&styled);
            assert!(
                page.starts_with("Usage\n  pulsar show performance"),
                "{page}"
            );
            assert!(
                page.contains(
                    "\nExamples\n  pulsar show performance\n  pulsar show performance --json\n"
                ),
                "{page}"
            );
        }
        let group = stripped(&run(&mut shell, "pulsar help show").1);
        assert!(group.contains("Subcommands\n  flag"), "{group}");
        assert!(
            group.contains("\n  performance  show_performance\n"),
            "{group}"
        );
    }

    #[test]
    fn descriptions_wrap_at_the_terminal_width() {
        let (_dir, mut shell) = engine(false);
        shell.columns = 44;
        let page = run(&mut shell, "pulsar help").1;
        let widest = page.lines().map(|line| line.chars().count()).max().unwrap();
        assert!(widest <= 44, "{widest}: {page}");
        assert!(page.contains("plain is the"), "{page}");
    }

    #[test]
    fn errors_are_coloured_with_the_offending_word_emphasised() {
        let (_dir, mut shell) = engine(true);
        let (status, out, err) = run(&mut shell, "pulsar shw performance");
        assert_eq!((status, out.as_str()), (127, ""));
        assert!(err.contains("\x1b[38;2;250;250;0m`shw`\x1b[0m"), "{err:?}");
        assert!(err.contains("\x1b[38;2;200;0;0m"), "{err:?}");

        let err = run(&mut shell, "pulsar shw").2;
        assert_eq!(
            stripped(&err),
            "pulsar: unknown command `shw`, did you mean `show`? (`pulsar help` lists the commands)\n"
        );
        assert_eq!(run(&mut shell, "pulsar shw").0, 127);

        let err = stripped(&run(&mut shell, "pulsar show perf").2);
        assert_eq!(
            err,
            "pulsar show: no subcommand `perf`, did you mean `performance`?; available: flag, performance, text, wide\n"
        );
        let err = stripped(&run(&mut shell, "pulsar show performance --bogus").2);
        assert!(
            err.starts_with("pulsar: unknown argument `--bogus`"),
            "{err}"
        );
        assert!(err.contains("\nusage: pulsar show performance"), "{err}");
    }

    #[test]
    fn errors_are_plain_when_stderr_is_not_read() {
        let (_dir, mut shell) = engine(true);
        run(&mut shell, "pulsar frobnicate 2> err.txt");
        let saved = run(&mut shell, "cat err.txt").1;
        assert!(!saved.contains('\x1b'), "{saved:?}");
        assert!(
            saved.starts_with("pulsar: unknown command `frobnicate`"),
            "{saved:?}"
        );
        let (_dir, mut bare) = engine(false);
        assert!(!run(&mut bare, "pulsar frobnicate").2.contains('\x1b'));
    }
}
