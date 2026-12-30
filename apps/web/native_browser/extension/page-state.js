// SPDX-License-Identifier: AGPL-3.0-only
// Serialized into Chrome's isolated world. Managed CDP uses the same reader
// with limit=0 because it indexes its own element refs and shadow roots.
function collectPageState(limit) {
  const encoder = typeof TextEncoder === "function" ? new TextEncoder() : null;
  const utf8Len = (s) => (encoder ? encoder.encode(s).length : s.length * 3);
  function readViewport() {
    if (!document.body) return "";
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    const lines = [];
    let length = 0;
    let bytes = 0;
    let lastY = -Infinity;
    // A clipped panel can have thousands of text nodes inside the window's
    // coordinates. Check actual painted lines, not just the parent's bounds.
    // Bound both UTF-16 code units (2800) and UTF-8 bytes (8 KiB) so CJK-heavy
    // pages stay comfortably within Nola's 24 KiB OutputStore inline budget.
    for (let scanned = 0; scanned < 25000 && length < 2800 && bytes < 8192; scanned++) {
      const node = walker.nextNode();
      if (!node) break;
      const parent = node.parentElement;
      if (!parent || !node.data.trim() || parent.matches("script,style,noscript,template,textarea,select,option")) continue;
      range.selectNodeContents(node);
      const bounds = range.getBoundingClientRect();
      if (bounds.bottom <= 0 || bounds.top >= innerHeight || bounds.right <= 0 || bounds.left >= innerWidth) continue;
      if (parent.checkVisibility && !parent.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
      const rects = range.getClientRects();
      let first, last;
      for (const rect of rects) {
        const left = Math.max(0, rect.left), right = Math.min(innerWidth, rect.right);
        const top = Math.max(0, rect.top), bottom = Math.min(innerHeight, rect.bottom);
        if (right <= left || bottom <= top) continue;
        const y = (top + bottom) / 2;
        const hit = document.elementFromPoint((left + right) / 2, y);
        if (!hit || !parent.contains(hit)) continue;
        const line = { left, right, y, height: rect.height };
        first ??= line;
        last = line;
      }
      if (!first) continue;
      // A single text node (e.g. a preformatted log) can span many screens.
      // Read only the portion between the first and last visible lines.
      let start = 0, end = node.length;
      if (rects.length > 1 && document.caretRangeFromPoint) {
        const rtl = getComputedStyle(parent).direction === "rtl";
        const a = document.caretRangeFromPoint(rtl ? first.right : first.left, first.y);
        const b = document.caretRangeFromPoint(rtl ? last.left : last.right, last.y);
        if (a?.startContainer === node) start = a.startOffset;
        if (b?.startContainer === node && b.startOffset > start) end = b.startOffset;
      }
      const text = node.data.slice(start, Math.min(end, start + 2800 - length)).replace(/\s+/g, " ").trim();
      if (text) {
        const sep = Math.abs(lastY - first.y) > first.height * 0.65 ? "\n" : " ";
        const addBytes = utf8Len(text) + 1;
        if (bytes + addBytes > 8192 && lines.length > 0) break;
        lines.push(sep, text);
        length += text.length + 1;
        bytes += addBytes;
        lastY = last.y;
      }
    }
    return lines.join("").trim();
  }
  const visibleText = readViewport();
  if (!limit) return visibleText;
  const cssEscape = (value) => {
    if (window.CSS && CSS.escape) return CSS.escape(String(value));
    return String(value).replace(/[^a-zA-Z0-9_-]/g, "\\$&");
  };
  const attrEscape = (value) => String(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  const isVisible = (el) => {
    const style = window.getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    return style.display !== "none" && style.visibility !== "hidden" && rect.width > 0 && rect.height > 0;
  };
  const textOf = (el) => {
    const value = (el.type !== "password" && el.value) || el.innerText || el.getAttribute("aria-label") ||
      el.getAttribute("placeholder") || el.getAttribute("title") || "";
    return String(value).replace(/\s+/g, " ").trim().slice(0, 120);
  };
  const selectorOf = (el) => {
    const unique = (selector) => {
      if (!selector || selector.length > 384) return false;
      try {
        const matches = document.querySelectorAll(selector);
        return matches.length === 1 && matches[0] === el;
      } catch { return false; }
    };
    const tag = el.tagName.toLowerCase();
    for (const attr of ["id", "name", "aria-label"]) {
      const value = el.getAttribute(attr);
      if (!value || value.length > 120) continue;
      const selector = attr === "id" ? "#" + cssEscape(value) : tag + "[" + attr + '="' + attrEscape(value) + '"]';
      if (unique(selector)) return selector;
    }
    const parts = [];
    let node = el;
    for (let depth = 0; node && node.nodeType === 1 && node !== document.body && depth < 24; depth += 1) {
      if (node.id && node.id.length <= 120) {
        const anchored = ["#" + cssEscape(node.id), ...parts].join(" > ");
        if (unique(anchored)) return anchored;
      }
      const nodeTag = node.tagName.toLowerCase();
      let index = 1;
      let sibling = node.previousElementSibling;
      while (sibling) {
        if (sibling.tagName.toLowerCase() === nodeTag) index += 1;
        sibling = sibling.previousElementSibling;
      }
      parts.unshift(`${nodeTag}:nth-of-type(${index})`);
      node = node.parentElement;
    }
    // A truncated ancestor chain is not necessarily a direct child of body.
    const path = parts.join(" > ");
    const selector = node === document.body ? "body > " + path : path;
    return unique(selector) ? selector : "";
  };
  const maxElements = Math.min(Math.max(Number(limit) || 55, 1), 55);
  const onscreen = [];
  const other = [];
  for (const el of document.querySelectorAll(
    "a, button, input, textarea, select, summary, [role='button'], [role='link'], [role='application'], [contenteditable='true'], [tabindex]:not([tabindex='-1']), .xterm, .xterm-screen, canvas"
  )) {
    if (!isVisible(el)) continue;
    const rect = el.getBoundingClientRect();
    if (el.tagName.toLowerCase() === "canvas" && (rect.width < 120 || rect.height < 60)) continue;
    if (rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth) {
      onscreen.push(el);
      if (onscreen.length >= maxElements) break;
    } else if (other.length < maxElements) {
      other.push(el);
    }
  }
  const interactiveElements = onscreen.concat(other).slice(0, maxElements)
    .map((el, index) => {
      const tag = el.tagName.toLowerCase();
      const rect = el.getBoundingClientRect();
      const item = {
        element_index: index + 1,
        tag,
        selector: selectorOf(el),
        rect: {
          x: Math.round(rect.left + rect.width / 2),
          y: Math.round(rect.top + rect.height / 2),
          width: Math.round(rect.width),
          height: Math.round(rect.height),
        },
      };
      const text = textOf(el);
      if (text) item.text = text;
      if (tag === "a") {
        const href = el.getAttribute("href");
        if (href && !href.startsWith("javascript:")) item.href = href.slice(0, 160);
      }
      const role = el.getAttribute("role");
      if (role) item.role = role;
      const type = el.getAttribute("type");
      if (type) item.type = type;
      const name = el.getAttribute("name");
      if (name) item.name = name.slice(0, 96);
      const label = el.getAttribute("aria-label") || el.getAttribute("placeholder");
      if (label && label !== text) item.label = label.slice(0, 120);
      if (typeof el.checked === "boolean") item.checked = el.checked;
      if (typeof el.disabled === "boolean" && el.disabled) item.disabled = true;
      const ariaChecked = el.getAttribute("aria-checked");
      if (ariaChecked) item.ariaChecked = ariaChecked;
      const ariaDisabled = el.getAttribute("aria-disabled");
      if (ariaDisabled) item.ariaDisabled = ariaDisabled;
      if (!item.selector) delete item.selector;
      return item;
    });
  return {
    title: document.title || "",
    scrollX: Math.round(window.scrollX || 0),
    scrollY: Math.round(window.scrollY || 0),
    visibleText,
    // State observations need visible text and controls. Detailed markup is
    // available through the scoped, redacted DOM snapshot action.
    pageHtml: "",
    interactiveElements,
  };
}
