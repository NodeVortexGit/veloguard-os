//! Shell words, exactly as Python's shlex splits and quotes them — the guard's
//! sandbox targets, editors and audit lines were written by it.

/// shlex.split(s): POSIX quoting, no comments. Err says what's unfinished.
pub fn split(s: &str) -> Result<Vec<String>, &'static str> {
    #[derive(Clone, Copy, PartialEq)]
    enum St { Space, Word, Quote(char), Esc(Option<char>) }
    let mut out = Vec::new();
    let mut tok = String::new();
    let mut quoted = false; // '' is a word too
    let mut st = St::Space;
    for c in s.chars() {
        st = match st {
            St::Space | St::Word if matches!(c, ' ' | '\t' | '\r' | '\n') => {
                if st == St::Word && (!tok.is_empty() || quoted) {
                    out.push(std::mem::take(&mut tok));
                    quoted = false;
                }
                St::Space
            }
            St::Space | St::Word if c == '\\' => St::Esc(None),
            St::Space | St::Word if c == '\'' || c == '"' => { quoted = true; St::Quote(c) }
            St::Space | St::Word => { tok.push(c); St::Word }
            St::Quote(q) if c == q => St::Word,
            St::Quote('"') if c == '\\' => St::Esc(Some('"')),
            St::Quote(q) => { tok.push(c); St::Quote(q) }
            St::Esc(None) => { tok.push(c); St::Word }
            // inside "…" a backslash escapes only itself and the quote
            St::Esc(Some(q)) => {
                if c != '\\' && c != q { tok.push('\\'); }
                tok.push(c);
                St::Quote(q)
            }
        };
    }
    match st {
        St::Quote(_) => Err("No closing quotation"),
        St::Esc(_) => Err("No escaped character"),
        _ => {
            if !tok.is_empty() || quoted { out.push(tok); }
            Ok(out)
        }
    }
}

/// shlex.quote(s): as it is when every character is safe, else in '…'.
pub fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub fn join<S: AsRef<str>>(argv: &[S]) -> String {
    argv.iter().map(|a| quote(a.as_ref())).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_python() {
        // python3 -c 'import shlex; print(shlex.split(…))' for each
        for (s, want) in [
            ("a b  c", vec!["a", "b", "c"]),
            ("a 'b c' \"d e\"", vec!["a", "b c", "d e"]),
            ("a\\ b c", vec!["a b", "c"]),
            ("x'y'z \"\" ''", vec!["xyz", "", ""]),
            ("\"a\\\"b\\\\c\\d\"", vec!["a\"b\\c\\d"]),
            ("'a\\b'", vec!["a\\b"]),
            ("  ", vec![]),
            ("a\nb\tc # d", vec!["a", "b", "c", "#", "d"]),
        ] {
            assert_eq!(split(s).unwrap(), want, "{s:?}");
        }
        assert_eq!(split("'x"), Err("No closing quotation"));
        assert_eq!(split("\"x"), Err("No closing quotation"));
        assert_eq!(split("x\\"), Err("No escaped character"));
        assert_eq!(split("\"x\\"), Err("No escaped character"));
    }

    #[test]
    fn quotes_like_python() {
        assert_eq!(quote(""), "''");
        assert_eq!(quote("/usr/bin/x-1.2"), "/usr/bin/x-1.2");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), "'it'\"'\"'s'");
        assert_eq!(quote("Бг"), "'Бг'");
        assert_eq!(split(&join(&["a b", "it's", ""])).unwrap(), ["a b", "it's", ""]);
    }
}
