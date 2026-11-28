//! Times the shell on a directory made by `bench.ps1`, which times the same
//! work in a running PowerShell: `cargo run --release -p pulsar_shell
//! --example bench -- <directory>`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use pulsar_shell::ansi::AnsiBuffer;
use pulsar_shell::{parse, Job, Output, Shell, Stream};

/// What the terminal does with output: turn it into styled lines.
struct Lines {
    buffer: std::sync::Mutex<AnsiBuffer>,
    bytes: AtomicUsize,
}

impl Output for Lines {
    fn write(&self, _: Stream, bytes: &[u8]) {
        self.bytes.fetch_add(bytes.len(), Ordering::Relaxed);
        if let Ok(mut buffer) = self.buffer.lock() {
            buffer.write(bytes);
        }
    }
}

fn main() {
    let Some(directory) = std::env::args().nth(1) else {
        eprintln!("usage: bench <directory made by bench.ps1>");
        std::process::exit(2);
    };
    let mut shell = Shell::new(directory.into());
    for (name, line) in [
        ("list 2,000 files", "ls files"),
        ("print 200,000 lines", "cat big.log"),
        ("search 200,000 lines", "grep needle big.log"),
        ("count matches in a pipe", "cat big.log | grep -c needle"),
        ("first 10 lines", "head -n 10 big.log"),
        ("start a program", "cmd /c exit"),
    ] {
        let Ok(script) = parse(line) else {
            continue;
        };
        let mut times = Vec::new();
        let mut printed = 0;
        for _ in 0..5 {
            let sink = Arc::new(Lines {
                buffer: std::sync::Mutex::new(AnsiBuffer::new(100_000)),
                bytes: AtomicUsize::new(0),
            });
            let output: Arc<dyn Output> = sink.clone();
            let start = Instant::now();
            let status = shell.run(&script, &Job::new(), &output);
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            printed = sink.bytes.load(Ordering::Relaxed);
            assert_eq!(status, 0, "{line}");
        }
        times.sort_by(f64::total_cmp);
        println!("{name:<26}{:>10.1} ms   ({printed} bytes out)", times[2]);
    }
}
