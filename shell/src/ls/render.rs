//! Names to text: columns, the long listing, colours and marks.

use std::io::{self, Write};
use std::time::SystemTime;

use jiff::{fmt::strtime, tz::TimeZone, Timestamp};

use super::entry::{Entry, Kind};
use super::options::{Format, Indicator, Options, TimeStyle, Units};

/// How one listing is written.
pub(super) struct Style<'a> {
    pub options: &'a Options,
    pub format: Format,
    pub color: bool,
    /// Characters per line for the column formats; 0 is unlimited.
    pub width: usize,
}

/// A cell of the short formats: what is written, and how wide it looks.
struct Cell {
    text: String,
    width: usize,
}

fn human(bytes: u64, base: f64) -> String {
    const UNITS: [&str; 6] = ["", "K", "M", "G", "T", "P"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= base && unit + 1 < UNITS.len() {
        size /= base;
        unit += 1;
    }
    if unit == 0 {
        return bytes.to_string();
    }
    let suffix = if base == 1000.0 && unit == 1 {
        "k"
    } else {
        UNITS[unit]
    };
    // GNU rounds up, and shows one decimal below ten.
    let tenths = (size * 10.0).ceil() / 10.0;
    if tenths < 10.0 {
        format!("{tenths:.1}{suffix}")
    } else {
        format!("{:.0}{suffix}", size.ceil())
    }
}

impl Style<'_> {
    fn size(&self, bytes: u64) -> String {
        match self.options.units {
            Units::Bytes => bytes.to_string(),
            Units::Human => human(bytes, 1024.0),
            Units::Si => human(bytes, 1000.0),
            Units::Blocks(block) => bytes.div_ceil(block).to_string(),
        }
    }

    /// Allocated space, in 1 KiB blocks unless a unit was chosen.
    fn blocks(&self, bytes: u64) -> String {
        match self.options.units {
            Units::Bytes => bytes.div_ceil(1024).to_string(),
            _ => self.size(bytes),
        }
    }

    fn name(&self, entry: &Entry) -> Cell {
        let mut name = if self.options.quote {
            format!(
                "\"{}\"",
                entry.name.replace('\\', "\\\\").replace('"', "\\\"")
            )
        } else if self.options.escape {
            entry.name.replace('\\', "\\\\").replace(' ', "\\ ")
        } else {
            entry.name.clone()
        };
        // A name must never drive the terminal.
        if name.chars().any(char::is_control) {
            name = name
                .chars()
                .map(|c| {
                    if !c.is_control() {
                        c.to_string()
                    } else if self.options.escape {
                        c.escape_default().to_string()
                    } else {
                        "?".to_string()
                    }
                })
                .collect();
        }
        let mark = mark(entry.kind(), self.options.indicator);
        let width = name.chars().count() + mark.len();
        let text = match color_of(entry).filter(|_| self.color) {
            Some(color) => format!("\x1b[{color}m{name}\x1b[0m{mark}"),
            None => format!("{name}{mark}"),
        };
        Cell { text, width }
    }

    /// The inode and block columns that come before a name.
    fn prefix(&self, entry: &Entry, widths: (usize, usize)) -> String {
        let mut prefix = String::new();
        if self.options.inode {
            prefix.push_str(&format!("{:>width$} ", inode(entry), width = widths.0));
        }
        if self.options.show_blocks {
            let blocks = self.blocks(entry.allocated());
            prefix.push_str(&format!("{blocks:>width$} ", width = widths.1));
        }
        prefix
    }

    fn prefix_widths(&self, entries: &[Entry]) -> (usize, usize) {
        let widest = |text: &dyn Fn(&Entry) -> String, wanted: bool| {
            if wanted {
                entries.iter().map(|e| text(e).len()).max().unwrap_or(0)
            } else {
                0
            }
        };
        (
            widest(&inode, self.options.inode),
            widest(&|e| self.blocks(e.allocated()), self.options.show_blocks),
        )
    }

    /// The `total` line of a directory in a long or `-s` listing.
    pub fn total(&self, entries: &[Entry], out: &mut dyn Write) -> io::Result<()> {
        if self.format == Format::Long || self.options.show_blocks {
            let bytes = entries.iter().map(Entry::allocated).sum();
            write!(out, "total {}{}", self.blocks(bytes), self.end())?;
        }
        Ok(())
    }

    fn end(&self) -> char {
        if self.options.zero {
            '\0'
        } else {
            '\n'
        }
    }

    pub fn write(&self, entries: &[Entry], out: &mut dyn Write) -> io::Result<()> {
        if self.format == Format::Long {
            return self.long(entries, out);
        }
        let widths = self.prefix_widths(entries);
        let cells: Vec<Cell> = entries
            .iter()
            .map(|entry| {
                let prefix = self.prefix(entry, widths);
                let name = self.name(entry);
                Cell {
                    width: prefix.len() + name.width,
                    text: prefix + &name.text,
                }
            })
            .collect();
        match self.format {
            _ if self.options.zero => {
                for cell in &cells {
                    write!(out, "{}\0", cell.text)?;
                }
                Ok(())
            }
            Format::OnePerLine | Format::Long => {
                for cell in &cells {
                    writeln!(out, "{}", cell.text)?;
                }
                Ok(())
            }
            Format::Commas => commas(&cells, self.width, out),
            Format::Columns => grid(&cells, self.width, false, out),
            Format::Across => grid(&cells, self.width, true, out),
        }
    }

    fn long(&self, entries: &[Entry], out: &mut dyn Write) -> io::Result<()> {
        let rows: Vec<Vec<String>> = entries.iter().map(|e| self.columns(e)).collect();
        let columns = rows.first().map_or(0, Vec::len);
        let widths: Vec<usize> = (0..columns)
            .map(|column| {
                rows.iter()
                    .map(|row| row[column].chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let prefixes = self.prefix_widths(entries);
        let date = columns.saturating_sub(1);
        for (entry, row) in entries.iter().zip(&rows) {
            write!(out, "{}", self.prefix(entry, prefixes))?;
            for (index, (value, width)) in row.iter().zip(&widths).enumerate() {
                // The mode and the date read from the left; the rest are
                // numbers and ids, aligned right.
                if index == 0 || index == date {
                    write!(out, "{value:<width$} ")?;
                } else {
                    write!(out, "{value:>width$} ")?;
                }
            }
            write!(out, "{}", self.name(entry).text)?;
            if entry.kind() == Kind::Link {
                if let Ok(target) = std::fs::read_link(&entry.path) {
                    write!(out, " -> {}", target.display())?;
                }
            }
            write!(out, "{}", self.end())?;
        }
        Ok(())
    }

    /// Mode, then links, owner and group where the system has them, then size
    /// and date.
    fn columns(&self, entry: &Entry) -> Vec<String> {
        let mut columns = vec![mode(entry)];
        if let Some(owners) = owners(entry) {
            columns.push(owners.links);
            if self.options.owner {
                columns.push(owners.user);
            }
            if self.options.group {
                columns.push(owners.group);
            }
        }
        let known = entry.metadata.is_some();
        columns.push(if known {
            self.size(entry.size())
        } else {
            "?".into()
        });
        columns.push(
            entry
                .time(self.options.time)
                .map_or_else(|| "?".into(), |time| self.date(time)),
        );
        columns
    }

    fn date(&self, time: SystemTime) -> String {
        let Ok(time) = Timestamp::try_from(time) else {
            return "?".into();
        };
        let format = match &self.options.time_style {
            TimeStyle::FullIso => "%Y-%m-%d %H:%M:%S%.9f %z",
            TimeStyle::LongIso => "%Y-%m-%d %H:%M",
            TimeStyle::Iso => "%m-%d %H:%M",
            TimeStyle::Custom(format) => format,
            TimeStyle::Locale => {
                let age = Timestamp::now().duration_since(time);
                if (age.as_secs() / 86_400).abs() < 182 {
                    "%b %e %H:%M"
                } else {
                    "%b %e  %Y"
                }
            }
        };
        strtime::format(format, &time.to_zoned_datetime(TimeZone::system()))
            .unwrap_or_else(|_| "?".into())
    }
}

fn mark(kind: Kind, indicator: Indicator) -> &'static str {
    match (indicator, kind) {
        (Indicator::None, _) => "",
        (_, Kind::Directory) => "/",
        (Indicator::Slash, _) => "",
        (_, Kind::Link) => "@",
        (_, Kind::Pipe) => "|",
        (_, Kind::Socket) => "=",
        (Indicator::Classify, Kind::Program) => "*",
        _ => "",
    }
}

fn color_of(entry: &Entry) -> Option<&'static str> {
    Some(match entry.kind() {
        Kind::Directory => "1;34",
        Kind::Link => "1;36",
        Kind::Program => "1;32",
        Kind::Pipe | Kind::Socket => "33",
        Kind::File => {
            let (_, extension) = entry.name.rsplit_once('.')?;
            match extension.to_ascii_lowercase().as_str() {
                "zip" | "tar" | "gz" | "tgz" | "xz" | "zst" | "bz2" | "7z" | "rar" => "1;31",
                "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "mp4" | "mkv"
                | "mov" | "webm" => "35",
                "mp3" | "wav" | "ogg" | "flac" => "36",
                _ => return None,
            }
        }
    })
}

#[cfg(unix)]
fn inode(entry: &Entry) -> String {
    use std::os::unix::fs::MetadataExt;
    entry
        .metadata
        .as_ref()
        .map_or_else(|| "?".into(), |m| m.ino().to_string())
}

#[cfg(not(unix))]
fn inode(_: &Entry) -> String {
    "?".into()
}

struct Owners {
    links: String,
    user: String,
    group: String,
}

/// User and group are shown as ids.
#[cfg(unix)]
fn owners(entry: &Entry) -> Option<Owners> {
    use std::os::unix::fs::MetadataExt;
    let metadata = entry.metadata.as_ref();
    let text = |value: Option<u64>| value.map_or_else(|| "?".into(), |v| v.to_string());
    Some(Owners {
        links: text(metadata.map(|m| m.nlink())),
        user: text(metadata.map(|m| u64::from(m.uid()))),
        group: text(metadata.map(|m| u64::from(m.gid()))),
    })
}

/// Windows has no link count, user or group to show here.
#[cfg(not(unix))]
fn owners(_: &Entry) -> Option<Owners> {
    None
}

fn type_letter(kind: Kind) -> char {
    match kind {
        Kind::Directory => 'd',
        Kind::Link => 'l',
        Kind::Pipe => 'p',
        Kind::Socket => 's',
        Kind::Program | Kind::File => '-',
    }
}

#[cfg(unix)]
fn mode(entry: &Entry) -> String {
    use std::os::unix::fs::PermissionsExt;
    let Some(metadata) = &entry.metadata else {
        return "??????????".into();
    };
    let bits = metadata.permissions().mode();
    let mut mode = String::from(type_letter(entry.kind()));
    for shift in [6, 3, 0] {
        for (bit, letter) in [(4, 'r'), (2, 'w'), (1, 'x')] {
            mode.push(if (bits >> shift) & bit != 0 {
                letter
            } else {
                '-'
            });
        }
    }
    mode
}

/// Windows has one read-only attribute and decides what runs by extension.
#[cfg(not(unix))]
fn mode(entry: &Entry) -> String {
    let Some(metadata) = &entry.metadata else {
        return "??????????".into();
    };
    let kind = entry.kind();
    let write = if metadata.permissions().readonly() && !metadata.is_dir() {
        '-'
    } else {
        'w'
    };
    let run = if matches!(kind, Kind::Directory | Kind::Program) {
        'x'
    } else {
        '-'
    };
    let triple = format!("r{write}{run}");
    format!("{}{triple}{triple}{triple}", type_letter(kind))
}

fn commas(cells: &[Cell], width: usize, out: &mut dyn Write) -> io::Result<()> {
    let mut used = 0;
    for (index, cell) in cells.iter().enumerate() {
        let comma = usize::from(index + 1 < cells.len());
        if used > 0 {
            if width > 0 && used + 1 + cell.width + comma > width {
                writeln!(out)?;
                used = 0;
            } else {
                write!(out, " ")?;
                used += 1;
            }
        }
        write!(out, "{}{}", cell.text, if comma == 1 { "," } else { "" })?;
        used += cell.width + comma;
    }
    if !cells.is_empty() {
        writeln!(out)?;
    }
    Ok(())
}

const GAP: usize = 2;

/// The column widths if `cells` fit in `width` with this many rows.
fn fit(cells: &[Cell], rows: usize, width: usize, across: bool) -> Option<Vec<usize>> {
    let columns = cells.len().div_ceil(rows);
    // Every column is at least one character and a gap.
    if columns > 1 && columns * (GAP + 1) > width + GAP {
        return None;
    }
    let mut widths = vec![0; columns];
    let mut total = GAP * (columns - 1);
    for (index, cell) in cells.iter().enumerate() {
        let column = if across {
            index % columns
        } else {
            index / rows
        };
        if cell.width > widths[column] {
            total += cell.width - widths[column];
            widths[column] = cell.width;
            if total > width && columns > 1 {
                return None;
            }
        }
    }
    Some(widths)
}

fn grid(cells: &[Cell], width: usize, across: bool, out: &mut dyn Write) -> io::Result<()> {
    if cells.is_empty() {
        return Ok(());
    }
    let width = if width == 0 { usize::MAX / 2 } else { width };
    // No layout can have fewer rows than the total text needs.
    let text: usize = cells.iter().map(|cell| cell.width + GAP).sum();
    let least = (text / width.saturating_add(GAP)).max(1);
    let (rows, widths) = (least..cells.len())
        .find_map(|rows| fit(cells, rows, width, across).map(|widths| (rows, widths)))
        .unwrap_or_else(|| {
            let widest = cells.iter().map(|c| c.width).max().unwrap_or(0);
            (cells.len(), vec![widest])
        });
    let columns = widths.len();
    for row in 0..rows {
        let mut line = String::new();
        let mut pad = 0;
        for column in 0..columns {
            let index = if across {
                row * columns + column
            } else {
                column * rows + row
            };
            let Some(cell) = cells.get(index) else {
                continue;
            };
            line.extend(std::iter::repeat_n(' ', pad));
            line.push_str(&cell.text);
            pad = widths[column] - cell.width + GAP;
        }
        if !line.is_empty() {
            writeln!(out, "{line}")?;
        }
    }
    Ok(())
}
