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
