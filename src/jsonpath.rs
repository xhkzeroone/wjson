//! JSONPath (RFC 9535 và cú pháp Goessner quen thuộc) chạy thẳng trên tài liệu đã parse:
//! `$.store.book[*].author`, `$..price`, `$.items[-1]`, `$[0:10:2]`, `$['a b']`,
//! `$.books[?(@.price < 10 && @.tags[0] == 'x')]`, `?(@.name =~ /^L/i)`, `length(@.tags) > 2`,
//! `match(@.id, 'a.*')`, `search(...)`, `count(...)`.

use regex::Regex;
use w11ui::json::{Doc, Kind};

#[derive(Debug, Clone)]
enum Seg {
    Child(Vec<Sel>),
    Desc(Vec<Sel>),
}

#[derive(Debug, Clone)]
enum Sel {
    Name(String),
    Index(i64),
    Slice(Option<i64>, Option<i64>, Option<i64>),
    Wild,
    Filter(Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
enum Expr {
    Or(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Cmp(Op, Box<Expr>, Box<Expr>),
    Re(Box<Expr>, Regex),
    Path(bool, Vec<Seg>),
    Lit(Lit),
    Func(String, Vec<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
enum Lit {
    Num(f64),
    Str(String),
    Bool(bool),
    Null,
}

#[derive(Debug, Clone)]
pub struct Query {
    segs: Vec<Seg>,
}

/// Lỗi cú pháp: vị trí (ký tự) và lý do.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryError {
    pub at: usize,
    pub msg: String,
}

struct P<'a> {
    s: &'a [char],
    i: usize,
}

type R<T> = Result<T, QueryError>;

impl P<'_> {
    fn err<T>(&self, msg: impl Into<String>) -> R<T> {
        Err(QueryError {
            at: self.i,
            msg: msg.into(),
        })
    }
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: char) -> bool {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn eat_str(&mut self, t: &str) -> bool {
        self.ws();
        let cs: Vec<char> = t.chars().collect();
        if self.s[self.i..].starts_with(&cs) {
            self.i += cs.len();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: char) -> R<()> {
        if self.eat(c) {
            Ok(())
        } else {
            self.err(tr!("query.expected", c = c))
        }
    }

    fn name(&mut self) -> String {
        let st = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '-')
        {
            self.i += 1;
        }
        self.s[st..self.i].iter().collect()
    }

    fn string(&mut self) -> R<String> {
        let q = self.peek().unwrap();
        self.i += 1;
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return self.err(tr!("query.unclosed")),
                Some(c) if c == q => {
                    self.i += 1;
                    return Ok(out);
                }
                Some('\\') => {
                    self.i += 1;
                    match self.peek() {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some(c) => out.push(c),
                        None => return self.err(tr!("query.unclosed")),
                    }
                    self.i += 1;
                }
                Some(c) => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn int(&mut self) -> Option<i64> {
        self.ws();
        let st = self.i;
        if self.peek() == Some('-') {
            self.i += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        let t: String = self.s[st..self.i].iter().collect();
        match t.parse() {
            Ok(v) => Some(v),
            Err(_) => {
                self.i = st;
                None
            }
        }
    }

    fn segments(&mut self, in_filter: bool) -> R<Vec<Seg>> {
        let mut segs = vec![];
        loop {
            self.ws();
            if self.eat_str("..") {
                if self.peek() == Some('[') {
                    self.i += 1;
                    segs.push(Seg::Desc(self.bracket()?));
                } else if self.peek() == Some('*') {
                    self.i += 1;
                    segs.push(Seg::Desc(vec![Sel::Wild]));
                } else {
                    let n = self.name();
                    if n.is_empty() {
                        return self.err(tr!("query.name"));
                    }
                    segs.push(Seg::Desc(vec![Sel::Name(n)]));
                }
            } else if self.peek() == Some('.') {
                self.i += 1;
                if self.peek() == Some('*') {
                    self.i += 1;
                    segs.push(Seg::Child(vec![Sel::Wild]));
                } else {
                    let n = self.name();
                    if n.is_empty() {
                        return self.err(tr!("query.name"));
                    }
                    segs.push(Seg::Child(vec![Sel::Name(n)]));
                }
            } else if self.peek() == Some('[') {
                self.i += 1;
                segs.push(Seg::Child(self.bracket()?));
            } else {
                let _ = in_filter;
                return Ok(segs);
            }
        }
    }

    /// Sau `[`: các bộ chọn, tới `]`.
    fn bracket(&mut self) -> R<Vec<Sel>> {
        let mut sels = vec![];
        loop {
            self.ws();
            match self.peek() {
                Some('\'') | Some('"') => sels.push(Sel::Name(self.string()?)),
                Some('*') => {
                    self.i += 1;
                    sels.push(Sel::Wild);
                }
                Some('?') => {
                    self.i += 1;
                    let paren = self.eat('(');
                    let e = self.or()?;
                    if paren {
                        self.expect(')')?;
                    }
                    sels.push(Sel::Filter(Box::new(e)));
                }
                _ => {
                    let a = self.int();
                    if self.eat(':') {
                        let b = self.int();
                        let c = if self.eat(':') { self.int() } else { None };
                        sels.push(Sel::Slice(a, b, c));
                    } else if let Some(a) = a {
                        sels.push(Sel::Index(a));
                    } else {
                        return self.err(tr!("query.selector"));
                    }
                }
            }
            if self.eat(',') {
                continue;
            }
            self.expect(']')?;
            return Ok(sels);
        }
    }

    fn or(&mut self) -> R<Expr> {
        let mut l = self.and()?;
        while self.eat_str("||") {
            let r = self.and()?;
            l = Expr::Or(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn and(&mut self) -> R<Expr> {
        let mut l = self.unary()?;
        while self.eat_str("&&") {
            let r = self.unary()?;
            l = Expr::And(Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn unary(&mut self) -> R<Expr> {
        self.ws();
        if self.peek() == Some('!') && self.s.get(self.i + 1) != Some(&'=') {
            self.i += 1;
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        let l = self.primary()?;
        self.ws();
        if self.eat_str("=~") {
            self.ws();
            let (re, ci) = match self.peek() {
                Some('/') => {
                    self.i += 1;
                    let st = self.i;
                    while self.peek().is_some_and(|c| c != '/') {
                        if self.peek() == Some('\\') {
                            self.i += 1;
                        }
                        self.i += 1;
                    }
                    let body: String = self.s[st..self.i.min(self.s.len())].iter().collect();
                    self.expect('/')?;
                    let ci = self.peek() == Some('i');
                    if ci {
                        self.i += 1;
                    }
                    (body, ci)
                }
                Some('\'') | Some('"') => (self.string()?, false),
                _ => return self.err(tr!("query.regex")),
            };
            let re = regex::RegexBuilder::new(&re)
                .case_insensitive(ci)
                .build()
                .or_else(|e| self.err(e.to_string()))?;
            return Ok(Expr::Re(Box::new(l), re));
        }
        for (t, op) in [
            ("==", Op::Eq),
            ("!=", Op::Ne),
            ("<=", Op::Le),
            (">=", Op::Ge),
            ("<", Op::Lt),
            (">", Op::Gt),
        ] {
            if self.eat_str(t) {
                let r = self.primary()?;
                return Ok(Expr::Cmp(op, Box::new(l), Box::new(r)));
            }
        }
        Ok(l)
    }

    fn primary(&mut self) -> R<Expr> {
        self.ws();
        match self.peek() {
            Some('(') => {
                self.i += 1;
                let e = self.or()?;
                self.expect(')')?;
                Ok(e)
            }
            Some('@') => {
                self.i += 1;
                Ok(Expr::Path(false, self.segments(true)?))
            }
            Some('$') => {
                self.i += 1;
                Ok(Expr::Path(true, self.segments(true)?))
            }
            Some('\'') | Some('"') => Ok(Expr::Lit(Lit::Str(self.string()?))),
            Some(c) if c.is_ascii_digit() || c == '-' => {
                let st = self.i;
                self.i += 1;
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '+')
                {
                    self.i += 1;
                }
                let t: String = self.s[st..self.i].iter().collect();
                match t.parse::<f64>() {
                    Ok(v) => Ok(Expr::Lit(Lit::Num(v))),
                    Err(_) => {
                        self.i = st;
                        self.err(tr!("query.number"))
                    }
                }
            }
            Some(c) if c.is_alphabetic() => {
                let n = self.name();
                match n.as_str() {
                    "true" => Ok(Expr::Lit(Lit::Bool(true))),
                    "false" => Ok(Expr::Lit(Lit::Bool(false))),
                    "null" => Ok(Expr::Lit(Lit::Null)),
                    "length" | "count" | "match" | "search" | "value" => {
                        self.expect('(')?;
                        let mut args = vec![];
                        if !self.eat(')') {
                            loop {
                                args.push(self.or()?);
                                if self.eat(',') {
                                    continue;
                                }
                                self.expect(')')?;
                                break;
                            }
                        }
                        Ok(Expr::Func(n, args))
                    }
                    _ => self.err(tr!("query.unknown", w = n)),
                }
            }
            _ => self.err(tr!("query.operand")),
        }
    }
}

impl Query {
    pub fn parse(q: &str) -> Result<Query, QueryError> {
        let s: Vec<char> = q.chars().collect();
        let mut p = P { s: &s, i: 0 };
        p.ws();
        if !p.eat('$') {
            // cho phép bỏ `$`: `.a.b`, `a.b`, `[0]`
            if p.peek().is_some_and(|c| c.is_alphabetic() || c == '_') {
                let n = p.name();
                let mut segs = vec![Seg::Child(vec![Sel::Name(n)])];
                segs.extend(p.segments(false)?);
                p.ws();
                if p.i < s.len() {
                    return p.err(tr!("query.trailing"));
                }
                return Ok(Query { segs });
            }
        }
        let segs = p.segments(false)?;
        p.ws();
        if p.i < s.len() {
            return p.err(tr!("query.trailing"));
        }
        Ok(Query { segs })
    }

    /// Các nút khớp, theo thứ tự tìm thấy (không trùng).
    pub fn run(&self, d: &Doc) -> Vec<u32> {
        if d.is_empty() {
            return vec![];
        }
        let mut out = select(d, &self.segs, vec![0], 0);
        let mut seen = std::collections::HashSet::new();
        out.retain(|n| seen.insert(*n));
        out
    }
}

fn select(d: &Doc, segs: &[Seg], mut cur: Vec<u32>, root: u32) -> Vec<u32> {
    for s in segs {
        let mut next = vec![];
        for &n in &cur {
            match s {
                Seg::Child(sels) => apply(d, sels, n, root, &mut next),
                Seg::Desc(sels) => {
                    // n và mọi hậu duệ
                    let end = d.node(n).next;
                    for m in n..end {
                        if d.kind(m).is_container() {
                            apply(d, sels, m, root, &mut next);
                        }
                    }
                }
            }
        }
        cur = next;
        if cur.len() > 5_000_000 {
            break;
        }
    }
    cur
}

fn apply(d: &Doc, sels: &[Sel], n: u32, root: u32, out: &mut Vec<u32>) {
    let k = d.kind(n);
    for s in sels {
        match s {
            Sel::Name(name) => {
                if k == Kind::Obj {
                    out.extend(
                        d.children(n)
                            .filter(|&c| d.key(c).as_deref() == Some(name.as_str())),
                    );
                }
            }
            Sel::Wild => {
                if k.is_container() {
                    out.extend(d.children(n));
                }
            }
            Sel::Index(i) => {
                if k == Kind::Arr {
                    let len = d.node(n).len as i64;
                    let i = if *i < 0 { len + i } else { *i };
                    if i >= 0
                        && i < len
                        && let Some(c) = d.child(n, i as usize)
                    {
                        out.push(c);
                    }
                }
            }
            Sel::Slice(a, b, step) => {
                if k == Kind::Arr {
                    let kids: Vec<u32> = d.children(n).collect();
                    let len = kids.len() as i64;
                    let step = step.unwrap_or(1);
                    if step == 0 {
                        continue;
                    }
                    let norm = |v: i64| if v < 0 { (len + v).max(0) } else { v.min(len) };
                    if step > 0 {
                        let (mut i, e) = (norm(a.unwrap_or(0)), norm(b.unwrap_or(len)));
                        while i < e {
                            out.push(kids[i as usize]);
                            i += step;
                        }
                    } else {
                        let mut i =
                            a.map_or(len - 1, |v| if v < 0 { len + v } else { v.min(len - 1) });
                        let e = b.map_or(-1, |v| if v < 0 { (len + v).max(-1) } else { v });
                        while i > e && i >= 0 {
                            out.push(kids[i as usize]);
                            i += step;
                        }
                    }
                }
            }
            Sel::Filter(e) => {
                if k.is_container() {
                    for c in d.children(n) {
                        if truthy(&eval(d, e, c, root)) {
                            out.push(c);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
enum V {
    Lit(Lit),
    /// Nút (khi so sánh: giá trị của nó).
    Node(u32),
    Nodes(Vec<u32>),
    Nothing,
}

fn truthy(v: &V) -> bool {
    match v {
        V::Lit(Lit::Bool(b)) => *b,
        V::Lit(_) => true,
        V::Node(_) => true,
        V::Nodes(n) => !n.is_empty(),
        V::Nothing => false,
    }
}

fn eval(d: &Doc, e: &Expr, at: u32, root: u32) -> V {
    match e {
        Expr::Or(a, b) => V::Lit(Lit::Bool(
            truthy(&eval(d, a, at, root)) || truthy(&eval(d, b, at, root)),
        )),
        Expr::And(a, b) => V::Lit(Lit::Bool(
            truthy(&eval(d, a, at, root)) && truthy(&eval(d, b, at, root)),
        )),
        Expr::Not(a) => V::Lit(Lit::Bool(!truthy(&eval(d, a, at, root)))),
        Expr::Lit(l) => V::Lit(l.clone()),
        Expr::Path(abs, segs) => {
            let r = select(d, segs, vec![if *abs { root } else { at }], root);
            match r.len() {
                0 => V::Nothing,
                1 => V::Node(r[0]),
                _ => V::Nodes(r),
            }
        }
        Expr::Cmp(op, a, b) => {
            let (x, y) = (
                lit_of(d, &eval(d, a, at, root)),
                lit_of(d, &eval(d, b, at, root)),
            );
            V::Lit(Lit::Bool(compare(*op, x, y)))
        }
        Expr::Re(a, re) => {
            let ok =
                matches!(lit_of(d, &eval(d, a, at, root)), Some(Lit::Str(s)) if re.is_match(&s));
            V::Lit(Lit::Bool(ok))
        }
        Expr::Func(name, args) => {
            let a: Vec<V> = args.iter().map(|x| eval(d, x, at, root)).collect();
            match (name.as_str(), a.as_slice()) {
                ("length", [v]) => match v {
                    V::Node(n) => match d.kind(*n) {
                        Kind::Str => V::Lit(Lit::Num(d.str_value(*n).chars().count() as f64)),
                        Kind::Arr | Kind::Obj => V::Lit(Lit::Num(d.node(*n).len as f64)),
                        _ => V::Nothing,
                    },
                    V::Lit(Lit::Str(s)) => V::Lit(Lit::Num(s.chars().count() as f64)),
                    _ => V::Nothing,
                },
                ("count", [v]) => V::Lit(Lit::Num(match v {
                    V::Nodes(n) => n.len(),
                    V::Node(_) => 1,
                    _ => 0,
                } as f64)),
                ("value", [v]) => match lit_of(d, v) {
                    Some(l) => V::Lit(l),
                    None => V::Nothing,
                },
                ("match" | "search", [v, p]) => {
                    let (Some(Lit::Str(s)), Some(Lit::Str(pat))) = (lit_of(d, v), lit_of(d, p))
                    else {
                        return V::Lit(Lit::Bool(false));
                    };
                    let pat = if name == "match" {
                        format!("^(?:{pat})$")
                    } else {
                        pat
                    };
                    V::Lit(Lit::Bool(Regex::new(&pat).is_ok_and(|r| r.is_match(&s))))
                }
                _ => V::Nothing,
            }
        }
    }
}

fn lit_of(d: &Doc, v: &V) -> Option<Lit> {
    match v {
        V::Lit(l) => Some(l.clone()),
        V::Node(n) => match d.kind(*n) {
            Kind::Null => Some(Lit::Null),
            Kind::Bool => Some(Lit::Bool(d.raw(*n) == "true")),
            Kind::Num => d.num(*n).map(Lit::Num),
            Kind::Str => Some(Lit::Str(d.str_value(*n).into_owned())),
            _ => None,
        },
        _ => None,
    }
}

fn compare(op: Op, x: Option<Lit>, y: Option<Lit>) -> bool {
    use std::cmp::Ordering::*;
    let ord = match (&x, &y) {
        (Some(Lit::Num(a)), Some(Lit::Num(b))) => a.partial_cmp(b),
        (Some(Lit::Str(a)), Some(Lit::Str(b))) => Some(a.cmp(b)),
        (Some(a), Some(b)) if a == b => Some(Equal),
        (None, None) => Some(Equal),
        _ => None,
    };
    match op {
        Op::Eq => ord == Some(Equal),
        Op::Ne => ord != Some(Equal),
        Op::Lt => ord == Some(Less),
        Op::Le => matches!(ord, Some(Less | Equal)),
        Op::Gt => ord == Some(Greater),
        Op::Ge => matches!(ord, Some(Greater | Equal)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STORE: &str = r#"{"store": {
        "book": [
          {"category": "reference", "author": "Nigel Rees", "title": "Sayings", "price": 8.95},
          {"category": "fiction", "author": "Evelyn Waugh", "title": "Sword", "price": 12.99},
          {"category": "fiction", "author": "Herman Melville", "title": "Moby Dick", "isbn": "0-553-21311-3", "price": 8.99},
          {"category": "fiction", "author": "J. R. R. Tolkien", "title": "The Lord", "isbn": "0-395-19395-8", "price": 22.99}
        ],
        "bicycle": {"color": "red", "price": 19.95}
      }}"#;

    fn run(q: &str) -> Vec<String> {
        let d = Doc::parse_str(STORE).unwrap();
        Query::parse(q)
            .unwrap_or_else(|e| panic!("{q}: {e:?}"))
            .run(&d)
            .into_iter()
            .map(|n| d.path(n))
            .collect()
    }

    fn vals(q: &str) -> Vec<String> {
        let d = Doc::parse_str(STORE).unwrap();
        Query::parse(q)
            .unwrap()
            .run(&d)
            .into_iter()
            .map(|n| d.raw(n).to_string())
            .collect()
    }

    #[test]
    fn basics() {
        assert_eq!(vals("$.store.book[*].author").len(), 4);
        assert_eq!(vals("$..author")[3], "\"J. R. R. Tolkien\"");
        assert_eq!(run("$.store.*"), ["$.store.book", "$.store.bicycle"]);
        assert_eq!(
            vals("$.store..price"),
            ["8.95", "12.99", "8.99", "22.99", "19.95"]
        );
        assert_eq!(run("$..book[2]"), ["$.store.book[2]"]);
        assert_eq!(run("$..book[-1]"), ["$.store.book[3]"]);
        assert_eq!(run("$..book[0,1]"), ["$.store.book[0]", "$.store.book[1]"]);
        assert_eq!(run("$..book[:2]"), ["$.store.book[0]", "$.store.book[1]"]);
        assert_eq!(run("$..book[::-2]"), ["$.store.book[3]", "$.store.book[1]"]);
        assert_eq!(
            run("$['store']['bicycle'].color"),
            ["$.store.bicycle.color"]
        );
        assert_eq!(run("store.bicycle"), ["$.store.bicycle"]);
    }

    #[test]
    fn filters() {
        assert_eq!(
            run("$..book[?(@.isbn)]"),
            ["$.store.book[2]", "$.store.book[3]"]
        );
        assert_eq!(
            run("$..book[?(@.price < 10)]"),
            ["$.store.book[0]", "$.store.book[2]"]
        );
        assert_eq!(
            run("$..book[?(@.price < 10 && @.category == 'fiction')]"),
            ["$.store.book[2]"]
        );
        assert_eq!(run("$..book[?(@.author =~ /tolkien/i)].title").len(), 1);
        assert_eq!(run("$..book[?(!@.isbn)]").len(), 2);
        assert_eq!(
            run("$..book[?@.price > $.store.bicycle.price]"),
            ["$.store.book[3]"]
        );
        assert_eq!(run("$..book[?(length(@.title) > 8)]"), ["$.store.book[2]"]);
        assert_eq!(run("$..book[?(match(@.category, 'fic.*'))]").len(), 3);
        assert_eq!(run("$..[?(@.color == 'red')]"), ["$.store.bicycle"]);
    }

    #[test]
    fn errors() {
        assert!(Query::parse("$.store[").is_err());
        assert!(Query::parse("$.a[?(@.x ==)]").is_err());
        assert!(Query::parse("$.a b").is_err());
        let e = Query::parse("$[?(@.a =~ /(/)]").unwrap_err();
        assert!(e.at > 0);
    }
}
