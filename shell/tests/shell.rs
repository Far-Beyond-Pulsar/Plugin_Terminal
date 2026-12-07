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
            assert!(out.contains("show\n  memory"), "{out}");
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
    use pulsar_shell::{Format, Highlighter, HighlighterRef, Host, HostRef, Reply, Span, Tool};

    struct Json;

    impl Host for Json {
        fn tools(&self) -> Vec<Tool> {
            vec![
                Tool {
                    name: "show_data".into(),
                    title: "Data".into(),
                    description: "JSON".into(),
                    schema: serde_json::json!({"type":"object","properties":{}}),
                },
                Tool {
                    name: "show_text".into(),
                    title: "Text".into(),
                    description: "Text with a JSON form".into(),
                    schema: serde_json::json!({"type":"object","properties":{}}),
                },
            ]
        }

        fn call(&self, name: &str, _: &str) -> Option<Reply> {
            Some(match name {
                "show_data" => Reply {
                    text: r#"{"fps":60,"stats":{"draw_calls":12}}"#.into(),
                    structured: None,
                    is_error: false,
                },
                _ => Reply {
                    text: "fps 60\n".into(),
                    structured: Some(r#"{"fps":60}"#.into()),
                    is_error: false,
                },
            })
        }
    }

    /// Colours every digit red.
    struct Digits;

    impl Highlighter for Digits {
        fn spans(&self, _: Format, text: &str) -> Vec<Span> {
            text.char_indices()
                .filter(|(_, c)| c.is_ascii_digit())
                .map(|(at, _)| Span::new(at..at + 1, (255, 0, 0)))
                .collect()
        }
    }

    fn colored() -> (tempfile::TempDir, Shell) {
        let (dir, mut shell) = shell();
        shell.internal = Some(HostRef(Arc::new(Json)));
        shell.highlighter = Some(HighlighterRef(Arc::new(Digits)));
        (dir, shell)
    }

    const RED: &str = "\x1b[38;2;255;0;0m";

    #[test]
    fn json_is_pretty_printed_and_highlighted_for_a_reader() {
        let (_dir, mut shell) = colored();
        let (status, out, _) = run(&mut shell, "pulsar show data");
        assert_eq!(status, 0);
        assert!(out.contains("{\n  \"fps\": "), "{out:?}");
        assert!(
            out.contains(&format!("{RED}6\x1b[39m{RED}0\x1b[39m")),
            "{out:?}"
        );
    }

    #[test]
    fn pipes_and_redirects_get_plain_text() {
        let (_dir, mut shell) = colored();
        let plain = "{\n  \"fps\": 60,\n  \"stats\": {\n    \"draw_calls\": 12\n  }\n}\n";
        assert_eq!(run(&mut shell, "pulsar show data | cat").1, plain);
        assert_eq!(run(&mut shell, "pulsar show data | grep -c fps").1, "1\n");
        run(&mut shell, "pulsar show data > out.json");
        assert_eq!(run(&mut shell, "cat out.json").1, plain);
        assert!(!run(&mut shell, "pulsar show data | cat").1.contains('\x1b'));
    }

    #[test]
    fn without_a_highlighter_it_is_plain() {
        let (_dir, mut shell) = {
            let (dir, mut shell) = super::shell();
            shell.internal = Some(HostRef(Arc::new(Json)));
            (dir, shell)
        };
        let out = run(&mut shell, "pulsar show data").1;
        assert!(!out.contains('\x1b') && out.starts_with("{\n"), "{out:?}");
    }

    #[test]
    fn flags_choose_the_format() {
        let (_dir, mut shell) = colored();
        // Text stays text; --json prints the command's JSON form.
        assert_eq!(run(&mut shell, "pulsar show text").1, "fps 60\n");
        let json = run(&mut shell, "pulsar show text --json | cat").1;
        assert_eq!(json, "{\n  \"fps\": 60\n}\n");
        assert_eq!(
            run(&mut shell, "pulsar show text --format=json | cat").1,
            json
        );
        // `plain` keeps JSON text as the command printed it.
        let (_, out, _) = run(&mut shell, "pulsar show data --format plain");
        assert_eq!(out, "{\"fps\":60,\"stats\":{\"draw_calls\":12}}\n");
        // Unknown format and a command with no JSON form: status 2 and 1.
        let (status, _, err) = run(&mut shell, "pulsar show data --format yaml");
        assert_eq!(status, 2);
        assert!(err.contains("unknown format `yaml`"), "{err}");
    }
}
