//! The wake phrase in the spotter's own spelling. Its model splits words into
//! pieces (a SentencePiece BPE model, bpe.model); the spotter listens for a
//! phrase given as those pieces, and each has to be one it knows (tokens.txt).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use veloguard::wizard::phrase_ok;

/// Why this phrase can't be listened for; Err is only ever the phrase's fault.
pub enum Trouble { Phrase(String), Other(String) }

pub fn tokens(phrase: &str, kws: &Path) -> Result<Vec<String>, Trouble> {
    let phrase = phrase.trim();
    let quoted = veloguard::pyjson::repr(phrase);
    if !phrase_ok(phrase) { return Err(Trouble::Phrase(format!("wake phrase {quoted}: letters and spaces only"))); }
    let read = |f: &str| std::fs::read(kws.join(f)).map_err(|e| Trouble::Other(format!("{}: {e}", kws.join(f).display())));
    let bpe = Bpe::parse(&read("bpe.model")?).map_err(Trouble::Other)?;
    let list = read("tokens.txt")?;
    let known: HashSet<&str> = std::str::from_utf8(&list).unwrap_or("").lines().filter_map(|l| l.split_whitespace().next()).collect();
    let pieces = bpe.encode(&phrase.to_uppercase());
    let missing: Vec<&str> = pieces.iter().map(String::as_str).filter(|p| !known.contains(p)).collect();
    if !missing.is_empty() { return Err(Trouble::Phrase(format!("wake phrase {quoted}: the spotter can't spell {}", missing.join(" ")))); }
    Ok(pieces)
}

/// Of what the spotter's model heard when the phrase was said, the spellings to listen for too: as many words,
/// and for two or more the first one as spelled (else "hey, I care about…" or "he accurately…" wake it).
pub fn alike(spelling: &[String], heard: &[Vec<String>]) -> Vec<Vec<String>> {
    let words = |p: &[String]| p.iter().filter(|p| p.starts_with('▁')).count();
    let first = |p: &[String]| p.iter().enumerate().skip(1).find(|(_, p)| p.starts_with('▁')).map_or(p.len(), |(i, _)| i);
    let n = words(spelling);
    let mut found: Vec<(&Vec<String>, usize)> = vec![];
    for h in heard {
        if h == spelling || words(h) != n || (n > 1 && h[..first(h)] != spelling[..first(spelling)]) { continue; }
        match found.iter_mut().find(|f| f.0 == h) { Some(f) => f.1 += 1, None => found.push((h, 1)) }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.1)); // (stable: ties stay as first heard)
    found.into_iter().take(6).map(|f| f.0.clone()).collect()
}

/// The pieces and their scores.
struct Bpe(HashMap<String, f32>);

impl Bpe {
    /// A SentencePiece ModelProto: field 1, repeated, is a piece {1: text, 2: score}.
    fn parse(data: &[u8]) -> Result<Bpe, String> {
        let mut pieces = HashMap::new();
        for (n, v) in Fields(data) {
            let (1, Value::Bytes(p)) = (n, v) else { continue };
            let (mut text, mut score) = (None, 0.0);
            for f in Fields(p) {
                match f { (1, Value::Bytes(b)) => text = std::str::from_utf8(b).ok(), (2, Value::Fixed32(x)) => score = f32::from_bits(x), _ => {} }
            }
            if let Some(t) = text { pieces.insert(t.to_string(), score); }
        }
        if pieces.is_empty() { Err("bpe.model has no pieces".into()) } else { Ok(Bpe(pieces)) }
    }

    /// The words, each led by ▁, taken apart into letters and joined again pair
    /// by pair, the best-scored pair first (the leftmost of equals).
    fn encode(&self, text: &str) -> Vec<String> {
        let mut s: Vec<String> = text.split_whitespace().flat_map(|w| std::iter::once('▁').chain(w.chars())).map(String::from).collect();
        loop {
            let mut best: Option<(usize, f32)> = None;
            for i in 0..s.len().saturating_sub(1) {
                if let Some(&score) = self.0.get(&format!("{}{}", s[i], s[i + 1])) && best.is_none_or(|(_, b)| score > b) { best = Some((i, score)); }
            }
            let Some((i, _)) = best else { return s };
            let right = s.remove(i + 1);
            s[i].push_str(&right);
        }
    }
}

enum Value<'a> { Bytes(&'a [u8]), Fixed32(u32), Other }

/// A protobuf message's fields: (number, value). Ends at anything malformed.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            v |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 { return Some(v); }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Value<'a>);
    fn next(&mut self) -> Option<Self::Item> {
        let key = self.varint()?;
        let v = match key & 7 {
            0 => { self.varint()?; Value::Other }
            1 => { self.take(8)?; Value::Other }
            2 => { let n = self.varint()?; Value::Bytes(self.take(usize::try_from(n).ok()?)?) }
            5 => Value::Fixed32(u32::from_le_bytes(self.take(4)?.try_into().ok()?)),
            _ => return None,
        };
        Some((key >> 3, v))
    }
}

/// 'Hey Guard, check my firewall' → 'check my firewall' (also when only the
/// phrase's tail made it into the recording: 'guard, check …').
pub fn strip(text: &str, phrase: &str) -> String {
    let words: Vec<String> = phrase.to_lowercase().split_whitespace().map(regex::escape).collect();
    let Some((last, first)) = words.split_last() else { return text.trim().into() };
    let head: String = first.iter().map(|w| format!(r"(?:{w}\W+)?")).collect();
    regex::Regex::new(&format!(r"(?i)^\W*(?:{head}{last})\b\W*")).map_or(text.trim().into(), |r| r.replace(text.trim(), "").trim().to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A model of a few pieces, as the file has them.
    pub fn model(pieces: &[(&str, f32)]) -> Vec<u8> {
        pieces.iter().flat_map(|(t, s)| {
            let mut p = vec![0x0a, t.len() as u8];
            p.extend(t.as_bytes());
            p.push(0x15);
            p.extend(s.to_le_bytes());
            p.extend([0x18, 1]); // its type: read past
            [vec![0x0a, p.len() as u8], p].concat()
        }).collect()
    }

    #[test]
    fn the_best_pair_first() {
        let b = Bpe::parse(&model(&[("▁H", -3.0), ("EY", -1.0), ("HE", -2.0), ("▁HEY", -4.0), ("▁G", -1.0), ("UA", -2.0), ("RD", -2.0), ("UARD", -5.0)])).unwrap();
        assert_eq!(b.encode("HEY  GUARD"), ["▁HEY", "▁G", "UARD"]);
        assert_eq!(b.encode("HEQ"), ["▁", "HE", "Q"]);
        assert!(b.encode(" ").is_empty());
        assert!(Bpe::parse(b"\x12\x03abc").is_err() && Bpe::parse(&[0xff; 40]).is_err());
    }

    #[test]
    fn only_near_identical_hearings_are_listened_for() {
        let p = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let spelled = p("▁HE Y ▁A KI RA");
        let heard: Vec<_> = ["▁HE Y ▁A C UR A", "▁HE Y ▁KI RA", "▁HE Y ▁A KI RA", "▁HE Y ▁KI RA", "▁HE ▁A KI RA", "▁HE Y", "▁HE Y ▁A ▁KI RA", ""]
            .iter().map(|s| p(s)).collect();
        assert_eq!(alike(&spelled, &heard), [p("▁HE Y ▁KI RA"), p("▁HE Y ▁A C UR A")]);
        // one word has no first word to hold on to; six at most
        let many: Vec<_> = ["A", "B", "C", "D", "E", "F", "G"].iter().map(|x| p(&format!("▁{x}"))).collect();
        assert_eq!(alike(&p("▁X"), &many), many[..6]);
    }

    #[test]
    fn a_phrase_it_cant_spell_is_the_phrases_fault_and_nothing_else_is() {
        let d = veloguard::sys::TempDir::new("vg-kws-").unwrap();
        let why = |p: &str| match tokens(p, &d.0) { Ok(t) => t.join(" "), Err(Trouble::Phrase(e)) => format!("phrase: {e}"), Err(Trouble::Other(e)) => format!("other: {e}") };
        for bad in ["Hey, Akira!", "x", "", "9 lives", "хей", "'tis"] { assert!(why(bad).starts_with("phrase: "), "{bad}: {}", why(bad)); }
        assert!(why("hey akira").starts_with("other: "), "no model here");
        std::fs::write(d.join("bpe.model"), model(&[("▁HEY", -4.0), ("▁H", -1.0), ("EY", -1.0), ("KI", -1.0)])).unwrap();
        std::fs::write(d.join("tokens.txt"), "<blk> 0\n▁HEY 1\n▁ 2\nA 3\nKI 4\nR 5\n").unwrap();
        assert_eq!(why(" hey akira "), "▁HEY ▁ A KI R A");
        assert_eq!(why("hey bob"), "phrase: wake phrase 'hey bob': the spotter can't spell B O B");
    }

    #[test]
    fn the_wake_phrase_is_cut_from_the_question() {
        for (said, want) in [("Hey Guard, check my firewall.", "check my firewall."), ("guard, check my firewall", "check my firewall"),
                             ("Guardian angels", "Guardian angels"), ("Hey Guard.", ""), ("  hey   GUARD!! status ", "status"), ("what about the guard?", "what about the guard?")] {
            assert_eq!(strip(said, "hey guard"), want, "{said}");
        }
    }
}
