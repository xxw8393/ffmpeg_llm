//! 零依赖迷你 JSON：够用即可（对象保序、支持 \uXXXX 转义、紧凑/美化输出）。
//! Python 版用 dataclasses.asdict / json 模块，这里手写一份等价能力。
use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(k, _)| k == key).map(|(_, x)| x),
            _ => None,
        }
    }
    pub fn has(&self, key: &str) -> bool { self.get(key).is_some() }
    pub fn as_str(&self) -> Option<&str> {
        match self { Json::Str(s) => Some(s), _ => None }
    }
    pub fn str_or(&self, d: &str) -> String {
        self.as_str().map(|s| s.to_string()).unwrap_or_else(|| d.to_string())
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self { Json::Num(n) => Some(*n), Json::Str(s) => s.parse().ok(), _ => None }
    }
    pub fn f_or(&self, d: f64) -> f64 { self.as_f64().unwrap_or(d) }
    pub fn f_opt(&self) -> Option<f64> {
        match self { Json::Null | Json::Bool(_) => None, _ => self.as_f64() }
    }
    pub fn i_or(&self, d: i64) -> i64 { self.as_f64().map(|x| x as i64).unwrap_or(d) }
    pub fn i_opt(&self) -> Option<i64> { self.f_opt().map(|x| x as i64) }
    pub fn b_or(&self, d: bool) -> bool {
        match self { Json::Bool(b) => *b, Json::Num(n) => *n != 0.0,
                     Json::Str(s) => s == "true" || s == "1", _ => d }
    }
    pub fn arr(&self) -> &[Json] {
        match self { Json::Arr(a) => a, _ => &[] }
    }
    pub fn obj(&self) -> &[(String, Json)] {
        match self { Json::Obj(o) => o, _ => &[] }
    }
    pub fn is_null(&self) -> bool { matches!(self, Json::Null) }
    pub fn is_obj(&self) -> bool { matches!(self, Json::Obj(_)) }

    /// 紧凑序列化。
    pub fn dump(&self) -> String {
        let mut s = String::new();
        self.write_into(&mut s, 0, false);
        s
    }
    /// 美化序列化（2 空格缩进），对齐 Python 版 json.dumps(indent=2)。
    pub fn pretty(&self) -> String {
        let mut s = String::new();
        self.write_into(&mut s, 0, true);
        s
    }
    fn write_into(&self, out: &mut String, depth: usize, pretty: bool) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    let _ = write!(out, "{}", *n as i64);
                } else {
                    let _ = write!(out, "{}", n);
                }
            }
            Json::Str(s) => write_string(out, s),
            Json::Arr(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    if pretty { out.push('\n'); indent(out, depth + 1); }
                    x.write_into(out, depth + 1, pretty);
                }
                if pretty && !a.is_empty() { out.push('\n'); indent(out, depth); }
                out.push(']');
            }
            Json::Obj(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    if pretty { out.push('\n'); indent(out, depth + 1); }
                    write_string(out, k);
                    out.push(':');
                    if pretty { out.push(' '); }
                    v.write_into(out, depth + 1, pretty);
                }
                if pretty && !o.is_empty() { out.push('\n'); indent(out, depth); }
                out.push('}');
            }
        }
    }
}

fn indent(out: &mut String, n: usize) {
    for _ in 0..n { out.push_str("  "); }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => { let _ = write!(out, "\\u{:04x}", c as u32); }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ---- 构造器 ----
pub fn jnull() -> Json { Json::Null }
pub fn jbool(b: bool) -> Json { Json::Bool(b) }
pub fn jnum(v: f64) -> Json { Json::Num(v) }
pub fn jint(v: i64) -> Json { Json::Num(v as f64) }
pub fn jstr(s: impl Into<String>) -> Json { Json::Str(s.into()) }
pub fn jarr(v: Vec<Json>) -> Json { Json::Arr(v) }
pub fn jobj(v: Vec<(&str, Json)>) -> Json {
    Json::Obj(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect())
}
/// Option<f64> -> Json（None 输出 null）
pub fn jopt_num(v: Option<f64>) -> Json { v.map(jnum).unwrap_or(Json::Null) }
pub fn jopt_int(v: Option<i64>) -> Json { v.map(|x| jint(x)).unwrap_or(Json::Null) }
pub fn jopt_str(v: &Option<String>) -> Json {
    v.as_ref().map(|s| jstr(s.clone())).unwrap_or(Json::Null)
}
pub fn strings(v: &[String]) -> Json {
    jarr(v.iter().map(|s| jstr(s.clone())).collect())
}
pub fn nums(v: &[f64]) -> Json { jarr(v.iter().map(|x| jnum(*x)).collect()) }

// ---- 解析器 ----
pub fn parse(src: &str) -> Result<Json, String> {
    let mut p = Parser { b: src.as_bytes(), i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() { return Err(format!("JSON 尾部有多余内容 @{}", p.i)); }
    Ok(v)
}

struct Parser<'a> { b: &'a [u8], i: usize }

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> { self.b.get(self.i).copied() }
    fn err(&self, m: &str) -> String { format!("JSON 解析失败 @{}: {}", self.i, m) }

    fn value(&mut self) -> Result<Json, String> {
        self.ws();
        match self.peek() {
            Some(b'n') => { self.lit(b"null")?; Ok(Json::Null) }
            Some(b't') => { self.lit(b"true")?; Ok(Json::Bool(true)) }
            Some(b'f') => { self.lit(b"false")?; Ok(Json::Bool(false)) }
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b'[') => self.array(),
            Some(b'{') => self.object(),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            _ => Err(self.err("期望一个 JSON 值")),
        }
    }
    fn lit(&mut self, w: &[u8]) -> Result<(), String> {
        if self.b.get(self.i..self.i + w.len()) == Some(w) { self.i += w.len(); Ok(()) }
        else { Err(self.err("字面量不匹配")) }
    }
    fn string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') { return Err(self.err("期望字符串")); }
        self.i += 1;
        let mut s = String::new();
        loop {
            let c = self.peek().ok_or_else(|| self.err("字符串未闭合"))?;
            self.i += 1;
            match c {
                b'"' => return Ok(s),
                b'\\' => {
                    let e = self.peek().ok_or_else(|| self.err("转义未闭合"))?;
                    self.i += 1;
                    match e {
                        b'"' => s.push('"'), b'\\' => s.push('\\'), b'/' => s.push('/'),
                        b'b' => s.push('\u{8}'), b'f' => s.push('\u{c}'),
                        b'n' => s.push('\n'), b'r' => s.push('\r'), b't' => s.push('\t'),
                        b'u' => {
                            let cp = self.hex4()?;
                            if (0xD800..=0xDBFF).contains(&cp) {
                                // 代理对
                                if self.b.get(self.i..self.i + 2) == Some(b"\\u") {
                                    self.i += 2;
                                    let lo = self.hex4()?;
                                    let full = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                    if let Some(ch) = char::from_u32(full) { s.push(ch); }
                                }
                            } else if let Some(ch) = char::from_u32(cp) { s.push(ch); }
                        }
                        _ => return Err(self.err("未知转义")),
                    }
                }
                _ => {
                    // 按 UTF-8 边界取一个字符
                    let start = self.i - 1;
                    let rest = &self.b[start..];
                    let len = utf8_len(rest[0]);
                    if start + len > self.b.len() { return Err(self.err("非法 UTF-8")); }
                    s.push_str(std::str::from_utf8(&self.b[start..start + len])
                        .map_err(|_| self.err("非法 UTF-8"))?);
                    self.i = start + len;
                }
            }
        }
    }
    fn hex4(&mut self) -> Result<u32, String> {
        if self.i + 4 > self.b.len() { return Err(self.err("\\u 不完整")); }
        let h = std::str::from_utf8(&self.b[self.i..self.i + 4])
            .map_err(|_| self.err("\\u 非法"))?;
        self.i += 4;
        u32::from_str_radix(h, 16).map_err(|_| self.err("\\u 非法"))
    }
    fn number(&mut self) -> Result<Json, String> {
        let st = self.i;
        if self.peek() == Some(b'-') { self.i += 1; }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) { self.i += 1; }
        if self.peek() == Some(b'.') {
            self.i += 1;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) { self.i += 1; }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) { self.i += 1; }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) { self.i += 1; }
        }
        let t = std::str::from_utf8(&self.b[st..self.i]).unwrap();
        t.parse::<f64>().map(Json::Num).map_err(|_| self.err("数字非法"))
    }
    fn array(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut a = Vec::new();
        self.ws();
        if self.peek() == Some(b']') { self.i += 1; return Ok(Json::Arr(a)); }
        loop {
            a.push(self.value()?);
            self.ws();
            match self.peek() {
                Some(b',') => { self.i += 1; }
                Some(b']') => { self.i += 1; return Ok(Json::Arr(a)); }
                _ => return Err(self.err("数组期望 , 或 ]")),
            }
        }
    }
    fn object(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut o = Vec::new();
        self.ws();
        if self.peek() == Some(b'}') { self.i += 1; return Ok(Json::Obj(o)); }
        loop {
            self.ws();
            let k = self.string()?;
            self.ws();
            if self.peek() != Some(b':') { return Err(self.err("对象期望 :")); }
            self.i += 1;
            let v = self.value()?;
            o.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => { self.i += 1; }
                Some(b'}') => { self.i += 1; return Ok(Json::Obj(o)); }
                _ => return Err(self.err("对象期望 , 或 }")),
            }
        }
    }
}

fn utf8_len(b: u8) -> usize {
    if b < 0x80 { 1 } else if b >> 5 == 0b110 { 2 }
    else if b >> 4 == 0b1110 { 3 } else if b >> 3 == 0b11110 { 4 } else { 1 }
}

/// 从可能被 ```json 代码块 / 前后解释文字包裹的文本里抠出第一个完整 JSON 对象。
pub fn extract_object(text: &str) -> Result<Json, String> {
    let t = text.trim();
    if let Some(s) = t.find("```") {
        let body = &t[s + 3..];
        let body = body.strip_prefix("json").unwrap_or(body);
        if let Some(e) = body.find("```") {
            if let Ok(v) = parse(body[..e].trim()) { return Ok(v); }
        }
    }
    if let (Some(a), Some(b)) = (t.find('{'), t.rfind('}')) {
        if b > a { return parse(&t[a..=b]); }
    }
    parse(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let j = jobj(vec![
            ("name", jstr("中文 \"引号\"")),
            ("ok", jbool(true)),
            ("n", jnum(3.5)),
            ("nil", jnull()),
            ("list", jarr(vec![jint(1), jstr("\n"), jobj(vec![("k", jbool(false))])])),
        ]);
        let s = j.pretty();
        let back = parse(&s).unwrap();
        assert_eq!(j, back);
    }
    #[test]
    fn escaped_unicode() {
        let v = parse(r#"{"s":"\u4e2d\u6587\ud83d\ude00"}"#).unwrap();
        let s = v.get("s").unwrap().as_str().unwrap();
        assert!(s.starts_with("中文"));
    }
    #[test]
    fn extract_fenced() {
        let v = extract_object("blah\n```json\n{\"a\":1}\n```\nend").unwrap();
        assert_eq!(v.get("a").unwrap().as_f64(), Some(1.0));
    }
}
