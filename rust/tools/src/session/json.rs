//! JSON as jq rewrote the agents' settings: the keys in their order, numbers as
//! they were written, two spaces of indent. (serde_json sorts the keys.)

#[derive(Debug, Clone, PartialEq)]
pub enum Json { Null, Bool(bool), Num(String), Str(String), Arr(Vec<Json>), Obj(Vec<(String, Json)>) }

impl Json {
    pub fn text(s: &str) -> Json { Json::Str(s.into()) }

    pub fn obj<const N: usize>(entries: [(&str, Json); N]) -> Json { Json::Obj(entries.map(|(k, v)| (k.into(), v)).into()) }

    /// `.key` for changing: there as null when it wasn't; None when this holds no keys (jq's error).
    pub fn entry(&mut self, key: &str) -> Option<&mut Json> {
        if *self == Json::Null { *self = Json::Obj(Vec::new()); }
        let Json::Obj(all) = self else { return None };
        let at = all.iter().position(|(k, _)| k == key).unwrap_or_else(|| { all.push((key.into(), Json::Null)); all.len() - 1 });
        Some(&mut all[at].1)
    }

    /// jq's `tostring`: a string as it is, anything else on one line.
    pub fn tostring(&self) -> String {
        if let Json::Str(s) = self { return s.clone(); }
        let mut out = String::new();
        self.write(&mut out, None);
        out
    }

    /// As jq prints it (no newline at the end).
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(0));
        out
    }

    fn write(&self, out: &mut String, depth: Option<usize>) {
        let line = |out: &mut String, depth: Option<usize>| {
            if let Some(d) = depth {
                out.push('\n');
                out.extend(std::iter::repeat_n(' ', 2 * d));
            }
        };
        let inner = depth.map(|d| d + 1);
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => out.push_str(n),
            Json::Str(s) => quoted(out, s),
            Json::Arr(a) if a.is_empty() => out.push_str("[]"),
            Json::Obj(o) if o.is_empty() => out.push_str("{}"),
            Json::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    line(out, inner);
                    v.write(out, inner);
                }
                line(out, depth);
                out.push(']');
            }
            Json::Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    line(out, inner);
                    quoted(out, k);
                    out.push_str(if depth.is_some() { ": " } else { ":" });
                    v.write(out, inner);
                }
                line(out, depth);
                out.push('}');
            }
        }
    }
}

fn quoted(out: &mut String, s: &str) {
    // serde_json's escapes are jq's, but jq escapes DEL as well
    out.push_str(&serde_json::to_string(s).unwrap_or_default().replace('\x7f', "\\u007f"));
}

/// Every value in the text, one after another (jq reads a stream); None when it isn't JSON.
pub fn parse(text: &str) -> Option<Vec<Json>> {
    let mut p = Parser { text: text.strip_prefix('\u{feff}').unwrap_or(text), at: 0 };
    let mut all = Vec::new();
    while p.peek().is_some() {
        all.push(p.value(0)?);
    }
    Some(all)
}

struct Parser<'a> { text: &'a str, at: usize }

impl Parser<'_> {
    /// The next byte that isn't white space.
    fn peek(&mut self) -> Option<u8> {
        let rest = &self.text.as_bytes()[self.at..];
        self.at += rest.iter().position(|c| !b" \t\r\n".contains(c)).unwrap_or(rest.len());
        self.text.as_bytes().get(self.at).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let there = self.peek() == Some(c);
        self.at += usize::from(there);
        there
    }

    fn string(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') { return None; }
        let mut values = serde_json::Deserializer::from_str(&self.text[self.at..]).into_iter::<String>();
        let s = values.next()?.ok()?;
        self.at += values.byte_offset();
        Some(s)
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > 250 { return None; }
        match self.peek()? {
            b'"' => self.string().map(Json::Str),
            b'[' => {
                self.at += 1;
                let mut all = Vec::new();
                while !self.eat(b']') {
                    if !all.is_empty() && !self.eat(b',') { return None; }
                    all.push(self.value(depth + 1)?);
                }
                Some(Json::Arr(all))
            }
            b'{' => {
                self.at += 1;
                let (mut all, mut first) = (Json::Obj(Vec::new()), true);
                while !self.eat(b'}') {
                    if !first && !self.eat(b',') { return None; }
                    first = false;
                    let key = self.string()?;
                    if !self.eat(b':') { return None; }
                    let value = self.value(depth + 1)?;
                    *all.entry(&key)? = value; // a key said twice: the last one, in the first one's place
                }
                Some(all)
            }
            _ => self.word(),
        }
    }

    fn word(&mut self) -> Option<Json> {
        let rest = &self.text[self.at..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c))).unwrap_or(rest.len());
        let word = &rest[..end];
        self.at += end;
        match word {
            "null" => Some(Json::Null),
            "true" => Some(Json::Bool(true)),
            "false" => Some(Json::Bool(false)),
            _ => {
                serde_json::from_str::<serde_json::Number>(word).ok()?;
                number(word).map(Json::Num)
            }
        }
    }
}

/// A number as jq 1.7+ writes it back (decNumber's rules): every digit kept, an
/// exponent only for large or very small ones.
fn number(word: &str) -> Option<String> {
    let (sign, word) = word.strip_prefix('-').map_or(("", word), |w| ("-", w));
    let (mantissa, exponent) = word.split_once(['e', 'E']).unwrap_or((word, "0"));
    let (whole, part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{part}");
    let digits = match digits.trim_start_matches('0') { "" => "0", d => d };
    let exponent = exponent.parse::<i64>().ok()?.checked_sub(part.len() as i64)?;
    let adjusted = exponent.checked_add(digits.len() as i64 - 1)?;
    Some(if exponent <= 0 && adjusted >= -6 {
        let places = exponent.unsigned_abs() as usize;
        let padded = format!("{digits:0>width$}", width = places + 1);
        let (w, p) = padded.split_at(padded.len() - places);
        if p.is_empty() { format!("{sign}{w}") } else { format!("{sign}{w}.{p}") }
    } else {
        let (first, rest) = digits.split_at(1);
        format!("{sign}{first}{}{rest}E{adjusted:+}", if rest.is_empty() { "" } else { "." })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_keep_their_digits() {
        let pairs = [("100", "100"), ("-0", "-0"), ("1.50", "1.50"), ("1e5", "1E+5"), ("2E-3", "0.002"), ("1e-07", "1E-7"), ("12.5e1", "125"),
                     ("0.10", "0.10"), ("15e3", "1.5E+4")];
        for (written, back) in pairs {
            assert_eq!(number(written).unwrap(), back, "{written}");
        }
    }

    #[test]
    fn printed_as_jq_does() {
        let all = parse("{\"z\":1.50,\"a\":[],\"b\":{},\"s\":\"é\\/\\u0001\x7f\",\"z\":[1e5,true,null]}").unwrap();
        let want = "{\n  \"z\": [\n    1E+5,\n    true,\n    null\n  ],\n  \"a\": [],\n  \"b\": {},\n  \"s\": \"é/\\u0001\\u007f\"\n}";
        assert_eq!(all[0].pretty(), want);
        assert_eq!(parse("{\"a\":[1,\"x\"]}").unwrap()[0].tostring(), "{\"a\":[1,\"x\"]}");
        assert_eq!(parse(" {} {} ").map(|a| a.len()), Some(2));
        for bad in ["{", "[1,]", "{a:1}", "nul", "{\"a\":1,}"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
