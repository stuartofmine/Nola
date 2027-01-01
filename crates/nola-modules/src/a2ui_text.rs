//! An interface as Markdown, for places that can only show text, such as the terminal.
use crate::a2ui::{value_to_display_string, UiNodeSnapshot, UiSnapshot};
use serde_json::Value;

const MAX_ROWS: usize = 40;
const BAR: usize = 20;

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

fn is_title(block: &str) -> bool { block.starts_with("**") }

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

fn table(header: &[String], rows: impl Iterator<Item = Vec<String>>, hidden: usize) -> String {
    let line = |cells: &[String]| format!("| {} |", cells.join(" | "));
    let mut lines = vec![line(header), line(&vec!["---".to_string(); header.len()])];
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
            let cells = rows.iter().take(MAX_ROWS).map(|row| columns.iter().enumerate()
                .map(|(index, (key, _))| row.get(key).or_else(|| row.get(index)).map(|cell| field(cell, &["label", "text", "value"])).unwrap_or_default()).collect());
            out.push(bold(&prop(node, &["caption", "title"])));
            if header.is_empty() { String::new() } else { table(&header, cells, rows.len().saturating_sub(MAX_ROWS)) }
        }
        "Chart" => {
            let unit = prop(node, &["unit"]);
            let mut points: Vec<(String, f64)> = list(node, "series").iter()
                .filter_map(|point| Some((field(point, &["label"]), point.get("value")?.as_f64()?))).collect();
            if points.is_empty() {
                let names = list(node, "labels");
                points = list(node, "values").iter().enumerate()
                    .filter_map(|(index, v)| Some((names.get(index).map(|name| field(name, &["label"])).unwrap_or_default(), v.as_f64()?))).collect();
            }
            let most = points.iter().map(|(_, v)| v.abs()).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
            let rows = points.iter().take(MAX_ROWS).map(|(name, v)| vec![name.clone(), bar(v.abs() / most), words([v.to_string(), unit.clone()])]);
            if points.is_empty() { bold(&prop(node, &["title"])) }
            else { table(&[prop(node, &["title"]), String::new(), String::new()], rows, points.len().saturating_sub(MAX_ROWS)) }
        }
        _ => String::new(),
    };
    out.push(block);
}
