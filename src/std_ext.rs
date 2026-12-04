use std::time::{SystemTime, UNIX_EPOCH};

const MAX_JSON_DEPTH: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedJson {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<ParsedJson>),
    Object(Vec<(String, ParsedJson)>),
}

struct JsonParser<'a> {
    src: &'a [u8],
    raw: &'a str,
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            src: raw.as_bytes(),
            raw,
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() {
            match self.src[self.pos] {
                b' ' | b'\t' | b'\n' | b'\r' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<ParsedJson, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("JSON nesting depth limit exceeded".to_string());
        }
        self.skip_ws();
        let b = self
            .peek()
            .ok_or_else(|| "unexpected end of JSON input".to_string())?;
        match b {
            b'n' => {
                if self.src[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Ok(ParsedJson::Null)
                } else {
                    Err(format!("invalid JSON literal at byte {}", self.pos))
                }
            }
            b't' => {
                if self.src[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Ok(ParsedJson::Bool(true))
                } else {
                    Err(format!("invalid JSON literal at byte {}", self.pos))
                }
            }
            b'f' => {
                if self.src[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Ok(ParsedJson::Bool(false))
                } else {
                    Err(format!("invalid JSON literal at byte {}", self.pos))
                }
            }
            b'"' => self.parse_string().map(ParsedJson::String),
            b'[' => self.parse_array(depth),
            b'{' => self.parse_object(depth),
            b'-' | b'0'..=b'9' => self.parse_number().map(ParsedJson::Number),
            _ => Err(format!(
                "unexpected byte '{}' in JSON at position {}",
                b as char, self.pos
            )),
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(format!("expected '\"' at byte {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(format!("unescaped control character in JSON string at byte {}", self.pos));
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = self
                    .peek()
                    .ok_or_else(|| "unterminated escape in JSON string".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if !self.src[self.pos..].starts_with(b"\\u") {
                                return Err("unpaired high surrogate in JSON string".to_string());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate in JSON string".to_string());
                            }
                            let cp = 0x10000
                                + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(cp)
                                .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err("unexpected low surrogate in JSON string".to_string());
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| "invalid Unicode scalar value".to_string())?;
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(format!("invalid JSON escape '\\{}'", other as char));
                    }
                }
            } else {
                let s = &self.raw[self.pos..];
                let ch = s
                    .chars()
                    .next()
                    .ok_or_else(|| "unexpected end of UTF-8 in JSON string".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.src.len() {
            return Err("incomplete \\uXXXX escape in JSON string".to_string());
        }
        let hex_str = &self.raw[self.pos..self.pos + 4];
        self.pos += 4;
        u16::from_str_radix(hex_str, 16)
            .map_err(|_| format!("invalid hex escape '\\u{}'", hex_str))
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if matches!(self.peek(), Some(b'0'..=b'9')) {
                    return Err(format!("invalid leading zero in JSON number at byte {}", start));
                }
            }
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid JSON number at byte {}", start)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("expected digit after '.' in JSON number at byte {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("expected exponent digits in JSON number at byte {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let num_str = &self.raw[start..self.pos];
        let val: f64 = num_str
            .parse()
            .map_err(|_| format!("invalid JSON number '{}'", num_str))?;
        if !val.is_finite() {
            return Err(format!("non-finite JSON number '{}'", num_str));
        }
        Ok(val)
    }

    fn parse_array(&mut self, depth: usize) -> Result<ParsedJson, String> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(ParsedJson::Array(items));
        }
        loop {
            items.push(self.parse_value(depth + 1)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(ParsedJson::Array(items));
                }
                _ => {
                    return Err(format!(
                        "expected ',' or ']' in JSON array at byte {}",
                        self.pos
                    ));
                }
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<ParsedJson, String> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(ParsedJson::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!(
                    "expected ':' after object key in JSON at byte {}",
                    self.pos
                ));
            }
            self.pos += 1;
            let val = self.parse_value(depth + 1)?;
            if let Some(existing) = entries.iter_mut().find(|(k, _)| k == &key) {
                existing.1 = val;
            } else {
                entries.push((key, val));
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(ParsedJson::Object(entries));
                }
                _ => {
                    return Err(format!(
                        "expected ',' or '}}' in JSON object at byte {}",
                        self.pos
                    ));
                }
            }
        }
    }
}

pub fn parse_json(input: &str) -> Result<ParsedJson, String> {
    let mut parser = JsonParser::new(input);
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.src.len() {
        return Err(format!(
            "unexpected trailing token in JSON at byte {}",
            parser.pos
        ));
    }
    Ok(val)
}

pub fn escape_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn format_json_number(n: f64) -> String {
    if !n.is_finite() {
        "null".to_string()
    } else if n == 0.0 {
        "0".to_string()
    } else if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        format!("{}", n as i64)
    } else {
        format!("{}", n)
    }
}

pub fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, String> {
    let s = hex.trim();
    if s.len() % 2 != 0 {
        return Err("hex string must have even length".to_string());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for i in (0..bytes.len()).step_by(2) {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex digit '{}'", b as char)),
    }
}

const B64_ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn bytes_to_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHA[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_ALPHA[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_ALPHA[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_ALPHA[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_to_bytes(input: &str) -> Result<Vec<u8>, String> {
    let s = input.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = s.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let is_last = idx + 1 == bytes.len() / 4;
        let pad = match (chunk[2] == b'=', chunk[3] == b'=') {
            (true, false) => return Err("invalid base64 padding".to_string()),
            (true, true) => 2,
            (false, true) => 1,
            (false, false) => 0,
        };
        if pad > 0 && !is_last {
            return Err("unexpected '=' padding in middle of base64".to_string());
        }
        let c0 = b64_val(chunk[0])?;
        let c1 = b64_val(chunk[1])?;
        let c2 = if pad == 2 { 0 } else { b64_val(chunk[2])? };
        let c3 = if pad >= 1 { 0 } else { b64_val(chunk[3])? };
        let triple = ((c0 as u32) << 18)
            | ((c1 as u32) << 12)
            | ((c2 as u32) << 6)
            | (c3 as u32);
        out.push(((triple >> 16) & 0xFF) as u8);
        if pad < 2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if pad == 0 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u8, String> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(format!("invalid base64 character '{}'", b as char)),
    }
}

pub struct Rng64 {
    state: u64,
}

impl Rng64 {
    pub fn new_seeded(seed: u64) -> Self {
        // SplitMix64 mixing guarantees non-zero state even when seed == 0.
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let state = (z ^ (z >> 31)) | 1;
        Self { state }
    }

    pub fn new_from_clock() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xA5A5_5A5A_1234_5678);
        Self::new_seeded(nanos ^ 0xD1B5_4A32_D192_ED03)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_i32_range(&mut self, min: i32, max: i32) -> Result<i32, String> {
        if min >= max {
            return Err(format!("Random.NextInt: min ({}) must be < max ({})", min, max));
        }
        let span = (max as i64 - min as i64) as u64;
        let offset = (self.next_u64() % span) as i64;
        Ok((min as i64 + offset) as i32)
    }

    pub fn next_f64(&mut self) -> f64 {
        let upper53 = self.next_u64() >> 11;
        (upper53 as f64) * (1.0 / 9_007_199_254_740_992.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_parse_primitives_surrogates_and_errors() {
        assert_eq!(parse_json("null").unwrap(), ParsedJson::Null);
        assert_eq!(parse_json(" true ").unwrap(), ParsedJson::Bool(true));
        assert_eq!(parse_json("-1.5e2").unwrap(), ParsedJson::Number(-150.0));
        assert_eq!(
            parse_json("\"\\uD83D\\uDE00\"").unwrap(),
            ParsedJson::String("😀".to_string())
        );
        let obj = parse_json("{\"a\":1,\"b\":[true,\"x\"],\"a\":2}").unwrap();
        assert_eq!(
            obj,
            ParsedJson::Object(vec![
                ("a".to_string(), ParsedJson::Number(2.0)),
                (
                    "b".to_string(),
                    ParsedJson::Array(vec![
                        ParsedJson::Bool(true),
                        ParsedJson::String("x".to_string()),
                    ])
                ),
            ])
        );
        assert!(parse_json("01").is_err());
        assert!(parse_json("{\"a\":1,} ").is_err());
        assert!(parse_json("1 2").is_err());
    }

    #[test]
    fn hex_and_base64_roundtrip() {
        let data = b"Crust v0.5 \x00\xFF";
        let hex = bytes_to_hex(data);
        assert_eq!(hex_to_bytes(&hex).unwrap(), data);
        assert!(hex_to_bytes("abc").is_err());

        for sample in [&[][..], b"f", b"fo", b"foo", b"foobar", data] {
            let b64 = bytes_to_base64(sample);
            assert_eq!(base64_to_bytes(&b64).unwrap(), sample);
        }
        assert!(base64_to_bytes("===").is_err());
        assert!(base64_to_bytes("ab=").is_err());
    }

    #[test]
    fn rng_seeded_determinism_and_range() {
        let mut r1 = Rng64::new_seeded(42);
        let mut r2 = Rng64::new_seeded(42);
        for _ in 0..10 {
            assert_eq!(r1.next_u64(), r2.next_u64());
        }
        for _ in 0..50 {
            let v = r1.next_i32_range(-5, 5).unwrap();
            assert!((-5..5).contains(&v));
            let f = r1.next_f64();
            assert!((0.0..1.0).contains(&f));
        }
        assert!(r1.next_i32_range(5, 5).is_err());
    }
}
