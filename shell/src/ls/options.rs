//! `ls`'s command line: GNU coreutils' options, short and long.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hidden {
    Skip,
    /// `-A`: all but `.` and `..`.
    AlmostAll,
    /// `-a`
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    /// Down the columns (`-C`).
    Columns,
    /// Across the rows (`-x`).
    Across,
    OnePerLine,
    Commas,
    Long,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Name,
    None,
    Size,
    Time,
    Extension,
    Version,
    Width,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TimeField {
    Modified,
    Accessed,
    /// Status change on Unix, creation on Windows.
    Changed,
    Created,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TimeStyle {
    /// `Mar  3 14:05`, or with the year for dates over six months away.
    Locale,
    FullIso,
    LongIso,
    Iso,
    /// `+FORMAT`
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Indicator {
    None,
    /// `-p`: `/` after directories.
    Slash,
    /// `--file-type`
    FileType,
    /// `-F`: file type, and `*` after programs.
    Classify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum When {
    Always,
    Auto,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Units {
    Bytes,
    /// `-h`: powers of 1024.
    Human,
    /// `--si`: powers of 1000.
    Si,
    /// `--block-size`
    Blocks(u64),
}

#[derive(Debug, Clone)]
pub(super) struct Options {
    pub hidden: Hidden,
    /// `None` picks columns on a terminal and one per line elsewhere.
    pub format: Option<Format>,
    pub sort: Option<Sort>,
    pub reverse: bool,
    pub recursive: bool,
    pub directory: bool,
    pub directories_first: bool,
    pub time: TimeField,
    /// `-c`, `-u` or `--time` was given.
    pub time_chosen: bool,
    pub time_style: TimeStyle,
    pub indicator: Indicator,
    pub color: When,
    pub units: Units,
    pub inode: bool,
    pub show_blocks: bool,
    pub owner: bool,
    pub group: bool,
    pub numeric_ids: bool,
    /// `-L`
    pub follow: bool,
    /// `-H`
    pub follow_operands: bool,
    pub quote: bool,
    pub escape: bool,
    pub zero: bool,
    pub width: Option<usize>,
    pub ignore_backups: bool,
    /// `-I`: never listed.
    pub ignore: Vec<String>,
    /// `--hide`: not listed unless `-a` or `-A`.
    pub hide: Vec<String>,
    pub help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hidden: Hidden::Skip,
            format: None,
            sort: None,
            reverse: false,
            recursive: false,
            directory: false,
            directories_first: false,
            time: TimeField::Modified,
            time_chosen: false,
            time_style: TimeStyle::Locale,
            indicator: Indicator::None,
            color: When::Auto,
            units: Units::Bytes,
            inode: false,
            show_blocks: false,
            owner: true,
            group: true,
            numeric_ids: false,
            follow: false,
            follow_operands: false,
            quote: false,
            escape: false,
            zero: false,
            width: None,
            ignore_backups: false,
            ignore: Vec::new(),
            hide: Vec::new(),
            help: false,
        }
    }
}

impl Options {
    /// The sort to use. Choosing a time without `-l` sorts by it, as GNU does.
    pub fn sorting(&self) -> Sort {
        match self.sort {
            Some(sort) => sort,
            None if self.time_chosen && self.format != Some(Format::Long) => Sort::Time,
            None => Sort::Name,
        }
    }

    fn short(&mut self, flag: char) -> bool {
        match flag {
            'a' => self.hidden = Hidden::All,
            'A' => self.hidden = Hidden::AlmostAll,
            'b' => self.escape = true,
            'B' => self.ignore_backups = true,
            'c' => self.choose_time(TimeField::Changed),
            'C' => self.format = Some(Format::Columns),
            'd' => self.directory = true,
            'f' => {
                self.hidden = Hidden::All;
                self.sort = Some(Sort::None);
            }
            'F' => self.indicator = Indicator::Classify,
            'g' => {
                self.format = Some(Format::Long);
                self.owner = false;
            }
            'G' => self.group = false,
            'h' => self.units = Units::Human,
            'H' => self.follow_operands = true,
            'i' => self.inode = true,
            'k' => self.units = Units::Blocks(1024),
            'l' => self.format = Some(Format::Long),
            'L' => self.follow = true,
            'm' => self.format = Some(Format::Commas),
            'n' => {
                self.format = Some(Format::Long);
                self.numeric_ids = true;
            }
            'o' => {
                self.format = Some(Format::Long);
                self.group = false;
            }
            'p' => self.indicator = Indicator::Slash,
            'Q' => self.quote = true,
            'r' => self.reverse = true,
            'R' => self.recursive = true,
            's' => self.show_blocks = true,
            'S' => self.sort = Some(Sort::Size),
            't' => self.sort = Some(Sort::Time),
            'u' => self.choose_time(TimeField::Accessed),
            'U' => self.sort = Some(Sort::None),
            'v' => self.sort = Some(Sort::Version),
            'x' => self.format = Some(Format::Across),
            'X' => self.sort = Some(Sort::Extension),
            // Names are always literal and shown as they are; there is no
            // security context to show.
            'N' | 'q' | 'Z' => {}
            '1' => {
                // `-l -1` stays long.
                if self.format != Some(Format::Long) {
                    self.format = Some(Format::OnePerLine);
                }
            }
            _ => return false,
        }
        true
    }

    fn choose_time(&mut self, time: TimeField) {
        self.time = time;
        self.time_chosen = true;
    }

    /// A short option that takes a value.
    fn short_value(&mut self, flag: char, value: &str) -> Result<(), String> {
        match flag {
            'I' => self.ignore.push(value.to_string()),
            'w' => self.width = Some(number(value, "width")?),
            // Tab stops: output is aligned with spaces.
            'T' => {
                number::<usize>(value, "tab size")?;
            }
            _ => unreachable!("only -I, -w and -T take a value"),
        }
        Ok(())
    }

    fn long_flag(&mut self, name: &str) -> bool {
        let short = match name {
            "all" => 'a',
            "almost-all" => 'A',
            "escape" => 'b',
            "ignore-backups" => 'B',
            "directory" => 'd',
            "no-group" => 'G',
            "human-readable" => 'h',
            "dereference-command-line" | "dereference-command-line-symlink-to-dir" => 'H',
            "inode" => 'i',
            "kibibytes" => 'k',
            "dereference" => 'L',
            "numeric-uid-gid" => 'n',
            "literal" => 'N',
            "hide-control-chars" => 'q',
            "quote-name" => 'Q',
            "reverse" => 'r',
            "recursive" => 'R',
            "size" => 's',
            "context" => 'Z',
            _ => return self.long_only(name),
        };
        self.short(short)
    }

    fn long_only(&mut self, name: &str) -> bool {
        match name {
            "si" => self.units = Units::Si,
            "group-directories-first" => self.directories_first = true,
            "file-type" => self.indicator = Indicator::FileType,
            "full-time" => {
                self.format = Some(Format::Long);
                self.time_style = TimeStyle::FullIso;
            }
            "zero" => self.zero = true,
            "help" => self.help = true,
            // The author is the owner, already shown.
            "author" | "show-control-chars" => {}
            _ => return false,
        }
        true
    }

    /// `--name=value`. `value` is absent for the options where it is optional.
    fn long_value(&mut self, name: &str, value: Option<&str>) -> Result<bool, String> {
        let invalid = || format!("invalid value '{}' for --{name}", value.unwrap_or(""));
        match name {
            "color" | "colour" => self.color = when(value).ok_or_else(invalid)?,
            "hyperlink" => {
                if when(value).ok_or_else(invalid)? == When::Always {
                    return Err("hyperlinks are not supported".into());
                }
            }
            "classify" => {
                if when(value).ok_or_else(invalid)? != When::Never {
                    self.indicator = Indicator::Classify;
                }
            }
            _ => {
                let Some(value) = value else {
                    return Ok(false);
                };
                return self.long_required(name, value);
            }
        }
        Ok(true)
    }

    fn long_required(&mut self, name: &str, value: &str) -> Result<bool, String> {
        let invalid = || format!("invalid value '{value}' for --{name}");
        match name {
            "ignore" => self.ignore.push(value.to_string()),
            "hide" => self.hide.push(value.to_string()),
            "width" => self.width = Some(number(value, "width")?),
            "tabsize" => {
                number::<usize>(value, "tab size")?;
            }
            "sort" => self.sort = Some(sort(value).ok_or_else(invalid)?),
            "time" => self.choose_time(time_field(value).ok_or_else(invalid)?),
            "time-style" => self.time_style = time_style(value).ok_or_else(invalid)?,
            "format" => self.format = Some(format(value).ok_or_else(invalid)?),
            "block-size" => self.units = Units::Blocks(block_size(value).ok_or_else(invalid)?),
            "indicator-style" => {
                self.indicator = match value {
                    "none" => Indicator::None,
                    "slash" => Indicator::Slash,
                    "file-type" => Indicator::FileType,
                    "classify" => Indicator::Classify,
                    _ => return Err(invalid()),
                }
            }
            "quoting-style" => match value {
                "literal" => self.quote = false,
                "c" => self.quote = true,
                "escape" => self.escape = true,
                _ => return Err(invalid()),
            },
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn number<T: std::str::FromStr>(value: &str, what: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("invalid {what}: '{value}'"))
}

fn when(value: Option<&str>) -> Option<When> {
    Some(match value {
        None | Some("always" | "yes" | "force") => When::Always,
        Some("auto" | "tty" | "if-tty") => When::Auto,
        Some("never" | "no" | "none") => When::Never,
        Some(_) => return None,
    })
}

fn sort(value: &str) -> Option<Sort> {
    Some(match value {
        "name" => Sort::Name,
        "none" => Sort::None,
        "size" => Sort::Size,
        "time" => Sort::Time,
        "extension" => Sort::Extension,
        "version" => Sort::Version,
        "width" => Sort::Width,
        _ => return None,
    })
}

fn time_field(value: &str) -> Option<TimeField> {
    Some(match value {
        "mtime" | "modification" => TimeField::Modified,
        "atime" | "access" | "use" => TimeField::Accessed,
        "ctime" | "status" => TimeField::Changed,
        "birth" | "creation" => TimeField::Created,
        _ => return None,
    })
}

fn time_style(value: &str) -> Option<TimeStyle> {
    if let Some(format) = value.strip_prefix('+') {
        let valid = chrono::format::StrftimeItems::new(format)
            .all(|item| item != chrono::format::Item::Error);
        return valid.then(|| TimeStyle::Custom(format.to_string()));
    }
    Some(match value {
        "full-iso" => TimeStyle::FullIso,
        "long-iso" => TimeStyle::LongIso,
        "iso" => TimeStyle::Iso,
        "locale" => TimeStyle::Locale,
        _ => return None,
    })
}

fn format(value: &str) -> Option<Format> {
    Some(match value {
        "across" | "horizontal" => Format::Across,
        "commas" => Format::Commas,
        "long" | "verbose" => Format::Long,
        "single-column" => Format::OnePerLine,
        "vertical" => Format::Columns,
        _ => return None,
    })
}

/// `K`, `4K`, `M`, `MB`, `1024`.
fn block_size(value: &str) -> Option<u64> {
    let digits = value.chars().take_while(char::is_ascii_digit).count();
    let (number, suffix) = value.split_at(digits);
    let number: u64 = if number.is_empty() {
        1
    } else {
        number.parse().ok()?
    };
    let unit: u64 = match suffix {
        "" => 1,
        "K" | "k" | "KiB" => 1 << 10,
        "M" | "MiB" => 1 << 20,
        "G" | "GiB" => 1 << 30,
        "T" | "TiB" => 1 << 40,
        "KB" | "kB" => 1_000,
        "MB" => 1_000_000,
        "GB" => 1_000_000_000,
        "TB" => 1_000_000_000_000,
        _ => return None,
    };
    number.checked_mul(unit).filter(|size| *size > 0)
}

/// Options and operands may be mixed; `--` ends the options.
pub(super) fn parse(args: &[String]) -> Result<(Options, Vec<&str>), String> {
    let mut options = Options::default();
    let mut operands = Vec::new();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if arg == "--" {
            operands.extend(args.by_ref());
        } else if let Some(long) = arg.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            let known = match value {
                None if options.long_flag(name) => true,
                _ => options.long_value(name, value)?,
            };
            if !known {
                return Err(format!("unrecognized option '{arg}' (see ls --help)"));
            }
        } else if arg.len() > 1 && arg.starts_with('-') {
            let mut flags = arg[1..].char_indices();
            while let Some((index, flag)) = flags.next() {
                if matches!(flag, 'I' | 'w' | 'T') {
                    let rest = &arg[1 + index + 1..];
                    let value = match rest {
                        "" => args
                            .next()
                            .ok_or_else(|| format!("option -{flag} requires a value"))?,
                        rest => rest,
                    };
                    options.short_value(flag, value)?;
                    break;
                }
                if flag == 'D' {
                    return Err("-D (Emacs dired output) is not supported".into());
                }
                if !options.short(flag) {
                    return Err(format!("invalid option -- '{flag}' (see ls --help)"));
                }
            }
        } else {
            operands.push(arg);
        }
    }
    Ok((options, operands))
}

pub(super) const HELP: &str = "\
Usage: ls [OPTION]... [FILE]...
  -a --all              show names starting with '.', and . and ..
  -A --almost-all       show names starting with '.', not . and ..
  -b --escape           write unprintable characters as escapes
  -B --ignore-backups   skip names ending in ~
  -c                    use change time (creation time on Windows)
  -C -x -1 -m           columns down, columns across, one per line, commas
     --format=WORD      across, commas, long, single-column, vertical
  -d --directory        list directories themselves
  -f                    all, unsorted
  -F --classify         mark kinds: / @ * |
  -p --file-type        mark directories; mark kinds except programs
     --indicator-style=WORD
  -l -g -o -n           long; without owner; without group; numeric ids
  -G --no-group         leave out the group
  -h --human-readable   sizes like 1.5K    --si  powers of 1000
     --block-size=SIZE  -k --kibibytes
  -s --size             show allocated blocks
  -i --inode            show inode numbers (? on Windows)
  -H -L                 follow links named / all links
  -I --ignore=PATTERN   --hide=PATTERN
  -N -q -Q              literal names; (default); quoted names
     --quoting-style=WORD
  -r --reverse          -R --recursive
  -S -t -U -v -X        sort by size, time, nothing, version, extension
     --sort=WORD        name, none, size, time, extension, version, width
     --group-directories-first
  -u                    use access time
     --time=WORD        atime, ctime, mtime, birth
     --time-style=WORD  full-iso, long-iso, iso, locale, +FORMAT
     --full-time
  -w --width=COLS       output width, 0 for no limit
     --color[=WHEN]     always, auto, never
     --zero             end names with NUL
Not supported: -D (dired) and --hyperlink=always.
";
