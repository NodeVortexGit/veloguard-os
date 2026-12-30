//! Files by pattern, as a shell with globstar names them: `*`, `?`, `[…]`
//! within a name, `**` for any depth of folders (none included). Names that
//! start with a dot are matched only by a pattern that starts with one.
use std::path::{Path, PathBuf};

/// Does one name match one pattern component?
pub fn matches(pat: &str, name: &str) -> bool {
    if name.starts_with('.') && !pat.starts_with('.') {
        return false;
    }
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&p[1..], &n[i..])),
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some('[') => {
                let not = matches!(p.get(1), Some('!' | '^'));
                let from = if not { 2 } else { 1 };
                let Some(end) = (from + 1..p.len()).find(|i| p[*i] == ']') else {
                    return n.first() == Some(&'[') && go(&p[1..], &n[1..]);
                };
                let Some(c) = n.first() else { return false };
                let (set, mut i, mut hit) = (&p[from..end], 0, false);
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        hit |= set[i] <= *c && *c <= set[i + 2];
                        i += 3;
                    } else {
                        hit |= set[i] == *c;
                        i += 1;
                    }
                }
                hit != not && go(&p[end + 1..], &n[1..])
            }
            Some(c) => n.first() == Some(c) && go(&p[1..], &n[1..]),
        }
    }
    go(&pat.chars().collect::<Vec<_>>(), &name.chars().collect::<Vec<_>>())
}

/// The regular files an absolute pattern names, in no particular order.
pub fn files(pattern: &Path) -> Vec<PathBuf> {
    let text = pattern.to_string_lossy();
    let parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty()).collect();
    let mut out = Vec::new();
    walk(Path::new("/"), &parts, 0, &mut out);
    out
}

fn walk(dir: &Path, parts: &[&str], depth: usize, out: &mut Vec<PathBuf>) {
    let Some((first, rest)) = parts.split_first() else { return };
    if depth > 40 {
        return; // links that lead back up
    }
    if *first == "**" {
        walk(dir, rest, depth, out);
        for (name, path) in entries(dir) {
            if !name.starts_with('.') && path.is_dir() {
                walk(&path, parts, depth + 1, out);
            }
        }
        return;
    }
    if !first.contains(['*', '?', '[']) {
        let p = dir.join(first);
        if rest.is_empty() {
            if p.is_file() { out.push(p) }
        } else if p.is_dir() {
            walk(&p, rest, depth + 1, out);
        }
        return;
    }
    for (name, path) in entries(dir) {
        if !matches(first, &name) {
            continue;
        }
        if rest.is_empty() {
            if path.is_file() { out.push(path) }
        } else if path.is_dir() {
            walk(&path, rest, depth + 1, out);
        }
    }
}

fn entries(dir: &Path) -> Vec<(String, PathBuf)> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(matches("*.json*", "a.jsonl") && matches("*.jsonl", "a.jsonl") && !matches("*.jsonl", "a.json"));
        assert!(matches("usage*.jsonl", "usage-2026.jsonl") && matches("a?c", "abc") && matches("[a-c]x", "bx") && matches("[!a-c]x", "dx"));
        assert!(!matches("*", ".hidden") && matches(".*", ".hidden"));
    }

    #[test]
    fn any_depth_but_not_hidden_folders() {
        let d = std::env::temp_dir().join(format!("vg-glob-{}", std::process::id()));
        for f in ["s/top.jsonl", "s/a/b/deep.jsonl", "s/.git/no.jsonl", "s/a/no.txt"] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let mut got: Vec<String> = files(&d.join("s/**/*.jsonl")).iter().map(|p| p.strip_prefix(&d).unwrap().display().to_string()).collect();
        got.sort();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got, ["s/a/b/deep.jsonl", "s/top.jsonl"]);
    }
}
