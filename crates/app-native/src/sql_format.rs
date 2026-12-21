//! Lightweight pure-Rust SQL formatter for the SQL Workbench toolbar.

const MAJOR_CLAUSES: &[&str] = &[
    "SELECT", "FROM", "WHERE", "LEFT JOIN", "RIGHT JOIN", "INNER JOIN", "FULL JOIN",
    "CROSS JOIN", "JOIN", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OFFSET",
    "UNION ALL", "UNION", "VALUES", "SET",
];

pub fn format_sql(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = normalized;
    for clause in MAJOR_CLAUSES {
        let needle = format!(" {clause} ");
        let replacement = format!("\n{clause} ");
        // Case-insensitive replacement preserving clean uppercase clause keywords
        let mut res = String::with_capacity(out.len() + 16);
        let lower = out.to_ascii_uppercase();
        let mut cursor = 0usize;
        while let Some(pos) = lower[cursor..].find(&needle) {
            let abs = cursor + pos;
            res.push_str(&out[cursor..abs]);
            res.push_str(&replacement);
            cursor = abs + needle.len();
        }
        res.push_str(&out[cursor..]);
        out = res;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_select_into_multi_line_clauses() {
        let formatted = format_sql("select id, name from roads where id > 10 order by id limit 50");
        assert!(formatted.contains("\nFROM "));
        assert!(formatted.contains("\nWHERE "));
        assert!(formatted.contains("\nORDER BY "));
        assert!(formatted.contains("\nLIMIT "));
    }
}
