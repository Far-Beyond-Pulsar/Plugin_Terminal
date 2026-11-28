//! `ls` and the directory commands.

// Temporary files on the local disk, as the shell sees them.
#![allow(clippy::disallowed_methods)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use pulsar_shell::{parse, Job, Output, Shell, Stream};

#[derive(Default)]
struct Captured(Mutex<(Vec<u8>, Vec<u8>)>);

impl Output for Captured {
    fn write(&self, stream: Stream, bytes: &[u8]) {
        let mut both = self.0.lock().unwrap();
        match stream {
            Stream::Stdout => both.0.extend_from_slice(bytes),
            Stream::Stderr => both.1.extend_from_slice(bytes),
        }
    }
}

fn run(shell: &mut Shell, line: &str) -> (i32, String, String) {
    let captured = Arc::new(Captured::default());
    let output: Arc<dyn Output> = captured.clone();
    let status = shell.run(&parse(line).unwrap(), &Job::new(), &output);
    let both = captured.0.lock().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (status, text(&both.0), text(&both.1))
}

/// The names `ls` prints into a file (not a terminal), joined by spaces.
fn names(shell: &mut Shell, line: &str) -> String {
    let out_file = tempfile::NamedTempFile::new().unwrap();
    let path = out_file.path().display();
    let (status, out, err) = run(shell, &format!("{line} > '{path}'"));
    assert_eq!(status, 0, "{line}: {out}{err}");
    let listed = std::fs::read_to_string(out_file.path()).unwrap();
    listed.lines().collect::<Vec<_>>().join(" ")
}

/// `b.txt` (3000 bytes, oldest), `A.md` (10 bytes, newest), `c10`, `c9`,
/// `.hid`, `old~`, `Sub Dir/inner.rs` and `zdir/`.
fn fixture() -> (tempfile::TempDir, Shell) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join("Sub Dir")).unwrap();
    std::fs::create_dir(root.join("zdir")).unwrap();
    std::fs::write(root.join("Sub Dir/inner.rs"), "").unwrap();
    let hour = Duration::from_secs(3600);
    for (name, size, age) in [
        ("b.txt", 3000, 9),
        ("A.md", 10, 1),
        ("c10", 200, 5),
        ("c9", 100, 7),
        (".hid", 0, 3),
        ("old~", 1, 4),
    ] {
        let path = root.join(name);
        std::fs::write(&path, vec![b'x'; size]).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - hour * age).unwrap();
    }
    let shell = Shell::new(root.to_path_buf());
    (dir, shell)
}

const FILES: &str = "A.md b.txt c10 c9";

#[test]
fn which_names_are_shown() {
    let (_dir, mut shell) = fixture();
    assert_eq!(
        names(&mut shell, "ls"),
        "A.md b.txt c10 c9 old~ Sub Dir zdir"
    );
    let all = names(&mut shell, "ls -a");
    assert!(all.starts_with(". .. A.md b.txt c10 c9 .hid"), "{all}");
    let almost = names(&mut shell, "ls --almost-all");
    assert!(almost.starts_with("A.md b.txt c10 c9 .hid"), "{almost}");
    assert_eq!(names(&mut shell, "ls -B -I '*dir' -I 'Sub*'"), FILES);
    assert_eq!(
        names(&mut shell, "ls -B --hide='c*' --hide='*dir' --hide='Sub*'"),
        "A.md b.txt"
    );
    // `-a` shows what `--hide` hides.
    assert!(names(&mut shell, "ls -a --hide='c*'").contains("c10"));
}

#[test]
fn sorting() {
    let (_dir, mut shell) = fixture();
    for (flags, expected) in [
        ("-S", "b.txt c10 c9 A.md"),
        ("--sort=size", "b.txt c10 c9 A.md"),
        ("-t", "A.md c10 c9 b.txt"),
        ("-tr", "b.txt c9 c10 A.md"),
        ("-r", "c9 c10 b.txt A.md"),
        ("-v", "A.md b.txt c9 c10"),
        ("-X", "c10 c9 A.md b.txt"),
    ] {
        assert_eq!(
            names(&mut shell, &format!("ls {flags} {FILES}")),
            expected,
            "{flags}"
        );
    }
    assert_eq!(names(&mut shell, "ls -U c9 A.md c10"), "c9 A.md c10");
    assert_eq!(
        names(&mut shell, "ls --group-directories-first -B"),
        "Sub Dir zdir A.md b.txt c10 c9"
    );
}

#[test]
fn marks_quotes_recursion_and_operands() {
    let (_dir, mut shell) = fixture();
    assert_eq!(names(&mut shell, "ls -d zdir A.md -F"), "A.md zdir/");
    assert_eq!(names(&mut shell, "ls -dp ."), "./");
    assert_eq!(names(&mut shell, "ls -dQ 'Sub Dir'"), "\"Sub Dir\"");
    assert_eq!(names(&mut shell, "ls -db 'Sub Dir'"), "Sub\\ Dir");
    assert_eq!(
        names(&mut shell, "ls -R 'Sub Dir' zdir"),
        "Sub Dir: inner.rs  zdir:"
    );
    let recursive = names(&mut shell, "ls -R");
    assert!(recursive.contains("./Sub Dir: inner.rs"), "{recursive}");
    // Files come before directories, and a bad operand does not hide the rest.
    let (status, out, err) = run(&mut shell, "ls 'Sub Dir' nothing A.md");
    assert_eq!(status, 2);
    assert_eq!(out, "A.md\n\nSub Dir:\ninner.rs\n");
    assert!(err.contains("cannot access 'nothing'"), "{err}");
}

#[test]
fn layouts_fit_the_width() {
    let (_dir, mut shell) = fixture();
    let ls = |shell: &mut Shell, flags: &str| run(shell, &format!("ls {flags} {FILES}")).1;
    assert_eq!(ls(&mut shell, "-C -w 80"), "A.md  b.txt  c10  c9\n");
    assert_eq!(ls(&mut shell, "-C -w 12"), "A.md   c10\nb.txt  c9\n");
    assert_eq!(ls(&mut shell, "-x -w 12"), "A.md  b.txt\nc10   c9\n");
    assert_eq!(ls(&mut shell, "-C -w1"), "A.md\nb.txt\nc10\nc9\n");
    assert_eq!(ls(&mut shell, "-m -w 12"), "A.md, b.txt,\nc10, c9\n");
    assert_eq!(ls(&mut shell, "-C --width=0"), "A.md  b.txt  c10  c9\n");
    assert_eq!(ls(&mut shell, "--zero"), "A.md\0b.txt\0c10\0c9\0");
    // On a terminal columns are the default; into a pipe, one per line.
    assert_eq!(ls(&mut shell, ""), "A.md  b.txt  c10  c9\n");
    assert_eq!(run(&mut shell, "ls A.md c9 | cat").1, "A.md\nc9\n");
    assert!(run(&mut shell, "ls --color=always -d zdir | cat")
        .1
        .contains("\x1b[1;34m"));
    assert!(!run(&mut shell, "ls --color=never -d zdir")
        .1
        .contains('\x1b'));
}

#[test]
fn many_files_are_all_listed() {
    let (dir, mut shell) = fixture();
    let many = dir.path().join("many");
    std::fs::create_dir(&many).unwrap();
    for index in 0..3000 {
        std::fs::write(many.join(format!("file{index}")), "").unwrap();
    }
    for flags in ["-1", "-C", "-x", "-m", "-l"] {
        let out = run(&mut shell, &format!("ls {flags} many")).1;
        let shown = out
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|word| word.starts_with("file"))
            .count();
        assert_eq!(shown, 3000, "{flags}");
    }
}

#[test]
fn long_listing() {
    let (_dir, mut shell) = fixture();
    let fields = |shell: &mut Shell, line: &str| -> Vec<String> {
        let out = run(shell, &format!("{line} | cat")).1;
        out.split_whitespace().map(str::to_string).collect()
    };
    let plain = fields(&mut shell, "ls -l b.txt");
    assert!(plain[0].starts_with("-r"), "{plain:?}");
    assert!(plain.contains(&"3000".to_string()), "{plain:?}");
    assert_eq!(plain.last().unwrap(), "b.txt");
    assert!(fields(&mut shell, "ls -lh b.txt").contains(&"3.0K".to_string()));
    assert!(fields(&mut shell, "ls -l --si b.txt").contains(&"3.0k".to_string()));
    assert!(fields(&mut shell, "ls -l --block-size=K b.txt").contains(&"3".to_string()));
    let year = run(&mut shell, "ls -l --time-style=+%Y b.txt").1;
    assert!(year.contains(" 20"), "{year}");
    assert!(run(&mut shell, "ls --full-time b.txt").1.contains(':'));
    let total = run(&mut shell, "ls -la --color=never").1;
    assert!(total.starts_with("total "), "{total}");
    assert!(total.lines().any(|line| line.ends_with(" ..")), "{total}");
    assert!(run(&mut shell, "ll").1.starts_with("total "));
}

#[test]
fn every_flag_is_accepted() {
    let (_dir, mut shell) = fixture();
    let flags = "-a -A -b -B -c -C -d -f -F -g -G -h -H -i -k -l -L -m -n -N -o -p -q -Q -r -R \
        -s -S -t -u -U -v -x -X -Z -1 -w40 --all --almost-all --author --escape \
        --block-size=1M --ignore-backups --classify --classify=auto --color --color=auto \
        --directory --file-type --format=across --full-time --group-directories-first \
        --no-group --human-readable --si --dereference-command-line \
        --dereference-command-line-symlink-to-dir --hide=x --hyperlink=never \
        --indicator-style=slash --inode --ignore=x --kibibytes --dereference \
        --numeric-uid-gid --literal --hide-control-chars --show-control-chars --quote-name \
        --quoting-style=c --reverse --recursive --size --sort=extension --sort=width \
        --time=birth --time=atime --time-style=long-iso --tabsize=2 --width=60 --context \
        --zero -lahtrSR";
    let with_values = ["-I x", "-w 40", "-T 4"];
    for flag in flags.split_whitespace().chain(with_values) {
        let (status, _, err) = run(&mut shell, &format!("ls {flag}"));
        assert_eq!((status, err.as_str()), (0, ""), "ls {flag}");
    }
    assert!(run(&mut shell, "ls --help").1.starts_with("Usage: ls"));
    for bad in ["-D", "-y", "--nope", "--sort=colour", "-w", "-w x"] {
        assert_eq!(run(&mut shell, &format!("ls {bad}")).0, 2, "{bad}");
    }
}

#[test]
fn cd_forms() {
    let (_dir, mut shell) = fixture();
    let root = shell.cwd.clone();
    let at = |shell: &mut Shell, line: &str| {
        let (status, _, err) = run(shell, line);
        assert_eq!(status, 0, "{line}: {err}");
        shell.cwd.clone()
    };
    assert_eq!(at(&mut shell, "cd 'Sub Dir'"), root.join("Sub Dir"));
    assert_eq!(at(&mut shell, "cd.."), root);
    assert_eq!(at(&mut shell, "cd Sub Dir"), root.join("Sub Dir"));
    assert_eq!(at(&mut shell, ".."), root);
    assert_eq!(at(&mut shell, "cd -"), root.join("Sub Dir"));
    let old = run(&mut shell, "echo $OLDPWD").1;
    assert_eq!(old.trim(), root.display().to_string());
    assert_eq!(at(&mut shell, "cd ../zdir/./"), root.join("zdir"));
    at(&mut shell, "cd -P -- ..");
    assert_eq!(at(&mut shell, "cd"), shell.home().unwrap());
    at(&mut shell, &format!("cd '{}'", root.display()));
    for bad in ["cd nothing", "cd A.md", "cd a b", "cd -z"] {
        let before = shell.cwd.clone();
        assert_eq!(run(&mut shell, bad).0, 1, "{bad}");
        assert_eq!(shell.cwd, before, "{bad}");
    }
    assert!(run(&mut shell, "cd --help").1.starts_with("Usage: cd"));
}

#[cfg(windows)]
#[test]
fn cd_on_windows() {
    let (_dir, mut shell) = fixture();
    run(&mut shell, "cd zdir");
    let here = shell.cwd.clone();
    let name = |shell: &Shell| shell.cwd.file_name().map(|n| n.to_owned());
    // The disk's spelling is shown, whatever was typed.
    run(&mut shell, "cd ..\\ZDIR\\");
    assert_eq!(name(&shell).unwrap(), "zdir");
    // A bare drive stays on the current directory of that drive.
    let drive = here.display().to_string()[..2].to_string();
    assert_eq!(run(&mut shell, &format!("cd {drive}")).0, 0);
    assert_eq!(name(&shell).unwrap(), "zdir");
    assert_eq!(run(&mut shell, &drive).0, 0);
    assert_eq!(name(&shell).unwrap(), "zdir");
    run(&mut shell, "cd\\");
    assert_eq!(shell.cwd.parent(), None);
    run(&mut shell, &format!("cd /d \"{}\\\"", here.display()));
    assert_eq!(name(&shell).unwrap(), "zdir");
}

#[test]
fn directory_stack() {
    let (_dir, mut shell) = fixture();
    let root = shell.cwd.clone();
    run(&mut shell, "pushd zdir");
    run(&mut shell, "pushd '../Sub Dir'");
    assert_eq!(run(&mut shell, "dirs -v").1.lines().count(), 3);
    run(&mut shell, "pushd");
    assert_eq!(shell.cwd, root.join("zdir"));
    run(&mut shell, "pushd +2");
    assert_eq!(shell.cwd, root);
    run(&mut shell, "popd");
    run(&mut shell, "popd");
    assert_eq!(run(&mut shell, "popd").0, 1);
    run(&mut shell, "pushd -n zdir");
    assert_eq!(run(&mut shell, "dirs -p").1.lines().count(), 2);
    run(&mut shell, "dirs -c");
    assert_eq!(run(&mut shell, "dirs -p").1.lines().count(), 1);
}

#[test]
fn merged_streams_share_one_pipe() {
    let (_dir, mut shell) = fixture();
    shell.merge_streams = true;
    let (_, out, err) = run(&mut shell, "ls A.md nothing; echo end");
    assert!(err.is_empty(), "{err}");
    assert!(
        out.contains("cannot access") && out.ends_with("end\n"),
        "{out}"
    );
}
