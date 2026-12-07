//! Layout helpers for help and error text: aligned columns, wrapped
//! descriptions, backtick-marked words and did-you-mean suggestions. They
//! build [`Line`]s of [`Role`]d text, which [`crate::table::to_text`] prints with
//! the theme's colours for a reader and as plain, still aligned, text otherwise.

use crate::table::{seg, spaces, width, Line, Role, Seg};

/// `text` in lines of at most `limit` columns, broken between words.
pub fn wrap(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(10);
    let mut lines = Vec::new();
    for paragraph in text.trim().lines() {
        let mut current = String::new();
        for word in paragraph.split_whitespace() {
            if !current.is_empty() && width(&current) + 1 + width(word) > limit {
                lines.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
        lines.push(current);
    }
    lines
}

/// Text with the parts between backticks in `tick` (the backticks stay, so the
/// plain text is what was written).
pub fn inline(text: &str, base: Option<Role>, tick: Role) -> Vec<Seg> {
    let mut segs = Vec::new();
    for (index, piece) in text.split('`').enumerate() {
        let inside = index % 2 == 1;
        if inside {
            segs.push(seg(format!("`{piece}`"), Some(tick)));
        } else if !piece.is_empty() {
            segs.push(seg(piece, base));
        }
    }
    segs
}

/// A row of a two-column list: `left` padded to `left_width` after `indent`,
/// then `desc` wrapped to the rest of `columns`, continuation lines under it.
pub fn row(
    indent: usize,
    left: Vec<Seg>,
    left_width: usize,
    desc: &str,
    desc_role: Option<Role>,
    columns: usize,
) -> Vec<Line> {
    let used: usize = left.iter().map(|s| width(&s.text)).sum();
    let start = indent + left_width + 2;
    // A narrow terminal puts the description under the name instead.
    if columns.saturating_sub(start) < 24 && !desc.is_empty() {
        let mut first: Line = vec![spaces(indent)];
        first.extend(left);
        let mut out = vec![first];
        for text in wrap(desc, columns.saturating_sub(indent + 4)) {
            out.push(vec![spaces(indent + 4), seg(text, desc_role)]);
        }
        return out;
    }
    let lines = wrap(desc, columns.saturating_sub(start));
    let mut out = Vec::new();
    for (index, text) in lines.iter().enumerate() {
        let mut line: Line = vec![spaces(indent)];
        if index == 0 {
            line.extend(left.clone());
            line.push(spaces(left_width.saturating_sub(used) + 2));
        } else {
            line.push(spaces(left_width + 2));
        }
        if !text.is_empty() {
            line.push(seg(text.clone(), desc_role));
        }
        out.push(crate::table::trim_end(line));
    }
    if out.is_empty() {
        let mut line: Line = vec![spaces(indent)];
        line.extend(left);
        out.push(line);
    }
    out
}

/// Edit distance between two short words.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            current.push(
                (previous[j] + cost)
                    .min(previous[j + 1] + 1)
                    .min(current[j] + 1),
            );
        }
        previous = current;
    }
    previous[b.len()]
}

/// Whether the words differ by one pair of neighbouring letters.
fn swapped(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    a.len() == b.len()
        && a.iter().zip(&b).position(|(x, y)| x != y).is_some_and(|i| {
            i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..]
        })
}

/// The candidates `word` is probably a slip for: near by spelling, or one
/// begins with the other. Closest first, at most three.
pub fn closest(word: &str, candidates: &[String]) -> Vec<String> {
    let word = word.to_ascii_lowercase().replace('-', "_");
    if word.is_empty() {
        return Vec::new();
    }
    let allowed = (word.chars().count() / 3).max(1);
    let mut found: Vec<(usize, &String)> = candidates
        .iter()
        .filter_map(|candidate| {
            let key = candidate.to_ascii_lowercase().replace('-', "_");
            let mut d = distance(&word, &key);
            // Two neighbouring letters swapped is one slip, not two.
            if d == 2 && swapped(&word, &key) {
                d = 1;
            }
            let prefix = word.len() >= 2 && (key.starts_with(&word) || word.starts_with(&key));
            (d <= allowed || prefix).then_some((if prefix { d.min(allowed) } else { d }, candidate))
        })
        .collect();
    found.sort();
    found.into_iter().take(3).map(|(_, c)| c.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_between_words_and_keeps_paragraphs() {
        assert_eq!(wrap("aaa bbb ccc", 7), ["aaa bbb", "ccc"].map(String::from));
        assert_eq!(wrap("a\n\nb", 20), ["a", "", "b"].map(String::from));
        // A word longer than the line is kept whole.
        assert_eq!(wrap("abcdefghijklmnop q", 10)[0], "abcdefghijklmnop");
    }

    #[test]
    fn backtick_words_get_their_own_role() {
        let segs = inline("no `x` here", Some(Role::Err), Role::Emphasis);
        assert_eq!(
            segs.iter()
                .map(|s| (s.text.as_str(), s.role))
                .collect::<Vec<_>>(),
            [
                ("no ", Some(Role::Err)),
                ("`x`", Some(Role::Emphasis)),
                (" here", Some(Role::Err))
            ]
        );
    }

    #[test]
    fn suggestions_are_near_spellings_and_prefixes() {
        let names: Vec<String> = ["show", "profile", "tasks", "frame-times"]
            .map(String::from)
            .to_vec();
        assert_eq!(closest("shwo", &names), ["show"]);
        assert_eq!(closest("task", &names), ["tasks"]);
        assert_eq!(closest("frame_time", &names), ["frame-times"]);
        assert_eq!(closest("prof", &names), ["profile"]);
        assert!(closest("zzzzzz", &names).is_empty());
        assert!(closest("", &names).is_empty());
    }

    #[test]
    fn rows_align_and_continue_under_the_description() {
        let left = || vec![seg("--json", Some(Role::Option))];
        let lines = row(2, left(), 8, "aaa bbb ccc ddd eee fff ggg", None, 36);
        let text = crate::table::to_text(&lines, None);
        assert_eq!(
            text,
            "  --json    aaa bbb ccc ddd eee fff\n            ggg\n"
        );
        // Too narrow for two columns: the description goes under the name.
        let narrow = crate::table::to_text(&row(2, left(), 8, "aaa bbb", None, 20), None);
        assert_eq!(narrow, "  --json\n      aaa bbb\n");
    }
}
