//! `cd`, `pushd`, `popd` and `dirs`.

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::builtins::{Io, Outcome};
use crate::exec::Shell;

/// Drop `.` and `..` without resolving links.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The path with each name spelled as the disk spells it, so `cd documents`
/// shows `Documents`. A name that cannot be looked up stays as typed.
#[cfg(windows)]
fn disk_case(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                out.push(prefix.as_os_str().to_string_lossy().to_uppercase());
            }
            Component::Normal(name) => {
                let wanted = name.to_string_lossy().to_lowercase();
                let found = std::fs::read_dir(&out).ok().and_then(|entries| {
                    entries
                        .filter_map(Result::ok)
                        .map(|entry| entry.file_name())
                        .find(|found| found.to_string_lossy().to_lowercase() == wanted)
                });
                out.push(found.as_deref().unwrap_or(name));
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(not(windows))]
fn disk_case(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// `C:` as typed on Windows: a drive with no path.
pub(crate) fn drive_letter(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (cfg!(windows) && chars.next() == Some(':') && chars.next().is_none())
        .then(|| letter.to_ascii_uppercase())
}

impl Shell {
    /// Where `target` leads from the current directory. A bare drive returns
    /// to the directory last used on it.
    fn destination(&self, target: &str) -> PathBuf {
        match drive_letter(target) {
            Some(drive) if self.drive_of(&self.cwd) == Some(drive) => self.cwd.clone(),
            Some(drive) => self
                .drives
                .get(&drive)
                .cloned()
                .unwrap_or_else(|| PathBuf::from(format!("{drive}:\\"))),
            None => self.resolve(target),
        }
    }

    fn drive_of(&self, path: &Path) -> Option<char> {
        let text = path.to_string_lossy();
        drive_letter(text.get(..2)?)
    }

    /// Move to `path`, which must be a directory.
    pub(crate) fn enter(&mut self, path: &Path, physical: bool) -> Result<(), String> {
        let absolute = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let normal = normalize(&absolute);
        let shown = path.display();
        let metadata = std::fs::metadata(&normal).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("{shown}: no such file or directory")
            } else {
                format!("{shown}: {error}")
            }
        })?;
        if !metadata.is_dir() {
            return Err(format!("{shown}: not a directory"));
        }
        // Entering must also mean being able to read what is there.
        std::fs::read_dir(&normal).map_err(|error| format!("{shown}: {error}"))?;
        let target = if physical {
            let real = std::fs::canonicalize(&normal).map_err(|e| format!("{shown}: {e}"))?;
            simplify(real)
        } else {
            disk_case(&normal)
        };
        if let Some(drive) = self.drive_of(&self.cwd) {
            self.drives.insert(drive, self.cwd.clone());
        }
        self.change_directory(target);
        Ok(())
    }

    /// A relative name looked up in `CDPATH`, when it is not found here.
    fn search_cdpath(&self, name: &str) -> Option<PathBuf> {
        let relative = Path::new(name).components().next();
        if !matches!(relative, Some(Component::Normal(_))) || self.resolve(name).is_dir() {
            return None;
        }
        let paths = self.var("CDPATH")?;
        std::env::split_paths(&paths)
            .map(|base| self.cwd.join(base).join(name))
            .find(|candidate| candidate.is_dir())
    }

    /// `~`-shortened, as `dirs` prints.
    pub fn display_path(&self, path: &Path) -> String {
        match self.home() {
            Some(home) if path.starts_with(&home) => {
                let rest = path.strip_prefix(&home).unwrap_or(path);
                if rest.as_os_str().is_empty() {
                    "~".into()
                } else {
                    Path::new("~").join(rest).display().to_string()
                }
            }
            _ => path.display().to_string(),
        }
    }
}

/// Remove the `\\?\` prefix `canonicalize` adds to Windows drive paths.
fn simplify(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.get(1..2) == Some(":") => PathBuf::from(rest),
        _ => path,
    }
}

const CD_HELP: &str = "\
Usage: cd [-L|-P] [-e] [DIRECTORY]
  cd            go home
  cd -          go back to the previous directory
  cd D:         go to the directory last used on drive D
  -L            keep links in the path (default)
  -P            resolve links to the real directory
  -e            accepted; a directory that cannot be entered is always an error
Relative names are also looked up in CDPATH. Spaces need no quotes when the
whole text names one directory. See also pushd, popd and dirs.
";

pub(crate) fn cd(shell: &mut Shell, args: &[String], io: &mut Io) -> Outcome {
    let mut physical = false;
    let mut rest = args;
    while let Some(flag) = rest.first() {
        match flag.as_str() {
            "--" => {
                rest = &rest[1..];
                break;
            }
            "--help" => {
                io.stdout.write_all(CD_HELP.as_bytes())?;
                return Ok(0);
            }
            // The `cmd` habit `cd /d D:\path`.
            "/d" | "/D" if cfg!(windows) && rest.len() > 1 => {}
            flag if flag.len() > 1 && flag.starts_with('-') => {
                for letter in flag[1..].chars() {
                    match letter {
                        'L' => physical = false,
                        'P' => physical = true,
                        'e' => {}
                        _ => return Err(format!("invalid option -{letter} (see cd --help)").into()),
                    }
                }
            }
            _ => break,
        }
        rest = &rest[1..];
    }

    let mut announce = false;
    let target = match rest {
        [] => shell.home().ok_or("no home directory")?,
        [back] if back == "-" => {
            announce = true;
            shell
                .previous_cwd()
                .ok_or("no previous directory")?
                .to_path_buf()
        }
        [name] => match shell.search_cdpath(name) {
            Some(found) => {
                announce = true;
                found
            }
            None => shell.destination(name),
        },
        // `cd My Documents`, unquoted.
        words => {
            let joined = shell.destination(&words.join(" "));
            if !joined.is_dir() {
                return Err("too many arguments (quote a path with spaces)".into());
            }
            joined
        }
    };
    shell.enter(&target, physical)?;
    if announce {
        writeln!(io.stdout, "{}", shell.cwd.display())?;
    }
    Ok(0)
}

/// The directory stack, top first: the current directory, then what was pushed.
fn stack(shell: &Shell) -> Vec<PathBuf> {
    std::iter::once(shell.cwd.clone())
        .chain(shell.stack.iter().rev().cloned())
        .collect()
}

fn print_stack(shell: &Shell, io: &mut Io) -> Outcome {
    let line: Vec<String> = stack(shell)
        .iter()
        .map(|path| shell.display_path(path))
        .collect();
    writeln!(io.stdout, "{}", line.join(" "))?;
    Ok(0)
}

/// `+N` counts from the top of the stack, `-N` from the bottom.
fn position(argument: &str, length: usize) -> Option<usize> {
    let (from_top, digits) = match argument.split_at_checked(1)? {
        ("+", digits) => (true, digits),
        ("-", digits) => (false, digits),
        _ => return None,
    };
    let index: usize = digits.parse().ok()?;
    if from_top {
        (index < length).then_some(index)
    } else {
        length.checked_sub(index + 1)
    }
}

/// Make `order` the stack, entering its first directory.
fn restack(shell: &mut Shell, mut order: Vec<PathBuf>) -> Result<(), String> {
    let top = order.remove(0);
    if top != shell.cwd {
        shell.enter(&top, false)?;
    }
    order.reverse();
    shell.stack = order;
    Ok(())
}

pub(crate) fn pushd(shell: &mut Shell, args: &[String], io: &mut Io) -> Outcome {
    let keep = args.first().is_some_and(|a| a == "-n");
    let args = &args[usize::from(keep)..];
    let mut order = stack(shell);
    match args {
        [] => {
            if order.len() < 2 {
                return Err("no other directory".into());
            }
            order.swap(0, 1);
            restack(shell, order)?;
        }
        [argument] => match position(argument, order.len()) {
            Some(index) => {
                order.rotate_left(index);
                restack(shell, order)?;
            }
            None => {
                let target = shell.destination(argument);
                if keep {
                    let absolute = std::path::absolute(&target)?;
                    shell.stack.push(normalize(&absolute));
                } else {
                    let here = shell.cwd.clone();
                    shell.enter(&target, false)?;
                    shell.stack.push(here);
                }
            }
        },
        _ => return Err("too many arguments".into()),
    }
    print_stack(shell, io)
}

pub(crate) fn popd(shell: &mut Shell, args: &[String], io: &mut Io) -> Outcome {
    let keep = args.first().is_some_and(|a| a == "-n");
    let args = &args[usize::from(keep)..];
    let mut order = stack(shell);
    if order.len() < 2 {
        return Err("directory stack empty".into());
    }
    let index = match args {
        [] => usize::from(keep),
        [argument] => position(argument, order.len())
            .ok_or_else(|| format!("{argument}: not a stack position"))?,
        _ => return Err("too many arguments".into()),
    };
    order.remove(index);
    restack(shell, order)?;
    print_stack(shell, io)
}

pub(crate) fn dirs(shell: &mut Shell, args: &[String], io: &mut Io) -> Outcome {
    let (mut long, mut lines, mut numbered) = (false, false, false);
    let mut only = None;
    let length = shell.stack.len() + 1;
    for argument in args {
        if let Some(index) = position(argument, length) {
            only = Some(index);
            continue;
        }
        match argument.as_str() {
            "-c" => {
                shell.stack.clear();
                return Ok(0);
            }
            "-l" => long = true,
            "-p" => lines = true,
            "-v" => numbered = true,
            other => return Err(format!("{other}: invalid argument").into()),
        }
    }
    let shown: Vec<String> = stack(shell)
        .iter()
        .map(|path| {
            if long {
                path.display().to_string()
            } else {
                shell.display_path(path)
            }
        })
        .collect();
    if let Some(index) = only {
        writeln!(io.stdout, "{}", shown[index])?;
    } else if numbered {
        for (index, path) in shown.iter().enumerate() {
            writeln!(io.stdout, "{index:2}  {path}")?;
        }
    } else {
        writeln!(io.stdout, "{}", shown.join(if lines { "\n" } else { " " }))?;
    }
    Ok(0)
}
