// SPDX-License-Identifier: AGPL-3.0-only
//! Reads the source of an inline interface while it is still arriving: constants and state first,
//! then elements. What is not complete yet is left out, and open elements are closed.

use serde_json::{json, Map, Value};

use super::expr::{call, negate, take_arrow, ExprParser, Names, Scanner};
use super::{MAX_JSX_DEPTH, MAX_JSX_NODES};

#[derive(Debug, Clone)]
pub(super) enum JsxNode {
    Element(JsxElement),
    Text(String),
    Expr(Value),
    /// Children that are there only under a condition, or once for every item of a list.
    Group { rule: Map<String, Value>, children: Vec<JsxNode> },
}

#[derive(Debug, Clone)]
pub(super) struct JsxElement {
    pub tag: String,
    pub props: Map<String, Value>,
    /// The source of `onClick` and the like, with the names it may use.
    pub handlers: Vec<(String, super::expr::Handler)>,
    pub children: Vec<JsxNode>,
}

pub(super) struct JsxParser<'a> {
    sc: Scanner<'a>,
    is_final: bool,
    node_count: usize,
    pub names: Names,
}

impl<'a> JsxParser<'a> {
    pub fn new(src: &'a str, is_final: bool) -> Self {
        Self { sc: Scanner::new(src), is_final, node_count: 0, names: Names::default() }
    }

    /// The whole source. `import`, `export default function App() {` and `return (` are stepped over.
    pub fn parse_source(&mut self, model: &mut Map<String, Value>) -> Vec<JsxElement> {
        let mut roots = Vec::new();
        loop {
            self.sc.skip_ws_and_comments();
            if self.sc.at_end() || self.node_count >= MAX_JSX_NODES { return roots; }
            let start = self.sc.pos;
            if self.sc.at_element() && self.sc.peek() == Some('<') {
                match self.parse_element(0) {
                    Some(el) if el.tag.eq_ignore_ascii_case("State") => {
                        merge_state(&el, model);
                        self.names.state(model);
                    }
                    Some(el) => roots.push(el),
                    None if self.sc.at_end() => return roots,
                    None => { self.sc.pos = self.sc.pos.max(start + 1); }
                }
                continue;
            }
            if self.sc.peek() == Some('<') {
                // `<!-- … -->` or a closing tag without its opening one.
                self.sc.pos += self.sc.rest().find('>').map_or(self.sc.rest().len(), |i| i + 1);
                continue;
            }
            if self.sc.eat_word("export") || self.sc.eat_word("default") || self.sc.eat_word("async") || self.sc.eat_word("return") { continue; }
            if self.sc.eat_word("import") {
                if self.sc.take_statement(self.is_final).is_none() { return roots; }
                continue;
            }
            if self.sc.eat_word("function") {
                self.sc.skip_ws();
                let name = self.sc.take_while(|c| c.is_alphanumeric() || c == '_').to_string();
                let params = self.sc.eat("(").then(|| self.sc.skip_to_close()).flatten();
                let Some(params) = params.filter(|_| self.sc.eat("{")) else { return roots };
                // A component is where the elements are. Any other function is called later.
                if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    let Some(body) = self.sc.skip_to_close() else { return roots };
                    self.names.declare_function(&name, params, body);
                }
                continue;
            }
            if ["const", "let", "var"].iter().any(|word| self.sc.eat_word(word)) {
                self.sc.skip_ws();
                if self.enter_component() { continue; }
                let Some(source) = self.sc.take_statement(self.is_final) else { return roots };
                self.names.declare(source, model);
                continue;
            }
            if self.sc.peek() == Some('{') {
                if let Some(nodes) = self.parse_braces(0) {
                    roots.push(JsxElement { tag: "Fragment".into(), props: Map::new(), handlers: Vec::new(), children: nodes });
                    continue;
                }
                if !self.is_final { return roots; }
                self.sc.pos = start + 1;
                continue;
            }
            // Text around the elements, and brackets that close a component.
            if self.sc.take_while(|c| c.is_alphanumeric()).is_empty() { self.sc.bump(); }
        }
    }

    /// `App = () => {` or `App = () => (`
    fn enter_component(&mut self) -> bool {
        let mut ahead = self.sc;
        if !ahead.peek().is_some_and(|c| c.is_ascii_uppercase()) { return false; }
        ahead.take_while(|c| c.is_ascii_alphanumeric() || c == '_');
        if !ahead.eat("=") || take_arrow(&mut ahead).is_none() { return false; }
        self.sc = ahead;
        self.sc.eat("{");
        true
    }

    fn parse_nodes(&mut self, depth: usize) -> Vec<JsxNode> {
        let mut nodes = Vec::new();
        if depth > MAX_JSX_DEPTH { return nodes; }
        while !self.sc.at_end() && self.node_count < MAX_JSX_NODES {
            let rest = self.sc.rest();
            if rest.starts_with("</") { break; }
            if rest.starts_with("<!--") {
                self.sc.pos += rest.find("-->").map_or(rest.len(), |end| end + 3);
                continue;
            }
            match self.sc.peek() {
                Some('{') => {
                    let Some(children) = self.parse_braces(depth) else { break };
                    nodes.extend(children);
                }
                Some('<') => {
                    let start = self.sc.pos;
                    let Some(el) = self.parse_element(depth) else {
                        if self.sc.pos == start { self.sc.bump(); }
                        break;
                    };
                    nodes.push(JsxNode::Element(el));
                }
                _ => {
                    let text = self.sc.take_while(|ch| ch != '<' && ch != '{');
                    if !text.trim().is_empty() || !text.contains('\n') {
                        nodes.push(JsxNode::Text(text.to_string()));
                    }
                }
            }
        }
        nodes
    }

    /// `{…}` between elements. `None`: its end has not arrived. What cannot be read is left out.
    fn parse_braces(&mut self, depth: usize) -> Option<Vec<JsxNode>> {
        let start = self.sc.pos;
        self.sc.bump();
        if self.sc.eat("}") { return Some(Vec::new()); } // a comment
        let (names, count) = (self.names.clone(), self.node_count);
        let parsed = self.parse_child(depth + 1);
        self.names = names;
        if let Ok(nodes) = parsed {
            if self.sc.eat("}") { return Some(nodes); }
        }
        if self.sc.at_end() && !self.is_final { return None; }
        self.node_count = count;
        self.sc.pos = start + 1;
        self.sc.skip_to_close().map(|_| Vec::new())
    }

    fn expression<T>(&mut self, read: impl FnOnce(&mut ExprParser<'a>) -> Result<T, String>) -> Result<T, String> {
        let mut parser = ExprParser { sc: self.sc, names: self.names.clone(), nested: 0 };
        let result = read(&mut parser);
        self.sc.pos = parser.sc.pos;
        result
    }

    /// `text`, `open && <Card/>`, `done ? <A/> : <B/>` or `items.map(item => <Row/>)`.
    fn parse_child(&mut self, depth: usize) -> Result<Vec<JsxNode>, String> {
        if depth > MAX_JSX_DEPTH { return Err("interface exceeds max depth".into()); }
        self.sc.skip_ws_and_comments();
        let start = self.sc.pos;
        if self.sc.at_element() {
            if self.sc.eat("(") {
                let nodes = self.parse_child(depth + 1)?;
                return if self.sc.eat(")") { Ok(nodes) } else { Err("expected ')'".into()) };
            }
            let el = self.parse_element(depth).ok_or("unfinished element")?;
            return Ok(vec![JsxNode::Element(el)]);
        }
        let mut value = self.expression(|p| p.parse_or(0));
        if value.is_err() {
            // `a && (b ? <A/> : <B/>)` and `(a && <B/>)`: read only up to the first part.
            self.sc.pos = start;
            value = self.expression(|p| p.parse_equality(0));
        }
        if value.is_err() {
            self.sc.pos = start;
            if !self.sc.eat("(") { return Err("unsupported child".into()); }
            let nodes = self.parse_child(depth + 1)?;
            return if self.sc.eat(")") { Ok(nodes) } else { Err("expected ')'".into()) };
        }
        let value = value?;
        if self.sc.eat("&&") {
            let nodes = self.parse_child(depth + 1)?;
            return Ok(choose(&value, nodes, Vec::new()));
        }
        if self.expression(|p| Ok(p.eat_question()))? {
            let then = self.parse_child(depth + 1)?;
            if !self.sc.eat(":") { return Err("expected ':'".into()); }
            let other = self.parse_child(depth + 1)?;
            return Ok(choose(&value, then, other));
        }
        if self.sc.eat("?.map(") || self.sc.eat(".map(") {
            let params = take_arrow(&mut self.sc).ok_or("expected a function")?;
            let (item, index) = self.names.bind_item(&params);
            let nodes = self.parse_item(depth + 1)?;
            self.sc.eat(",");
            if !self.sc.eat(")") { return Err("expected ')'".into()); }
            let rule = [("each".to_string(), value), ("as".into(), json!(item)), ("index".into(), json!(index))];
            return Ok(vec![JsxNode::Group { rule: rule.into_iter().collect(), children: nodes }]);
        }
        Ok(match value {
            // Nothing is shown for these, as in React.
            Value::Null | Value::Bool(_) => Vec::new(),
            Value::Object(_) if value["call"] == "andThen" => match value["args"]["values"].as_array().map(Vec::as_slice) {
                Some([cond, text]) => vec![JsxNode::Expr(call("if", json!({ "cond": cond, "then": text, "else": "" })))],
                _ => vec![JsxNode::Expr(value)],
            },
            value => vec![JsxNode::Expr(value)],
        })
    }

    /// The body of `map`: an element, or a block with constants and `return`.
    fn parse_item(&mut self, depth: usize) -> Result<Vec<JsxNode>, String> {
        if !self.sc.eat("{") { return self.parse_child(depth); }
        self.parse_returns(depth)
    }

    fn parse_returns(&mut self, depth: usize) -> Result<Vec<JsxNode>, String> {
        if depth > MAX_JSX_DEPTH { return Err("interface exceeds max depth".into()); }
        loop {
            if self.sc.eat(";") { continue; }
            if self.sc.eat("}") { return Ok(Vec::new()); }
            let mut names = self.names.clone();
            let declared = self.expression(|p| { let found = p.skip_constant()?; names = p.names.clone(); Ok(found) })?;
            if declared { self.names = names; continue; }
            if self.sc.eat_word("if") {
                if !self.sc.eat("(") { return Err("expected '('".into()); }
                let cond = self.expression(|p| p.parse_ternary(0))?;
                if !self.sc.eat(")") { return Err("expected ')'".into()); }
                let then = if self.sc.eat("{") { self.parse_returns(depth + 1)? }
                    else if self.sc.eat_word("return") { self.parse_child(depth + 1)? }
                    else { return Err("unsupported statement".into()) };
                self.sc.eat(";");
                let other = if self.sc.eat_word("else") && self.sc.eat("{") { self.parse_returns(depth + 1)? } else { Vec::new() };
                let rest = if self.sc.rest().trim_start().starts_with('}') && !other.is_empty() { self.sc.eat("}"); other }
                    else { other.into_iter().chain(self.parse_returns(depth + 1)?).collect() };
                return Ok(choose(&cond, then, rest));
            }
            if !self.sc.eat_word("return") { return Err("unsupported statement".into()); }
            let nodes = self.parse_child(depth + 1)?;
            self.sc.eat(";");
            return if self.sc.eat("}") { Ok(nodes) } else { Err("expected '}'".into()) };
        }
    }

    fn parse_element(&mut self, depth: usize) -> Option<JsxElement> {
        if self.node_count >= MAX_JSX_NODES || self.sc.bump() != Some('<') { return None; }
        self.node_count += 1;
        let (mut props, mut handlers) = (Map::new(), Vec::new());
        // `<>…</>`
        if self.sc.peek() == Some('>') {
            self.sc.bump();
            let children = self.parse_nodes(depth + 1);
            self.consume_closing_tag();
            return Some(JsxElement { tag: "Fragment".into(), props, handlers, children });
        }
        let tag = self.parse_tag_name()?;
        loop {
            self.sc.skip_ws();
            if self.sc.at_end() { return None; }
            let rest = self.sc.rest();
            if rest.starts_with("{/*") {
                self.sc.pos += rest.find("*/}")? + 3;
                continue;
            }
            if rest.starts_with("/>") {
                self.sc.pos += 2;
                return Some(JsxElement { tag, props, handlers, children: Vec::new() });
            }
            if self.sc.peek() == Some('>') {
                self.sc.bump();
                break;
            }
            if self.sc.peek() == Some('{') {
                // `{...item}`
                self.sc.bump();
                self.sc.skip_to_close()?;
                continue;
            }
            let Some(name) = self.parse_tag_name() else {
                if !self.is_final { return None; }
                self.sc.bump();
                continue;
            };
            self.sc.skip_ws();
            if self.sc.peek() != Some('=') {
                props.insert(name, Value::Bool(true));
                continue;
            }
            self.sc.bump();
            self.sc.skip_ws();
            match self.sc.peek() {
                Some('"' | '\'') => { props.insert(name, Value::String(self.sc.parse_quoted_string()?)); }
                Some('{') => {
                    self.sc.bump();
                    let source = self.sc.skip_to_close()?;
                    let source = source.trim();
                    let handler = name.strip_prefix("on").is_some_and(|n| n.starts_with(|c: char| c.is_ascii_uppercase()))
                        && !source.starts_with(['"', '\'', '{']);
                    if handler {
                        handlers.push((name, self.names.handler(source)));
                    } else if let Ok(value) = self.names.parse(source) {
                        props.insert(name, value);
                    }
                }
                _ => {
                    let raw = self.sc.take_while(|c| !c.is_whitespace() && c != '>' && c != '/');
                    if !raw.is_empty() {
                        props.insert(name, self.names.parse(raw).unwrap_or_else(|_| json!(raw)));
                    }
                }
            }
        }
        // `<img src="…">` has no end of its own, as in HTML.
        if matches!(tag.as_str(), "img" | "br" | "hr" | "input") {
            if self.sc.rest().trim_start().starts_with(&format!("</{tag}")) { self.sc.skip_ws(); self.consume_closing_tag(); }
            return Some(JsxElement { tag, props, handlers, children: Vec::new() });
        }
        let children = if tag.eq_ignore_ascii_case("State") {
            // Its text is data, not elements.
            let close = self.sc.rest().to_ascii_lowercase().find("</state");
            let body = &self.sc.rest()[..close.unwrap_or(0)];
            self.sc.pos += close.unwrap_or(self.sc.rest().len());
            vec![JsxNode::Text(body.to_string())]
        } else {
            self.parse_nodes(depth + 1)
        };
        self.consume_closing_tag();
        Some(JsxElement { tag, props, handlers, children })
    }

    fn consume_closing_tag(&mut self) {
        if self.sc.rest().starts_with("</") {
            self.sc.pos += self.sc.rest().find('>').map_or(self.sc.rest().len(), |i| i + 1);
        }
    }

    fn parse_tag_name(&mut self) -> Option<String> {
        let name = self.sc.take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'));
        (!name.is_empty()).then(|| name.to_string())
    }
}

/// `cond ? then : other`. Two plain texts stay one text.
fn choose(cond: &Value, then: Vec<JsxNode>, other: Vec<JsxNode>) -> Vec<JsxNode> {
    let plain = |nodes: &[JsxNode]| match nodes {
        [] => Some(json!("")),
        [JsxNode::Expr(value)] => Some(value.clone()),
        _ => None,
    };
    if !(then.is_empty() && other.is_empty()) {
        if let (Some(a), Some(b)) = (plain(&then), plain(&other)) {
            return vec![JsxNode::Expr(call("if", json!({ "cond": cond, "then": a, "else": b })))];
        }
    }
    [(cond.clone(), then), (negate(cond), other)].into_iter().filter(|(_, nodes)| !nodes.is_empty())
        .map(|(when, children)| JsxNode::Group { rule: [("when".to_string(), when)].into_iter().collect(), children })
        .collect()
}

/// `<State>{"amount": 100}</State>`
pub(super) fn merge_state(el: &JsxElement, model: &mut Map<String, Value>) {
    let Some(JsxNode::Text(body)) = el.children.first() else { return };
    let body = body.trim();
    let value = serde_json::from_str::<Value>(body).ok().or_else(|| Names::default().parse(body).ok());
    if let Some(Value::Object(fields)) = value { model.extend(fields); }
}
