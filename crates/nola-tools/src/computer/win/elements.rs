// SPDX-License-Identifier: AGPL-3.0-only
use super::*;
use std::collections::VecDeque;

struct Node {
    el: IUIAutomationElement,
    id: String,
    name: String,
    role: String,
    bounds: RECT,
    menu: bool,
}
impl Node {
    fn read(el: IUIAutomationElement) -> R<Self> {
        unsafe {
            if el.CurrentIsPassword().map_err(|_| "access")?.as_bool() {
                return Err("access");
            }
            let bounds = el.CurrentBoundingRectangle().map_err(|_| "target")?;
            let role = el
                .CurrentLocalizedControlType()
                .unwrap_or_default()
                .to_string();
            let name = el
                .CurrentName()
                .unwrap_or_default()
                .to_string()
                .chars()
                .take(256)
                .collect::<String>();
            let pid = el.CurrentProcessId().map_err(|_| "target")?;
            let aid = el.CurrentAutomationId().unwrap_or_default();
            let id = super::super::sha256_hex(
                format!("{pid}:{aid}:{role}:{name}:{bounds:?}").as_bytes(),
            )[..24]
                .to_string();
            let menu = el.CurrentControlType().ok() == Some(UIA_MenuItemControlTypeId);
            Ok(Self {
                el,
                id,
                name,
                role,
                bounds,
                menu,
            })
        }
    }
    fn describe(&self) -> Value {
        json!({"element_id":self.id,"role":self.role,"text":self.name,"bounds":rect(self.bounds),"source":"accessibility"})
    }
    fn invoke(&self, expand: bool) -> R<()> {
        unsafe {
            if expand {
                let pattern: IUIAutomationExpandCollapsePattern = self
                    .el
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map_err(|_| "target")?;
                pattern.Expand().map_err(|_| "access")
            } else {
                let pattern: IUIAutomationInvokePattern = self
                    .el
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|_| "target")?;
                pattern.Invoke().map_err(|_| "access")
            }
        }
    }
}
fn snapshot(ui: &IUIAutomation, w: &Window) -> R<Vec<Node>> {
    unsafe {
        let root = ui.ElementFromHandle(w.hwnd).map_err(|_| "access")?;
        let walker = ui.ControlViewWalker().map_err(|_| "access")?;
        let mut pending = VecDeque::from([root]);
        let mut nodes = Vec::new();
        let mut count = 1;
        while let Some(el) = pending.pop_front() {
            if el.CurrentIsPassword().map(|v| v.as_bool()).unwrap_or(true) {
                continue;
            }
            if count < 500 {
                let mut next = walker.GetFirstChildElement(&el);
                while let Ok(child) = next {
                    next = walker.GetNextSiblingElement(&child);
                    pending.push_back(child);
                    count += 1;
                    if count >= 500 {
                        break;
                    }
                }
            }
            if el.CurrentIsOffscreen().map(|v| v.as_bool()).unwrap_or(true) {
                continue;
            }
            if let Ok(node) = Node::read(el) {
                nodes.push(node)
            }
        }
        Ok(nodes)
    }
}
fn center(bounds: RECT, w: &Window) -> R<POINT> {
    let width = bounds.right.saturating_sub(bounds.left);
    let height = bounds.bottom.saturating_sub(bounds.top);
    if width <= 0 || height <= 0 {
        return Err("target");
    }
    let p = POINT {
        x: bounds.left + width / 2,
        y: bounds.top + height / 2,
    };
    unsafe {
        if GetForegroundWindow() != w.hwnd || GetAncestor(WindowFromPoint(p), GA_ROOT) != w.hwnd {
            return Err("focus");
        }
    }
    Ok(p)
}
fn select_menu(ui: &IUIAutomation, w: &Window, a: &Value) -> R<Value> {
    let path = a["menu_path"]
        .as_array()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 10
                && v.iter()
                    .all(|s| s.as_str().is_some_and(|n| !n.trim().is_empty()))
        })
        .ok_or("invalid")?;
    for (i, name) in path.iter().enumerate() {
        if unsafe { GetForegroundWindow() } != w.hwnd {
            return Err("focus");
        }
        let mut matches = snapshot(ui, w)?
            .into_iter()
            .filter(|n| n.menu && name == &n.name);
        let item = matches.next().ok_or("target")?;
        if matches.next().is_some() {
            return Err("target");
        }
        item.invoke(i + 1 < path.len())?;
        sleep(Duration::from_millis(120));
    }
    Ok(json!({}))
}
fn text(action: &str, a: &Value, nodes: &[Node], w: &Window) -> R<Value> {
    let query = if action == "read_text" {
        String::new()
    } else {
        a["query"]
            .as_str()
            .or(a["text"].as_str())
            .filter(|s| !s.trim().is_empty())
            .ok_or("invalid")?
            .to_lowercase()
    };
    let matches = |s: &str| !s.is_empty() && s.to_lowercase().contains(&query);
    let mut rows = Vec::new();
    if string(a, "source") != "ocr" && a["include_accessibility"] != false {
        rows.extend(
            nodes
                .iter()
                .filter(|n| matches(&n.name))
                .map(Node::describe),
        );
    }
    if rows.is_empty() && string(a, "source") != "accessibility" && a["include_ocr"] != false {
        rows = capture::ocr(a)?
            .into_iter()
            .filter(|r| matches(string(r, "text")))
            .collect();
    }
    if rows.is_empty() {
        return Err("target");
    }
    if action == "click_text" {
        if rows.len() != 1 {
            return Err("target");
        }
        let p = center(capture::region(&rows[0]["bounds"])?, w)?;
        input::pointer("click", a, p)?;
    }
    let count = rows.len();
    rows.truncate(100);
    Ok(json!({"match_count":count,"matches":rows}))
}
pub fn run(action: &str, a: &Value, dir: &Path) -> R<Value> {
    let ui: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
        .map_err(|_| "access")?;
    if action == "element_at" {
        let el = unsafe { ui.ElementFromPoint(point(a)?) }.map_err(|_| "target")?;
        return Ok(Node::read(el)?.describe());
    }
    let w = window(a, false)?;
    if action == "select_menu" {
        return select_menu(&ui, &w, a);
    }
    let is_text = matches!(
        action,
        "read_text" | "find_text" | "wait_for_text" | "click_text"
    );
    let nodes = if is_text && (string(a, "source") == "ocr" || a["include_accessibility"] == false)
    {
        vec![]
    } else {
        match snapshot(&ui, &w) {
            Ok(nodes) => nodes,
            Err(_)
                if is_text
                    && string(a, "source") != "accessibility"
                    && a["include_ocr"] != false =>
            {
                vec![]
            }
            Err(code) => return Err(code),
        }
    };
    if is_text {
        return text(action, a, &nodes, &w);
    }
    if matches!(action, "accessibility_snapshot" | "observe" | "list_menus") {
        let elements = nodes
            .iter()
            .filter(|n| action != "list_menus" || n.menu)
            .map(Node::describe)
            .collect::<Vec<_>>();
        return Ok(json!({"window":w.describe(),"elements":elements}));
    }
    let id = string(a, "element_id");
    let role = string(a, "role");
    let query = string(a, "query").to_lowercase();
    if id.is_empty() && query.is_empty() && role.is_empty() {
        return Err("invalid");
    }
    let mut hits = nodes.iter().filter(|n| {
        (id.is_empty() || id == n.id)
            && (role.is_empty() || role == n.role)
            && (query.is_empty() || n.name.to_lowercase().contains(&query))
    });
    let node = hits.next().ok_or("target")?;
    if action == "wait_for_element" {
        return Ok(node.describe());
    }
    if hits.next().is_some() {
        return Err("target");
    }
    if action == "screenshot_element" {
        return capture::shot(node.bounds, dir);
    }
    if unsafe { GetForegroundWindow() } != w.hwnd {
        return Err("focus");
    }
    match action {
        "click_element" | "scroll_element" | "drag_element" => {
            let p = center(node.bounds, &w)?;
            input::pointer(action.trim_end_matches("_element"), a, p)?;
        }
        "type_element" => {
            unsafe {
                node.el.SetFocus().map_err(|_| "focus")?;
                if !node
                    .el
                    .CurrentHasKeyboardFocus()
                    .map_err(|_| "focus")?
                    .as_bool()
                    || GetForegroundWindow() != w.hwnd
                {
                    return Err("focus");
                }
            }
            input::run("type_text", a)?;
        }
        "set_element_value" => {
            let value = a["value"]
                .as_str()
                .filter(|s| s.len() <= 65536)
                .ok_or("invalid")?;
            unsafe {
                let pattern: IUIAutomationValuePattern = node
                    .el
                    .GetCurrentPatternAs(UIA_ValuePatternId)
                    .map_err(|_| "target")?;
                pattern.SetValue(&BSTR::from(value)).map_err(|_| "access")?;
            }
        }
        "press_element" => node.invoke(false)?,
        _ => return Err("invalid"),
    }
    Ok(json!({}))
}
