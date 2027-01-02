//! An interface as Markdown, for places that can only show text, such as the terminal.
use crate::a2ui::{value_to_display_string, UiNodeSnapshot, UiSnapshot};
use serde_json::Value;

const MAX_ROWS: usize = 40;
const BAR: usize = 20;
/// A line with more points than this is shown as one course.
const MAX_POINTS: usize = 12;

/// What the interface shows right now: its words, numbers and tables, and what is filled in or chosen.
pub fn as_markdown(snapshot: &UiSnapshot) -> String {
    let mut blocks = Vec::new();
    if let Some(root) = snapshot.root_instance_id.as_deref() { walk(snapshot, root, 0, &mut blocks); }
    blocks.retain(|block| !block.trim().is_empty());
    // Single lines stay together. Titles, tables, notes and rules get room.
    let single = |block: &str| !block.contains('\n') && !block.starts_with("> ") && block != "---";
    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 { out.push_str(if single(&blocks[index - 1]) && single(block) && !is_title(block) { "\\\n" } else { "\n\n" }); }
        out.push_str(block);
    }
    out
}

/// The same for what a model writes between its fences, also while it is still writing.
pub fn source_as_markdown(source: &str) -> String {
    crate::intelligent_ui::compile_inline_jsx_to_a2ui_spec("shown", source, false)
        .and_then(|spec| crate::a2ui::draw_unsaved(&spec)).map(|snapshot| as_markdown(&snapshot)).unwrap_or_default()
}

fn is_title(block: &str) -> bool { block.starts_with("**") || block.starts_with("#### ") }

/// The name of a table or chart. It stands right above it.
fn caption(text: &str) -> String { if text.is_empty() { String::new() } else { format!("#### {text}") } }

fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if matches!(c, '\\' | '*' | '_' | '`' | '<' | '|' | '#' | '~') { out.push('\\'); }
        out.push(if c == '\n' { ' ' } else { c });
    }
    out
}

fn prop(node: &UiNodeSnapshot, names: &[&str]) -> String {
    names.iter().filter_map(|name| node.props.get(*name)).map(|v| plain(&value_to_display_string(v)))
        .find(|text| !text.is_empty()).unwrap_or_default()
}

/// Longer texts may hold Markdown of their own.
fn markdown(node: &UiNodeSnapshot) -> String {
    node.props.get("text").map(value_to_display_string).unwrap_or_default().trim().to_string()
}

fn list<'a>(node: &'a UiNodeSnapshot, name: &str) -> &'a [Value] {
    node.props.get(name).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// The text of the first of these fields, or of the value itself when it is no object.
fn field(value: &Value, names: &[&str]) -> String {
    if !value.is_object() { return plain(&value_to_display_string(value)); }
    names.iter().filter_map(|name| value.get(*name)).map(|v| plain(&value_to_display_string(v)))
        .find(|text| !text.is_empty()).unwrap_or_default()
}

fn bold(text: &str) -> String { if text.is_empty() { String::new() } else { format!("**{text}**") } }

fn words<const N: usize>(parts: [String; N]) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

fn bar(share: f64) -> String { "━".repeat(((share.clamp(0.0, 1.0) * BAR as f64).round() as usize).max(1)) }

/// `Label: value`, or the one of them that is there.
fn labelled(label: String, value: String) -> String {
    if label.is_empty() { value } else if value.is_empty() { label } else { format!("{label}: {value}") }
}

/// `▂▃▅█`: how a number went, between its lowest and its highest value. A long way is drawn from averages.
fn course(values: &[Option<f64>], low: f64, high: f64) -> String {
    let average = |part: &[Option<f64>]| {
        let known: Vec<f64> = part.iter().flatten().copied().collect();
        (!known.is_empty()).then(|| known.iter().sum::<f64>() / known.len() as f64)
    };
    let values = values.chunks(values.len().div_ceil(MAX_ROWS)).map(average);
    const STEPS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    values.map(|n| n.map_or(' ', |n| STEPS[if high > low { ((n - low) / (high - low) * 7.0).round() as usize } else { 3 }])).collect()
}

/// `right` says which columns hold numbers.
fn table(header: &[String], right: &[bool], rows: impl Iterator<Item = Vec<String>>, hidden: usize) -> String {
    let line = |cells: &[String]| format!("| {} |", cells.join(" | "));
    let rule: Vec<String> = (0..header.len()).map(|at| if right.get(at) == Some(&true) { "---:" } else { "---" }.to_string()).collect();
    let mut lines = vec![line(header), line(&rule)];
    lines.extend(rows.map(|cells| line(&cells)));
    if hidden > 0 { lines.push(format!("\n… +{hidden}")); }
    lines.join("\n")
}

fn walk(snapshot: &UiSnapshot, id: &str, depth: usize, out: &mut Vec<String>) {
    let Some(node) = snapshot.nodes.get(id).filter(|_| depth <= 32) else { return };
    let inside = |slot: &str| {
        let mut blocks = Vec::new();
        for child in node.slots.get(slot).into_iter().flatten() { walk(snapshot, child, depth + 1, &mut blocks); }
        blocks.retain(|block| !block.trim().is_empty());
        blocks
    };
    let label = || prop(node, &["label", "ariaLabel"]);
    let value = || prop(node, &["value"]);
    let variant = node.props.get("variant").and_then(Value::as_str).unwrap_or("");
    let block = match node.component.as_str() {
        "Text" => {
            let text = markdown(node);
            if matches!(variant, "h1" | "h2" | "h3" | "h4" | "title" | "heading") { bold(&text) } else { text }
        }
        "Row" | "Column" | "List" => {
            let children = inside("children");
            let across = node.component == "Row" || node.props.get("direction").and_then(Value::as_str) == Some("horizontal");
            if across && children.iter().all(|child| !child.contains('\n')) { children.join("   ") }
            else { out.extend(children); return; }
        }
        "Card" => { out.extend(inside("child")); return; }
        "Tabs" => {
            for (index, title) in list(node, "tab_titles").iter().enumerate() {
                out.push(bold(&field(title, &["title", "label"])));
                out.extend(inside(&format!("tab:{index}")));
            }
            return;
        }
        "Accordion" => {
            out.push(words([bold(&prop(node, &["title"])), prop(node, &["subtitle"])]));
            out.extend(inside("child"));
            return;
        }
        // What opens only after a click stays behind its button.
        "Button" | "Modal" => {
            let name = inside(if node.component == "Modal" { "trigger" } else { "child" }).join(" ").replace("**", "");
            let name = if name.is_empty() { label() } else { name };
            if name.is_empty() || name.starts_with("[ ") { name } else { format!("[ {name} ]") }
        }
        "Divider" => "---".into(),
        "TextField" => {
            let secret = variant == "obscured" && !value().is_empty();
            labelled(label(), if secret { "••••".into() } else if value().is_empty() { "\\_\\_\\_\\_".into() } else { bold(&value()) })
        }
        "DateTimeInput" | "Slider" => labelled(label(), bold(&value())),
        "CheckBox" => format!("{} {}", if node.props.get("value") == Some(&Value::Bool(true)) { "☑" } else { "☐" }, label()),
        "ChoicePicker" => {
            let many = variant == "multipleSelection";
            let chosen = node.props.get("value").map(|v| match v { Value::Array(items) => items.clone(), one => vec![one.clone()] }).unwrap_or_default();
            let options = list(node, "options").iter().map(|option| {
                let own = option.get("value").unwrap_or(option);
                let on = chosen.iter().any(|v| v == own || value_to_display_string(v) == value_to_display_string(own));
                let name = field(option, &["label", "value"]);
                match (many, on) { (true, true) => format!("☑ {name}"), (true, false) => format!("☐ {name}"), (false, true) => format!("● {name}"), _ => format!("○ {name}") }
            }).collect::<Vec<_>>().join("   ");
            labelled(label(), options)
        }
        "Metric" => {
            let trend = match node.props.get("trend").and_then(Value::as_str) { Some("up") => "↑", Some("down") => "↓", _ => "" };
            words([labelled(prop(node, &["label", "title"]), bold(&words([value(), prop(node, &["unit"])]))), trend.into(), prop(node, &["delta"]), prop(node, &["caption"])])
        }
        "Image" => {
            let address = node.props.get("src").and_then(Value::as_str).unwrap_or("").replace('(', "%28").replace(')', "%29");
            let (name, caption) = (prop(node, &["alt"]), prop(node, &["caption"]));
            let name = if name.is_empty() { caption.clone() } else { name };
            let shown = if address.is_empty() { name.clone() } else { format!("[{}]({address})", if name.is_empty() { &address } else { &name }) };
            words([shown, if caption == name { String::new() } else { caption }])
        }
        "Badge" => prop(node, &["text"]),
        "Progress" => {
            let number = |name: &str| node.props.get(name).and_then(Value::as_f64);
            let share = number("value").unwrap_or(0.0) / number("max").filter(|max| *max > 0.0).unwrap_or(100.0);
            let filled = bar(share);
            let rest = "─".repeat(BAR - filled.chars().count());
            words([label(), filled + &rest, format!("{:.0}%", share.clamp(0.0, 1.0) * 100.0)])
        }
        "Callout" => format!("> {}", words([bold(&prop(node, &["title"])), markdown(node).replace('\n', "\n> ")])),
        "Table" => {
            let keys = ["key", "dataIndex", "accessorKey", "accessor", "field", "id", "name", "label", "title", "header"];
            let rows = list(node, "rows");
            let mut columns: Vec<(String, String)> = ["columns", "headers", "header", "cols"].iter().map(|name| list(node, name)).find(|c| !c.is_empty()).unwrap_or(&[]).iter()
                .map(|column| (keys.iter().find_map(|key| column.get(*key)).unwrap_or(column).as_str().unwrap_or("").to_string(), field(column, &["label", "title", "header", "name", "key"])))
                .collect();
            if columns.is_empty() {
                columns = rows.first().and_then(Value::as_object).map(|row| row.keys().map(|key| (key.clone(), plain(key))).collect()).unwrap_or_default();
            }
            let header: Vec<String> = columns.iter().map(|(_, name)| name.clone()).collect();
            let asked = ["columns", "headers", "header", "cols"].iter().map(|name| list(node, name)).find(|c| !c.is_empty()).unwrap_or(&[]);
            let right: Vec<bool> = asked.iter().map(|column| column["align"] == "right").collect();
            let cells = rows.iter().take(MAX_ROWS).map(|row| columns.iter().enumerate()
                .map(|(index, (key, _))| row.get(key).or_else(|| row.get(index)).map(|cell| field(cell, &["label", "text", "value"])).unwrap_or_default()).collect());
            out.push(caption(&prop(node, &["caption", "title"])));
            if header.is_empty() { String::new() } else { table(&header, &right, cells, rows.len().saturating_sub(MAX_ROWS)) }
        }
        "Chart" => {
            let plot = node.props.get("plot").unwrap_or(&Value::Null);
            let part = |key: &str| plot.get(key).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            let (names, series) = (part("names"), part("series"));
            let number = |one: &Value, at: usize| one["values"].get(at).and_then(Value::as_f64);
            let amount = |n: Option<f64>| n.map(|n| plain(&crate::a2ui_chart::amount(plot, n))).unwrap_or_default();
            let name = |at: usize| plain(names[at].as_str().unwrap_or(""));
            let (rows, more) = (0..names.len().min(MAX_ROWS), names.len().saturating_sub(MAX_ROWS));
            out.push(caption(&prop(node, &["title"])));
            let called = |one: &Value| plain(one["name"].as_str().unwrap_or(""));
            match series {
                [] => String::new(),
                // Many points say more as a course than as a long list.
                _ if names.len() > MAX_POINTS && node.props.get("chartType").and_then(Value::as_str) == Some("line") => {
                    let period = format!("{} – {}", name(0), name(names.len() - 1));
                    let courses = series.iter().map(|one| {
                        let (low, high) = (0..names.len()).filter_map(|at| number(one, at)).fold((f64::MAX, f64::MIN), |(low, high), n| (low.min(n), high.max(n)));
                        vec![course(&(0..names.len()).map(|at| number(one, at)).collect::<Vec<_>>(), low, high), format!("{} – {}", amount(Some(low)), amount(Some(high))), called(one)]
                    });
                    table(&[period, String::new(), String::new()], &[false, true], courses, 0)
                }
                [one] => {
                    let most = (0..names.len()).filter_map(|at| number(one, at)).map(f64::abs).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
                    table(&[const { String::new() }; 3], &[false, false, true], rows.map(|at| vec![name(at), number(one, at).map(|n| bar(n.abs() / most)).unwrap_or_default(), amount(number(one, at))]), more)
                }
                several => {
                    let header: Vec<String> = std::iter::once(String::new()).chain(several.iter().map(called)).collect();
                    let right: Vec<bool> = (0..header.len()).map(|at| at > 0).collect();
                    table(&header, &right, rows.map(|at| std::iter::once(name(at)).chain(several.iter().map(|one| amount(number(one, at)))).collect()), more)
                }
            }
        }
        _ => String::new(),
    };
    out.push(block);
}
