// SPDX-License-Identifier: AGPL-3.0-only
//! Reads the small part of JavaScript that an inline interface uses: values, state, derived
//! constants, list functions and click handlers. Nothing here runs: every expression becomes the
//! same plain JSON that `a2ui::PureEvaluator` evaluates under its budget.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{json, Map, Value};

use super::MAX_JSX_DEPTH;
use crate::a2ui::CONSTANTS_KEY;

// ============================================================================
// Scanner
// ============================================================================

#[derive(Clone, Copy)]
pub(super) struct Scanner<'a> {
    pub src: &'a str,
    pub pos: usize,
}

impl<'a> Scanner<'a> {
    pub fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    pub fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    pub fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    pub fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    pub fn skip_line_comment(&mut self) {
        self.pos += self.rest().find('\n').map_or(self.rest().len(), |nl| nl + 1);
    }

    pub fn skip_ws_and_comments(&mut self) {
        loop {
            self.skip_ws();
            if self.rest().starts_with("//") {
                self.skip_line_comment();
            } else if self.rest().starts_with("/*") {
                self.pos += self.rest().find("*/").map_or(self.rest().len(), |end| end + 2);
            } else {
                break;
            }
        }
    }

    pub fn eat(&mut self, token: &str) -> bool {
        self.skip_ws_and_comments();
        let found = self.rest().starts_with(token);
        if found {
            self.pos += token.len();
        }
        found
    }

    /// A word of the language, not the start of a longer name.
    pub fn eat_word(&mut self, word: &str) -> bool {
        self.skip_ws_and_comments();
        let found = self.rest().strip_prefix(word).is_some_and(|after| !after.starts_with(is_name_char));
        if found {
            self.pos += word.len();
        }
        found
    }

    pub fn take_while(&mut self, pred: impl Fn(char) -> bool) -> &'a str {
        let start = self.pos;
        while self.peek().is_some_and(&pred) {
            self.bump();
        }
        &self.src[start..self.pos]
    }

    pub fn parse_quoted_string(&mut self) -> Option<String> {
        let quote = self.bump()?;
        let mut out = String::new();
        while let Some(c) = self.bump() {
            if c == '\\' {
                push_escape(&mut out, self.bump()?, false);
            } else if c == quote {
                return Some(out);
            } else {
                out.push(c);
            }
        }
        None
    }

    /// Is the next thing an element, also inside parentheses?
    pub fn at_element(mut self) -> bool {
        self.skip_ws_and_comments();
        while self.peek() == Some('(') {
            self.bump();
            self.skip_ws_and_comments();
        }
        let mut next = self.rest().chars();
        next.next() == Some('<') && next.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '>')
    }

    /// Steps over one string, template, comment or character. `None`: the source ends inside it.
    fn skip_one(&mut self, depth: &mut i32) -> Option<()> {
        match self.peek()? {
            '"' | '\'' => self.parse_quoted_string().map(|_| ()),
            '`' => {
                self.bump();
                loop {
                    match self.bump()? {
                        '\\' => { self.bump()?; }
                        '`' => return Some(()),
                        '$' if self.peek() == Some('{') => {
                            self.bump();
                            self.skip_to_close()?;
                        }
                        _ => {}
                    }
                }
            }
            '/' if self.rest().starts_with("//") || self.rest().starts_with("/*") => {
                let block = self.rest().starts_with("/*");
                if block && !self.rest().contains("*/") { return None; }
                self.skip_ws_and_comments();
                Some(())
            }
            c => {
                *depth += i32::from(matches!(c, '(' | '[' | '{')) - i32::from(matches!(c, ')' | ']' | '}'));
                self.bump();
                Some(())
            }
        }
    }

    /// After an opening bracket: steps past the one that closes it and gives what was between.
    pub fn skip_to_close(&mut self) -> Option<&'a str> {
        let (start, mut depth) = (self.pos, 1);
        while depth > 0 {
            self.skip_one(&mut depth)?;
        }
        Some(&self.src[start..self.pos - 1])
    }

    /// One statement up to its `;` or the line end where nothing goes on. `None`: it is still coming.
    pub fn take_statement(&mut self, is_final: bool) -> Option<&'a str> {
        let (start, mut depth) = (self.pos, 0);
        while !self.at_end() {
            let next = self.peek();
            if depth <= 0 && (next == Some(';') || matches!(next, Some(')' | ']' | '}'))) {
                return Some(&self.src[start..self.pos]);
            }
            if depth == 0 && next == Some('\n') {
                let mut after = *self;
                after.skip_ws_and_comments();
                let (before, rest) = (self.src[start..self.pos].trim_end(), after.rest());
                let goes_on = before.is_empty()
                    || before.ends_with(['=', '(', ',', '+', '-', '*', '/', '?', ':', '&', '|', '>', '.'])
                    || rest.starts_with(['.', '?', ':', '&', '|', '+', '-', '*', '/', '=']);
                if after.at_end() && !is_final { return None; }
                if !goes_on { return Some(before); }
            }
            self.skip_one(&mut depth)?;
        }
        is_final.then(|| &self.src[start..self.pos])
    }
}

/// As in JavaScript, a name may be written in any script: `{ 收入: 120 }`.
fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

fn push_escape(out: &mut String, esc: char, is_template: bool) {
    match esc {
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        '\\' => out.push('\\'),
        '"' if !is_template => out.push('"'),
        '\'' if !is_template => out.push('\''),
        '`' if is_template => out.push('`'),
        '$' if is_template => out.push('$'),
        other => {
            out.push('\\');
            out.push(other);
        }
    }
}

// ============================================================================
// Names
// ============================================================================

/// A function of the source. It is read again with its arguments wherever it is called.
#[derive(Clone)]
struct Function {
    params: String,
    body: String,
}

/// What the names in an expression stand for. State is a path such as `/n`, the item of a list is
/// a path such as `@item3`, and a derived constant is its whole expression.
#[derive(Clone, Default)]
pub(super) struct Names {
    values: HashMap<String, Rc<Value>>,
    setters: HashMap<String, String>,
    functions: HashMap<String, Rc<Function>>,
    /// Gives every list item its own name, so that an expression can move into another function.
    fresh: Rc<Cell<usize>>,
    calls: Rc<Cell<usize>>,
    /// Parts of constants put in place so far, in the whole interface.
    placed: Rc<Cell<usize>>,
}

/// Calls of the source's own functions are read in place, so a function that calls itself must end.
const MAX_INLINED_CALLS: usize = 400;

/// A constant is put in place wherever it is used. `b = a + a; c = b + b; …` must not grow without end,
/// and neither may many uses of one large constant.
const MAX_VALUE_PARTS: usize = 4_000;
const MAX_PLACED_PARTS: usize = 100_000;

/// The number of parts, counted up to one more than `most`.
fn parts(value: &Value, most: usize) -> usize {
    let mut count = 1;
    let mut add = |v: &Value| { if count <= most { count += parts(v, most - count); } count <= most };
    match value {
        Value::Array(items) => { items.iter().all(&mut add); }
        Value::Object(map) => { map.values().all(&mut add); }
        _ => {}
    }
    count
}

fn is_too_big(value: &Value) -> bool { parts(value, MAX_VALUE_PARTS) > MAX_VALUE_PARTS }

/// Names the value a control passes to its handler.
pub(super) const EVENT: &str = "@$event";

impl Names {
    fn bind_local(&mut self, name: &str) -> String {
        let n = self.fresh.get();
        self.fresh.set(n + 1);
        let local = format!("{name}{n}");
        self.values.insert(name.to_string(), Rc::new(json!({ "path": format!("@{local}") })));
        local
    }

    /// `name`, `{ a, b: c }` or `[a, b]` on the left of `=` or in a parameter list.
    fn bind_pattern(&mut self, pattern: &str, value: &Value) {
        let pattern = pattern.trim().trim_start_matches("...").trim();
        let parts = |inner: &str| split_top_level(inner).into_iter().map(str::to_string).collect::<Vec<_>>();
        if let Some(inner) = pattern.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
            for part in parts(inner) {
                let part = part.split('=').next().unwrap_or("").trim();
                let (key, name) = part.split_once(':').unwrap_or((part, part));
                self.bind_pattern(name, &member(value.clone(), key.trim()));
            }
        } else if let Some(inner) = pattern.strip_prefix('[').and_then(|p| p.strip_suffix(']')) {
            for (i, part) in parts(inner).iter().enumerate() {
                self.bind_pattern(part, &member(value.clone(), &i.to_string()));
            }
        } else {
            let name = pattern.split([':', '=']).next().unwrap_or("").trim();
            if !name.is_empty() && name.chars().all(is_name_char) {
                self.values.insert(name.to_string(), Rc::new(value.clone()));
                self.functions.remove(name);
            }
        }
    }

    /// Reads `[n, setN] = useState(10)`, `total = n * 2` or `reset = () => setN(0)`.
    pub fn declare(&mut self, source: &str, model: &mut Map<String, Value>) {
        let mut sc = Scanner::new(source.trim());
        let pattern = match sc.peek() {
            Some(open @ ('[' | '{')) => {
                sc.bump();
                let Some(inner) = sc.skip_to_close() else { return };
                format!("{open}{inner}{}", if open == '[' { ']' } else { '}' })
            }
            _ => sc.take_while(is_name_char).to_string(),
        };
        // `const n: number = 1`
        if sc.eat(":") { sc.take_while(|c| c != '='); }
        if !sc.eat("=") { return; }
        sc.skip_ws_and_comments();
        let init = sc.rest().trim_end_matches(';').trim_end();
        for hook in ["React.useState", "useState"] {
            let Some(call) = init.strip_prefix(hook) else { continue };
            // `useState<number>(1)`
            let Some(open) = call.find('(') else { return };
            let mut inner = Scanner { src: call, pos: open + 1 };
            let Some(first) = inner.skip_to_close() else { return };
            let names: Vec<&str> = pattern.trim_matches(['[', ']']).split(',').map(str::trim).collect();
            let Some(name) = names.first().filter(|n| !n.is_empty()) else { return };
            let source = first.trim().strip_prefix("() =>").or_else(|| first.trim().strip_prefix("()=>")).unwrap_or(first);
            let start = if source.trim().is_empty() { Value::Null } else { self.parse(source).map_or(Value::Null, |e| constant(&e, model)) };
            model.entry((*name).to_string()).or_insert(start);
            self.values.insert((*name).to_string(), Rc::new(json!({ "path": format!("/{name}") })));
            if let Some(setter) = names.get(1).filter(|n| !n.is_empty()) {
                self.setters.insert((*setter).to_string(), format!("/{name}"));
            }
            return;
        }
        // `useMemo(() => value, [n])` is the value, `useCallback(f, [n])` the function.
        let hook = ["React.useMemo(", "useMemo(", "React.useCallback(", "useCallback("].iter()
            .find_map(|hook| Scanner::new(init.strip_prefix(hook)?).skip_to_close().map(|inner| (hook.contains("Memo"), inner)))
            .and_then(|(memo, inner)| split_top_level(inner).first().map(|body| if memo { format!("({})()", body.trim()) } else { body.trim().to_string() }));
        let init = hook.unwrap_or_else(|| init.to_string());
        if let Some(function) = read_function(&init) {
            self.functions.insert(pattern, Rc::new(function));
            return;
        }
        let Ok(value) = self.parse(&init) else { return };
        // Data that never changes is stored once, beside the state, and not repeated at every use.
        let big = value.is_array() || value.is_object();
        if big && !pattern.starts_with(['[', '{']) && !is_expression(&value) {
            let constants = model.entry(CONSTANTS_KEY.to_string()).or_insert_with(|| json!({}));
            if let Some(map) = constants.as_object_mut() { map.insert(pattern.clone(), value); }
            self.values.insert(pattern.clone(), Rc::new(json!({ "path": format!("/{CONSTANTS_KEY}/{pattern}") })));
        } else if !is_too_big(&value) {
            self.bind_pattern(&pattern, &value);
        }
    }

    /// `function reset() { … }`
    pub fn declare_function(&mut self, name: &str, params: &str, body: &str) {
        self.functions.insert(name.to_string(), Rc::new(Function { params: params.to_string(), body: format!("{{{body}}}") }));
    }

    pub fn state(&mut self, model: &Map<String, Value>) {
        for key in model.keys().filter(|k| *k != CONSTANTS_KEY) {
            self.values.entry(key.clone()).or_insert_with(|| Rc::new(json!({ "path": format!("/{key}") })));
        }
    }

    pub fn parse(&self, source: &str) -> Result<Value, String> {
        let source = source.trim();
        if source.is_empty() {
            return Err("empty expression".into());
        }
        let mut parser = ExprParser { sc: Scanner::new(source), names: self.clone(), nested: 0 };
        let value = parser.parse_ternary(0)?;
        parser.sc.skip_ws_and_comments();
        if !parser.sc.at_end() {
            return Err(format!("unexpected trailing token in expression: '{}'", parser.sc.rest()));
        }
        Ok(value)
    }

    /// Two parameters of a list function: the item and its index.
    pub fn bind_item(&mut self, params: &str) -> (String, String) {
        let params = split_top_level(params);
        let mut bind = |i: usize, fallback: &str| {
            let pattern = params.get(i).map_or(fallback, |p| p.trim());
            if pattern.starts_with(['{', '[']) {
                let local = self.bind_local("item");
                self.values.remove("item");
                self.bind_pattern(pattern, &json!({ "path": format!("@{local}") }));
                local
            } else {
                self.bind_local(pattern.split(':').next().unwrap_or(fallback).trim())
            }
        };
        (bind(0, "$item"), bind(1, "$index"))
    }
}

/// Parts between commas that are not inside brackets or strings.
fn split_top_level(source: &str) -> Vec<&str> {
    let (mut sc, mut depth, mut start, mut parts) = (Scanner::new(source), 0, 0, Vec::new());
    while !sc.at_end() {
        if depth == 0 && sc.peek() == Some(',') {
            parts.push(&source[start..sc.pos]);
            start = sc.pos + 1;
        }
        if sc.skip_one(&mut depth).is_none() { break; }
    }
    if !source[start..].trim().is_empty() { parts.push(&source[start..]); }
    parts
}

/// `(a, b) => …`, `a => …` or `function (a) { … }` when that is all there is.
fn read_function(source: &str) -> Option<Function> {
    let mut sc = Scanner::new(source.trim());
    sc.eat_word("async");
    if sc.eat_word("function") {
        sc.skip_ws();
        sc.take_while(is_name_char);
        if !sc.eat("(") { return None; }
        let params = sc.skip_to_close()?.to_string();
        sc.skip_ws();
        return Some(Function { params, body: sc.rest().to_string() });
    }
    let params = take_arrow(&mut sc)?;
    Some(Function { params, body: sc.rest().trim().to_string() })
}

/// Steps over `(a, b) =>` or `a =>` and gives the parameters. Stays where it is otherwise.
pub(super) fn take_arrow(sc: &mut Scanner) -> Option<String> {
    let start = sc.pos;
    sc.skip_ws_and_comments();
    let params = if sc.peek() == Some('(') {
        sc.bump();
        sc.skip_to_close().map(str::to_string)
    } else {
        Some(sc.take_while(is_name_char).to_string()).filter(|p| !p.is_empty())
    };
    if params.is_some() && sc.eat("=>") { return params; }
    sc.pos = start;
    None
}

pub(super) fn is_expression(value: &Value) -> bool {
    match value {
        Value::Object(o) => (o.len() == 1 && o.contains_key("path")) || o.contains_key("call") || o.values().any(is_expression),
        Value::Array(a) => a.iter().any(is_expression),
        _ => false,
    }
}

/// The value an expression has before anything is shown, such as the start of a state.
fn constant(expression: &Value, model: &Map<String, Value>) -> Value {
    if !is_expression(expression) { return expression.clone(); }
    let model = Value::Object(model.clone());
    crate::a2ui::PureEvaluator::new(&model).resolve(expression, "").unwrap_or(Value::Null)
}

pub(super) fn call(name: &str, args: Value) -> Value {
    json!({ "call": name, "args": args })
}

pub(super) fn negate(condition: &Value) -> Value {
    call("not", json!({ "value": condition }))
}

/// `value.key`. A path grows, plain data is looked up now, and everything else when it is shown.
fn member(value: Value, key: &str) -> Value {
    if let Some(path) = value.as_object().filter(|o| o.len() == 1).and_then(|o| o.get("path")).and_then(Value::as_str) {
        let key = key.replace('~', "~0").replace('/', "~1");
        return json!({ "path": format!("{}/{key}", path.trim_end_matches('/')) });
    }
    if !is_expression(&value) {
        return match &value {
            Value::Object(o) => o.get(key).cloned(),
            Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i).cloned()),
            _ => None,
        }.unwrap_or(Value::Null);
    }
    call("get", json!({ "value": value, "key": key }))
}

// ============================================================================
// Expressions
// ============================================================================

pub(super) struct ExprParser<'a> {
    pub sc: Scanner<'a>,
    pub names: Names,
    /// How many brackets or arguments this expression is inside. An element list `xs.map(x => <Row/>)`
    /// at the outside is left for the element parser.
    pub nested: usize,
}

type Parsed = Result<Value, String>;

impl<'a> ExprParser<'a> {
    pub fn parse_ternary(&mut self, depth: usize) -> Parsed {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        let cond = self.parse_or(depth)?;
        if !self.eat_question() {
            return Ok(cond);
        }
        let then_branch = self.parse_ternary(depth + 1)?;
        if !self.sc.eat(":") {
            return Err("expected ':' in ternary expression".into());
        }
        let else_branch = self.parse_ternary(depth + 1)?;
        Ok(call("if", json!({ "cond": cond, "then": then_branch, "else": else_branch })))
    }

    /// `?` of a condition, not `?.` or `??`.
    pub fn eat_question(&mut self) -> bool {
        self.sc.skip_ws_and_comments();
        let rest = self.sc.rest();
        let found = rest.starts_with('?') && !rest.starts_with("??")
            && !(rest.starts_with("?.") && !rest[2..].starts_with(|c: char| c.is_ascii_digit()));
        if found { self.sc.pos += 1; }
        found
    }

    /// An element after `&&` is not part of the condition.
    fn eat_logical(&mut self, op: &str) -> bool {
        let start = self.sc.pos;
        if self.sc.eat(op) {
            if !self.sc.at_element() { return true; }
            self.sc.pos = start;
        }
        false
    }

    pub fn parse_or(&mut self, d: usize) -> Parsed {
        let mut left = self.parse_and(d)?;
        loop {
            let name = if self.eat_logical("||") { "or" } else if self.eat_logical("??") { "coalesce" } else { return Ok(left) };
            let right = self.parse_and(d)?;
            left = call(name, json!({ "values": [left, right] }));
        }
    }

    fn parse_and(&mut self, d: usize) -> Parsed {
        let mut left = self.parse_equality(d)?;
        while self.eat_logical("&&") {
            let right = self.parse_equality(d)?;
            left = call("andThen", json!({ "values": [left, right] }));
        }
        Ok(left)
    }

    fn parse_binop(&mut self, depth: usize, ops: &[(&str, &str)], next: fn(&mut Self, usize) -> Parsed) -> Parsed {
        let mut left = next(self, depth)?;
        'outer: loop {
            self.sc.skip_ws_and_comments();
            for &(tok, name) in ops {
                let Some(after) = self.sc.rest().strip_prefix(tok) else { continue };
                // `n += 1`, `n++` and `a ** b` are other operators.
                if "+-*/%".contains(tok) && (after.starts_with('=') || after.starts_with(tok)) { continue; }
                self.sc.pos += tok.len();
                let right = next(self, depth)?;
                left = call(name, json!({ "a": left, "b": right }));
                continue 'outer;
            }
            return Ok(left);
        }
    }

    pub fn parse_equality(&mut self, d: usize) -> Parsed {
        self.parse_binop(d, &[("===", "eq"), ("==", "eq"), ("!==", "ne"), ("!=", "ne")], Self::parse_comparison)
    }
    fn parse_comparison(&mut self, d: usize) -> Parsed {
        self.parse_binop(d, &[(">=", "gte"), ("<=", "lte"), (">", "gt"), ("<", "lt")], Self::parse_additive)
    }
    fn parse_additive(&mut self, d: usize) -> Parsed {
        self.parse_binop(d, &[("+", "add"), ("-", "sub")], Self::parse_multiplicative)
    }
    fn parse_multiplicative(&mut self, d: usize) -> Parsed {
        self.parse_binop(d, &[("*", "mul"), ("/", "div"), ("%", "mod")], Self::parse_power)
    }
    fn parse_power(&mut self, d: usize) -> Parsed {
        let base = self.parse_unary(d)?;
        if !self.sc.eat("**") { return Ok(base); }
        let exponent = self.parse_power(d + 1)?;
        Ok(call("pow", json!({ "a": base, "b": exponent })))
    }

    fn parse_unary(&mut self, depth: usize) -> Parsed {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        if self.sc.eat("!") {
            return Ok(negate(&self.parse_unary(depth + 1)?));
        }
        if self.sc.eat("-") {
            let inner = self.parse_unary(depth + 1)?;
            return Ok(match inner.as_f64() {
                Some(n) if n.fract() == 0.0 && n.abs() <= i64::MAX as f64 => json!((-n) as i64),
                Some(n) => json!(-n),
                None => call("sub", json!({ "a": 0, "b": inner })),
            });
        }
        if self.sc.eat("+") {
            return Ok(call("number", json!({ "value": self.parse_unary(depth + 1)? })));
        }
        let value = self.parse_primary(depth)?;
        self.parse_postfix(value, depth)
    }

    fn parse_primary(&mut self, depth: usize) -> Parsed {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.sc.skip_ws_and_comments();
        let ch = self.sc.peek().ok_or_else(|| "unexpected end of expression".to_string())?;
        match ch {
            '(' => {
                // `(() => value)()`
                let start = self.sc.pos;
                self.sc.bump();
                if let Some(source) = self.sc.skip_to_close() {
                    if let Some(function) = read_function(source).filter(|_| self.sc.eat("()")) {
                        return self.inline(&function, Vec::new(), depth);
                    }
                }
                self.sc.pos = start + 1;
                self.nested += 1;
                let inner = self.parse_ternary(depth + 1);
                self.nested -= 1;
                let inner = inner?;
                if self.sc.eat(")") { Ok(inner) } else { Err("expected ')'".into()) }
            }
            '[' => {
                self.sc.bump();
                self.parse_items("]", depth + 1).map(list_of)
            }
            '{' => self.parse_object(depth + 1),
            '"' | '\'' => self.sc.parse_quoted_string().map(Value::String).ok_or_else(|| "unterminated string literal".to_string()),
            '`' => self.parse_template_literal(depth + 1),
            '0'..='9' => self.parse_number(),
            '/' => {
                let path = self.sc.take_while(|c| c.is_alphanumeric() || matches!(c, '/' | '_' | '-' | '.'));
                Ok(json!({ "path": path }))
            }
            c if is_name_char(c) => self.parse_name(depth),
            other => Err(format!("unexpected character '{other}' in expression")),
        }
    }

    /// Arguments or list entries. The flag marks `...spread`.
    fn parse_items(&mut self, close: &str, depth: usize) -> Result<Vec<(bool, Value)>, String> {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.nested += 1;
        let mut items = Vec::new();
        while !self.sc.eat(close) {
            let spread = self.sc.eat("...");
            items.push((spread, self.parse_ternary(depth)?));
            if !self.sc.eat(",") && !self.sc.rest().trim_start().starts_with(close) {
                return Err(format!("expected ',' or '{close}'"));
            }
        }
        self.nested -= 1;
        Ok(items)
    }

    fn parse_template_literal(&mut self, depth: usize) -> Parsed {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.sc.bump();
        let (mut parts, mut lit) = (Vec::new(), String::new());
        while let Some(c) = self.sc.bump() {
            if c == '\\' {
                let esc = self.sc.bump().ok_or_else(|| "unterminated escape in template literal".to_string())?;
                push_escape(&mut lit, esc, true);
            } else if c == '`' {
                if !lit.is_empty() {
                    parts.push(Value::String(lit));
                }
                return Ok(match parts.len() {
                    0 => Value::String(String::new()),
                    1 if parts[0].is_string() => parts.remove(0),
                    _ => call("concat", json!({ "values": parts })),
                });
            } else if c == '$' && self.sc.peek() == Some('{') {
                self.sc.bump();
                if !lit.is_empty() {
                    parts.push(Value::String(std::mem::take(&mut lit)));
                }
                self.nested += 1;
                let value = self.parse_ternary(depth + 1);
                self.nested -= 1;
                parts.push(value?);
                if !self.sc.eat("}") {
                    return Err("expected '}' in template literal interpolation".into());
                }
            } else {
                lit.push(c);
            }
        }
        Err("unterminated template literal".into())
    }

    fn parse_object(&mut self, depth: usize) -> Parsed {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        self.sc.bump(); // '{'
        self.nested += 1;
        // `{ ...form, name: value, [key]: value }` has parts, a plain object is only one.
        let (mut parts, mut map) = (Vec::new(), Map::new());
        while !self.sc.eat("}") {
            if self.sc.eat("...") {
                if !map.is_empty() { parts.push(Value::Object(std::mem::take(&mut map))); }
                parts.push(self.parse_ternary(depth)?);
            } else if self.sc.eat("[") {
                let key = self.parse_ternary(depth)?;
                if !(self.sc.eat("]") && self.sc.eat(":")) { return Err("expected ':' after object key".into()); }
                let value = self.parse_ternary(depth)?;
                if !map.is_empty() { parts.push(Value::Object(std::mem::take(&mut map))); }
                parts.push(call("entry", json!({ "key": key, "value": value })));
            } else {
                let quoted = matches!(self.sc.peek(), Some('"' | '\''));
                let key = if quoted {
                    self.sc.parse_quoted_string().ok_or_else(|| "unterminated string literal".to_string())?
                } else {
                    self.sc.take_while(|c| is_name_char(c) || c == '-').to_string()
                };
                if key.is_empty() { return Err("expected object key".into()); }
                let value = if self.sc.eat(":") {
                    self.parse_ternary(depth)?
                } else if !quoted && self.sc.rest().trim_start().starts_with([',', '}']) {
                    self.lookup(&key)?
                } else {
                    return Err(format!("expected ':' after object key '{key}'"));
                };
                map.insert(key, value);
            }
            if !self.sc.eat(",") && !self.sc.rest().starts_with('}') {
                return Err("expected ',' or '}' in object".into());
            }
        }
        self.nested -= 1;
        if parts.is_empty() { return Ok(Value::Object(map)); }
        if !map.is_empty() { parts.push(Value::Object(map)); }
        Ok(call("merge", json!({ "parts": parts })))
    }

    fn parse_number(&mut self) -> Parsed {
        let start = self.sc.pos;
        while let Some(c) = self.sc.peek() {
            let sign = matches!(c, '+' | '-') && self.sc.pos > start
                && matches!(self.sc.src.as_bytes()[self.sc.pos - 1], b'e' | b'E');
            if !(c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '_') || sign) { break; }
            self.sc.bump();
        }
        let slice = self.sc.src[start..self.sc.pos].replace('_', "");
        if let Ok(i) = slice.parse::<i64>() {
            return Ok(json!(i));
        }
        slice.parse::<f64>().map(|f| json!(f)).map_err(|_| format!("invalid number '{slice}'"))
    }

    fn lookup(&self, name: &str) -> Parsed {
        let Some(value) = self.names.values.get(name) else { return Ok(json!({ "path": format!("/{name}") })) };
        let placed = self.names.placed.get() + parts(value, MAX_VALUE_PARTS);
        if placed > MAX_PLACED_PARTS { return Err("the interface uses too much constant data".into()); }
        self.names.placed.set(placed);
        Ok((**value).clone())
    }

    fn parse_name(&mut self, depth: usize) -> Parsed {
        let name = self.sc.take_while(is_name_char);
        match name {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            "null" | "undefined" | "NaN" => return Ok(Value::Null),
            "new" => {
                self.sc.skip_ws();
                return self.parse_name(depth);
            }
            _ => {}
        }
        let known = self.names.values.contains_key(name);
        if !known && self.sc.rest().starts_with('.') && matches!(name, "Math" | "Array" | "Object" | "Number" | "String") {
            self.sc.bump();
            let method = self.sc.take_while(is_name_char);
            if method == "PI" { return Ok(json!(std::f64::consts::PI)); }
            if !self.sc.eat("(") { return Ok(json!({ "path": format!("/{name}/{method}") })); }
            return self.parse_library_call(name, method, depth + 1);
        }
        // Only the explicit model names stand for the whole state.
        if !known && matches!(name, "data" | "state" | "model") && self.sc.rest().starts_with(['.', '[', '?']) {
            return Ok(json!({ "path": "/" }));
        }
        if !self.sc.rest().trim_start().starts_with('(') {
            return self.lookup(name);
        }
        self.sc.eat("(");
        if let Some(function) = self.names.functions.get(name).cloned() {
            let args = self.parse_items(")", depth + 1)?.into_iter().map(|(_, v)| v).collect();
            return self.inline(&function, args, depth);
        }
        let args = self.parse_items(")", depth + 1)?;
        let first = || args.first().map_or(Value::Null, |(_, v)| v.clone());
        Ok(match name {
            "Number" | "parseInt" | "parseFloat" => call("number", json!({ "value": first() })),
            "String" => call("concat", json!({ "values": [first()] })),
            "Boolean" => negate(&negate(&first())),
            "Array" => call("range", json!({ "count": first() })),
            _ => pure_call(name, args),
        })
    }

    fn parse_library_call(&mut self, library: &str, method: &str, depth: usize) -> Parsed {
        if library == "Array" && method == "from" {
            self.nested += 1;
            let source = self.parse_ternary(depth);
            self.nested -= 1;
            let source = source?;
            let list = match source.get("length") {
                Some(count) => call("range", json!({ "count": count })),
                None => source,
            };
            if self.sc.eat(",") { return self.parse_lambda("map", list, depth); }
            return if self.sc.eat(")") { Ok(list) } else { Err("expected ')'".into()) };
        }
        let args = self.parse_items(")", depth)?;
        let first = || args.first().map_or(Value::Null, |(_, v)| v.clone());
        match (library, method) {
            ("Math", "round" | "min" | "max" | "floor" | "ceil" | "abs" | "sqrt" | "trunc" | "sign" | "pow") => Ok(pure_call(method, args)),
            ("Object", "keys" | "values" | "entries") => Ok(call(method, json!({ "value": first() }))),
            ("Array", "isArray") => Ok(call("isList", json!({ "value": first() }))),
            _ => Err(format!("unsupported method '{library}.{method}'")),
        }
    }

    /// Reads the function again with its arguments in place of its parameters.
    fn inline(&mut self, function: &Function, args: Vec<Value>, depth: usize) -> Parsed {
        let calls = self.names.calls.get() + 1;
        if calls > MAX_INLINED_CALLS { return Err("too many function calls".into()); }
        self.names.calls.set(calls);
        let mut names = self.names.clone();
        let params = split_top_level(&function.params);
        for (i, param) in params.iter().enumerate() {
            names.bind_pattern(param, args.get(i).unwrap_or(&Value::Null));
        }
        let value = ExprParser { sc: Scanner::new(&function.body), names, nested: 0 }.parse_body(depth + 1)?;
        if is_too_big(&value) { Err("expression is too long".into()) } else { Ok(value) }
    }

    /// What a function gives back: an expression, or a block with constants, `if` and `return`.
    fn parse_body(&mut self, depth: usize) -> Parsed {
        if !self.sc.rest().trim_start().starts_with('{') { return self.parse_ternary(depth); }
        self.sc.eat("{");
        self.parse_returns(depth)
    }

    fn parse_returns(&mut self, depth: usize) -> Parsed {
        if depth > MAX_JSX_DEPTH {
            return Err("expression exceeds max depth".into());
        }
        loop {
            if self.sc.eat(";") { continue; }
            if self.sc.eat("}") || self.sc.at_end() { return Ok(Value::Null); }
            if self.skip_constant()? { continue; }
            if self.sc.eat_word("if") {
                if !self.sc.eat("(") { return Err("expected '('".into()); }
                let cond = self.parse_ternary(depth + 1)?;
                if !self.sc.eat(")") { return Err("expected ')'".into()); }
                let start = self.sc.pos;
                let then = self.parse_branch(depth + 1)?;
                if self.sc.pos == start { return Err("unsupported statement".into()); }
                self.sc.eat(";");
                let rest = if self.sc.eat_word("else") { self.parse_branch(depth + 1)? } else { self.parse_returns(depth + 1)? };
                return Ok(call("if", json!({ "cond": cond, "then": then, "else": rest })));
            }
            if self.sc.eat_word("return") {
                let value = self.parse_ternary(depth)?;
                while !self.sc.at_end() && !self.sc.rest().trim_start().starts_with('}') {
                    self.sc.skip_one(&mut 0);
                }
                self.sc.eat("}");
                return Ok(value);
            }
            return Err("unsupported statement in a function".into());
        }
    }

    fn parse_branch(&mut self, depth: usize) -> Parsed {
        if self.sc.eat("{") { return self.parse_returns(depth); }
        if self.sc.eat_word("return") { return self.parse_ternary(depth); }
        if self.sc.rest().trim_start().starts_with("if") { return self.parse_returns(depth); }
        Err("unsupported statement in a function".into())
    }

    /// `const name = …;` inside a function.
    pub fn skip_constant(&mut self) -> Result<bool, String> {
        if !["const", "let", "var"].iter().any(|word| self.sc.eat_word(word)) { return Ok(false); }
        let source = self.sc.take_statement(true).ok_or("unfinished statement")?;
        // A constant of a function cannot be shared data: it can depend on the arguments.
        let (mut shared, before) = (Map::new(), self.names.values.len());
        self.names.declare(source, &mut shared);
        if let Some(Value::Object(constants)) = shared.remove(CONSTANTS_KEY) {
            self.names.values.extend(constants.into_iter().map(|(name, value)| (name, Rc::new(value))));
        }
        debug_assert!(self.names.values.len() >= before);
        Ok(true)
    }

    /// The function argument of `map`, `filter` and the like, up to the closing bracket.
    fn parse_lambda(&mut self, name: &str, list: Value, depth: usize) -> Parsed {
        let saved = self.names.clone();
        self.nested += 1;
        let result = self.parse_lambda_body(name, list, depth);
        self.nested -= 1;
        self.names = Names { fresh: self.names.fresh.clone(), ..saved };
        result
    }

    fn parse_lambda_body(&mut self, name: &str, list: Value, depth: usize) -> Parsed {
        let start = self.sc.pos;
        let mut args = Map::new();
        args.insert("values".into(), list);
        let Some(params) = take_arrow(&mut self.sc) else {
            // `map(format)` and `filter(Boolean)`
            let function = self.sc.take_while(is_name_char).to_string();
            if !self.sc.eat(")") { self.sc.pos = start; return Err("expected a function".into()); }
            let (item, index) = self.names.bind_item("$item");
            let value = json!({ "path": format!("@{item}") });
            let body = match self.names.functions.get(&function).cloned() {
                Some(function) => self.inline(&function, vec![value], depth)?,
                None if matches!(function.as_str(), "Boolean" | "Number" | "String") => value,
                None => return Err(format!("unknown function '{function}'")),
            };
            args.extend([("as".to_string(), json!(item)), ("index".into(), json!(index)), ("body".into(), body)]);
            return Ok(call(name, Value::Object(args)));
        };
        let params = split_top_level(&params);
        if matches!(name, "reduce" | "sort") {
            let (first, second) = self.names.bind_item(&params.join(","));
            args.insert(if name == "sort" { "a" } else { "acc" }.into(), json!(first));
            args.insert(if name == "sort" { "b" } else { "as" }.into(), json!(second));
            if let Some(third) = params.get(2) {
                args.insert("index".into(), json!(self.names.bind_local(third.trim())));
            }
        } else {
            let (item, index) = self.names.bind_item(&params.join(","));
            args.extend([("as".to_string(), json!(item)), ("index".into(), json!(index))]);
        }
        let body = self.parse_body(depth)?;
        args.insert("body".into(), body);
        if self.sc.eat(",") && name == "reduce" { args.insert("init".into(), self.parse_ternary(depth)?); }
        self.sc.eat(",");
        if self.sc.eat(")") { Ok(call(name, Value::Object(args))) } else { Err("expected ')'".into()) }
    }

    /// `.name`, `?.name`, `[index]` and methods.
    fn parse_postfix(&mut self, mut value: Value, depth: usize) -> Parsed {
        loop {
            let start = self.sc.pos;
            let optional = self.sc.eat("?.");
            if self.sc.eat("[") {
                self.nested += 1;
                let key = self.parse_ternary(depth + 1);
                self.nested -= 1;
                let key = key?;
                if !self.sc.eat("]") { return Err("expected ']'".into()); }
                value = match &key {
                    Value::String(s) => member(value, s),
                    Value::Number(n) => member(value, &n.to_string()),
                    _ => call("get", json!({ "value": value, "key": key })),
                };
                continue;
            }
            if !optional && !self.sc.eat(".") {
                self.sc.pos = start;
                return Ok(value);
            }
            self.sc.skip_ws();
            let name = self.sc.take_while(is_name_char);
            if name.is_empty() { return Err("expected identifier".into()); }
            if !self.sc.rest().starts_with('(') {
                value = match name {
                    "length" => call("count", json!({ "value": value })),
                    // What a control passes to its handler is the value itself.
                    "target" | "currentTarget" | "value" | "checked" if value["path"] == EVENT => value,
                    _ => member(value, name),
                };
                continue;
            }
            self.sc.bump();
            let outside = self.nested == 0 && name == "map";
            match self.parse_method(name, value.clone(), depth + 1) {
                Ok(next) => value = next,
                // `items.map(item => <Row/>)`
                Err(_) if outside => {
                    self.sc.pos = start;
                    return Ok(value);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn parse_method(&mut self, name: &str, value: Value, depth: usize) -> Parsed {
        if matches!(name, "map" | "filter" | "find" | "findIndex" | "some" | "every" | "reduce") {
            return self.parse_lambda(name, value, depth);
        }
        if name == "sort" || name == "toSorted" {
            if self.sc.eat(")") { return Ok(call("sort", json!({ "values": value }))); }
            return self.parse_lambda("sort", value, depth);
        }
        let args: Vec<Value> = self.parse_items(")", depth)?.into_iter().map(|(_, v)| v).collect();
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
        Ok(match name {
            "toFixed" => call("formatNumber", json!({ "value": value, "decimals": args.first().cloned().unwrap_or(json!(0)), "grouping": false })),
            "toLocaleString" => {
                let options = args.iter().find(|a| a.is_object() && !is_expression(a)).cloned().unwrap_or_default();
                let digits = options.get("maximumFractionDigits").or_else(|| options.get("minimumFractionDigits"));
                if options["style"] == "currency" {
                    let mut fields = json!({ "value": value, "currency": options["currency"] });
                    if let Some(digits) = digits { fields["decimals"] = digits.clone(); }
                    call("formatCurrency", fields)
                } else if options["style"] == "percent" {
                    let percent = call("mul", json!({ "a": value, "b": 100 }));
                    let text = call("formatNumber", json!({ "value": percent, "decimals": digits.cloned().unwrap_or(json!(0)) }));
                    call("concat", json!({ "values": [text, "%"] }))
                } else if let Some(digits) = options.get("minimumFractionDigits") {
                    call("formatNumber", json!({ "value": value, "decimals": digits }))
                } else {
                    let rounded = call("round", json!({ "value": value, "decimals": digits.cloned().unwrap_or(json!(3)) }));
                    call("formatNumber", json!({ "value": rounded }))
                }
            }
            "toString" | "valueOf" => call("concat", json!({ "values": [value] })),
            "toUpperCase" => call("upper", json!({ "value": value })),
            "toLowerCase" => call("lower", json!({ "value": value })),
            "trim" => call("trim", json!({ "value": value })),
            "split" => call("split", json!({ "value": value, "separator": arg(0) })),
            "replace" | "replaceAll" => call("replace", json!({ "value": value, "from": arg(0), "to": arg(1), "all": name == "replaceAll" })),
            "includes" | "indexOf" | "startsWith" | "endsWith" => call(name, json!({ "value": value, "item": arg(0) })),
            "padStart" => call("padStart", json!({ "value": value, "length": arg(0), "fill": args.get(1).cloned().unwrap_or(json!(" ")) })),
            "repeat" => call("repeat", json!({ "value": value, "count": arg(0) })),
            "slice" | "substring" => call("slice", json!({ "value": value, "start": arg(0), "end": arg(1) })),
            "at" => call("get", json!({ "value": value, "key": arg(0) })),
            "join" => call("concat", json!({ "values": value, "separator": args.first().cloned().unwrap_or(json!(",")) })),
            "reverse" | "toReversed" => call("reverse", json!({ "value": value })),
            "concat" => list_of(std::iter::once(value).chain(args).map(|v| (true, v)).collect()),
            "fill" => call("map", json!({ "values": value, "as": "$filled", "index": "$at", "body": arg(0) })),
            _ => return Err(format!("unsupported method '{name}'")),
        })
    }
}

/// A list literal. Only one with `...spread` has to be put together later.
fn list_of(items: Vec<(bool, Value)>) -> Value {
    if items.iter().all(|(spread, _)| !spread) {
        return Value::Array(items.into_iter().map(|(_, v)| v).collect());
    }
    let parts: Vec<Value> = items.into_iter().map(|(spread, v)| if spread { json!({ "spread": v }) } else { json!({ "item": v }) }).collect();
    call("list", json!({ "parts": parts }))
}

pub(super) fn options_list(parts: Vec<(bool, Value)>) -> Value {
    list_of(parts)
}

fn pure_call(name: &str, items: Vec<(bool, Value)>) -> Value {
    if items.iter().any(|(spread, _)| *spread) {
        return call(name, json!({ "values": list_of(items) }));
    }
    let args: Vec<Value> = items.into_iter().map(|(_, v)| v).collect();
    if let [Value::Object(obj)] = args.as_slice() {
        if !obj.contains_key("path") && !obj.contains_key("call") {
            return call(name, args[0].clone());
        }
    }
    let positional: &[&str] = match name {
        "round" | "formatNumber" => &["value", "decimals"],
        "floor" | "ceil" | "abs" | "sqrt" | "trunc" | "sign" | "not" | "required" | "email" => &["value"],
        "clamp" => &["value", "min", "max"],
        "percent" => &["value", "total"],
        "eq" | "ne" | "gt" | "gte" | "lt" | "lte" | "mod" | "pow" => &["a", "b"],
        "if" => &["cond", "then", "else"],
        "formatCurrency" => &["value", "currency", "decimals"],
        "formatDate" => &["value", "format"],
        "pluralize" => &["count", "one", "other"],
        "add" | "sub" | "mul" | "div" | "min" | "max" if args.len() == 2 => &["a", "b"],
        "sum" | "avg" | "count" if args.len() == 1 => &["values"],
        "sum" | "avg" | "count" if args.len() == 2 && args[1].is_string() => &["values", "field"],
        _ => &[],
    };
    let mut map = Map::new();
    if !positional.is_empty() {
        map.extend(positional.iter().map(|k| (*k).to_string()).zip(args));
        return call(name, Value::Object(map));
    }
    match name {
        "add" | "sub" | "mul" | "div" | "min" | "max" | "sum" | "avg" | "count" | "concat" | "and" | "or" => {
            map.insert("values".into(), Value::Array(args));
        }
        "formatString" => {
            if let Some(template) = args.first() { map.insert("template".into(), template.clone()); }
            if args.len() > 1 { map.insert("values".into(), Value::Array(args[1..].to_vec())); }
        }
        _ => {
            if let Some(v) = args.first() { map.insert("value".into(), v.clone()); }
            if args.len() > 1 { map.insert("values".into(), Value::Array(args)); }
        }
    }
    call(name, Value::Object(map))
}

// ============================================================================
// Handlers
// ============================================================================

/// What a click or a change does: state to set, and perhaps something to send to the model.
#[derive(Default, Debug, Clone)]
pub(super) struct Handler {
    /// `{ path, value, when?, live? }`, in the order of the source.
    pub sets: Vec<Value>,
    pub action: Option<String>,
    pub message: Option<Value>,
}

impl Names {
    pub fn handler(&self, source: &str) -> Handler {
        let mut out = Handler::default();
        let source = source.trim().trim_end_matches(';').trim();
        let mut names = self.clone();
        if let Some(setter) = names.setter(source) {
            out.sets.push(json!({ "path": setter, "value": { "path": EVENT } }));
            return out;
        }
        let function = read_function(source).map(Rc::new).or_else(|| names.functions.get(source).cloned());
        let Some(function) = function else {
            if source.chars().all(is_name_char) {
                out.action = Some(source.to_string());
            } else {
                ExprParser { sc: Scanner::new(source), names, nested: 0 }.statements(&mut out, None, 0);
            }
            return out;
        };
        for (i, param) in split_top_level(&function.params).iter().enumerate() {
            names.bind_pattern(param, &if i == 0 { json!({ "path": EVENT }) } else { Value::Null });
        }
        ExprParser { sc: Scanner::new(&function.body), names, nested: 0 }.statements(&mut out, None, 0);
        out
    }

    /// `setN` of a `useState`, or `setN` for the state `n` of a `<State>` block.
    fn setter(&self, name: &str) -> Option<String> {
        if let Some(path) = self.setters.get(name) { return Some(path.clone()); }
        let rest = name.strip_prefix("set")?;
        let first = rest.chars().next().filter(char::is_ascii_uppercase)?;
        let key = format!("{}{}", first.to_ascii_lowercase(), &rest[1..]);
        (!self.functions.contains_key(name) && self.values.get(&key)?["path"] == format!("/{key}")).then(|| format!("/{key}"))
    }
}

/// Both conditions, when there is one already.
fn and_also(outer: Option<&Value>, condition: Value) -> Value {
    match outer {
        Some(outer) => call("andThen", json!({ "values": [outer, condition] })),
        None => condition,
    }
}

impl ExprParser<'_> {
    /// Reads up to the end of the block. True when it always ends with `return`.
    fn statements(&mut self, out: &mut Handler, when: Option<&Value>, depth: usize) -> bool {
        if depth > MAX_JSX_DEPTH { return true; }
        let mut when = when.cloned();
        while !self.sc.at_end() {
            if self.sc.eat(";") { continue; }
            if self.sc.eat("}") { return false; }
            let start = self.sc.pos;
            match self.statement(out, &mut when, depth) {
                Ok(true) => {
                    let mut open = 1;
                    while open > 0 && self.sc.skip_one(&mut open).is_some() {}
                    return true;
                }
                Ok(false) if self.sc.pos > start => {}
                _ => {
                    // One line that is not understood does not take the others with it.
                    self.sc.pos = start;
                    if self.sc.take_statement(true).is_none() || self.sc.pos == start { self.sc.bump(); }
                }
            }
            self.sc.skip_ws_and_comments();
        }
        false
    }

    /// `if (…) return;` narrows `when` for everything after it. True: nothing comes after.
    fn statement(&mut self, out: &mut Handler, when: &mut Option<Value>, depth: usize) -> Result<bool, String> {
        if depth > MAX_JSX_DEPTH { return Err("handler exceeds max depth".into()); }
        if self.sc.eat("{") { return Ok(self.statements(out, when.as_ref(), depth + 1)); }
        if self.skip_constant()? { return Ok(false); }
        if self.sc.eat_word("return") { return Ok(true); }
        if self.sc.eat_word("if") {
            if !self.sc.eat("(") { return Err("expected '('".into()); }
            let cond = self.parse_ternary(depth + 1)?;
            if !self.sc.eat(")") { return Err("expected ')'".into()); }
            let (mut yes, mut no) = (Some(and_also(when.as_ref(), cond.clone())), Some(and_also(when.as_ref(), negate(&cond))));
            let yes_ends = self.statement(out, &mut yes, depth + 1)?;
            self.sc.eat(";");
            let no_ends = if self.sc.eat_word("else") { self.statement(out, &mut no, depth + 1)? } else { false };
            if yes_ends != no_ends { *when = if yes_ends { no } else { yes }; }
            return Ok(yes_ends && no_ends);
        }
        let set = |out: &mut Handler, path: &str, value: Value, live: bool| {
            let mut set = json!({ "path": path, "value": value });
            if let Some(when) = when.as_ref() { set["when"] = when.clone(); }
            if live { set["live"] = json!(true); }
            out.sets.push(set);
        };
        self.sc.skip_ws_and_comments();
        let mut after = self.sc;
        let name = after.take_while(is_name_char).to_string();
        if !name.is_empty() && after.eat("(") {
            if let Some(path) = self.names.setter(&name) {
                self.sc = after;
                let (value, live) = self.parse_new_value(&path, depth)?;
                set(out, &path, value, live);
                return if self.sc.eat(")") { Ok(false) } else { Err("expected ')'".into()) };
            }
            if let Some(function) = self.names.functions.get(&name).cloned() {
                self.sc = after;
                let args: Vec<Value> = self.parse_items(")", depth + 1)?.into_iter().map(|(_, v)| v).collect();
                let mut names = self.names.clone();
                for (i, param) in split_top_level(&function.params).iter().enumerate() {
                    names.bind_pattern(param, args.get(i).unwrap_or(&Value::Null));
                }
                let calls = self.names.calls.get() + 1;
                if calls > MAX_INLINED_CALLS { return Err("too many function calls".into()); }
                self.names.calls.set(calls);
                ExprParser { sc: Scanner::new(&function.body), names, nested: 0 }.statements(out, when.as_ref(), depth + 1);
                return Ok(false);
            }
            self.sc = after;
            let mut args = self.parse_items(")", depth + 1)?.into_iter().map(|(_, v)| v);
            match (name.as_str(), args.next(), args.next()) {
                ("set" | "setState", Some(Value::String(key)), Some(value)) => set(out, &format!("/{}", key.trim_start_matches('/')), value, false),
                ("setState" | "set", Some(Value::Object(fields)), None) if !fields.contains_key("call") => {
                    for (key, value) in fields { set(out, &format!("/{key}"), value, false); }
                }
                // Sending only under a condition cannot be promised to the person who clicks.
                ("submit", id, _) if when.is_none() => {
                    out.action = Some(id.as_ref().and_then(Value::as_str).unwrap_or("submit").to_string());
                }
                ("send" | "sendMessage" | "sendPrompt" | "ask", Some(text), _) if when.is_none() => {
                    out.action = Some("sendMessage".into());
                    out.message = Some(text);
                }
                _ => {}
            }
            return Ok(false);
        }
        let target = self.parse_unary(depth)?;
        let path = target.as_object().filter(|o| o.len() == 1).and_then(|o| o.get("path")).and_then(Value::as_str)
            .ok_or("only state can be changed")?.to_string();
        let one = |op: &str, by: Value| call(op, json!({ "a": target, "b": by }));
        let value = if self.sc.eat("++") { one("add", json!(1)) }
            else if self.sc.eat("--") { one("sub", json!(1)) }
            else if self.sc.eat("+=") { one("add", self.parse_ternary(depth)?) }
            else if self.sc.eat("-=") { one("sub", self.parse_ternary(depth)?) }
            else if self.sc.eat("=") { self.parse_ternary(depth)? }
            else { return Err("nothing happens here".into()); };
        set(out, &path, value, true);
        Ok(false)
    }

    /// The argument of a setter: a value, or a function of the value so far.
    fn parse_new_value(&mut self, path: &str, depth: usize) -> Result<(Value, bool), String> {
        let Some(params) = take_arrow(&mut self.sc) else {
            self.nested += 1;
            let value = self.parse_ternary(depth + 1);
            self.nested -= 1;
            return Ok((value?, false));
        };
        let saved = self.names.clone();
        self.names.bind_pattern(&params, &json!({ "path": path }));
        self.nested += 1;
        let value = self.parse_body(depth + 1);
        self.nested -= 1;
        self.names = saved;
        Ok((value?, true))
    }
}
