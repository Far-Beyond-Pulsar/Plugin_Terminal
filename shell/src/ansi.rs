//! Program output to styled lines. It keeps a cursor, so output that redraws
//! itself (progress bars, Cargo's status lines, spinners) comes out as a
//! terminal would show it: carriage returns, cursor movement, line and screen
//! erasing, and colours (SGR). Programs that take over the whole screen need
//! the character grid.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    /// The 256-colour palette; 0-15 are the theme's named colours.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// Byte length and style of each run; the lengths add up to `text.len()`.
    pub runs: Vec<(usize, Style)>,
    /// The length of `text` in characters.
    columns: usize,
}

impl Line {
    pub fn columns(&self) -> usize {
        self.columns
    }

    /// The rows this line takes when wrapped at `width` characters. Trailing
    /// spaces (which Cargo pads its lines with) never make a row of their own.
    pub fn wrapped_rows(&self, width: usize) -> usize {
        let padding = self.text.len() - self.text.trim_end_matches(' ').len();
        (self.columns - padding).div_ceil(width.max(1)).max(1)
    }

    /// Row `row` of this line wrapped at `width` characters.
    pub fn wrapped(&self, row: usize, width: usize) -> Line {
        let width = width.max(1);
        if row == 0 && self.columns <= width {
            return self.clone();
        }
        let cells = self.cells();
        let start = row.saturating_mul(width).min(cells.len());
        let end = start.saturating_add(width).min(cells.len());
        Line::from_cells(&cells[start..end])
    }

    fn append(&mut self, text: &str, columns: usize, style: Style) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        self.columns += columns;
        match self.runs.last_mut() {
            Some((length, last)) if *last == style => *length += text.len(),
            _ => self.runs.push((text.len(), style)),
        }
    }

    fn cells(&self) -> Vec<(char, Style)> {
        let mut cells = Vec::with_capacity(self.columns);
        let mut start = 0;
        for (length, style) in &self.runs {
            cells.extend(
                self.text[start..start + length]
                    .chars()
                    .map(|c| (c, *style)),
            );
            start += length;
        }
        cells
    }

    fn from_cells(cells: &[(char, Style)]) -> Self {
        let mut line = Self::default();
        let mut buffer = [0; 4];
        for (c, style) in cells {
            line.append(c.encode_utf8(&mut buffer), 1, *style);
        }
        line
    }

    /// Write `text` at `column`, over what is there.
    fn write_at(&mut self, column: usize, text: &str, columns: usize, style: Style) {
        // Almost all output is written at the end of its line.
        if column >= self.columns {
            let gap = column - self.columns;
            if gap > 0 {
                self.append(&" ".repeat(gap), gap, Style::default());
            }
            self.append(text, columns, style);
            return;
        }
        let mut cells = self.cells();
        for (offset, c) in text.chars().enumerate() {
            match cells.get_mut(column + offset) {
                Some(cell) => *cell = (c, style),
                None => cells.push((c, style)),
            }
        }
        *self = Self::from_cells(&cells);
    }

    fn truncate(&mut self, column: usize) {
        if column < self.columns {
            let mut cells = self.cells();
            cells.truncate(column);
            *self = Self::from_cells(&cells);
        }
    }

    /// Blank everything before and including `column`.
    fn blank_to(&mut self, column: usize) {
        let mut cells = self.cells();
        for cell in cells.iter_mut().take(column + 1) {
            *cell = (' ', Style::default());
        }
        *self = Self::from_cells(&cells);
    }
}

/// A buffer's lines as the rows shown when long ones wrap, so a list of equal
/// rows can find any of them at once.
#[derive(Debug, Default)]
pub struct Wrap {
    width: usize,
    revision: Option<u64>,
    /// For each line, the number of rows up to and including it.
    ends: Vec<usize>,
}

impl Wrap {
    /// Lay the buffer out again if it or the width changed.
    pub fn update(&mut self, buffer: &AnsiBuffer, width: usize) {
        if self.width == width && self.revision == Some(buffer.revision) {
            return;
        }
        self.width = width;
        self.revision = Some(buffer.revision);
        self.ends.clear();
        let mut rows = 0;
        self.ends.extend(buffer.lines.iter().map(|line| {
            rows += line.wrapped_rows(width);
            rows
        }));
    }

    pub fn rows(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    /// What row `row` shows.
    pub fn row(&self, buffer: &AnsiBuffer, row: usize) -> Option<Line> {
        let line = self.ends.partition_point(|end| *end <= row);
        let first = line.checked_sub(1).map_or(0, |before| self.ends[before]);
        Some(buffer.line(line)?.wrapped(row - first, self.width))
    }
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Text,
    Escape,
    Csi(String),
    Osc {
        escaped: bool,
    },
    /// One more byte to skip (`ESC ( B`).
    Skip,
}

/// Longer lines are split, so one line cannot stall drawing.
pub const MAX_LINE: usize = 4096;
/// How far up or down a program can move: the height of a tall screen.
const SCREEN_ROWS: usize = 200;

#[derive(Debug)]
pub struct AnsiBuffer {
    lines: VecDeque<Line>,
    /// The cursor's line. It may be past the last line; the line appears when
    /// something is written on it.
    row: usize,
    column: usize,
    saved: (usize, usize),
    style: Style,
    state: State,
    /// Bytes of a character split between two reads.
    partial: Vec<u8>,
    limit: usize,
    /// Changes with every write, so a layout knows when it is out of date.
    revision: u64,
    /// Lines discarded from the front because of the limit.
    pub dropped: usize,
    /// Set when a `clear` sequence arrives; the owner resets it.
    pub cleared: bool,
}

impl AnsiBuffer {
    /// Keeps at most `limit` lines.
    pub fn new(limit: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            row: 0,
            column: 0,
            saved: (0, 0),
            style: Style::default(),
            state: State::Text,
            partial: Vec::new(),
            limit: limit.max(1),
            revision: 0,
            dropped: 0,
            cleared: false,
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn line(&self, index: usize) -> Option<&Line> {
        self.lines.get(index)
    }

    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Make the cursor's line exist, discarding the oldest past the limit.
    fn materialize(&mut self) {
        while self.lines.len() <= self.row {
            self.lines.push_back(Line::default());
        }
        while self.lines.len() > self.limit {
            self.lines.pop_front();
            self.dropped += 1;
            self.row -= 1;
            self.saved.0 = self.saved.0.saturating_sub(1);
        }
    }

    fn new_line(&mut self) {
        self.materialize();
        self.row += 1;
        self.column = 0;
    }

    fn print(&mut self, mut text: &str) {
        while !text.is_empty() {
            if self.column >= MAX_LINE {
                self.new_line();
            }
            let room = MAX_LINE - self.column;
            let (end, columns) = match text.char_indices().nth(room) {
                Some((end, _)) => (end, room),
                None => (text.len(), text.chars().count()),
            };
            self.materialize();
            let line = &mut self.lines[self.row];
            line.write_at(self.column, &text[..end], columns, self.style);
            self.column += columns;
            text = &text[end..];
        }
    }

    /// Print the characters in `bytes`, keeping an incomplete one for later.
    fn print_bytes(&mut self, bytes: &[u8]) {
        let mut joined = std::mem::take(&mut self.partial);
        let mut bytes = if joined.is_empty() {
            bytes
        } else {
            joined.extend_from_slice(bytes);
            &joined[..]
        };
        loop {
            let error = match std::str::from_utf8(bytes) {
                Ok(text) => return self.print(text),
                Err(error) => error,
            };
            let (valid, rest) = bytes.split_at(error.valid_up_to());
            self.print(std::str::from_utf8(valid).unwrap_or_default());
            let Some(bad) = error.error_len() else {
                self.partial = rest.to_vec();
                return;
            };
            self.print("\u{fffd}");
            bytes = &rest[bad..];
        }
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.revision += 1;
        let mut index = 0;
        while index < bytes.len() {
            if matches!(self.state, State::Text) {
                // Plain runs are written whole.
                let run = bytes[index..]
                    .iter()
                    .position(|b| *b < 0x20 || *b == 0x7f)
                    .unwrap_or(bytes.len() - index);
                if run > 0 {
                    self.print_bytes(&bytes[index..index + run]);
                    index += run;
                    continue;
                }
            }
            self.step(bytes[index]);
            index += 1;
        }
    }

    /// One control byte, or one byte of an escape sequence.
    fn step(&mut self, byte: u8) {
        match &mut self.state {
            State::Text => self.control_byte(byte),
            State::Escape => {
                self.state = State::Text;
                match byte {
                    b'[' => self.state = State::Csi(String::new()),
                    b']' => self.state = State::Osc { escaped: false },
                    b'(' | b')' => self.state = State::Skip,
                    b'7' => self.saved = (self.row, self.column),
                    b'8' => (self.row, self.column) = self.saved,
                    // Reverse index: up one line.
                    b'M' => self.up(1),
                    _ => {}
                }
            }
            State::Csi(parameters) => {
                if (0x40..=0x7e).contains(&byte) {
                    let parameters = std::mem::take(parameters);
                    self.state = State::Text;
                    self.sequence(&parameters, byte);
                } else if parameters.len() < 64 {
                    parameters.push(byte as char);
                }
            }
            State::Osc { escaped } => {
                if byte == 0x07 || (*escaped && byte == b'\\') {
                    self.state = State::Text;
                } else {
                    *escaped = byte == 0x1b;
                }
            }
            State::Skip => self.state = State::Text,
        }
    }

    fn control_byte(&mut self, byte: u8) {
        match byte {
            b'\n' => self.new_line(),
            b'\r' => self.column = 0,
            b'\t' => {
                let spaces = 8 - self.column % 8;
                self.print(&"        "[..spaces]);
            }
            0x08 => self.column = self.column.saturating_sub(1),
            0x1b => self.state = State::Escape,
            _ => {}
        }
    }

    /// The first line a program can still reach.
    fn top(&self) -> usize {
        self.lines.len().saturating_sub(SCREEN_ROWS)
    }

    fn up(&mut self, rows: usize) {
        self.row = self.row.saturating_sub(rows).max(self.top().min(self.row));
    }

    fn sequence(&mut self, parameters: &str, command: u8) {
        // Private sequences (`ESC[?25l`) change nothing that is kept here.
        if parameters.starts_with(['?', '>', '=']) {
            return;
        }
        let mut numbers = parameters
            .split(';')
            .map(|n| n.parse::<usize>().unwrap_or(0));
        let first = numbers.next().unwrap_or(0);
        let second = numbers.next().unwrap_or(0);
        let count = first.clamp(1, SCREEN_ROWS);
        match command {
            b'm' => self.select_style(parameters),
            b'A' => self.up(count),
            b'B' => self.row += count,
            b'C' => self.column = (self.column + first.max(1)).min(MAX_LINE),
            b'D' => self.column = self.column.saturating_sub(first.max(1)),
            b'E' => {
                self.row += count;
                self.column = 0;
            }
            b'F' => {
                self.up(count);
                self.column = 0;
            }
            b'G' | b'`' => self.column = (first.max(1) - 1).min(MAX_LINE),
            b'H' | b'f' => {
                self.row = self.top() + count - 1;
                self.column = (second.max(1) - 1).min(MAX_LINE);
            }
            b'd' => self.row = self.top() + count - 1,
            b's' => self.saved = (self.row, self.column),
            b'u' => (self.row, self.column) = self.saved,
            b'K' => self.erase_line(first),
            b'J' => self.erase_screen(first),
            b'P' => self.edit_line(|cells, column| {
                let end = (column + count).min(cells.len());
                cells.drain(column.min(end)..end);
            }),
            b'X' => self.edit_line(|cells, column| {
                for cell in cells.iter_mut().skip(column).take(count) {
                    *cell = (' ', Style::default());
                }
            }),
            b'@' => self.edit_line(|cells, column| {
                for _ in 0..count {
                    cells.insert(column.min(cells.len()), (' ', Style::default()));
                }
            }),
            _ => {}
        }
    }

    fn edit_line(&mut self, edit: impl FnOnce(&mut Vec<(char, Style)>, usize)) {
        if let Some(line) = self.lines.get_mut(self.row) {
            let mut cells = line.cells();
            edit(&mut cells, self.column);
            *line = Line::from_cells(&cells);
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let column = self.column;
        if let Some(line) = self.lines.get_mut(self.row) {
            match mode {
                0 => line.truncate(column),
                1 => line.blank_to(column),
                _ => *line = Line::default(),
            }
        }
    }

    fn erase_screen(&mut self, mode: usize) {
        match mode {
            // From the cursor down.
            0 => {
                self.erase_line(0);
                self.lines.truncate(self.row + 1);
                // An emptied last line is not output.
                if self.column == 0 && self.lines.len() == self.row + 1 {
                    self.lines.truncate(self.row);
                }
            }
            // Clear the history: the owner drops its earlier output too.
            3 => {
                self.lines.clear();
                (self.row, self.column) = (0, 0);
                self.cleared = true;
            }
            2 => {
                for line in self
                    .lines
                    .iter_mut()
                    .skip(self.row.saturating_sub(SCREEN_ROWS))
                {
                    *line = Line::default();
                }
            }
            _ => {}
        }
    }

    fn select_style(&mut self, parameters: &str) {
        let mut codes = parameters
            .split([';', ':'])
            .map(|code| code.parse::<u16>().unwrap_or(0));
        while let Some(code) = codes.next() {
            let style = &mut self.style;
            match code {
                0 => *style = Style::default(),
                1 => style.bold = true,
                22 => style.bold = false,
                4 => style.underline = true,
                24 => style.underline = false,
                30..=37 => style.fg = Color::Indexed(code as u8 - 30),
                90..=97 => style.fg = Color::Indexed(code as u8 - 90 + 8),
                40..=47 => style.bg = Color::Indexed(code as u8 - 40),
                100..=107 => style.bg = Color::Indexed(code as u8 - 100 + 8),
                39 => style.fg = Color::Default,
                49 => style.bg = Color::Default,
                38 | 48 => {
                    let mut next = || codes.next().unwrap_or(0).min(255) as u8;
                    let color = match next() {
                        5 => Color::Indexed(next()),
                        2 => Color::Rgb(next(), next(), next()),
                        _ => continue,
                    };
                    if code == 38 {
                        style.fg = color;
                    } else {
                        style.bg = color;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(chunks: &[&str]) -> String {
        let mut buffer = AnsiBuffer::new(1000);
        for chunk in chunks {
            buffer.write(chunk.as_bytes());
        }
        buffer.text()
    }

    #[test]
    fn colors_and_split_reads() {
        let mut buffer = AnsiBuffer::new(100);
        buffer.write(b"\x1b[1;3");
        buffer.write(b"1mred\x1b[0m ok\r\n\xe2\x9c");
        buffer.write(b"\x93\x1b]0;title\x07\ta");
        assert_eq!(buffer.text(), "red ok\n\u{2713}       a");
        let first = buffer.line(0).unwrap();
        assert_eq!(first.runs[0].0, 3);
        assert_eq!(first.runs[0].1.fg, Color::Indexed(1));
        assert!(first.runs[0].1.bold);
        assert_eq!(
            first.runs.iter().map(|r| r.0).sum::<usize>(),
            first.text.len()
        );
    }

    #[test]
    fn highlighted_json_shows_in_colour_and_copies_as_plain_text() {
        use crate::format::{colorize, Span};
        let pretty = "{\n  \"fps\": 60\n}\n";
        let start = pretty.find("60").unwrap();
        let colored = colorize(pretty, &[Span::new(start..start + 2, (1, 2, 3))]);
        let mut buffer = AnsiBuffer::new(100);
        buffer.write(colored.replace('\n', "\r\n").as_bytes());
        // What the copy button takes: no escape codes, the same text.
        assert_eq!(buffer.text().trim_end(), pretty.trim_end());
        let line = buffer.line(1).unwrap();
        assert!(line.runs.iter().any(|(_, s)| s.fg == Color::Rgb(1, 2, 3)));
    }

    #[test]
    fn carriage_return_overwrites_and_keeps_the_rest() {
        assert_eq!(shown(&["10%\r50%\r99%"]), "99%");
        assert_eq!(shown(&["abcdef\rXY"]), "XYcdef");
        assert_eq!(shown(&["abcdef\rXY\x1b[K"]), "XY");
        assert_eq!(shown(&["done\r"]), "done");
        assert_eq!(shown(&["ab\x08c"]), "ac");
        assert_eq!(shown(&["é✓é\r\x1b[1Cx"]), "éxé");
    }

    #[test]
    fn cargo_progress_is_replaced_by_the_next_message() {
        let output = shown(&[
            "   Compiling a v1\n",
            "    Building [=>    ] 1/3: a\r",
            "\x1b[K   Compiling b v1\n    Building [==>   ] 2/3: b\r",
            "    Building [====> ] 3/3: c\r",
            "\x1b[K    Finished\n",
        ]);
        assert_eq!(output, "   Compiling a v1\n   Compiling b v1\n    Finished");
    }

    #[test]
    fn multi_line_status_redraws_in_place() {
        // As test runners and package managers draw: up, erase, redraw.
        let output = shown(&[
            "start\none 0%\ntwo 0%\n",
            "\x1b[2A\x1b[2Kone 50%\n\x1b[2Ktwo 20%\n",
            "\x1b[2A\x1b[0Jall done\n",
        ]);
        assert_eq!(output, "start\nall done");
        assert_eq!(shown(&["a\nb\n\x1b[1Fc\x1b[5Gd"]), "a\nc   d");
        assert_eq!(shown(&["abc\x1b7\nxyz\x1b8!"]), "abc!\nxyz");
        assert_eq!(shown(&["\x1b[?25lspin\x1b[?25h"]), "spin");
    }

    #[test]
    fn long_lines_wrap_without_losing_text() {
        let mut buffer = AnsiBuffer::new(100);
        buffer.write(b"\x1b[31mabcdefgh\x1b[0mij\n\nshort      \nend");
        let mut wrap = Wrap::default();
        wrap.update(&buffer, 4);
        let rows: Vec<String> = (0..wrap.rows())
            .map(|row| wrap.row(&buffer, row).unwrap().text)
            .collect();
        assert_eq!(rows, ["abcd", "efgh", "ij", "", "shor", "t   ", "end"]);
        // Colours carry onto the wrapped rows.
        let second = wrap.row(&buffer, 1).unwrap();
        assert_eq!(second.runs, [(4, buffer.line(0).unwrap().runs[0].1)]);
        assert!(wrap.row(&buffer, 7).is_none());
        // A new width, or new output, lays out again.
        wrap.update(&buffer, 80);
        assert_eq!(wrap.rows(), 4);
        buffer.write(b"\nmore");
        wrap.update(&buffer, 80);
        assert_eq!(wrap.rows(), 5);
    }

    #[test]
    fn limits_and_long_lines() {
        let mut buffer = AnsiBuffer::new(2);
        buffer.write(b"a\nb\nc\n");
        assert_eq!((buffer.text().as_str(), buffer.dropped), ("b\nc", 1));
        let mut buffer = AnsiBuffer::new(100);
        buffer.write("é".repeat(MAX_LINE + 1).as_bytes());
        assert_eq!(buffer.len(), 2);
        buffer.write(b"\x1b[3J");
        assert!(buffer.cleared && buffer.is_empty());
    }
}
