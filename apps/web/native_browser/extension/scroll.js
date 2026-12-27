// SPDX-License-Identifier: AGPL-3.0-only
// Self-contained for both chrome.scripting and CDP. An explicit target
// must never silently redirect the action to another scroll container.
function scrollPage(args, resolved) {
  const fail = error => ({ ok: false, error });
  const point = args.x != null || args.y != null;
  let target = resolved;
  if (args.ref || args.ref_id) {
    if (!target) return fail("Missing or stale scroll ref. Refresh the snapshot.");
  } else if (args.selector) {
    let matches;
    try { matches = document.querySelectorAll(args.selector); }
    catch { return fail("Invalid scroll selector."); }
    if (matches.length !== 1) return fail("Scroll selector must match exactly one element.");
    target = matches[0];
  } else if (point) {
    if (!Number.isFinite(args.x) || !Number.isFinite(args.y)) return fail("Provide both x and y.");
    target = document.elementFromPoint(args.x, args.y);
    if (!target) return fail("Scroll point outside the viewport.");
    while (target.shadowRoot) {
      const child = target.shadowRoot.elementFromPoint(args.x, args.y);
      if (!child || child === target || child.getRootNode() !== target.shadowRoot) break;
      target = child;
    }
  }
  const direction = args.direction || "down";
  const amount = Number(args.amount || 800);
  const explicit = args.delta_x != null || args.delta_y != null;
  const dx = explicit ? Number(args.delta_x ?? 0) : direction === "left" ? -amount : direction === "right" ? amount : 0;
  const dy = explicit ? Number(args.delta_y ?? 0) : dx ? 0 : direction === "up" ? -amount : amount;
  if (![dx, dy].every(Number.isFinite) || (!dx && !dy)) return fail("Provide a non-zero scroll delta.");
  const root = (target?.ownerDocument || document).scrollingElement;
  let el = target || root;
  while (el && el !== root) {
    const style = el.ownerDocument.defaultView.getComputedStyle(el);
    const scrollable = value => /^(auto|scroll|overlay)$/.test(value);
    if ((dy && scrollable(style.overflowY) && el.scrollHeight > el.clientHeight) ||
        (dx && scrollable(style.overflowX) && el.scrollWidth > el.clientWidth)) break;
    el = el.parentElement || el.getRootNode().host;
  }
  if (!el || (el === root && target && target !== root && !point)) {
    return fail("No scrollable panel at this target. Omit the target to scroll the document.");
  }
  const x = el.scrollLeft, y = el.scrollTop;
  if (!explicit && (direction === "top" || direction === "bottom")) {
    el.scrollTo({ top: direction === "top" ? 0 : el.scrollHeight, behavior: "instant" });
  } else {
    el.scrollBy({ left: dx, top: dy, behavior: "instant" });
  }
  const moved = x !== el.scrollLeft || y !== el.scrollTop;
  return {
    ok: true, moved, scope: el === root ? "document" : "panel",
    scrollX: Math.round(el.scrollLeft), scrollY: Math.round(el.scrollTop),
    ...(moved ? {} : { warning: "No movement. Check the scroll boundary or choose a different target." }),
  };
}
