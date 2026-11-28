//! A real `cargo build`, run and rendered as the terminal does it: its
//! progress bar redraws one line, and none of that may be left behind.

// Temporary files on the local disk, as the shell sees them.
#![allow(clippy::disallowed_methods)]

use std::sync::{Arc, Mutex};

use pulsar_shell::ansi::AnsiBuffer;
use pulsar_shell::{parse, Job, Output, Shell, Stream};

struct Rendered(Mutex<(AnsiBuffer, Vec<u8>)>);

impl Output for Rendered {
    fn write(&self, _: Stream, bytes: &[u8]) {
        let mut both = self.0.lock().unwrap();
        both.0.write(bytes);
        both.1.extend_from_slice(bytes);
    }
}

#[test]
fn cargo_build_renders_without_leftover_progress() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let manifest = |name: &str, dependencies: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [dependencies]\n{dependencies}"
        )
    };
    // A chain of crates, so the progress bar is redrawn several times.
    write(
        "app/Cargo.toml",
        &(manifest("app", "one = { path = \"../one\" }\n") + "[workspace]\n"),
    );
    write("app/src/lib.rs", "");
    write(
        "one/Cargo.toml",
        &manifest("one", "two = { path = \"../two\" }\n"),
    );
    write("one/src/lib.rs", "");
    write("two/Cargo.toml", &manifest("two", ""));
    write("two/src/lib.rs", "");

    let mut shell = Shell::new(dir.path().join("app"));
    shell.merge_streams = true;
    shell.columns = 100;
    shell.env.insert(
        "CARGO_TARGET_DIR".into(),
        dir.path().join("target").display().to_string(),
    );
    let rendered = Arc::new(Rendered(Mutex::new((AnsiBuffer::new(1000), Vec::new()))));
    let output: Arc<dyn Output> = rendered.clone();
    let status = shell.run(
        &parse("cargo build --offline").unwrap(),
        &Job::new(),
        &output,
    );

    let both = rendered.0.lock().unwrap();
    let (screen, raw) = (both.0.text(), String::from_utf8_lossy(&both.1));
    assert_eq!(status, 0, "{screen}");
    // Cargo really did redraw, in colour.
    assert!(raw.contains("Building") && raw.contains('\r'), "{raw:?}");
    assert!(raw.contains("\x1b["), "{raw:?}");
    // What is left is what a terminal would show.
    assert!(!screen.contains("Building"), "{screen}");
    let lines: Vec<&str> = screen
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("Locking"))
        .collect();
    for (index, name) in ["two", "one", "app"].iter().enumerate() {
        let expected = format!("Compiling {name} v0.1.0");
        assert!(lines[index].starts_with(&expected), "{screen}");
    }
    assert!(lines[3].starts_with("Finished"), "{screen}");
    assert_eq!(lines.len(), 4, "{screen}");
}
