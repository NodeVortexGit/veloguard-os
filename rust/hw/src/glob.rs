//! fnmatch(3)-style matching, the dialect of kmod's modules.alias and of the
//! wildcards drivers put in their firmware names ("brcm/brcmfmac*-sdio.*.bin"):
//! `*` any run, `?` one character, `[...]` a set (ranges, `!`/`^` negation).
//! No escapes and no special treatment of `/` — neither file uses them.

/// Does `text` match `pat`?
pub fn matches(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    // Iterative matcher with backtracking to the last `*` (linear in practice).
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark): (Option<usize>, usize) = (None, 0);
    while ti < t.len() {
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    star = Some(pi);
                    mark = ti;
                    pi += 1;
                    continue;
                }
                '?' => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                '[' => {
                    if let Some((ok, next)) = set(&p, pi, t[ti]) {
                        if ok {
                            pi = next;
                            ti += 1;
                            continue;
                        }
                    } else if t[ti] == '[' {
                        // an unclosed '[' is a literal
                        pi += 1;
                        ti += 1;
                        continue;
                    }
                }
                c if c == t[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some(s) => {
                pi = s + 1;
                mark += 1;
                ti = mark;
            }
            None => return false,
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// `[...]` at `p[i]` against `c`: (matched, index after the set), or None when
/// the set never closes.
fn set(p: &[char], i: usize, c: char) -> Option<(bool, usize)> {
    let mut j = i + 1;
    let negate = j < p.len() && (p[j] == '!' || p[j] == '^');
    if negate {
        j += 1;
    }
    let mut hit = false;
    let mut first = true;
    while j < p.len() && (first || p[j] != ']') {
        first = false;
        if j + 2 < p.len() && p[j + 1] == '-' && p[j + 2] != ']' {
            if p[j] <= c && c <= p[j + 2] {
                hit = true;
            }
            j += 3;
        } else {
            if p[j] == c {
                hit = true;
            }
            j += 1;
        }
    }
    if j >= p.len() {
        return None;
    }
    Some((hit != negate, j + 1))
}

/// The literal start of a pattern (up to its first wildcard): a cheap
/// prefilter before the real match.
pub fn literal_prefix(pat: &str) -> &str {
    let end = pat.find(['*', '?', '[']).unwrap_or(pat.len());
    &pat[..end]
}

pub fn has_wildcard(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kmod_aliases() {
        let a = "pci:v00008086d00002723sv*sd*bc*sc*i*";
        assert!(matches(a, "pci:v00008086d00002723sv00008086sd00000084bc02sc80i00"));
        assert!(!matches(a, "pci:v00008086d00002724sv00008086sd00000084bc02sc80i00"));
        assert!(matches("usb:v0BDAp*d*dc*dsc*dp*icE0isc01ip01in*", "usb:v0BDAp8771d0200dcE0dsc01dp01icE0isc01ip01in00"));
        assert!(matches("acpi*:PNP0C0A:*", "acpi:PNP0C0A:"));
        assert!(matches("of:N*T*Cbrcm,bcm2711-pcie", "of:NpcieT(null)Cbrcm,bcm2711-pcie"));
    }

    #[test]
    fn sets_and_question_marks() {
        assert!(matches("rtl_nic/rtl81[0-9][0-9]*.fw", "rtl_nic/rtl8168h-2.fw"));
        assert!(!matches("x[!a-c]y", "xby"));
        assert!(matches("x[!a-c]y", "xdy"));
        assert!(matches("a?c", "abc"));
        assert!(!matches("a?c", "ac"));
        assert!(matches("[", "["));
    }

    #[test]
    fn firmware_wildcards() {
        assert!(matches("brcm/brcmfmac*-sdio.*.bin", "brcm/brcmfmac43455-sdio.raspberrypi,4-model-b.bin"));
        assert!(matches("ath11k/WCN6855/hw2.1/*", "ath11k/WCN6855/hw2.1/amss.bin"));
        assert!(!matches("ath11k/WCN6855/hw2.1/*", "ath11k/WCN6855/hw2.0/amss.bin"));
        assert_eq!(literal_prefix("brcm/brcmfmac*-sdio.*.bin"), "brcm/brcmfmac");
        assert!(has_wildcard("a*") && !has_wildcard("a/b.bin"));
    }

    #[test]
    fn star_backtracking() {
        assert!(matches("*a*b*c*", "xxaxxbxxcxx"));
        assert!(!matches("*a*b*c*", "xxaxxcxxbxx"));
        assert!(matches("**", ""));
        assert!(matches("*", ""));
        assert!(!matches("?", ""));
    }
}
