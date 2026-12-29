//! Bộ lọc kiểu jq (tập con thường dùng), chạy trên `serde_json::Value`:
//!
//! `.`, `..`, `.a.b`, `."a b"`, `.[0]`, `.[-1]`, `.[2:5]`, `.[]`, `?`, `|`, `,`, `//`,
//! `and` / `or` / `not`, so sánh, `+ - * / %`, `[ … ]`, `{a, b: .x, "c": 1, (.k): .v}`,
//! `if … then … elif … else … end`, `. as $x | …`, `$__root`, và các hàm: `length keys
//! keys_unsorted values map select has type sort sort_by group_by unique unique_by min max
//! min_by max_by add first last reverse to_entries from_entries with_entries tostring tonumber
//! ascii_downcase ascii_upcase test contains startswith endswith split join ltrimstr rtrimstr
//! range flatten any all empty limit tojson fromjson floor ceil round sqrt abs map_values
//! paths leaf_paths getpath del`.

use serde_json::{Map, Number, Value};

#[derive(Debug, Clone)]
enum E {
    Identity,
    Recurse,
    Field(Box<E>, String, bool),
    Index(Box<E>, Box<E>, bool),
    Slice(Box<E>, Option<Box<E>>, Option<Box<E>>, bool),
    Iter(Box<E>, bool),
    Lit(Value),
    Arr(Option<Box<E>>),
    Obj(Vec<(E, Option<E>)>),
    Pipe(Box<E>, Box<E>),
    Comma(Box<E>, Box<E>),
    Alt(Box<E>, Box<E>),
    Or(Box<E>, Box<E>),
    And(Box<E>, Box<E>),
    Bin(char, Box<E>, Box<E>),
    Cmp(&'static str, Box<E>, Box<E>),
    Neg(Box<E>),
    If(Vec<(E, E)>, Option<Box<E>>),
    As(Box<E>, String, Box<E>),
    Var(String),
    Call(String, Vec<E>),
    Try(Box<E>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct JqError(pub String);

type R<T> = Result<T, JqError>;

fn err<T>(m: impl Into<String>) -> R<T> {
    Err(JqError(m.into()))
}

#[derive(Debug, Clone, PartialEq)]
enum T {
    Dot,
    DotDot,
    Field(String),
    Str(String),
    Num(f64),
    Ident(String),
    Var(String),
    Sym(&'static str),
}

fn lex(s: &str) -> R<Vec<T>> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = vec![];
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '"' {
            i += 1;
            let mut st = String::new();
            loop {
                match c.get(i) {
                    None => return err(tr!("jq.unclosed")),
                    Some('"') => {
                        i += 1;
                        break;
                    }
                    Some('\\') => {
                        i += 1;
                        match c.get(i) {
                            Some('n') => st.push('\n'),
                            Some('t') => st.push('\t'),
                            Some('r') => st.push('\r'),
                            Some(x) => st.push(*x),
                            None => return err(tr!("jq.unclosed")),
                        }
                        i += 1;
                    }
                    Some(x) => {
                        st.push(*x);
                        i += 1;
                    }
                }
            }
            out.push(T::Str(st));
            continue;
        }
        if ch == '.' {
            if c.get(i + 1) == Some(&'.') {
                out.push(T::DotDot);
                i += 2;
                continue;
            }
            let st = i + 1;
            let mut j = st;
            while j < c.len() && (c[j].is_alphanumeric() || c[j] == '_') {
                j += 1;
            }
            if j > st && !c[st].is_ascii_digit() {
                out.push(T::Field(c[st..j].iter().collect()));
                i = j;
            } else if c.get(i + 1).is_some_and(|x| x.is_ascii_digit()) {
                // .5
                let mut j = i + 1;
                while j < c.len() && c[j].is_ascii_digit() {
                    j += 1;
                }
                let t: String = c[i..j].iter().collect();
                out.push(T::Num(t.parse().unwrap_or(0.0)));
                i = j;
            } else {
                out.push(T::Dot);
                i += 1;
            }
            continue;
        }
        if ch.is_ascii_digit() {
            let st = i;
            while i < c.len()
                && (c[i].is_ascii_digit()
                    || c[i] == '.'
                    || c[i] == 'e'
                    || c[i] == 'E'
                    || ((c[i] == '-' || c[i] == '+') && matches!(c[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            let t: String = c[st..i].iter().collect();
            out.push(T::Num(
                t.parse().map_err(|_| JqError(tr!("jq.number", t = t)))?,
            ));
            continue;
        }
        if ch == '$' {
            let st = i + 1;
            i += 1;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(T::Var(c[st..i].iter().collect()));
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let st = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push(T::Ident(c[st..i].iter().collect()));
            continue;
        }
        let two: String = c[i..(i + 2).min(c.len())].iter().collect();
        let sym2 = ["==", "!=", "<=", ">=", "//", "|="];
        if let Some(s) = sym2.iter().find(|s| **s == two) {
            out.push(T::Sym(s));
            i += 2;
            continue;
        }
        let sym1 = [
            "|", ",", "(", ")", "[", "]", "{", "}", ":", ";", "<", ">", "+", "-", "*", "/", "%",
            "?",
        ];
        match sym1.iter().find(|s| s.starts_with(ch)) {
            Some(s) => {
                out.push(T::Sym(s));
                i += 1;
            }
            None => return err(tr!("jq.char", c = ch)),
        }
    }
    Ok(out)
}

struct P {
    t: Vec<T>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&T> {
        self.t.get(self.i)
    }
    fn is(&self, s: &str) -> bool {
        matches!(self.peek(), Some(T::Sym(x)) if *x == s)
    }
    fn is_kw(&self, k: &str) -> bool {
        matches!(self.peek(), Some(T::Ident(x)) if x == k)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.is(s) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn eat_kw(&mut self, k: &str) -> bool {
        if self.is_kw(k) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> R<()> {
        if self.eat(s) {
            Ok(())
        } else {
            err(tr!("jq.expected", s = s))
        }
    }
    fn expect_kw(&mut self, k: &str) -> R<()> {
        if self.eat_kw(k) {
            Ok(())
        } else {
            err(tr!("jq.expected", s = k))
        }
    }

    fn pipe(&mut self) -> R<E> {
        let l = self.comma()?;
        if self.eat_kw("as") {
            let Some(T::Var(v)) = self.peek().cloned() else {
                return err(tr!("jq.expected", s = "$name"));
            };
            self.i += 1;
            self.expect("|")?;
            let body = self.pipe()?;
            return Ok(E::As(Box::new(l), v, Box::new(body)));
        }
        if self.eat("|") {
            let r = self.pipe()?;
            return Ok(E::Pipe(Box::new(l), Box::new(r)));
        }
        Ok(l)
    }

    fn comma(&mut self) -> R<E> {
        let mut l = self.alt()?;
        while self.eat(",") {
            let r = self.alt()?;
            l = E::Comma(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn alt(&mut self) -> R<E> {
        let l = self.or()?;
        if self.eat("//") {
            let r = self.alt()?;
            return Ok(E::Alt(Box::new(l), Box::new(r)));
        }
        Ok(l)
    }

    fn or(&mut self) -> R<E> {
        let mut l = self.and()?;
        while self.eat_kw("or") {
            let r = self.and()?;
            l = E::Or(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn and(&mut self) -> R<E> {
        let mut l = self.cmp()?;
        while self.eat_kw("and") {
            let r = self.cmp()?;
            l = E::And(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn cmp(&mut self) -> R<E> {
        let l = self.add()?;
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.eat(op) {
                let r = self.add()?;
                return Ok(E::Cmp(op, Box::new(l), Box::new(r)));
            }
        }
        Ok(l)
    }

    fn add(&mut self) -> R<E> {
        let mut l = self.mul()?;
        loop {
            let op = if self.eat("+") {
                '+'
            } else if self.eat("-") {
                '-'
            } else {
                return Ok(l);
            };
            let r = self.mul()?;
            l = E::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn mul(&mut self) -> R<E> {
        let mut l = self.unary()?;
        loop {
            let op = if self.eat("*") {
                '*'
            } else if self.eat("/") {
                '/'
            } else if self.eat("%") {
                '%'
            } else {
                return Ok(l);
            };
            let r = self.unary()?;
            l = E::Bin(op, Box::new(l), Box::new(r));
        }
    }

    fn unary(&mut self) -> R<E> {
        if self.eat("-") {
            return Ok(E::Neg(Box::new(self.postfix()?)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> R<E> {
        let mut e = self.term()?;
        loop {
            match self.peek().cloned() {
                Some(T::Field(f)) => {
                    self.i += 1;
                    let opt = self.eat("?");
                    e = E::Field(Box::new(e), f, opt);
                }
                Some(T::Dot)
                    if matches!(self.t.get(self.i + 1), Some(T::Str(_)) | Some(T::Sym("["))) =>
                {
                    self.i += 1;
                    if let Some(T::Str(s)) = self.peek().cloned() {
                        self.i += 1;
                        let opt = self.eat("?");
                        e = E::Field(Box::new(e), s, opt);
                    }
                }
                Some(T::Sym("[")) => {
                    self.i += 1;
                    e = self.bracket(e)?;
                }
                Some(T::Sym("?")) => {
                    self.i += 1;
                    e = E::Try(Box::new(e));
                }
                _ => return Ok(e),
            }
        }
    }

    /// Sau `[` của `e[…]`.
    fn bracket(&mut self, e: E) -> R<E> {
        if self.eat("]") {
            let opt = self.eat("?");
            return Ok(E::Iter(Box::new(e), opt));
        }
        if self.eat(":") {
            let b = self.pipe()?;
            self.expect("]")?;
            let opt = self.eat("?");
            return Ok(E::Slice(Box::new(e), None, Some(Box::new(b)), opt));
        }
        let a = self.pipe()?;
        if self.eat(":") {
            let b = if self.is("]") {
                None
            } else {
                Some(Box::new(self.pipe()?))
            };
            self.expect("]")?;
            let opt = self.eat("?");
            return Ok(E::Slice(Box::new(e), Some(Box::new(a)), b, opt));
        }
        self.expect("]")?;
        let opt = self.eat("?");
        Ok(E::Index(Box::new(e), Box::new(a), opt))
    }

    fn term(&mut self) -> R<E> {
        let Some(t) = self.peek().cloned() else {
            return err(tr!("jq.end"));
        };
        self.i += 1;
        Ok(match t {
            T::Dot => {
                if let Some(T::Str(s)) = self.peek().cloned() {
                    self.i += 1;
                    let opt = self.eat("?");
                    E::Field(Box::new(E::Identity), s, opt)
                } else if self.is("[") {
                    self.i += 1;
                    self.bracket(E::Identity)?
                } else {
                    E::Identity
                }
            }
            T::DotDot => E::Recurse,
            T::Field(f) => {
                let opt = self.eat("?");
                E::Field(Box::new(E::Identity), f, opt)
            }
            T::Str(s) => E::Lit(Value::String(s)),
            T::Num(n) => E::Lit(num(n)),
            T::Var(v) => E::Var(v),
            T::Sym("(") => {
                let e = self.pipe()?;
                self.expect(")")?;
                e
            }
            T::Sym("[") => {
                if self.eat("]") {
                    E::Arr(None)
                } else {
                    let e = self.pipe()?;
                    self.expect("]")?;
                    E::Arr(Some(Box::new(e)))
                }
            }
            T::Sym("{") => {
                let mut fields = vec![];
                if !self.eat("}") {
                    loop {
                        let key = match self.peek().cloned() {
                            Some(T::Ident(k)) => {
                                self.i += 1;
                                E::Lit(Value::String(k))
                            }
                            Some(T::Str(k)) => {
                                self.i += 1;
                                E::Lit(Value::String(k))
                            }
                            Some(T::Var(v)) => {
                                self.i += 1;
                                fields.push((E::Lit(Value::String(v.clone())), Some(E::Var(v))));
                                if self.eat(",") {
                                    continue;
                                }
                                self.expect("}")?;
                                break;
                            }
                            Some(T::Sym("(")) => {
                                self.i += 1;
                                let k = self.pipe()?;
                                self.expect(")")?;
                                k
                            }
                            _ => return err(tr!("jq.key")),
                        };
                        let val = if self.eat(":") {
                            Some(self.alt_no_comma()?)
                        } else {
                            None
                        };
                        fields.push((key, val));
                        if self.eat(",") {
                            continue;
                        }
                        self.expect("}")?;
                        break;
                    }
                }
                E::Obj(fields)
            }
            T::Ident(k) => match k.as_str() {
                "true" => E::Lit(Value::Bool(true)),
                "false" => E::Lit(Value::Bool(false)),
                "null" => E::Lit(Value::Null),
                "if" => {
                    let mut arms = vec![];
                    let c = self.pipe()?;
                    self.expect_kw("then")?;
                    let t = self.pipe()?;
                    arms.push((c, t));
                    let mut els = None;
                    loop {
                        if self.eat_kw("elif") {
                            let c = self.pipe()?;
                            self.expect_kw("then")?;
                            let t = self.pipe()?;
                            arms.push((c, t));
                        } else if self.eat_kw("else") {
                            els = Some(Box::new(self.pipe()?));
                        } else {
                            self.expect_kw("end")?;
                            break;
                        }
                    }
                    E::If(arms, els)
                }
                _ => {
                    let mut args = vec![];
                    if self.eat("(") {
                        loop {
                            args.push(self.pipe()?);
                            if self.eat(";") {
                                continue;
                            }
                            self.expect(")")?;
                            break;
                        }
                    }
                    E::Call(k, args)
                }
            },
            T::Sym(s) => return err(tr!("jq.unexpected", s = s)),
        })
    }

    /// Giá trị trong `{k: v}`: không có dấu phẩy ở mức này.
    fn alt_no_comma(&mut self) -> R<E> {
        let l = self.alt()?;
        if self.eat("|") {
            let r = self.alt_no_comma()?;
            return Ok(E::Pipe(Box::new(l), Box::new(r)));
        }
        Ok(l)
    }
}

fn num(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        Value::Number((n as i64).into())
    } else {
        Number::from_f64(n)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

/// Thứ tự của jq: null < false < true < số < chuỗi < mảng < object.
fn order(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn rank(v: &Value) -> u8 {
        match v {
            Value::Null => 0,
            Value::Bool(false) => 1,
            Value::Bool(true) => 2,
            Value::Number(_) => 3,
            Value::String(_) => 4,
            Value::Array(_) => 5,
            Value::Object(_) => 6,
        }
    }
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x
            .as_f64()
            .partial_cmp(&y.as_f64())
            .unwrap_or(Ordering::Equal),
        (Value::String(x), Value::String(y)) => x.cmp(y),
        (Value::Array(x), Value::Array(y)) => {
            for (p, q) in x.iter().zip(y) {
                let o = order(p, q);
                if o != Ordering::Equal {
                    return o;
                }
            }
            x.len().cmp(&y.len())
        }
        (Value::Object(x), Value::Object(y)) => {
            let mut kx: Vec<_> = x.keys().collect();
            let mut ky: Vec<_> = y.keys().collect();
            kx.sort();
            ky.sort();
            kx.cmp(&ky).then_with(|| {
                for k in kx {
                    let o = order(&x[k], &y[k]);
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                Ordering::Equal
            })
        }
        _ => rank(a).cmp(&rank(b)),
    }
}

struct Ctx {
    vars: Vec<(String, Value)>,
    steps: usize,
}

const MAX_STEPS: usize = 50_000_000;

impl Ctx {
    fn var(&self, n: &str) -> R<Value> {
        self.vars
            .iter()
            .rev()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.clone())
            .ok_or_else(|| JqError(tr!("jq.var", v = n)))
    }

    fn one(&mut self, e: &E, v: &Value) -> R<Value> {
        self.eval(e, v)?
            .into_iter()
            .next()
            .ok_or_else(|| JqError(tr!("jq.empty")))
    }

    fn eval(&mut self, e: &E, v: &Value) -> R<Vec<Value>> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return err(tr!("jq.too_long"));
        }
        Ok(match e {
            E::Identity => vec![v.clone()],
            E::Recurse => {
                let mut out = vec![];
                fn walk(v: &Value, out: &mut Vec<Value>) {
                    out.push(v.clone());
                    match v {
                        Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
                        Value::Object(o) => o.values().for_each(|x| walk(x, out)),
                        _ => {}
                    }
                }
                walk(v, &mut out);
                out
            }
            E::Field(base, k, opt) => {
                let mut out = vec![];
                for b in self.eval(base, v)? {
                    match b {
                        Value::Object(o) => out.push(o.get(k).cloned().unwrap_or(Value::Null)),
                        Value::Null => out.push(Value::Null),
                        other => {
                            if !opt {
                                return err(tr!("jq.index", t = type_name(&other), k = k));
                            }
                        }
                    }
                }
                out
            }
            E::Index(base, idx, opt) => {
                let mut out = vec![];
                for b in self.eval(base, v)? {
                    for i in self.eval(idx, v)? {
                        match (&b, &i) {
                            (Value::Array(a), Value::Number(n)) => {
                                let n = n.as_f64().unwrap_or(0.0) as i64;
                                let n = if n < 0 { a.len() as i64 + n } else { n };
                                out.push(
                                    a.get(n as usize)
                                        .cloned()
                                        .filter(|_| n >= 0)
                                        .unwrap_or(Value::Null),
                                );
                            }
                            (Value::Object(o), Value::String(k)) => {
                                out.push(o.get(k).cloned().unwrap_or(Value::Null))
                            }
                            (Value::Null, _) => out.push(Value::Null),
                            _ => {
                                if !opt {
                                    return err(tr!(
                                        "jq.index",
                                        t = type_name(&b),
                                        k = i.to_string()
                                    ));
                                }
                            }
                        }
                    }
                }
                out
            }
            E::Slice(base, a, b, opt) => {
                let mut out = vec![];
                for x in self.eval(base, v)? {
                    let len = match &x {
                        Value::Array(a) => a.len(),
                        Value::String(s) => s.chars().count(),
                        Value::Null => {
                            out.push(Value::Null);
                            continue;
                        }
                        _ => {
                            if *opt {
                                continue;
                            }
                            return err(tr!("jq.slice", t = type_name(&x)));
                        }
                    } as i64;
                    let norm = |n: i64| if n < 0 { (len + n).max(0) } else { n.min(len) };
                    let s = match a {
                        Some(e) => norm(f(&self.one(e, v)?).unwrap_or(0.0) as i64),
                        None => 0,
                    };
                    let t = match b {
                        Some(e) => norm(f(&self.one(e, v)?).unwrap_or(len as f64) as i64),
                        None => len,
                    };
                    let t = t.max(s);
                    out.push(match x {
                        Value::Array(a) => Value::Array(a[s as usize..t as usize].to_vec()),
                        Value::String(st) => Value::String(
                            st.chars().skip(s as usize).take((t - s) as usize).collect(),
                        ),
                        _ => Value::Null,
                    });
                }
                out
            }
            E::Iter(base, opt) => {
                let mut out = vec![];
                for b in self.eval(base, v)? {
                    match b {
                        Value::Array(a) => out.extend(a),
                        Value::Object(o) => out.extend(o.into_iter().map(|(_, x)| x)),
                        other => {
                            if !opt {
                                return err(tr!("jq.iter", t = type_name(&other)));
                            }
                        }
                    }
                }
                out
            }
            E::Lit(x) => vec![x.clone()],
            E::Arr(None) => vec![Value::Array(vec![])],
            E::Arr(Some(e)) => vec![Value::Array(self.eval(e, v)?)],
            E::Obj(fields) => {
                let mut objs = vec![Map::new()];
                for (k, val) in fields {
                    let keys = self.eval(k, v)?;
                    let mut next = vec![];
                    for key in keys {
                        let Value::String(ks) = key else {
                            return err(tr!("jq.obj_key"));
                        };
                        let vals = match val {
                            Some(e) => self.eval(e, v)?,
                            None => vec![match v {
                                Value::Object(o) => o.get(&ks).cloned().unwrap_or(Value::Null),
                                _ => Value::Null,
                            }],
                        };
                        for o in &objs {
                            for x in &vals {
                                let mut o = o.clone();
                                o.insert(ks.clone(), x.clone());
                                next.push(o);
                            }
                        }
                    }
                    objs = next;
                }
                objs.into_iter().map(Value::Object).collect()
            }
            E::Pipe(a, b) => {
                let mut out = vec![];
                for x in self.eval(a, v)? {
                    out.extend(self.eval(b, &x)?);
                }
                out
            }
            E::Comma(a, b) => {
                let mut out = self.eval(a, v)?;
                out.extend(self.eval(b, v)?);
                out
            }
            E::Alt(a, b) => {
                let l: Vec<Value> = self
                    .eval(a, v)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(truthy)
                    .collect();
                if l.is_empty() { self.eval(b, v)? } else { l }
            }
            E::Or(a, b) => {
                let x = truthy(&self.one(a, v)?);
                vec![Value::Bool(x || truthy(&self.one(b, v)?))]
            }
            E::And(a, b) => {
                let x = truthy(&self.one(a, v)?);
                vec![Value::Bool(x && truthy(&self.one(b, v)?))]
            }
            E::Cmp(op, a, b) => {
                let mut out = vec![];
                for y in self.eval(b, v)? {
                    for x in self.eval(a, v)? {
                        let o = order(&x, &y);
                        use std::cmp::Ordering::*;
                        out.push(Value::Bool(match *op {
                            "==" => o == Equal,
                            "!=" => o != Equal,
                            "<" => o == Less,
                            "<=" => o != Greater,
                            ">" => o == Greater,
                            _ => o != Less,
                        }));
                    }
                }
                out
            }
            E::Neg(a) => {
                let mut out = vec![];
                for x in self.eval(a, v)? {
                    match f(&x) {
                        Some(n) => out.push(num(-n)),
                        None => return err(tr!("jq.neg", t = type_name(&x))),
                    }
                }
                out
            }
            E::Bin(op, a, b) => {
                let mut out = vec![];
                for y in self.eval(b, v)? {
                    for x in self.eval(a, v)? {
                        out.push(arith(*op, x, y.clone())?);
                    }
                }
                out
            }
            E::If(arms, els) => {
                for (c, t) in arms {
                    if truthy(&self.one(c, v)?) {
                        return self.eval(t, v);
                    }
                }
                match els {
                    Some(e) => self.eval(e, v)?,
                    None => vec![v.clone()],
                }
            }
            E::As(src, name, body) => {
                let mut out = vec![];
                for x in self.eval(src, v)? {
                    self.vars.push((name.clone(), x));
                    let r = self.eval(body, v);
                    self.vars.pop();
                    out.extend(r?);
                }
                out
            }
            E::Var(n) => vec![self.var(n)?],
            E::Try(a) => self.eval(a, v).unwrap_or_default(),
            E::Call(name, args) => self.call(name, args, v)?,
        })
    }

    fn call(&mut self, name: &str, args: &[E], v: &Value) -> R<Vec<Value>> {
        let s = |x: &Value| x.as_str().map(|s| s.to_string());
        let need_str = |x: &Value| -> R<String> {
            s(x).ok_or_else(|| JqError(tr!("jq.need", f = name, t = "string")))
        };
        Ok(match (name, args.len()) {
            ("empty", 0) => vec![],
            ("not", 0) => vec![Value::Bool(!truthy(v))],
            ("length", 0) => vec![match v {
                Value::Array(a) => num(a.len() as f64),
                Value::Object(o) => num(o.len() as f64),
                Value::String(st) => num(st.chars().count() as f64),
                Value::Number(n) => num(n.as_f64().unwrap_or(0.0).abs()),
                Value::Null => num(0.0),
                Value::Bool(_) => return err(tr!("jq.length")),
            }],
            ("keys", 0) | ("keys_unsorted", 0) => vec![match v {
                Value::Object(o) => {
                    let mut k: Vec<String> = o.keys().cloned().collect();
                    if name == "keys" {
                        k.sort();
                    }
                    Value::Array(k.into_iter().map(Value::String).collect())
                }
                Value::Array(a) => Value::Array((0..a.len()).map(|i| num(i as f64)).collect()),
                _ => return err(tr!("jq.need", f = name, t = "object")),
            }],
            ("values", 0) => self.eval(&E::Iter(Box::new(E::Identity), false), v)?,
            ("type", 0) => vec![Value::String(type_name(v).into())],
            ("map", 1) => {
                let items = self.eval(&E::Iter(Box::new(E::Identity), false), v)?;
                let mut out = vec![];
                for x in items {
                    out.extend(self.eval(&args[0], &x)?);
                }
                vec![Value::Array(out)]
            }
            ("map_values", 1) => vec![match v {
                Value::Object(o) => {
                    let mut m = Map::new();
                    for (k, x) in o {
                        if let Some(y) = self.eval(&args[0], x)?.into_iter().next() {
                            m.insert(k.clone(), y);
                        }
                    }
                    Value::Object(m)
                }
                Value::Array(a) => {
                    let mut out = vec![];
                    for x in a {
                        if let Some(y) = self.eval(&args[0], x)?.into_iter().next() {
                            out.push(y);
                        }
                    }
                    Value::Array(out)
                }
                _ => return err(tr!("jq.need", f = name, t = "object")),
            }],
            ("select", 1) => {
                let mut out = vec![];
                for c in self.eval(&args[0], v)? {
                    if truthy(&c) {
                        out.push(v.clone());
                    }
                }
                out
            }
            ("has", 1) => {
                let k = self.one(&args[0], v)?;
                vec![Value::Bool(match (v, &k) {
                    (Value::Object(o), Value::String(k)) => o.contains_key(k),
                    (Value::Array(a), Value::Number(n)) => {
                        (n.as_f64().unwrap_or(-1.0) as usize) < a.len()
                    }
                    _ => return err(tr!("jq.need", f = name, t = "object")),
                })]
            }
            ("sort", 0)
            | ("sort_by", 1)
            | ("group_by", 1)
            | ("unique", 0)
            | ("unique_by", 1)
            | ("min", 0)
            | ("max", 0)
            | ("min_by", 1)
            | ("max_by", 1) => {
                let Value::Array(a) = v else {
                    return err(tr!("jq.need", f = name, t = "array"));
                };
                let mut keyed = vec![];
                for x in a {
                    let k = if args.is_empty() {
                        x.clone()
                    } else {
                        Value::Array(self.eval(&args[0], x)?)
                    };
                    keyed.push((k, x.clone()));
                }
                keyed.sort_by(|p, q| order(&p.0, &q.0));
                match name {
                    "sort" | "sort_by" => {
                        vec![Value::Array(keyed.into_iter().map(|p| p.1).collect())]
                    }
                    "group_by" => {
                        let mut groups: Vec<Value> = vec![];
                        let mut last: Option<Value> = None;
                        for (k, x) in keyed {
                            if last.as_ref().is_some_and(|l| order(l, &k).is_eq()) {
                                if let Some(Value::Array(g)) = groups.last_mut() {
                                    g.push(x);
                                }
                            } else {
                                groups.push(Value::Array(vec![x]));
                                last = Some(k);
                            }
                        }
                        vec![Value::Array(groups)]
                    }
                    "unique" | "unique_by" => {
                        keyed.dedup_by(|p, q| order(&p.0, &q.0).is_eq());
                        vec![Value::Array(keyed.into_iter().map(|p| p.1).collect())]
                    }
                    "min" | "min_by" => vec![keyed.into_iter().next().map_or(Value::Null, |p| p.1)],
                    _ => vec![keyed.into_iter().last().map_or(Value::Null, |p| p.1)],
                }
            }
            ("add", 0) => {
                let items = self.eval(&E::Iter(Box::new(E::Identity), false), v)?;
                let mut acc = Value::Null;
                for x in items {
                    acc = if acc.is_null() {
                        x
                    } else {
                        arith('+', acc, x)?
                    };
                }
                vec![acc]
            }
            ("first", 0) => vec![self.one(
                &E::Index(Box::new(E::Identity), Box::new(E::Lit(num(0.0))), false),
                v,
            )?],
            ("last", 0) => vec![self.one(
                &E::Index(Box::new(E::Identity), Box::new(E::Lit(num(-1.0))), false),
                v,
            )?],
            ("first", 1) => self.eval(&args[0], v)?.into_iter().take(1).collect(),
            ("last", 1) => self
                .eval(&args[0], v)?
                .into_iter()
                .last()
                .into_iter()
                .collect(),
            ("limit", 2) => {
                let n = f(&self.one(&args[0], v)?).unwrap_or(0.0) as usize;
                self.eval(&args[1], v)?.into_iter().take(n).collect()
            }
            ("reverse", 0) => vec![match v {
                Value::Array(a) => Value::Array(a.iter().rev().cloned().collect()),
                Value::String(st) => Value::String(st.chars().rev().collect()),
                Value::Null => Value::Array(vec![]),
                _ => return err(tr!("jq.need", f = name, t = "array")),
            }],
            ("to_entries", 0) => vec![match v {
                Value::Object(o) => Value::Array(
                    o.iter()
                        .map(|(k, x)| {
                            let mut m = Map::new();
                            m.insert("key".into(), Value::String(k.clone()));
                            m.insert("value".into(), x.clone());
                            Value::Object(m)
                        })
                        .collect(),
                ),
                _ => return err(tr!("jq.need", f = name, t = "object")),
            }],
            ("from_entries", 0) => {
                let Value::Array(a) = v else {
                    return err(tr!("jq.need", f = name, t = "array"));
                };
                let mut m = Map::new();
                for e in a {
                    let k = e
                        .get("key")
                        .or_else(|| e.get("k"))
                        .or_else(|| e.get("name"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let k = match k {
                        Value::String(st) => st,
                        other => other.to_string(),
                    };
                    m.insert(
                        k,
                        e.get("value")
                            .or_else(|| e.get("v"))
                            .cloned()
                            .unwrap_or(Value::Null),
                    );
                }
                vec![Value::Object(m)]
            }
            ("with_entries", 1) => {
                let entries = self.call("to_entries", &[], v)?;
                let mapped = self.call("map", args, &entries[0])?;
                self.call("from_entries", &[], &mapped[0])?
            }
            ("tostring", 0) => vec![Value::String(match v {
                Value::String(st) => st.clone(),
                o => o.to_string(),
            })],
            ("tojson", 0) => vec![Value::String(v.to_string())],
            ("fromjson", 0) => {
                vec![serde_json::from_str(&need_str(v)?).map_err(|e| JqError(e.to_string()))?]
            }
            ("tonumber", 0) => vec![match v {
                Value::Number(_) => v.clone(),
                Value::String(st) => num(st
                    .trim()
                    .parse()
                    .map_err(|_| JqError(tr!("jq.number", t = st)))?),
                _ => return err(tr!("jq.need", f = name, t = "string")),
            }],
            ("ascii_downcase", 0) => vec![Value::String(need_str(v)?.to_lowercase())],
            ("ascii_upcase", 0) => vec![Value::String(need_str(v)?.to_uppercase())],
            ("test", 1) | ("test", 2) => {
                let re = need_str(&self.one(&args[0], v)?)?;
                let flags = if args.len() == 2 {
                    s(&self.one(&args[1], v)?).unwrap_or_default()
                } else {
                    String::new()
                };
                let r = regex::RegexBuilder::new(&re)
                    .case_insensitive(flags.contains('i'))
                    .build()
                    .map_err(|e| JqError(e.to_string()))?;
                vec![Value::Bool(r.is_match(&need_str(v)?))]
            }
            ("contains", 1) => {
                let x = self.one(&args[0], v)?;
                vec![Value::Bool(contains(v, &x))]
            }
            ("startswith", 1) => vec![Value::Bool(
                need_str(v)?.starts_with(&need_str(&self.one(&args[0], v)?)?),
            )],
            ("endswith", 1) => vec![Value::Bool(
                need_str(v)?.ends_with(&need_str(&self.one(&args[0], v)?)?),
            )],
            ("ltrimstr", 1) => {
                let p = self.one(&args[0], v)?;
                vec![match (v, p) {
                    (Value::String(st), Value::String(p)) => {
                        Value::String(st.strip_prefix(&p).unwrap_or(st).to_string())
                    }
                    _ => v.clone(),
                }]
            }
            ("rtrimstr", 1) => {
                let p = self.one(&args[0], v)?;
                vec![match (v, p) {
                    (Value::String(st), Value::String(p)) => {
                        Value::String(st.strip_suffix(&p).unwrap_or(st).to_string())
                    }
                    _ => v.clone(),
                }]
            }
            ("split", 1) => {
                let sep = need_str(&self.one(&args[0], v)?)?;
                vec![Value::Array(
                    need_str(v)?
                        .split(&sep)
                        .map(|x| Value::String(x.into()))
                        .collect(),
                )]
            }
            ("join", 1) => {
                let sep = need_str(&self.one(&args[0], v)?)?;
                let Value::Array(a) = v else {
                    return err(tr!("jq.need", f = name, t = "array"));
                };
                let parts: Vec<String> = a
                    .iter()
                    .map(|x| match x {
                        Value::String(st) => st.clone(),
                        Value::Null => String::new(),
                        o => o.to_string(),
                    })
                    .collect();
                vec![Value::String(parts.join(&sep))]
            }
            ("range", 1) | ("range", 2) => {
                let (a, b) = if args.len() == 1 {
                    (0.0, f(&self.one(&args[0], v)?).unwrap_or(0.0))
                } else {
                    (
                        f(&self.one(&args[0], v)?).unwrap_or(0.0),
                        f(&self.one(&args[1], v)?).unwrap_or(0.0),
                    )
                };
                if b - a > 10_000_000.0 {
                    return err(tr!("jq.too_long"));
                }
                let mut out = vec![];
                let mut x = a;
                while x < b {
                    out.push(num(x));
                    x += 1.0;
                }
                out
            }
            ("flatten", 0) | ("flatten", 1) => {
                let depth = if args.is_empty() {
                    1e9
                } else {
                    f(&self.one(&args[0], v)?).unwrap_or(1.0)
                };
                fn flat(a: &[Value], d: f64, out: &mut Vec<Value>) {
                    for x in a {
                        match x {
                            Value::Array(b) if d > 0.0 => flat(b, d - 1.0, out),
                            o => out.push(o.clone()),
                        }
                    }
                }
                let Value::Array(a) = v else {
                    return err(tr!("jq.need", f = name, t = "array"));
                };
                let mut out = vec![];
                flat(a, depth, &mut out);
                vec![Value::Array(out)]
            }
            ("any", 0) | ("all", 0) => {
                let Value::Array(a) = v else {
                    return err(tr!("jq.need", f = name, t = "array"));
                };
                vec![Value::Bool(if name == "any" {
                    a.iter().any(truthy)
                } else {
                    a.iter().all(truthy)
                })]
            }
            ("any", 1) | ("all", 1) => {
                let items = self.eval(&E::Iter(Box::new(E::Identity), false), v)?;
                let mut res = name == "all";
                for x in items {
                    let t = truthy(&self.one(&args[0], &x)?);
                    if name == "any" && t {
                        res = true;
                        break;
                    }
                    if name == "all" && !t {
                        res = false;
                        break;
                    }
                }
                vec![Value::Bool(res)]
            }
            ("floor" | "ceil" | "round" | "sqrt" | "abs", 0) => {
                let n = f(v).ok_or_else(|| JqError(tr!("jq.need", f = name, t = "number")))?;
                vec![num(match name {
                    "floor" => n.floor(),
                    "ceil" => n.ceil(),
                    "round" => n.round(),
                    "sqrt" => n.sqrt(),
                    _ => n.abs(),
                })]
            }
            ("paths", 0) | ("leaf_paths", 0) => {
                let mut out = vec![];
                fn walk(v: &Value, p: &mut Vec<Value>, leaf: bool, out: &mut Vec<Value>) {
                    match v {
                        Value::Array(a) => {
                            for (i, x) in a.iter().enumerate() {
                                p.push(num(i as f64));
                                if !leaf || !matches!(x, Value::Array(_) | Value::Object(_)) {
                                    out.push(Value::Array(p.clone()));
                                }
                                walk(x, p, leaf, out);
                                p.pop();
                            }
                        }
                        Value::Object(o) => {
                            for (k, x) in o {
                                p.push(Value::String(k.clone()));
                                if !leaf || !matches!(x, Value::Array(_) | Value::Object(_)) {
                                    out.push(Value::Array(p.clone()));
                                }
                                walk(x, p, leaf, out);
                                p.pop();
                            }
                        }
                        _ => {}
                    }
                }
                walk(v, &mut vec![], name == "leaf_paths", &mut out);
                out
            }
            ("getpath", 1) => {
                let p = self.one(&args[0], v)?;
                let Value::Array(p) = p else {
                    return err(tr!("jq.need", f = name, t = "array"));
                };
                let mut cur = v.clone();
                for k in p {
                    cur = match (&cur, &k) {
                        (Value::Object(o), Value::String(k)) => {
                            o.get(k).cloned().unwrap_or(Value::Null)
                        }
                        (Value::Array(a), Value::Number(n)) => a
                            .get(n.as_f64().unwrap_or(0.0) as usize)
                            .cloned()
                            .unwrap_or(Value::Null),
                        _ => Value::Null,
                    };
                }
                vec![cur]
            }
            ("del", 1) => {
                // del(.a), del(.a.b), del(.[0]): đường dẫn đơn
                let mut path = vec![];
                if !simple_path(&args[0], &mut path) {
                    return err(tr!("jq.del"));
                }
                let mut out = v.clone();
                delete(&mut out, &path);
                vec![out]
            }
            ("error", _) => {
                return err(match args.first() {
                    Some(e) => s(&self.one(e, v)?).unwrap_or_default(),
                    None => v.to_string(),
                });
            }
            _ => return err(tr!("jq.func", f = format!("{name}/{}", args.len()))),
        })
    }
}

fn simple_path(e: &E, out: &mut Vec<Value>) -> bool {
    match e {
        E::Identity => true,
        E::Field(b, k, _) => {
            simple_path(b, out) && {
                out.push(Value::String(k.clone()));
                true
            }
        }
        E::Index(b, i, _) => match &**i {
            E::Lit(x) => {
                simple_path(b, out) && {
                    out.push(x.clone());
                    true
                }
            }
            _ => false,
        },
        _ => false,
    }
}

fn delete(v: &mut Value, path: &[Value]) {
    let Some((last, head)) = path.split_last() else {
        *v = Value::Null;
        return;
    };
    let mut cur = v;
    for k in head {
        cur = match (cur, k) {
            (Value::Object(o), Value::String(k)) => match o.get_mut(k) {
                Some(x) => x,
                None => return,
            },
            (Value::Array(a), Value::Number(n)) => {
                match a.get_mut(n.as_f64().unwrap_or(0.0) as usize) {
                    Some(x) => x,
                    None => return,
                }
            }
            _ => return,
        };
    }
    match (cur, last) {
        (Value::Object(o), Value::String(k)) => {
            o.shift_remove(k);
        }
        (Value::Array(a), Value::Number(n)) => {
            let n = n.as_f64().unwrap_or(0.0) as i64;
            let n = if n < 0 { a.len() as i64 + n } else { n };
            if n >= 0 && (n as usize) < a.len() {
                a.remove(n as usize);
            }
        }
        _ => {}
    }
}

fn contains(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(x), Value::String(y)) => x.contains(y.as_str()),
        (Value::Array(x), Value::Array(y)) => y.iter().all(|q| x.iter().any(|p| contains(p, q))),
        (Value::Object(x), Value::Object(y)) => y
            .iter()
            .all(|(k, q)| x.get(k).is_some_and(|p| contains(p, q))),
        _ => a == b,
    }
}

fn arith(op: char, x: Value, y: Value) -> R<Value> {
    Ok(match (op, x, y) {
        ('+', Value::Null, b) => b,
        ('+', a, Value::Null) => a,
        ('+', Value::Number(a), Value::Number(b)) => {
            num(a.as_f64().unwrap_or(0.0) + b.as_f64().unwrap_or(0.0))
        }
        ('+', Value::String(a), Value::String(b)) => Value::String(a + &b),
        ('+', Value::Array(mut a), Value::Array(b)) => {
            a.extend(b);
            Value::Array(a)
        }
        ('+', Value::Object(mut a), Value::Object(b)) => {
            a.extend(b);
            Value::Object(a)
        }
        ('-', Value::Number(a), Value::Number(b)) => {
            num(a.as_f64().unwrap_or(0.0) - b.as_f64().unwrap_or(0.0))
        }
        ('-', Value::Array(a), Value::Array(b)) => {
            Value::Array(a.into_iter().filter(|x| !b.contains(x)).collect())
        }
        ('*', Value::Number(a), Value::Number(b)) => {
            num(a.as_f64().unwrap_or(0.0) * b.as_f64().unwrap_or(0.0))
        }
        ('/', Value::Number(a), Value::Number(b)) => {
            let d = b.as_f64().unwrap_or(0.0);
            if d == 0.0 {
                return err(tr!("jq.div0"));
            }
            num(a.as_f64().unwrap_or(0.0) / d)
        }
        ('/', Value::String(a), Value::String(b)) => {
            Value::Array(a.split(&b).map(|x| Value::String(x.into())).collect())
        }
        ('%', Value::Number(a), Value::Number(b)) => {
            let d = b.as_f64().unwrap_or(0.0) as i64;
            if d == 0 {
                return err(tr!("jq.div0"));
            }
            num((a.as_f64().unwrap_or(0.0) as i64 % d) as f64)
        }
        (op, a, b) => {
            return err(tr!(
                "jq.arith",
                op = op,
                a = type_name(&a),
                b = type_name(&b)
            ));
        }
    })
}

/// Chạy bộ lọc `q` trên `input`; mỗi kết quả là một giá trị.
pub fn run(q: &str, input: &Value) -> Result<Vec<Value>, JqError> {
    let toks = lex(q)?;
    if toks.is_empty() {
        return Ok(vec![input.clone()]);
    }
    let mut p = P { t: toks, i: 0 };
    let e = p.pipe()?;
    if p.i < p.t.len() {
        return err(tr!("jq.trailing"));
    }
    let mut c = Ctx {
        vars: vec![("__root".into(), input.clone())],
        steps: 0,
    };
    c.eval(&e, input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn q(f: &str, v: Value) -> Vec<Value> {
        run(f, &v).unwrap_or_else(|e| panic!("{f}: {e:?}"))
    }

    #[test]
    fn paths_and_pipes() {
        let v = json!({"users": [{"name": "Lan", "age": 30, "tags": ["a"]}, {"name": "Minh", "age": 17, "tags": []}]});
        assert_eq!(q(".users[0].name", v.clone()), [json!("Lan")]);
        assert_eq!(q(".users[-1].age", v.clone()), [json!(17)]);
        assert_eq!(
            q(".users[] | .name", v.clone()),
            [json!("Lan"), json!("Minh")]
        );
        assert_eq!(
            q("[.users[] | select(.age >= 18) | .name]", v.clone()),
            [json!(["Lan"])]
        );
        assert_eq!(
            q(".users | map({name, adult: (.age > 18)})", v.clone()),
            [json!([{"name": "Lan", "adult": true}, {"name": "Minh", "adult": false}])]
        );
        assert_eq!(q(".users | length", v.clone()), [json!(2)]);
        assert_eq!(q(".users | map(.age) | add", v.clone()), [json!(47)]);
        assert_eq!(
            q(".users | sort_by(.age) | .[0].name", v.clone()),
            [json!("Minh")]
        );
        assert_eq!(q(".missing // \"none\"", v.clone()), [json!("none")]);
        assert_eq!(
            q(".users[0] | keys", v.clone()),
            [json!(["age", "name", "tags"])]
        );
        assert_eq!(
            q(".users[] | .name as $n | .age | {($n): .}", v.clone()),
            [json!({"Lan": 30}), json!({"Minh": 17})]
        );
        assert_eq!(
            q(
                "[.users[] | if .age > 18 then \"A\" elif .age > 10 then \"B\" else \"C\" end]",
                v.clone()
            ),
            [json!(["A", "B"])]
        );
        assert!(
            run("[..|numbers]", &json!(1)).is_err(),
            "unknown function is an error"
        );
    }

    #[test]
    fn builtins() {
        assert_eq!(
            q("to_entries | map(.key)", json!({"b": 1, "a": 2})),
            [json!(["b", "a"])]
        );
        assert_eq!(
            q("with_entries(select(.value > 1))", json!({"a": 5, "b": 1})),
            [json!({"a": 5})]
        );
        assert_eq!(q("[range(3)]", json!(null)), [json!([0, 1, 2])]);
        assert_eq!(
            q(
                "group_by(.k) | map(length)",
                json!([{"k": 1}, {"k": 2}, {"k": 1}])
            ),
            [json!([2, 1])]
        );
        assert_eq!(
            q("split(\",\") | join(\"-\")", json!("a,b,c")),
            [json!("a-b-c")]
        );
        assert_eq!(q("test(\"^l\"; \"i\")", json!("Lan")), [json!(true)]);
        assert_eq!(
            q("del(.a.b)", json!({"a": {"b": 1, "c": 2}})),
            [json!({"a": {"c": 2}})]
        );
        assert_eq!(q(".[2:4]", json!([0, 1, 2, 3, 4])), [json!([2, 3])]);
        assert_eq!(q("unique", json!([3, 1, 3])), [json!([1, 3])]);
        assert_eq!(q("[paths] | length", json!({"a": [1, 2]})), [json!(3)]);
        assert_eq!(
            q("contains({a: [1]})", json!({"a": [1, 2], "b": 0})),
            [json!(true)]
        );
    }

    #[test]
    fn errors() {
        assert!(run(".a[", &json!({})).is_err());
        assert!(run("nope(1)", &json!({})).is_err());
        assert!(run(".a.b", &json!({"a": 5})).is_err());
        assert_eq!(run(".a.b?", &json!({"a": 5})).unwrap(), Vec::<Value>::new());
    }
}
