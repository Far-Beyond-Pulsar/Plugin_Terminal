//! Professional terminal rendering with batched text runs
//! Based on Zed's terminal_element.rs implementation

use super::terminal_core::TerminalBounds;
use alacritty_terminal::{
    index::Point as AlacPoint,
    term::cell::{Cell, Flags},
    vte::ansi::{Color as AnsiColor, NamedColor},
};
use gpui::*;

/// A batched text run combining multiple adjacent cells with the same style
#[derive(Debug)]
pub struct BatchedTextRun {
    pub start_point: AlacPoint,
    pub text: String,
    pub cell_count: usize,
    pub style: TextRun,
    pub font_size: AbsoluteLength,
}

impl BatchedTextRun {
    fn new_from_char(
        start_point: AlacPoint,
        c: char,
        style: TextRun,
        font_size: AbsoluteLength,
    ) -> Self {
        let mut text = String::with_capacity(100);
        text.push(c);
        BatchedTextRun {
            start_point,
            text,
            cell_count: 1,
            style,
            font_size,
        }
    }

    fn can_append(&self, other_style: &TextRun) -> bool {
        self.style.font == other_style.font
            && self.style.color == other_style.color
            && self.style.background_color == other_style.background_color
            && self.style.underline == other_style.underline
            && self.style.strikethrough == other_style.strikethrough
    }

    fn append_char(&mut self, c: char) {
        self.text.push(c);
        self.cell_count += 1;
    }

    pub fn paint(
        &self,
        origin: Point<Pixels>,
        dimensions: &TerminalBounds,
        window: &mut Window,
        cx: &mut App,
    ) {
        let pos = Point::new(
            origin.x + self.start_point.column.0 as f32 * dimensions.cell_width,
            origin.y + self.start_point.line.0 as f32 * dimensions.line_height,
        );

        let shaped = window.text_system().shape_line(
            self.text.clone().into(),
            self.font_size.to_pixels(window.rem_size()),
            std::slice::from_ref(&self.style),
            Some(dimensions.cell_width), // Use cell width like Zed for monospace alignment
        );

        let _ = shaped.paint(pos, dimensions.line_height, window, cx);
    }
}

/// Background rectangle for terminal cells
#[derive(Clone, Debug, Default)]
pub struct LayoutRect {
    point: AlacPoint,
    num_of_cells: usize,
    color: Hsla,
}

impl LayoutRect {
    fn new(point: AlacPoint, num_of_cells: usize, color: Hsla) -> LayoutRect {
        LayoutRect {
            point,
            num_of_cells,
            color,
        }
    }

    pub fn paint(&self, origin: Point<Pixels>, dimensions: &TerminalBounds, window: &mut Window) {
        let position = point(
            (origin.x + self.point.column.0 as f32 * dimensions.cell_width).floor(),
            origin.y + self.point.line.0 as f32 * dimensions.line_height,
        );
        let size = point(
            (dimensions.cell_width * self.num_of_cells as f32).ceil(),
            dimensions.line_height,
        )
        .into();

        window.paint_quad(fill(Bounds::new(position, size), self.color));
    }
}

/// Convert ANSI color to GPUI Hsla
pub(crate) fn convert_color(color: &AnsiColor, theme: &ui::Theme) -> Hsla {
    match color {
        AnsiColor::Named(named) => named_color(*named, theme),
        AnsiColor::Spec(rgb) => {
            let r = rgb.r as f32 / 255.0;
            let g = rgb.g as f32 / 255.0;
            let b = rgb.b as f32 / 255.0;
            Rgba { r, g, b, a: 1.0 }.into()
        }
        AnsiColor::Indexed(idx) if *idx < 16 => palette(usize::from(*idx), theme),
        AnsiColor::Indexed(idx) => indexed_color(*idx),
    }
}

/// The 16 named colours for dark and for light backgrounds: black, red,
/// green, yellow, blue, magenta, cyan, white, then their bright forms.
const DARK: [u32; 16] = [
    0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4, 0x7f848e,
    0xff7b86, 0xb5e890, 0xffd88a, 0x7cc3ff, 0xde8ff5, 0x6cd9e6, 0xffffff,
];
const LIGHT: [u32; 16] = [
    0x000000, 0xc41a16, 0x1a7f37, 0x8a6100, 0x0550ae, 0x8250df, 0x0f7285, 0x57606a, 0x424a53,
    0xa40e26, 0x116329, 0x6f4e00, 0x0969da, 0x6639ba, 0x0a5e6e, 0x24292f,
];

fn palette(index: usize, theme: &ui::Theme) -> Hsla {
    let colors = if theme.mode.is_dark() { &DARK } else { &LIGHT };
    gpui::rgb(colors[index]).into()
}

fn named_color(color: NamedColor, theme: &ui::Theme) -> Hsla {
    let index = color as usize;
    match color {
        NamedColor::Background => theme.background,
        _ if index < 16 => palette(index, theme),
        _ => theme.foreground,
    }
}

/// The 256-colour palette above the named colours: a 6x6x6 colour cube, then
/// a grey ramp.
fn indexed_color(idx: u8) -> Hsla {
    let (r, g, b) = if idx >= 232 {
        let gray = 8 + (idx - 232) * 10;
        (gray, gray, gray)
    } else {
        let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
        let cube = idx.saturating_sub(16);
        (level(cube / 36), level(cube / 6 % 6), level(cube % 6))
    };
    gpui::rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).into()
}

/// Cell style conversion from Alacritty to GPUI
fn cell_style(
    cell: &Cell,
    fg: AnsiColor,
    bg: AnsiColor,
    theme: &ui::Theme,
    font: &Font,
) -> TextRun {
    let flags = cell.flags;
    let mut fg_color = convert_color(&fg, theme);
    let _bg_color = convert_color(&bg, theme);

    // Handle DIM flag
    if flags.contains(Flags::DIM) {
        fg_color.a *= 0.7;
    }

    let underline = (flags.contains(Flags::UNDERLINE) || flags.contains(Flags::DOUBLE_UNDERLINE))
        .then(|| UnderlineStyle {
            color: Some(fg_color),
            thickness: px(1.0),
            wavy: flags.contains(Flags::UNDERCURL),
        });

    let strikethrough = flags
        .contains(Flags::STRIKEOUT)
        .then(|| StrikethroughStyle {
            color: Some(fg_color),
            thickness: px(1.0),
        });

    let weight = if flags.contains(Flags::BOLD) {
        FontWeight::BOLD
    } else {
        font.weight
    };

    let style = if flags.contains(Flags::ITALIC) {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };

    TextRun {
        len: cell.c.len_utf8(),
        color: fg_color.into(),
        letter_spacing: None,
        background_color: None,
        font: Font {
            family: font.family.clone(),
            features: font.features.clone(),
            weight,
            style,
            fallbacks: font.fallbacks.clone(),
        },
        underline,
        strikethrough,
    }
}

/// Check if cell is blank
fn is_blank(cell: &Cell) -> bool {
    cell.c == ' ' && !cell.flags.contains(Flags::INVERSE)
}

/// Layout terminal grid into batched text runs and background rects (Zed approach)
pub fn layout_grid(
    grid_iter: impl Iterator<Item = crate::terminal_core::IndexedCell>,
    _display_offset: usize,
    text_style: &TextStyle,
    font: &Font,
    theme: &ui::Theme,
) -> (Vec<LayoutRect>, Vec<BatchedTextRun>) {
    use itertools::Itertools;

    let font_size = text_style.font_size;

    let mut batched_runs = Vec::new();
    let mut rects = Vec::new();
    let mut current_batch: Option<BatchedTextRun> = None;
    let mut current_rect: Option<LayoutRect> = None;

    // Group cells by line, then enumerate to get viewport line numbers
    // This matches Zed's approach: regardless of what line the cells claim to be on,
    // we render them sequentially starting from line 0 in the viewport.
    // This is crucial for proper scrolling: when display_offset > 0 (scrolled up),
    // Alacritty's display_iter returns cells from scrollback, but we need to render
    // them at viewport positions 0, 1, 2, ... not at their original line numbers.
    let linegroups = grid_iter.chunk_by(|cell| cell.point.line);

    for (viewport_line, (_, line)) in linegroups.into_iter().enumerate() {
        let viewport_line = viewport_line as i32;

        // Flush batches when starting a new line
        if let Some(batch) = current_batch.take() {
            batched_runs.push(batch);
        }
        if let Some(rect) = current_rect.take() {
            rects.push(rect);
        }

        for indexed_cell in line {
            let cell = &indexed_cell.cell;
            let mut fg = cell.fg;
            let mut bg = cell.bg;
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }

            // Handle background color
            if !matches!(bg, AnsiColor::Named(NamedColor::Background)) {
                let color = convert_color(&bg, theme);
                let col = indexed_cell.point.column.0;

                if let Some(ref mut rect) = current_rect {
                    if rect.color == color
                        && rect.point.line.0 == viewport_line
                        && (rect.point.column.0 + rect.num_of_cells) == col
                    {
                        rect.num_of_cells += 1;
                    } else {
                        rects.push(current_rect.take().unwrap());
                        current_rect = Some(LayoutRect::new(
                            AlacPoint::new(
                                alacritty_terminal::index::Line(viewport_line),
                                alacritty_terminal::index::Column(col),
                            ),
                            1,
                            color,
                        ));
                    }
                } else {
                    current_rect = Some(LayoutRect::new(
                        AlacPoint::new(
                            alacritty_terminal::index::Line(viewport_line),
                            alacritty_terminal::index::Column(col),
                        ),
                        1,
                        color,
                    ));
                }
            }

            // Skip wide character spacers
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }

            // Layout current cell text
            if !is_blank(cell) {
                let cell_style_run = cell_style(cell, fg, bg, theme, font);
                let cell_point = AlacPoint::new(
                    alacritty_terminal::index::Line(viewport_line),
                    indexed_cell.point.column,
                );

                // Try to batch with existing run
                if let Some(ref mut batch) = current_batch {
                    if batch.can_append(&cell_style_run)
                        && batch.start_point.line.0 == cell_point.line.0
                        && (batch.start_point.column.0 + batch.cell_count) == cell_point.column.0
                    {
                        batch.append_char(cell.c);
                    } else {
                        // Flush current batch and start new one
                        batched_runs.push(current_batch.take().unwrap());
                        current_batch = Some(BatchedTextRun::new_from_char(
                            cell_point,
                            cell.c,
                            cell_style_run,
                            font_size,
                        ));
                    }
                } else {
                    // Start new batch
                    current_batch = Some(BatchedTextRun::new_from_char(
                        cell_point,
                        cell.c,
                        cell_style_run,
                        font_size,
                    ));
                }
            }
        }
    }

    // Flush any remaining batches
    if let Some(batch) = current_batch {
        batched_runs.push(batch);
    }
    if let Some(rect) = current_rect {
        rects.push(rect);
    }

    (rects, batched_runs)
}
