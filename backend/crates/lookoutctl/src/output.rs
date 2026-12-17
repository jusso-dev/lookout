//! Table and JSON output helpers for `lookoutctl` (#126).

use serde::Serialize;

/// Render an aligned plain-text ASCII table with uppercase headers.
pub fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < widths.len() {
                widths[i] = widths[i].max(cell.chars().count());
            }
        }
    }

    let mut out = String::new();
    write_row(&mut out, headers.iter().copied(), &widths);
    for row in rows {
        write_row(&mut out, row.iter().map(String::as_str), &widths);
    }
    out
}

fn write_row<'a>(out: &mut String, cells: impl Iterator<Item = &'a str>, widths: &[usize]) {
    let items: Vec<&str> = cells.collect();
    for (i, cell) in items.iter().enumerate() {
        if i > 0 {
            out.push_str("  ");
        }
        out.push_str(cell);
        if i + 1 < items.len()
            && let Some(&w) = widths.get(i)
        {
            let pad = w.saturating_sub(cell.chars().count());
            for _ in 0..pad {
                out.push(' ');
            }
        }
    }
    out.push('\n');
}

/// Truncate a string with an ellipsis if it exceeds `max_chars`.
pub fn truncate(s: &str, max_chars: usize) -> String {
    if max_chars <= 1 {
        return s.chars().take(max_chars).collect();
    }
    let count = s.chars().count();
    if count <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    }
}

pub fn render_json<T: Serialize>(value: &T) -> Result<String, String> {
    let mut s = serde_json::to_string_pretty(value)
        .map_err(|e| format!("failed to serialise JSON output: {e}"))?;
    s.push('\n');
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_columns_cleanly() {
        let table = render_table(
            &["ID", "NAME", "ENABLED"],
            &[
                vec!["1".into(), "Homepage".into(), "true".into()],
                vec!["222".into(), "API".into(), "false".into()],
            ],
        );
        assert_eq!(
            table,
            "ID   NAME      ENABLED\n1    Homepage  true\n222  API       false\n"
        );
    }

    #[test]
    fn truncates_long_strings() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 5), "hell…");
    }
}
