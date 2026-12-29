//! JSON Schema: tìm schema của tài liệu (`$schema`, hoặc theo tên tệp như `package.json`,
//! `tsconfig.json`), tải về (lưu đệm trong `~/.cache/wjson/schemas`), kiểm tra tài liệu và chỉ
//! ra nút sai để gạch chân.
//!
//! Từ khoá hỗ trợ (draft 4 → 2020-12): `type`, `enum`, `const`, `properties`, `required`,
//! `additionalProperties`, `patternProperties`, `propertyNames`, `minProperties`,
//! `maxProperties`, `dependentRequired` / `dependencies`, `items` (một schema hoặc mảng),
//! `prefixItems`, `additionalItems`, `minItems`, `maxItems`, `uniqueItems`, `contains`,
//! `minLength`, `maxLength`, `pattern`, `minimum`, `maximum`, `exclusiveMinimum`,
//! `exclusiveMaximum`, `multipleOf`, `allOf`, `anyOf`, `oneOf`, `not`, `if` / `then` / `else`,
//! `$ref` trong cùng schema (`#/definitions/…`, `#/$defs/…`, `$id` neo).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use serde_json::Value;
use w11ui::json::{Doc, Kind};

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub node: u32,
    pub on_key: bool,
    pub msg: String,
}

/// Schema có sẵn trong app (không cần mạng).
const PACKAGE_JSON: &str = include_str!("../assets/schemas/package.json");
const TSCONFIG_JSON: &str = include_str!("../assets/schemas/tsconfig.json");

/// Nguồn schema của tài liệu.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Builtin(&'static str),
    File(PathBuf),
    Url(String),
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Source::Builtin(n) => format!("{n} ({})", tr!("schema.builtin")),
            Source::File(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Source::Url(u) => u
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or(u)
                .to_string(),
        }
    }
}

/// Tên tệp → schema trên schemastore.org.
const BY_NAME: &[(&str, &str)] = &[
    ("composer.json", "https://getcomposer.org/schema.json"),
    (
        ".eslintrc.json",
        "https://json.schemastore.org/eslintrc.json",
    ),
    (".babelrc", "https://json.schemastore.org/babelrc.json"),
    (".babelrc.json", "https://json.schemastore.org/babelrc.json"),
    (
        ".prettierrc",
        "https://json.schemastore.org/prettierrc.json",
    ),
    (
        ".prettierrc.json",
        "https://json.schemastore.org/prettierrc.json",
    ),
    ("lerna.json", "https://json.schemastore.org/lerna.json"),
    (
        "renovate.json",
        "https://docs.renovatebot.com/renovate-schema.json",
    ),
    ("vercel.json", "https://openapi.vercel.sh/vercel.json"),
    (
        "deno.json",
        "https://deno.land/x/deno/cli/schemas/config-file.v1.json",
    ),
    (
        "deno.jsonc",
        "https://deno.land/x/deno/cli/schemas/config-file.v1.json",
    ),
    (
        "appsettings.json",
        "https://json.schemastore.org/appsettings.json",
    ),
    ("global.json", "https://json.schemastore.org/global.json"),
    (
        "nest-cli.json",
        "https://json.schemastore.org/nest-cli.json",
    ),
    (".swcrc", "https://swc.rs/schema.json"),
    ("turbo.json", "https://turbo.build/schema.json"),
    (
        "biome.json",
        "https://biomejs.dev/schemas/latest/schema.json",
    ),
    (
        "manifest.webmanifest",
        "https://json.schemastore.org/web-manifest-combined.json",
    ),
];

/// Schema của tài liệu, nếu nhận ra được.
pub fn detect(d: &Doc, path: Option<&Path>) -> Option<Source> {
    if d.kind(0) == Kind::Obj
        && let Some(s) = d.member(0, "$schema").filter(|&s| d.kind(s) == Kind::Str)
    {
        let s = d.str_value(s).trim().to_string();
        // bản thân tài liệu là một schema
        if s.contains("json-schema.org/") {
            return None;
        }
        if s.starts_with("http://") || s.starts_with("https://") {
            return Some(Source::Url(s));
        }
        let p = s.strip_prefix("file://").unwrap_or(&s);
        let p = Path::new(p);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            path?.parent()?.join(p)
        };
        return Some(Source::File(full));
    }
    let name = path?.file_name()?.to_string_lossy().to_lowercase();
    if name == "package.json" {
        return Some(Source::Builtin("package.json"));
    }
    if (name.starts_with("tsconfig") || name.starts_with("jsconfig")) && name.ends_with(".json") {
        return Some(Source::Builtin("tsconfig.json"));
    }
    BY_NAME
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, u)| Source::Url(u.to_string()))
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| w11ui::xdg::home_dir().join(".cache"))
        .join(crate::APP_ID)
        .join("schemas")
}

fn cache_file(url: &str) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in url.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    cache_dir().join(format!("{h:016x}.json"))
}

fn fetch(url: &str) -> Result<String, String> {
    let c = cache_file(url);
    if let Ok(m) = std::fs::metadata(&c) {
        let fresh = m
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|e| e.as_secs() < 7 * 86400);
        if fresh && let Ok(s) = std::fs::read_to_string(&c) {
            return Ok(s);
        }
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .user_agent("wjson")
        .build()
        .into();
    match agent.get(url).call() {
        Ok(mut r) => {
            let body = r
                .body_mut()
                .with_config()
                .limit(16 << 20)
                .read_to_string()
                .map_err(|e| e.to_string())?;
            let _ = std::fs::create_dir_all(cache_dir());
            let _ = std::fs::write(&c, &body);
            Ok(body)
        }
        Err(e) => {
            // không có mạng: bản đệm cũ còn hơn không
            std::fs::read_to_string(&c).map_err(|_| e.to_string())
        }
    }
}

/// Đọc schema (luồng nền với URL).
pub fn load(src: &Source) -> Result<Value, String> {
    let text = match src {
        Source::Builtin("package.json") => PACKAGE_JSON.to_string(),
        Source::Builtin(_) => TSCONFIG_JSON.to_string(),
        Source::File(p) => std::fs::read_to_string(p).map_err(|e| e.to_string())?,
        Source::Url(u) => fetch(u)?,
    };
    // schema có thể là JSONC
    let d = Doc::parse_str(&text).map_err(|e| format!("{}:{}: {}", e.line, e.col, e.message()))?;
    Ok(crate::value::to_value(&d, 0))
}

pub type Loading = Receiver<(Source, Result<Arc<Value>, String>)>;

pub fn spawn_load(src: Source, ctx: egui::Context) -> Loading {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = load(&src).map(Arc::new);
        let _ = tx.send((src, r));
        ctx.request_repaint();
    });
    rx
}

// ---------------------------------------------------------------------------------------------

struct V<'a> {
    d: &'a Doc,
    root: &'a Value,
    anchors: HashMap<String, &'a Value>,
    out: Vec<Problem>,
    steps: usize,
}

fn type_ok(d: &Doc, i: u32, t: &str) -> bool {
    match t {
        "null" => d.kind(i) == Kind::Null,
        "boolean" => d.kind(i) == Kind::Bool,
        "string" => d.kind(i) == Kind::Str,
        "object" => d.kind(i) == Kind::Obj,
        "array" => d.kind(i) == Kind::Arr,
        "number" => d.kind(i) == Kind::Num,
        "integer" => d.num(i).is_some_and(|v| v.fract() == 0.0),
        _ => true,
    }
}

fn kind_label(d: &Doc, i: u32) -> &'static str {
    d.kind(i).name()
}

fn short(v: &Value) -> String {
    crate::value::short(v, 60)
}

impl<'a> V<'a> {
    fn resolve(&self, r: &str) -> Option<&'a Value> {
        if let Some(p) = r.strip_prefix('#') {
            if p.is_empty() {
                return Some(self.root);
            }
            if p.starts_with('/') {
                let p = p.replace("%25", "%").replace("%22", "\"");
                return self.root.pointer(&p);
            }
            return self.anchors.get(p).copied();
        }
        self.anchors.get(r).copied()
    }

    fn err(&mut self, node: u32, on_key: bool, msg: String) {
        if self.out.len() < 5000 {
            self.out.push(Problem { node, on_key, msg });
        }
    }

    /// Kiểm nút `i` theo schema `s`. Lỗi ghi vào `self.out`.
    fn check(&mut self, i: u32, s: &'a Value, depth: usize) {
        self.steps += 1;
        if depth > 200 || self.steps > 5_000_000 {
            return;
        }
        let d = self.d;
        let Value::Object(s) = s else {
            if s == &Value::Bool(false) {
                self.err(i, false, tr!("schema.never"));
            }
            return;
        };
        if let Some(Value::String(r)) = s.get("$ref")
            && let Some(t) = self.resolve(r)
        {
            self.check(i, t, depth + 1);
        }
        // draft 7: $ref thay mọi từ khoá khác; bản sau thì không — kiểm cả hai cũng ổn
        if let Some(t) = s.get("type") {
            let ok = match t {
                Value::String(t) => type_ok(d, i, t),
                Value::Array(a) => a
                    .iter()
                    .any(|t| t.as_str().is_some_and(|t| type_ok(d, i, t))),
                _ => true,
            };
            if !ok {
                let want = match t {
                    Value::String(t) => t.clone(),
                    Value::Array(a) => a
                        .iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join(" | "),
                    _ => String::new(),
                };
                self.err(
                    i,
                    false,
                    tr!("schema.type", want = want, got = kind_label(d, i)),
                );
                return;
            }
        }
        let val = || crate::value::to_value(d, i);
        if let Some(Value::Array(e)) = s.get("enum") {
            let v = val();
            if !e.contains(&v) {
                let list = e.iter().take(12).map(short).collect::<Vec<_>>().join(", ");
                self.err(i, false, tr!("schema.enum", list = list));
            }
        }
        if let Some(c) = s.get("const")
            && val() != *c
        {
            self.err(i, false, tr!("schema.const", v = short(c)));
        }
        match d.kind(i) {
            Kind::Obj => self.object(i, s, depth),
            Kind::Arr => self.array(i, s, depth),
            Kind::Str => {
                let st = d.str_value(i);
                let n = st.chars().count() as u64;
                if let Some(m) = s.get("minLength").and_then(Value::as_u64)
                    && n < m
                {
                    self.err(i, false, tr!("schema.min_len", n = m));
                }
                if let Some(m) = s.get("maxLength").and_then(Value::as_u64)
                    && n > m
                {
                    self.err(i, false, tr!("schema.max_len", n = m));
                }
                if let Some(Value::String(p)) = s.get("pattern")
                    && let Ok(re) = regex::Regex::new(p)
                    && !re.is_match(&st)
                {
                    self.err(i, false, tr!("schema.pattern", p = p));
                }
            }
            Kind::Num => {
                let v = d.num(i).unwrap_or(0.0);
                let f = |k: &str| s.get(k).and_then(Value::as_f64);
                let ex_min_bool = s
                    .get("exclusiveMinimum")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let ex_max_bool = s
                    .get("exclusiveMaximum")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if let Some(m) = f("minimum")
                    && (v < m || (ex_min_bool && v == m))
                {
                    self.err(i, false, tr!("schema.minimum", n = m));
                }
                if let Some(m) = f("maximum")
                    && (v > m || (ex_max_bool && v == m))
                {
                    self.err(i, false, tr!("schema.maximum", n = m));
                }
                if let Some(m) = f("exclusiveMinimum")
                    && v <= m
                {
                    self.err(i, false, tr!("schema.ex_minimum", n = m));
                }
                if let Some(m) = f("exclusiveMaximum")
                    && v >= m
                {
                    self.err(i, false, tr!("schema.ex_maximum", n = m));
                }
                if let Some(m) = f("multipleOf")
                    && m > 0.0
                    && ((v / m) - (v / m).round()).abs() > 1e-9
                {
                    self.err(i, false, tr!("schema.multiple", n = m));
                }
            }
            _ => {}
        }
        if let Some(Value::Array(all)) = s.get("allOf") {
            for x in all {
                self.check(i, x, depth + 1);
            }
        }
        for (k, one) in [("anyOf", false), ("oneOf", true)] {
            if let Some(Value::Array(alts)) = s.get(k) {
                let mut ok = 0;
                let mut best: Option<Vec<Problem>> = None;
                for x in alts {
                    let errs = self.sub(i, x, depth);
                    if errs.is_empty() {
                        ok += 1;
                    } else if best.as_ref().is_none_or(|b| errs.len() < b.len()) {
                        best = Some(errs);
                    }
                }
                if ok == 0 {
                    // nhánh gần đúng nhất (ít lỗi nhất) nếu nó cùng kiểu; không thì báo chung
                    match best {
                        Some(b) if b.iter().all(|p| p.node != i) => self.out.extend(b),
                        _ => self.err(i, false, tr!("schema.any_of")),
                    }
                } else if one && ok > 1 {
                    self.err(i, false, tr!("schema.one_of"));
                }
            }
        }
        if let Some(n) = s.get("not")
            && self.sub(i, n, depth).is_empty()
        {
            self.err(i, false, tr!("schema.not"));
        }
        if let Some(c) = s.get("if") {
            let branch = if self.sub(i, c, depth).is_empty() {
                s.get("then")
            } else {
                s.get("else")
            };
            if let Some(b) = branch {
                self.check(i, b, depth + 1);
            }
        }
    }

    /// Lỗi của `i` theo `s`, không ghi vào kết quả chung.
    fn sub(&mut self, i: u32, s: &'a Value, depth: usize) -> Vec<Problem> {
        let saved = std::mem::take(&mut self.out);
        self.check(i, s, depth + 1);
        std::mem::replace(&mut self.out, saved)
    }

    fn object(&mut self, i: u32, s: &'a serde_json::Map<String, Value>, depth: usize) {
        let d = self.d;
        let kids: Vec<(String, u32)> = d
            .children(i)
            .map(|c| (d.key(c).map(|k| k.into_owned()).unwrap_or_default(), c))
            .collect();
        let props = s.get("properties").and_then(Value::as_object);
        let pats: Vec<(regex::Regex, &Value)> = s
            .get("patternProperties")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(p, v)| regex::Regex::new(p).ok().map(|r| (r, v)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(Value::Array(req)) = s.get("required") {
            for r in req.iter().filter_map(Value::as_str) {
                if !kids.iter().any(|(k, _)| k == r) {
                    let on_key = d.node(i).key != w11ui::json::NONE;
                    self.err(i, on_key, tr!("schema.required", k = r));
                }
            }
        }
        let n = kids.len() as u64;
        if let Some(m) = s.get("minProperties").and_then(Value::as_u64)
            && n < m
        {
            self.err(i, false, tr!("schema.min_props", n = m));
        }
        if let Some(m) = s.get("maxProperties").and_then(Value::as_u64)
            && n > m
        {
            self.err(i, false, tr!("schema.max_props", n = m));
        }
        let deps = s
            .get("dependentRequired")
            .or_else(|| s.get("dependencies"))
            .and_then(Value::as_object);
        for (k, c) in &kids {
            let mut matched = false;
            if let Some(ps) = props.and_then(|p| p.get(k)) {
                matched = true;
                self.check(*c, ps, depth + 1);
            }
            for (re, ps) in &pats {
                if re.is_match(k) {
                    matched = true;
                    self.check(*c, ps, depth + 1);
                }
            }
            if !matched {
                match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => self.err(*c, true, tr!("schema.additional", k = k)),
                    Some(a @ Value::Object(_)) => self.check(*c, a, depth + 1),
                    _ => {}
                }
            }
            if let Some(pn) = s.get("propertyNames").and_then(Value::as_object)
                && let Some(Value::String(p)) = pn.get("pattern")
                && regex::Regex::new(p).is_ok_and(|r| !r.is_match(k))
            {
                self.err(*c, true, tr!("schema.pattern", p = p));
            }
            if let Some(Value::Array(need)) = deps.and_then(|m| m.get(k)) {
                for r in need.iter().filter_map(Value::as_str) {
                    if !kids.iter().any(|(x, _)| x == r) {
                        self.err(*c, true, tr!("schema.dependent", k = k, r = r));
                    }
                }
            }
        }
    }

    fn array(&mut self, i: u32, s: &'a serde_json::Map<String, Value>, depth: usize) {
        let d = self.d;
        let kids: Vec<u32> = d.children(i).collect();
        let n = kids.len() as u64;
        if let Some(m) = s.get("minItems").and_then(Value::as_u64)
            && n < m
        {
            self.err(i, false, tr!("schema.min_items", n = m));
        }
        if let Some(m) = s.get("maxItems").and_then(Value::as_u64)
            && n > m
        {
            self.err(i, false, tr!("schema.max_items", n = m));
        }
        let mut tuple = 0;
        let prefix = s
            .get("prefixItems")
            .and_then(Value::as_array)
            .or_else(|| s.get("items").and_then(Value::as_array));
        if let Some(p) = prefix {
            tuple = p.len();
            for (k, ps) in p.iter().enumerate() {
                if let Some(&c) = kids.get(k) {
                    self.check(c, ps, depth + 1);
                }
            }
        }
        let rest = if s.get("prefixItems").is_some() {
            s.get("items")
        } else if prefix.is_some() {
            s.get("additionalItems")
        } else {
            s.get("items")
        };
        if let Some(r) = rest.filter(|r| !r.is_array()) {
            for &c in kids.iter().skip(tuple) {
                if r == &Value::Bool(false) {
                    self.err(c, false, tr!("schema.max_items", n = tuple));
                    break;
                }
                self.check(c, r, depth + 1);
            }
        }
        if s.get("uniqueItems") == Some(&Value::Bool(true)) {
            let mut seen = std::collections::HashSet::new();
            for &c in &kids {
                if !seen.insert(crate::value::to_value(d, c).to_string()) {
                    self.err(c, false, tr!("schema.unique"));
                }
            }
        }
        if let Some(c) = s.get("contains")
            && !kids.iter().any(|&k| self.sub(k, c, depth).is_empty())
        {
            self.err(i, false, tr!("schema.contains"));
        }
    }
}

fn collect_anchors<'a>(v: &'a Value, out: &mut HashMap<String, &'a Value>) {
    match v {
        Value::Object(m) => {
            for k in ["$id", "id", "$anchor"] {
                if let Some(Value::String(id)) = m.get(k) {
                    let id = id.trim_start_matches('#');
                    if !id.is_empty() && !id.contains("://") {
                        out.insert(id.to_string(), v);
                    }
                }
            }
            for x in m.values() {
                collect_anchors(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_anchors(x, out)),
        _ => {}
    }
}

/// Kiểm `d` theo `schema`. Kết quả sắp theo nút.
pub fn validate(d: &Doc, schema: &Value) -> Vec<Problem> {
    if d.is_empty() {
        return vec![];
    }
    let mut anchors = HashMap::new();
    collect_anchors(schema, &mut anchors);
    let mut v = V {
        d,
        root: schema,
        anchors,
        out: vec![],
        steps: 0,
    };
    if d.lines {
        for c in d.children(0).collect::<Vec<_>>() {
            v.check(c, schema, 0);
        }
    } else {
        v.check(0, schema, 0);
    }
    let mut out = v.out;
    out.sort_by_key(|p| (p.node, !p.on_key));
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msgs(doc: &str, schema: Value) -> Vec<(String, bool)> {
        let d = Doc::parse_str(doc).unwrap();
        validate(&d, &schema)
            .into_iter()
            .map(|p| (d.path(p.node), p.on_key))
            .collect()
    }

    #[test]
    fn basic_keywords() {
        let s = json!({
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {"type": "string", "minLength": 2},
                "age": {"type": "integer", "minimum": 0},
                "tags": {"type": "array", "items": {"type": "string"}, "uniqueItems": true},
                "kind": {"enum": ["a", "b"]}
            },
            "additionalProperties": false
        });
        assert!(
            msgs(
                r#"{"name": "Lan", "age": 3, "tags": ["x"], "kind": "a"}"#,
                s.clone()
            )
            .is_empty()
        );
        assert_eq!(
            msgs(
                r#"{"name": "L", "age": -1.5, "tags": ["x", 1, "x"], "kind": "c", "extra": 1}"#,
                s.clone()
            ),
            vec![
                ("$.name".into(), false),
                ("$.age".into(), false),
                ("$.tags[1]".into(), false),
                ("$.tags[2]".into(), false),
                ("$.kind".into(), false),
                ("$.extra".into(), true),
            ]
        );
        assert_eq!(msgs("{}", s), vec![("$".into(), false)]);
    }

    #[test]
    fn refs_and_combinators() {
        let s = json!({
            "$defs": {"pos": {"type": "number", "exclusiveMinimum": 0}},
            "properties": {
                "a": {"$ref": "#/$defs/pos"},
                "b": {"anyOf": [{"type": "string"}, {"type": "number"}]},
                "c": {"oneOf": [{"type": "number"}, {"type": "integer"}]},
                "d": {"if": {"properties": {"t": {"const": "x"}}}, "then": {"required": ["x"]}}
            }
        });
        assert_eq!(
            msgs(r#"{"a": 0, "b": true, "c": 1, "d": {"t": "x"}}"#, s.clone()).len(),
            4
        );
        assert!(msgs(r#"{"a": 1, "b": "s", "c": 1.5, "d": {"t": "y"}}"#, s).is_empty());
    }

    #[test]
    fn detection_and_builtins() {
        let d = Doc::parse_str(r#"{"$schema": "./s.json", "a": 1}"#).unwrap();
        assert_eq!(
            detect(&d, Some(Path::new("/x/y/conf.json"))),
            Some(Source::File("/x/y/./s.json".into()))
        );
        let d = Doc::parse_str(r#"{"name": "x"}"#).unwrap();
        assert_eq!(
            detect(&d, Some(Path::new("/p/package.json"))),
            Some(Source::Builtin("package.json"))
        );
        assert_eq!(
            detect(&d, Some(Path::new("/p/tsconfig.base.json"))),
            Some(Source::Builtin("tsconfig.json"))
        );
        let pkg = load(&Source::Builtin("package.json")).unwrap();
        let bad = Doc::parse_str(
            r#"{"name": "Bad Name", "version": 1, "private": "yes", "scripts": {"a": 1}}"#,
        )
        .unwrap();
        let p: Vec<String> = validate(&bad, &pkg)
            .into_iter()
            .map(|p| bad.path(p.node))
            .collect();
        assert_eq!(p, ["$.name", "$.version", "$.private", "$.scripts.a"]);
        let ts = load(&Source::Builtin("tsconfig.json")).unwrap();
        let bad = Doc::parse_str(
            "{\"compilerOptions\": {\"strict\": \"yes\", \"target\": \"ES2022\", \"nope\": 1}}",
        )
        .unwrap();
        let p: Vec<(String, bool)> = validate(&bad, &ts)
            .into_iter()
            .map(|p| (bad.path(p.node), p.on_key))
            .collect();
        assert_eq!(
            p,
            [
                ("$.compilerOptions.strict".into(), false),
                ("$.compilerOptions.nope".into(), true)
            ]
        );
    }
}
