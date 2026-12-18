import ctypes
import ctypes.util
import hashlib
import json
import os
import platform
import plistlib
import re
import subprocess
import sys
import tempfile
import time
import urllib.parse
import xml.parsers.expat
from pathlib import Path

MIN_SCREEN_COORDINATE = -100000
MAX_SCREEN_COORDINATE = 100000
MIN_ELEMENT_OFFSET = -10000
MAX_ELEMENT_OFFSET = 10000
DEFAULT_PASTE_SETTLE_MS = 120
CG_MOUSE_EVENT_CLICK_STATE_FIELD = 1
ALLOWED_ELEMENT_ACTIONS = {
    "AXPress", "AXShowMenu", "AXIncrement", "AXDecrement",
    "AXConfirm", "AXCancel", "AXRaise", "AXShowAlternateUI", "AXShowDefaultUI",
}
ALLOWED_WINDOW_ACTIONS = {
    "raise", "minimize", "zoom", "enter_full_screen", "exit_full_screen", "toggle_full_screen",
}
COMPUTER_ACTIONS = [
    "status", "observe", "list_displays", "screenshot", "screenshot_element", "screenshot_window",
    "zoom", "read_text", "find_text", "move_to_text", "click_text", "select_text",
    "assert_text", "wait_for_text", "wait", "accessibility_snapshot", "element_at", "press_at",
    "type_at", "scroll_at", "move_to_element", "click_element", "press_element", "focus_element",
    "perform_element_action", "type_element", "set_element_value", "assert_element", "wait_for_element",
    "get_position", "move_mouse", "mouse_down", "mouse_up", "click", "drag", "drag_element",
    "type_text", "get_clipboard", "set_clipboard", "copy_selection", "assert_clipboard",
    "wait_for_clipboard", "press_key", "hotkey", "key_down", "key_up", "scroll", "scroll_element",
    "list_apps", "assert_app", "wait_for_app", "list_windows", "focus_window", "set_window_bounds",
    "perform_window_action", "close_window", "assert_window", "wait_for_window", "list_menus",
    "select_menu", "activate_app", "quit_app", "open_item",
]

KEY_CODES = {
    "Enter": 36, "Tab": 48, "Escape": 53, "Backspace": 51, "Delete": 117, "Space": 49,
    "Home": 115, "End": 119, "PageUp": 116, "PageDown": 121,
    "ArrowLeft": 123, "ArrowRight": 124, "ArrowDown": 125, "ArrowUp": 126,
    "F1": 122, "F2": 120, "F3": 99, "F4": 118, "F5": 96, "F6": 97, "F7": 98, "F8": 100,
    "F9": 101, "F10": 109, "F11": 103, "F12": 111, "F13": 105, "F14": 107, "F15": 113,
    "F16": 106, "F17": 64, "F18": 79, "F19": 80, "F20": 90,
}
MODIFIERS = {
    "Control": "control down", "Meta": "command down", "Command": "command down",
    "Shift": "shift down", "Alt": "option down", "Option": "option down",
}
ALPHANUMERIC_KEY_CODES = {
    "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11,
    "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21,
    "6": 22, "5": 23, "=": 24, "9": 25, "7": 26, "-": 27, "8": 28, "0": 29, "]": 30, "o": 31,
    "u": 32, "[": 33, "i": 34, "p": 35, "l": 37, "j": 38, "'": 39, "k": 40, ";": 41, "\\": 42,
    ",": 43, "/": 44, "n": 45, "m": 46, ".": 47, "`": 50,
}
PUNCTUATION_KEYS = {"/", ".", ",", "-", "=", "[", "]", ";", "'", "`", "\\"}
MODIFIER_KEY_CODES = {"Command": 55, "Shift": 56, "Option": 58, "Control": 59}
KEY_STATE_ALIASES = {"Meta": "Command", "Alt": "Option"}
_KEY_NAME_CI_MAP = {
    **{k.lower(): k for k in KEY_CODES},
    "return": "Enter", "esc": "Escape", "left": "ArrowLeft", "left_arrow": "ArrowLeft",
    "right": "ArrowRight", "right_arrow": "ArrowRight", "up": "ArrowUp", "up_arrow": "ArrowUp",
    "down": "ArrowDown", "down_arrow": "ArrowDown", "page_up": "PageUp", "page_down": "PageDown",
}
_MODIFIER_CI_MAP = {
    "command": "Command", "cmd": "Command", "meta": "Command", "control": "Control",
    "ctrl": "Control", "shift": "Shift", "option": "Option", "opt": "Option", "alt": "Option",
}


def normalize_modifier_name(raw_modifier):
    cleaned = str(raw_modifier or "").strip()
    if not cleaned:
        return None
    return _MODIFIER_CI_MAP.get(cleaned.lower())


def normalize_key_name(raw_key):
    cleaned = str(raw_key or "").strip()
    if not cleaned:
        return ""
    lowered = cleaned.lower()
    if lowered in _KEY_NAME_CI_MAP:
        return _KEY_NAME_CI_MAP[lowered]
    if lowered in _MODIFIER_CI_MAP:
        return _MODIFIER_CI_MAP[lowered]
    return cleaned


def ok(text, display, details=None):
    res = {"ok": True, "text": text, "display": display}
    if details is not None:
        res["details"] = details
    return res


def err(text, display="Computer action failed", details=None):
    res = {"ok": False, "text": text, "display": display}
    if details is not None:
        res["details"] = details
    return res


def is_macos():
    return sys.platform == "darwin"


def ensure_macos(action):
    if not is_macos():
        raise RuntimeError(f"computer {action} is currently supported on macOS only")


def _framework_path(name):
    return ctypes.util.find_library(name) or f"/System/Library/Frameworks/{name}.framework/{name}"


def accessibility_permission(prompt=False):
    if not is_macos():
        return True, "not-macos"
    framework_path = _framework_path("ApplicationServices")
    corefoundation_path = _framework_path("CoreFoundation")
    if not framework_path or not corefoundation_path:
        return False, "application services framework not available"
    try:
        app_services_lib = ctypes.CDLL(framework_path)
        core_foundation = ctypes.CDLL(corefoundation_path)
        app_services_lib.AXIsProcessTrustedWithOptions.argtypes = [ctypes.c_void_p]
        app_services_lib.AXIsProcessTrustedWithOptions.restype = ctypes.c_bool
        core_foundation.CFDictionaryCreateMutable.argtypes = [ctypes.c_void_p, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
        core_foundation.CFDictionaryCreateMutable.restype = ctypes.c_void_p
        core_foundation.CFDictionarySetValue.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p]
        core_foundation.CFDictionarySetValue.restype = None
        core_foundation.CFRelease.argtypes = [ctypes.c_void_p]
        core_foundation.CFRelease.restype = None

        key_ref = ctypes.c_void_p.in_dll(app_services_lib, "kAXTrustedCheckOptionPrompt")
        true_ref = ctypes.c_void_p.in_dll(core_foundation, "kCFBooleanTrue")
        false_ref = ctypes.c_void_p.in_dll(core_foundation, "kCFBooleanFalse")
        options = core_foundation.CFDictionaryCreateMutable(None, 0, None, None)
        if not options:
            return False, "failed to build AX options dictionary"
        try:
            core_foundation.CFDictionarySetValue(options, key_ref.value, true_ref.value if prompt else false_ref.value)
            trusted = bool(app_services_lib.AXIsProcessTrustedWithOptions(options))
        finally:
            core_foundation.CFRelease(options)
        return trusted, ""
    except Exception as exc:
        return False, f"accessibility check failed: {exc}"


def screen_capture_permission(prompt=False):
    if not is_macos():
        return True, "not-macos"
    framework_path = _framework_path("CoreGraphics")
    if not framework_path:
        return False, "core graphics framework not available"
    try:
        core_graphics = ctypes.CDLL(framework_path)
        preflight = getattr(core_graphics, "CGPreflightScreenCaptureAccess", None)
        request = getattr(core_graphics, "CGRequestScreenCaptureAccess", None)
        if preflight is None:
            return False, "CGPreflightScreenCaptureAccess is unavailable"
        preflight.argtypes = []
        preflight.restype = ctypes.c_bool
        if request is not None:
            request.argtypes = []
            request.restype = ctypes.c_bool
        if bool(preflight()) or (prompt and request is not None and bool(request())):
            return True, ""
        return False, ""
    except Exception as exc:
        return False, f"screen capture check failed: {exc}"


def computer_permission_status():
    ax_ok, ax_detail = accessibility_permission(False)
    screen_ok, screen_detail = screen_capture_permission(False)
    return {
        "accessibility_permission": ax_ok,
        "accessibility_detail": ax_detail,
        "screen_recording_permission": screen_ok,
        "screen_recording_detail": screen_detail,
    }


def int_arg(args, key, default, low, high):
    try:
        raw = args.get(key)
        value = int(default if raw is None or raw == "" else raw)
    except (TypeError, ValueError) as exc:
        raise RuntimeError(f"{key} must be an integer") from exc
    if value < low or value > high:
        raise RuntimeError(f"{key} must be between {low} and {high}")
    return value


def float_arg(args, key, low, high):
    try:
        value = float(args.get(key))
    except (TypeError, ValueError) as exc:
        raise RuntimeError(f"{key} must be a number") from exc
    if value < low or value > high:
        raise RuntimeError(f"{key} must be between {low} and {high}") from None
    return value


def _has_arg(args, key):
    return args.get(key) is not None and args.get(key) != ""


def optional_int_arg(args, key, low, high):
    if not _has_arg(args, key):
        return None
    return int_arg(args, key, low, low, high)


def bool_arg(args, key, default):
    raw = args.get(key)
    if raw is None:
        return default
    if isinstance(raw, bool):
        return raw
    if isinstance(raw, str):
        value = raw.strip().lower()
        if value in {"true", "1", "yes", "on"}:
            return True
        if value in {"false", "0", "no", "off"}:
            return False
    if isinstance(raw, (int, float)) and raw in (0, 1):
        return bool(raw)
    return default


def optional_bool_arg(args, key):
    if key not in args or not _has_arg(args, key):
        return None
    return bool_arg(args, key, False)


def _validated_str(args, key, max_len, *, required=False, aliases=()):
    raw = args.get(key)
    for alias in aliases:
        if raw is None or raw == "":
            raw = args.get(alias)
    value = str(raw or "").strip()
    if required and not value:
        raise RuntimeError(f"{key} is required")
    if len(value) > max_len or "\n" in value or "\r" in value:
        raise RuntimeError(f"{key} is invalid")
    return value


def _match_mode_arg(args, key="match_mode", default="contains", *, normalize=True):
    raw = str(args.get(key) or default)
    mode = raw.strip().lower() if normalize else raw
    if mode not in {"contains", "exact"}:
        raise RuntimeError(f"{key} must be contains/exact")
    return mode


def _confidence_arg(args, key="min_confidence", default=0.25):
    raw = args.get(key, default)
    value = float(default if raw is None or raw == "" else raw)
    if value < 0 or value > 1:
        raise RuntimeError(f"{key} must be between 0 and 1")
    return value


def _required_text_arg(args, key="text", max_len=10000):
    value = args.get(key)
    if not isinstance(value, str):
        raise RuntimeError(f"{key} is required")
    if len(value) > max_len:
        raise RuntimeError(f"{key} must be <= {max_len} characters")
    return value


def _sleep_ms(ms):
    if ms:
        time.sleep(ms / 1000)


def _after_action(result):
    result["_observe_after"] = True
    return result


def _rect_dict(x, y, width, height):
    return {
        "x": x,
        "y": y,
        "width": width,
        "height": height,
        "center_x": x + width / 2,
        "center_y": y + height / 2,
    }


def _xywh(src, xk="x", yk="y", wk="width", hk="height"):
    return {
        "x": float(src.get(xk) or 0),
        "y": float(src.get(yk) or 0),
        "width": float(src.get(wk) or 0),
        "height": float(src.get(hk) or 0),
    }


def _extract_screenshot_args(args, *, include_timeout=False, timeout_sec=None):
    keys = ("x", "y", "width", "height", "display_index", "display_id", "path")
    if include_timeout:
        keys = (*keys, "timeout_sec")
    extracted = {key: args.get(key) for key in keys if _has_arg(args, key)}
    if timeout_sec is not None:
        extracted["timeout_sec"] = timeout_sec
    return extracted


def _apply_screen_rect_metadata(res, source, *, always_scale=True):
    res["logical_width"] = float(source.get("width") or source.get("coordinate_width") or 0)
    res["logical_height"] = float(source.get("height") or source.get("coordinate_height") or 0)
    res["origin_x"] = float(source.get("origin_x") or source.get("coordinate_x") or 0)
    res["origin_y"] = float(source.get("origin_y") or source.get("coordinate_y") or 0)
    if always_scale:
        res["backing_scale"] = float(source.get("backing_scale") or source.get("scale_x") or 1.0)
    elif source.get("backing_scale"):
        res["backing_scale"] = float(source["backing_scale"])


class ComputerPermissionError(RuntimeError):
    def __init__(self, kind):
        super().__init__(kind)
        self.kind = kind


def _require_accessibility_permission(purpose):
    granted, detail = accessibility_permission(False)
    if not granted:
        if detail:
            raise RuntimeError(f"{purpose}: {detail}")
        raise ComputerPermissionError("accessibility")


def _require_screen_recording():
    granted, detail = screen_capture_permission(False)
    if not granted:
        if detail:
            raise RuntimeError(detail)
        raise ComputerPermissionError("screen_recording")


def _poll_until(timeout_ms, interval_ms, probe):
    started = time.monotonic()
    deadline = started + (timeout_ms / 1000)
    attempts = 0
    last = None
    while True:
        attempts += 1
        done, last = probe(attempts)
        elapsed_ms = int((time.monotonic() - started) * 1000)
        if done:
            return True, last, attempts, elapsed_ms
        now = time.monotonic()
        if now >= deadline:
            return False, last, attempts, elapsed_ms
        time.sleep(min(interval_ms / 1000, max(0, deadline - now)))


def _perform_text_input(text_value, *, clear, paste, paste_settle_ms, press_enter):
    if clear:
        clear_focused_text()
    if paste:
        paste_text_with_clipboard(text_value, settle_ms=paste_settle_ms, timeout=8)
    else:
        run_osascript(f'tell application "System Events" to keystroke "{quote_applescript(text_value)}"', timeout=20)
    if press_enter:
        press_enter_key()


def _prepend_result_header(result, header, *, skip_if_empty=False):
    existing = str(result.get("text") or "")
    if skip_if_empty and not existing:
        return header
    tail = "\n".join(existing.splitlines()[1:])
    return f"{header}\n{tail}"


def _parse_modifiers(raw_modifiers, mapping, *, min_count=0, max_count=4):
    if not isinstance(raw_modifiers, list):
        raise RuntimeError("modifiers must be an array")
    if len(raw_modifiers) < min_count or len(raw_modifiers) > max_count:
        if min_count == 0:
            raise RuntimeError(f"modifiers must contain at most {max_count} items")
        raise RuntimeError(f"modifiers must contain {min_count} to {max_count} items")
    labels, values, seen = [], [], set()
    for raw_modifier in raw_modifiers:
        canonical = normalize_modifier_name(raw_modifier)
        mapped = mapping.get(canonical) if canonical else None
        if mapped is None:
            raise RuntimeError("modifier is not supported")
        if canonical in seen:
            continue
        seen.add(canonical)
        labels.append(canonical)
        values.append(mapped)
    return labels, values


def _format_list_result(action, label, items, frontmost, item_noun):
    lines = [f"Frontmost app: {frontmost}"] if frontmost else []
    lines.append(f"{label}: {json.dumps(items, ensure_ascii=False)}")
    return ok(_action_text(action, *lines), f"listed {len(items)} {item_noun}")


def _parse_list_result(listed, marker, *, strip_frontmost=True):
    text = str(listed.get("text") or "")
    frontmost = ""
    for line in text.splitlines():
        if line.startswith("Frontmost app: "):
            raw = line.split(": ", 1)[1]
            frontmost = raw.strip() if strip_frontmost else raw
            break
    items = []
    if marker in text:
        try:
            items = json.loads(text.split(marker, 1)[1].splitlines()[0])
        except Exception:
            items = []
    return frontmost, items


def state_expectations(args):
    expectations = {}
    for key in ("enabled", "focused", "selected"):
        expected = optional_bool_arg(args, key)
        if expected is not None:
            expectations[key] = expected
    return expectations


def element_matches_state_expectations(element, expectations):
    for key, expected in expectations.items():
        if element.get(key) is not expected:
            return False
    return True


def quote_applescript(text):
    return str(text or "").replace("\\", "\\\\").replace('"', '\\"')


def applescript_string_expr(text):
    normalized = str(text or "").replace("\r\n", "\n").replace("\r", "\n")
    return " & linefeed & ".join(f'"{quote_applescript(part)}"' for part in normalized.split("\n"))


def target_expression(target):
    value = str(target or "").strip()
    if value.startswith("id:"):
        return f'application id "{quote_applescript(value[3:])}"'
    if value.startswith("app:"):
        return f'application "{quote_applescript(value[4:])}"'
    return f'application "{quote_applescript(value)}"'


def permission_from_osascript_error(detail):
    lower = detail.lower()
    if "(-1743)" in lower or "not authorized to send apple events to system events" in lower:
        return "automation"
    if "(-25211)" in lower or "assistive access" in lower or "not authorized to send keystrokes" in lower:
        return "accessibility"
    return None


def run_osascript(script, timeout=12):
    try:
        completed = subprocess.run(
            ["osascript", "-e", script],
            capture_output=True,
            text=True,
            timeout=max(1, min(float(timeout), 60)),
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        # TimeoutExpired includes the entire script, which may contain user input.
        raise RuntimeError(f"osascript timed out after {exc.timeout:g}s") from exc
    except FileNotFoundError as exc:
        raise RuntimeError("osascript is unavailable on this host") from exc
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout or "").strip()
        permission = permission_from_osascript_error(detail)
        if permission:
            raise ComputerPermissionError(permission)
        raise RuntimeError(detail or f"osascript exited with code {completed.returncode}")
    return (completed.stdout or "").strip()


def _utf8_clipboard_env():
    env = dict(os.environ)
    env["LANG"] = "en_US.UTF-8"
    env["LC_ALL"] = "en_US.UTF-8"
    return env


def _run_pb_tool(tool, *, input_text=None, check=False):
    return subprocess.run(
        [tool],
        input=input_text,
        capture_output=True,
        text=True,
        encoding="utf-8",
        env=_utf8_clipboard_env(),
        check=check,
        timeout=5,
    )


def paste_text_with_clipboard(text, settle_ms=DEFAULT_PASTE_SETTLE_MS, timeout=8):
    old = _run_pb_tool("pbpaste").stdout
    try:
        _run_pb_tool("pbcopy", input_text=text, check=True)
        output = run_osascript('tell application "System Events" to keystroke "v" using command down', timeout=timeout)
        _sleep_ms(settle_ms)
        return output
    finally:
        try:
            _run_pb_tool("pbcopy", input_text=old)
        except Exception:
            pass


def clear_focused_text():
    run_osascript(
        'tell application "System Events"\n'
        '    keystroke "a" using command down\n'
        '    key code 51\n'
        'end tell',
        timeout=8,
    )


def press_enter_key():
    run_osascript('tell application "System Events" to key code 36', timeout=8)


def screen_size():
    details = screen_details()
    if not details:
        return ""
    return f"{details['pixel_width']}x{details['pixel_height']}"


class CGPoint(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double)]


class _CGSize(ctypes.Structure):
    _fields_ = [("width", ctypes.c_double), ("height", ctypes.c_double)]


class _CGRect(ctypes.Structure):
    _fields_ = [("origin", CGPoint), ("size", _CGSize)]


def screen_details():
    if not is_macos():
        return {}
    try:
        cg = app_services()
        cg.CGMainDisplayID.restype = ctypes.c_uint32
        main_display_id = cg.CGMainDisplayID()
        cg.CGDisplayPixelsWide.argtypes = [ctypes.c_uint32]
        cg.CGDisplayPixelsWide.restype = ctypes.c_size_t
        cg.CGDisplayPixelsHigh.argtypes = [ctypes.c_uint32]
        cg.CGDisplayPixelsHigh.restype = ctypes.c_size_t
        cg.CGDisplayBounds.argtypes = [ctypes.c_uint32]
        cg.CGDisplayBounds.restype = _CGRect

        copy_mode = getattr(cg, "CGDisplayCopyDisplayMode", None)
        mode_pixel_w = getattr(cg, "CGDisplayModeGetPixelWidth", None)
        mode_pixel_h = getattr(cg, "CGDisplayModeGetPixelHeight", None)
        mode_release = getattr(cg, "CGDisplayModeRelease", None)
        if copy_mode is not None and mode_pixel_w is not None and mode_pixel_h is not None:
            copy_mode.argtypes = [ctypes.c_uint32]
            copy_mode.restype = ctypes.c_void_p
            mode_pixel_w.argtypes = [ctypes.c_void_p]
            mode_pixel_w.restype = ctypes.c_size_t
            mode_pixel_h.argtypes = [ctypes.c_void_p]
            mode_pixel_h.restype = ctypes.c_size_t
            if mode_release is not None:
                mode_release.argtypes = [ctypes.c_void_p]
                mode_release.restype = None

        display_ids = [int(main_display_id)]
        get_active = getattr(cg, "CGGetActiveDisplayList", None)
        if get_active is not None:
            max_displays = 16
            active = (ctypes.c_uint32 * max_displays)()
            count = ctypes.c_uint32(0)
            get_active.argtypes = [ctypes.c_uint32, ctypes.POINTER(ctypes.c_uint32), ctypes.POINTER(ctypes.c_uint32)]
            get_active.restype = ctypes.c_int32
            if int(get_active(max_displays, active, ctypes.byref(count))) == 0 and count.value:
                display_ids = [int(active[index]) for index in range(min(count.value, max_displays))]

        displays = []
        for display_id in display_ids:
            bounds = cg.CGDisplayBounds(display_id)
            coordinate_width = float(bounds.size.width)
            coordinate_height = float(bounds.size.height)
            pixel_width = int(cg.CGDisplayPixelsWide(display_id))
            pixel_height = int(cg.CGDisplayPixelsHigh(display_id))
            if copy_mode is not None and mode_pixel_w is not None and mode_pixel_h is not None:
                mode = copy_mode(display_id)
                if mode:
                    try:
                        pw = int(mode_pixel_w(mode))
                        ph = int(mode_pixel_h(mode))
                        if pw > 0 and ph > 0:
                            pixel_width = pw
                            pixel_height = ph
                    finally:
                        if mode_release is not None:
                            mode_release(mode)
                        else:
                            cf_release(mode)
            backing_scale = (pixel_width / coordinate_width) if coordinate_width else 1.0
            scale_y = (pixel_height / coordinate_height) if coordinate_height else backing_scale
            displays.append({
                "display_id": display_id, "is_main": display_id == int(main_display_id),
                "width": coordinate_width, "height": coordinate_height,
                "origin_x": float(bounds.origin.x), "origin_y": float(bounds.origin.y),
                "backing_scale": backing_scale, "pixel_width": pixel_width, "pixel_height": pixel_height,
                "coordinate_x": float(bounds.origin.x), "coordinate_y": float(bounds.origin.y),
                "coordinate_width": coordinate_width, "coordinate_height": coordinate_height,
                "scale_x": backing_scale, "scale_y": scale_y,
            })
        main = next((item for item in displays if item.get("is_main")), displays[0] if displays else {})
        if not main:
            return {}
        min_x = min(float(item["coordinate_x"]) for item in displays)
        min_y = min(float(item["coordinate_y"]) for item in displays)
        max_x = max(float(item["coordinate_x"]) + float(item["coordinate_width"]) for item in displays)
        max_y = max(float(item["coordinate_y"]) + float(item["coordinate_height"]) for item in displays)
        return {
            **{
                k: main[k]
                for k in (
                    "width", "height", "origin_x", "origin_y", "backing_scale",
                    "pixel_width", "pixel_height", "coordinate_x", "coordinate_y",
                    "coordinate_width", "coordinate_height", "scale_x", "scale_y",
                )
            },
            "coordinate_bounds": {
                "x": min_x,
                "y": min_y,
                "width": max_x - min_x,
                "height": max_y - min_y,
            },
            "displays": displays,
        }
    except Exception:
        return {}


def png_dimensions(path):
    try:
        with Path(path).open("rb") as handle:
            header = handle.read(24)
        if header[:8] != b"\x89PNG\r\n\x1a\n" or header[12:16] != b"IHDR":
            return {}
        return {
            "width": int.from_bytes(header[16:20], "big"),
            "height": int.from_bytes(header[20:24], "big"),
        }
    except OSError:
        return {}


def console_locked():
    if not is_macos():
        return None
    try:
        snapshot = subprocess.run(
            ["/usr/sbin/ioreg", "-a", "-n", "Root", "-d1"],
            capture_output=True, timeout=2, check=True,
        )
        root = plistlib.loads(snapshot.stdout)
        locked = root.get("IOConsoleLocked")
        return locked if isinstance(locked, bool) else None
    except (OSError, subprocess.SubprocessError, ValueError, AttributeError, xml.parsers.expat.ExpatError):
        return None


def computer_status():
    permissions = computer_permission_status()
    lines = [
        f"Platform: {sys.platform}",
        f"Python: {platform.python_version()}",
        f"Screen size: {screen_size() or '(unknown)'}",
        f"Supported actions: {json.dumps(COMPUTER_ACTIONS, ensure_ascii=False)}",
        f"Accessibility permission: {str(permissions['accessibility_permission']).lower()}",
        f"Screen recording permission: {str(permissions['screen_recording_permission']).lower()}",
    ]
    if permissions.get("accessibility_detail"):
        lines.append(f"Accessibility detail: {permissions['accessibility_detail']}")
    if permissions.get("screen_recording_detail"):
        lines.append(f"Screen recording detail: {permissions['screen_recording_detail']}")
    if is_macos():
        lines.append("Input: macOS Quartz/System Events")
        lines.append("Screenshot: screencapture")
        lines.append("Automation permission: macOS may still require Apple Events approval for System Events.")
    else:
        lines.append("Input: unsupported on this platform")
    result = ok("\n".join(lines), "computer status")
    if is_macos():
        locked = console_locked()
        result["details"] = {**permissions, "screen_locked": locked}
        result["text"] += "\nscreen_locked=" + json.dumps(locked)
    return result


def _visible_text_summary(rows, max_results, sources, **extra):
    clipped = rows[:max_results]
    return {
        "texts": clipped,
        "text_count": len(clipped),
        "full_text": "\n".join(str(item.get("text") or "") for item in clipped),
        "sources": sources,
        **extra,
    }


def _extract_positive_rect(obj, noun, bounds_label="bounds"):
    try:
        x, y, width, height = (float(obj.get(k)) for k in ("x", "y", "width", "height"))
    except (TypeError, ValueError) as exc:
        raise RuntimeError(f"matched {noun} has no usable {bounds_label}") from exc
    if width <= 0 or height <= 0:
        raise RuntimeError(f"matched {noun} has invalid {bounds_label}")
    return x, y, width, height


def _parse_bounds_csv(raw, *, include_center=False):
    x_text, y_text, width_text, height_text = raw.split(",", 3)
    x, y, width, height = int(float(x_text)), int(float(y_text)), int(float(width_text)), int(float(height_text))
    return _rect_dict(x, y, width, height) if include_center else {"x": x, "y": y, "width": width, "height": height}


def _action_text(action, *lines, output=None):
    parts = [f"Computer action: {action}", *lines]
    if output:
        parts.append(f"Output: {output}")
    return "\n".join(parts)


def observe(args, state_dir):
    flags = {
        "include_screenshot": bool_arg(args, "include_screenshot", bool_arg(args, "screenshot", True)),
        "include_accessibility": bool_arg(args, "include_accessibility", True),
        "include_windows": bool_arg(args, "include_windows", True),
        "include_apps": bool_arg(args, "include_apps", False),
        "include_position": bool_arg(args, "include_position", True),
        "include_text": bool_arg(args, "include_text", True),
        "include_ocr_text": bool_arg(args, "include_ocr_text", False),
    }
    include_values = bool_arg(args, "include_values", True)
    include_actions = bool_arg(args, "include_actions", True)
    include_state = bool_arg(args, "include_state", True)
    include_background_apps = bool_arg(args, "include_background_apps", False)
    max_elements = int_arg(args, "max_elements", 80, 1, 500)
    max_windows = int_arg(args, "max_windows", 30, 1, 200)
    max_apps = int_arg(args, "max_apps", 50, 1, 500)
    max_text_results = int_arg(args, "max_text_results", 80, 1, 500)
    text_min_confidence = _confidence_arg(args, "text_min_confidence", 0.25)
    timeout_sec = int_arg(args, "timeout_sec", 20, 1, 120)

    details = {
        "observed_at_ms": int(time.time() * 1000),
        "status": {
            "platform": sys.platform,
            "python": platform.python_version(),
            "screen_size": screen_size() or "",
            "supported_actions": COMPUTER_ACTIONS,
            **computer_permission_status(),
        },
        **flags,
    }
    observed, warnings, visible_text_rows, visible_text_seen, visible_text_sources = ["status"], [], [], set(), []

    missing = set()

    def warn(component, exc):
        if isinstance(exc, ComputerPermissionError):
            missing.add(exc.kind)
        warnings.append(f"{component} failed: {exc}")

    screen = screen_details()
    if screen:
        displays = screen.get("displays") if isinstance(screen.get("displays"), list) else []
        details.update({"screen": screen, "displays": displays, "display_count": len(displays)})
        observed.append("displays")
    else:
        warnings.append("displays failed: screen details are unavailable")

    if flags["include_position"]:
        try:
            x, y = current_position()
            details["cursor"] = {"x": x, "y": y}
            observed.append("cursor")
        except Exception as exc:
            warn("cursor", exc)

    if flags["include_windows"]:
        try:
            frontmost, windows = _parse_list_result(list_windows({"max_windows": max_windows}, state_dir), "Windows: ")
            details["windows"] = windows
            if frontmost:
                details["frontmost_app"] = frontmost
            observed.append("windows")
        except Exception as exc:
            warn("windows", exc)

    if flags["include_accessibility"]:
        try:
            ax_opts = {
                "max_elements": max_elements, "include_values": include_values,
                "include_actions": include_actions, "include_state": include_state,
            }
            meta, elements = accessibility_snapshot_elements(ax_opts)
            details["accessibility"] = {
                "frontmost_app": meta.get("frontmost_app") or "",
                "front_window": meta.get("front_window") or "",
                "elements": elements,
                **ax_opts,
            }
            for key in ("frontmost_app", "front_window"):
                if meta.get(key):
                    details[key] = meta.get(key)
            observed.append("accessibility")
            if flags["include_text"]:
                visible_text_sources.append("accessibility")
                ax_rows, visible_text_seen = visible_text_rows_from_accessibility_elements(elements, max_text_results)
                visible_text_rows.extend(ax_rows)
        except Exception as exc:
            warn("accessibility", exc)

    if flags["include_apps"]:
        try:
            frontmost, apps = apps_from_list_result(
                list_apps({"include_background": include_background_apps, "max_apps": max_apps}, state_dir)
            )
            details["apps"] = apps
            if frontmost:
                details["frontmost_app"] = frontmost
            observed.append("apps")
        except Exception as exc:
            warn("apps", exc)

    screenshot = None
    if flags["include_screenshot"]:
        try:
            screenshot_args = _extract_screenshot_args(args, timeout_sec=timeout_sec)
            screenshot = take_screenshot(screenshot_args, state_dir)
            shot_details = {"path": str(screenshot), "pixel_size": png_dimensions(screenshot)}
            region = screenshot_region(screenshot_args)
            if region:
                shot_details["crop"] = region
            display = screenshot_display_selection(screenshot_args)
            if display:
                shot_details["display"] = display
            details["screenshot"] = shot_details
            observed.append("screenshot")
        except Exception as exc:
            warn("screenshot", exc)

    if flags["include_text"] and flags["include_ocr_text"] and len(visible_text_rows) < max_text_results:
        visible_text_sources.append("ocr")
        ocr_screenshot = screenshot
        if ocr_screenshot is None:
            try:
                ocr_screenshot = take_screenshot(_extract_screenshot_args(args, timeout_sec=timeout_sec), state_dir)
            except Exception as exc:
                warn("ocr text screenshot", exc)
                ocr_screenshot = None
        if ocr_screenshot is not None:
            try:
                _collect_ocr_visible_rows(
                    ocr_screenshot, args, timeout_sec, text_min_confidence,
                    visible_text_rows, visible_text_seen, max_text_results,
                )
            except Exception as exc:
                warn("ocr text", exc)

    if flags["include_text"]:
        details["visible_text"] = _visible_text_summary(
            visible_text_rows, max_text_results, visible_text_sources,
            max_text_results=max_text_results, include_ocr_text=flags["include_ocr_text"],
        )
        if visible_text_rows:
            observed.append("text")

    details.update({"observed_components": observed, "warnings": warnings})
    lines = [f"Observed components: {', '.join(observed)}"]
    if flags["include_text"]:
        lines.append(f"Visible text: {json.dumps(visible_text_rows[:max_text_results], ensure_ascii=False)}")
    lines.append(f"Observation: {json.dumps(details, ensure_ascii=False)}")
    if screenshot is not None:
        lines.append(f"Screenshot: {screenshot}")
    if warnings:
        lines.append(f"Warnings: {json.dumps(warnings, ensure_ascii=False)}")
    result = ok(_action_text("observe", *lines), f"observed desktop components: {', '.join(observed)}", details=details)
    if screenshot is not None:
        result["screenshot"] = result["screenshot_path"] = str(screenshot)
    if missing:
        result["observation_permissions"] = sorted(missing)
    return result


def list_displays(args, state_dir):
    ensure_macos("list displays")
    details = screen_details()
    if not details:
        raise RuntimeError("screen details are unavailable")
    displays = details.get("displays") if isinstance(details.get("displays"), list) else []
    main_display = next((item for item in displays if item.get("is_main")), displays[0] if displays else {})
    summary = {
        "display_count": len(displays), "main_display": main_display,
        "coordinate_bounds": details.get("coordinate_bounds") or {},
        "displays": displays, "screen": details,
    }
    text = _action_text(
        "list_displays",
        f"Screen size: {screen_size() or '(unknown)'}",
        f"Display count: {len(displays)}",
        f"Display details: {json.dumps(summary, ensure_ascii=False)}",
    )
    return ok(text, f"listed {len(displays)} displays")


def screenshot_path(raw_path, state_dir):
    value = str(raw_path or "").strip()
    if value:
        path = Path(value).expanduser()
        if path.suffix.lower() != ".png":
            path = path.with_suffix(".png")
        path.parent.mkdir(parents=True, exist_ok=True)
        return path
    root = Path(state_dir or tempfile.gettempdir()) / "computer"
    root.mkdir(parents=True, exist_ok=True)
    return root / f"computer-screenshot-{int(time.time() * 1000)}.png"


def crop_int(args, key, low, high):
    try:
        value = int(float(args.get(key)))
    except (TypeError, ValueError) as exc:
        raise RuntimeError(f"{key} must be a number") from exc
    if value < low or value > high:
        raise RuntimeError(f"{key} must be between {low} and {high}")
    return value


def screenshot_region(args):
    keys = ("x", "y", "width", "height")
    has_any = any(_has_arg(args, key) for key in keys)
    if _has_arg(args, "display_index") or _has_arg(args, "display_id"):
        if has_any:
            raise RuntimeError("display_index/display_id cannot be combined with x/y/width/height")
        region, _display = screenshot_display_region(args)
        return region
    if not has_any:
        return None
    if any(not _has_arg(args, key) for key in keys):
        raise RuntimeError("x, y, width, and height must be provided together")
    return {
        "x": crop_int(args, "x", MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE),
        "y": crop_int(args, "y", MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE),
        "width": crop_int(args, "width", 1, 100000),
        "height": crop_int(args, "height", 1, 100000),
    }


def screenshot_display_region(args):
    has_display_index = _has_arg(args, "display_index")
    has_display_id = _has_arg(args, "display_id")
    if has_display_index and has_display_id:
        raise RuntimeError("provide display_index or display_id, not both")
    details = screen_details()
    displays = details.get("displays") if isinstance(details.get("displays"), list) else []
    if not displays:
        raise RuntimeError("display details are unavailable")
    if has_display_index:
        display = displays[int_arg(args, "display_index", 1, 1, len(displays)) - 1]
    else:
        display_id = int_arg(args, "display_id", 1, 1, 2147483647)
        display = next((item for item in displays if int(item.get("display_id") or 0) == display_id), None)
        if display is None:
            raise RuntimeError(f"display_id {display_id} was not found")
    region = {
        k: int(round(float(display.get(f"coordinate_{k}") or 0)))
        for k in ("x", "y", "width", "height")
    }
    if region["width"] <= 0 or region["height"] <= 0:
        raise RuntimeError("selected display has invalid bounds")
    return region, display


def screenshot_display_selection(args):
    if not _has_arg(args, "display_index") and not _has_arg(args, "display_id"):
        return None
    _region, display = screenshot_display_region(args)
    return display


def take_screenshot(args, state_dir):
    ensure_macos("screenshot")
    _require_screen_recording()
    path = screenshot_path(args.get("path"), state_dir)
    region = screenshot_region(args)
    command = ["screencapture", "-x"]
    if region:
        command.extend(["-R", f"{region['x']},{region['y']},{region['width']},{region['height']}"])
    command.append(str(path))
    completed = subprocess.run(
        command,
        capture_output=True,
        text=True,
        timeout=int(args.get("timeout_sec") or 20),
        check=False,
    )
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout or "screencapture failed").strip()
        _require_screen_recording()
        raise RuntimeError(detail)
    return path


def screenshot_result(args, state_dir, action="screenshot"):
    path = take_screenshot(args, state_dir)
    selected_display = screenshot_display_selection(args)
    details = screen_details()
    lines = [
        f"Computer action: {action}",
        f"Platform: {sys.platform}",
        f"Screen size: {screen_size() or '(unknown)'}",
        f"Screenshot: {path}",
        f"Screenshot pixels: {json.dumps(png_dimensions(path), ensure_ascii=False)}",
        f"Screen details: {json.dumps(details, ensure_ascii=False)}",
    ]
    region = screenshot_region(args)
    if region:
        lines.append(f"Crop: {region['x']},{region['y']},{region['width']},{region['height']}")
    if selected_display:
        lines.append(f"Display: {json.dumps(selected_display, ensure_ascii=False)}")
    res = ok("\n".join(lines), f"{action}, screenshot saved")
    res["screenshot_path"] = str(path)
    if region:
        res["logical_width"] = float(region["width"])
        res["logical_height"] = float(region["height"])
        res["origin_x"] = float(region["x"])
        res["origin_y"] = float(region["y"])
        if details.get("backing_scale"):
            res["backing_scale"] = float(details["backing_scale"])
    elif selected_display:
        _apply_screen_rect_metadata(res, selected_display)
    elif details:
        _apply_screen_rect_metadata(res, details)
    return res


def text_search_query(args):
    query = _validated_str(args, "text", 200, required=True)
    return query, _match_mode_arg(args), bool_arg(args, "case_sensitive", False)


def text_search_matches(value, query, match_mode, case_sensitive=False):
    text = str(value or "").strip()
    if not text:
        return False
    expected = query if case_sensitive else query.lower()
    candidate = text if case_sensitive else text.lower()
    return candidate == expected if match_mode == "exact" else expected in candidate


def ocr_source_region(args, screenshot_path):
    region = screenshot_region(args)
    if region:
        return {key: float(value) for key, value in region.items()}
    display = screenshot_display_selection(args)
    if display:
        return _xywh(display, "coordinate_x", "coordinate_y", "coordinate_width", "coordinate_height")
    details = screen_details()
    bounds = details.get("coordinate_bounds") if isinstance(details.get("coordinate_bounds"), dict) else None
    if bounds:
        return _xywh(bounds)
    return _xywh(details, "coordinate_x", "coordinate_y", "coordinate_width", "coordinate_height")


def run_vision_text_recognition(path, timeout_sec):
    script = f'''
import Foundation
import ImageIO
import Vision

let url = URL(fileURLWithPath: {json.dumps(str(path))})
guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {{
    throw NSError(domain: "NolaOCR", code: 1, userInfo: [NSLocalizedDescriptionKey: "failed to load screenshot image"])
}}
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = true
let handler = VNImageRequestHandler(cgImage: image, options: [:])
try handler.perform([request])
let rows: [[String: Any]] = (request.results ?? []).compactMap {{ observation in
    guard let candidate = observation.topCandidates(1).first else {{ return nil }}
    let box = observation.boundingBox
    return [
        "text": candidate.string,
        "confidence": candidate.confidence,
        "x": box.origin.x,
        "y": box.origin.y,
        "width": box.size.width,
        "height": box.size.height,
    ]
}}
let data = try JSONSerialization.data(withJSONObject: rows, options: [])
FileHandle.standardOutput.write(data)
'''
    env = os.environ.copy()
    env.setdefault("CLANG_MODULE_CACHE_PATH", str(Path(tempfile.gettempdir()) / "nola-swift-module-cache"))
    completed = subprocess.run(
        ["swift", "-e", script],
        capture_output=True,
        text=True,
        timeout=timeout_sec,
        check=False,
        env=env,
    )
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout or "Vision text recognition failed").strip()
        raise RuntimeError(detail.splitlines()[0] if detail else "Vision text recognition failed")
    rows = json.loads(completed.stdout or "[]")
    if not isinstance(rows, list):
        raise RuntimeError("Vision text recognition returned invalid data")
    return [row for row in rows if isinstance(row, dict)]


def _ocr_row_to_item(row, region, text, confidence):
    nx = float(row.get("x") or 0)
    ny = float(row.get("y") or 0)
    nw = float(row.get("width") or 0)
    nh = float(row.get("height") or 0)
    x = region["x"] + nx * region["width"]
    y = region["y"] + (1.0 - ny - nh) * region["height"]
    width = nw * region["width"]
    height = nh * region["height"]
    return {"source": "ocr", "text": text, "confidence": confidence, **_rect_dict(x, y, width, height)}


def _collect_ocr_visible_rows(screenshot, region_args, timeout_sec, min_confidence, rows, seen, max_results):
    region = ocr_source_region(region_args, screenshot)
    for row in run_vision_text_recognition(screenshot, timeout_sec):
        text_value = str(row.get("text") or "").strip()
        if not text_value:
            continue
        confidence = float(row.get("confidence") or 0)
        if confidence < min_confidence:
            continue
        append_visible_text_row(rows, seen, _ocr_row_to_item(row, region, text_value, confidence), max_results)
        if len(rows) >= max_results:
            break


def _text_source_flags(args):
    include_accessibility = bool_arg(args, "include_accessibility", True)
    include_ocr = bool_arg(args, "include_ocr", True)
    if not include_accessibility and not include_ocr:
        raise RuntimeError("include_accessibility or include_ocr must be enabled")
    return include_accessibility, include_ocr


def find_text(args, state_dir):
    query, match_mode, case_sensitive = text_search_query(args)
    max_results = int_arg(args, "max_results", 20, 1, 100)
    max_elements = int_arg(args, "max_elements", 80, 1, 500)
    min_confidence = _confidence_arg(args, "min_confidence", 0.25)
    include_accessibility, include_ocr = _text_source_flags(args)

    matches = []
    candidates = []
    warnings = []
    denied = []
    screenshot = None

    if include_accessibility:
        try:
            snapshot = accessibility_snapshot(
                {
                    "max_elements": max_elements,
                    "include_values": True,
                    "include_state": True,
                    "timeout_sec": 6,
                },
                state_dir,
            )
            for element in snapshot.get("details", {}).get("elements", []):
                text_parts = [
                    str(element.get(field) or "").strip()
                    for field in ("title", "description", "value")
                    if str(element.get(field) or "").strip()
                ]
                candidates.extend(text_parts[:2])
                matched = next(
                    (text for text in text_parts if text_search_matches(text, query, match_mode, case_sensitive)),
                    "",
                )
                if not matched:
                    continue
                item = {
                    "source": "accessibility",
                    "text": matched,
                    "index": element.get("index"),
                    "role": element.get("role"),
                }
                bounds = element_bounds(element)
                if bounds:
                    item.update(_rect_dict(*bounds))
                matches.append({key: value for key, value in item.items() if value not in ("", None)})
                if len(matches) >= max_results:
                    break
        except Exception as exc:
            if isinstance(exc, ComputerPermissionError):
                denied.append(exc.kind)
            warnings.append(f"accessibility search failed: {exc}")

    if include_ocr and len(matches) < max_results:
        screenshot_args = _extract_screenshot_args(args, include_timeout=True)
        try:
            screenshot = take_screenshot(screenshot_args, state_dir)
            region = ocr_source_region(screenshot_args, screenshot)
            for row in run_vision_text_recognition(screenshot, int_arg(args, "timeout_sec", 12, 1, 120)):
                text = str(row.get("text") or "").strip()
                if text:
                    candidates.append(text)
                if not text or not text_search_matches(text, query, match_mode, case_sensitive):
                    continue
                confidence = float(row.get("confidence") or 0)
                if confidence < min_confidence:
                    continue
                matches.append(_ocr_row_to_item(row, region, text, confidence))
                if len(matches) >= max_results:
                    break
        except Exception as exc:
            if isinstance(exc, ComputerPermissionError):
                denied.append(exc.kind)
            warnings.append(f"ocr search failed: {exc}")

    details = {
        "text": query,
        "match_mode": match_mode,
        "case_sensitive": case_sensitive,
        "matches": matches[:max_results],
        "match_count": len(matches[:max_results]),
        "candidate_texts": candidates[:20],
        "warnings": warnings,
    }
    text = _action_text(
        "find_text",
        f"Query: {query}",
        f"Matches: {json.dumps(matches[:max_results], ensure_ascii=False)}",
        f"Candidate text: {json.dumps(candidates[:20], ensure_ascii=False)}",
    )
    if warnings:
        text += f"\nWarnings: {json.dumps(warnings, ensure_ascii=False)}"
    if screenshot is not None and bool_arg(args, "screenshot", False):
        text += f"\nScreenshot: {screenshot}"
    outcome = (
        err(text, f'no text matched "{query}"', details=details)
        if not matches
        else ok(text, f"found {len(matches[:max_results])} text match(es)", details=details)
    )
    if denied and not outcome["ok"]:
        outcome["observation_permissions"] = denied
    if screenshot is not None:
        outcome["screenshot"] = str(screenshot)
        if bool_arg(args, "include_screenshot", bool_arg(args, "screenshot", False)):
            outcome["screenshot_path"] = str(screenshot)
    return outcome


def visible_text_parts_from_element(element):
    parts = []
    seen = set()
    for field in ("title", "description", "value"):
        text = str(element.get(field) or "").strip()
        if not text:
            continue
        key = text.casefold()
        if key in seen:
            continue
        seen.add(key)
        parts.append(text)
    return parts


def append_visible_text_row(rows, seen, item, max_results):
    text = str(item.get("text") or "").strip()
    if not text or len(rows) >= max_results:
        return
    try:
        x_key = int(round(float(item.get("x") or 0)))
        y_key = int(round(float(item.get("y") or 0)))
    except (TypeError, ValueError):
        x_key = 0
        y_key = 0
    key = (str(item.get("source") or ""), text.casefold(), x_key, y_key)
    if key in seen:
        return
    seen.add(key)
    rows.append({key: value for key, value in item.items() if value not in ("", None)})


def visible_text_rows_from_accessibility_elements(elements, max_results):
    rows = []
    seen = set()
    for element in elements:
        if not isinstance(element, dict):
            continue
        text_parts = visible_text_parts_from_element(element)
        if not text_parts:
            continue
        item = {
            "source": "accessibility",
            "text": " | ".join(text_parts),
            "index": element.get("index"),
            "role": element.get("role"),
            "title": element.get("title"),
            "description": element.get("description"),
            "value": element.get("value"),
        }
        bounds = element_bounds(element)
        if bounds:
            item.update(_rect_dict(*bounds))
        append_visible_text_row(rows, seen, item, max_results)
        if len(rows) >= max_results:
            break
    return rows, seen


def read_text(args, state_dir):
    max_results = int_arg(args, "max_results", 120, 1, 500)
    max_elements = int_arg(args, "max_elements", 200, 1, 500)
    min_confidence = _confidence_arg(args, "min_confidence", 0.25)
    include_accessibility, include_ocr = _text_source_flags(args)

    rows = []
    seen = set()
    warnings = []
    denied = []
    sources = []
    frontmost_app = ""
    front_window = ""
    screenshot = None

    if include_accessibility:
        sources.append("accessibility")
        try:
            snapshot = accessibility_snapshot(
                {"max_elements": max_elements, "include_values": True, "include_state": True},
                state_dir,
            )
            details = snapshot.get("details", {})
            frontmost_app = str(details.get("frontmost_app") or "")
            front_window = str(details.get("front_window") or "")
            rows, seen = visible_text_rows_from_accessibility_elements(
                details.get("elements", []),
                max_results,
            )
        except Exception as exc:
            if isinstance(exc, ComputerPermissionError):
                denied.append(exc.kind)
            warnings.append(f"accessibility read failed: {exc}")

    if include_ocr and len(rows) < max_results:
        sources.append("ocr")
        screenshot_args = _extract_screenshot_args(args, include_timeout=True)
        try:
            screenshot = take_screenshot(screenshot_args, state_dir)
            _collect_ocr_visible_rows(
                screenshot, screenshot_args, int_arg(args, "timeout_sec", 20, 1, 120),
                min_confidence, rows, seen, max_results,
            )
        except Exception as exc:
            if isinstance(exc, ComputerPermissionError):
                denied.append(exc.kind)
            warnings.append(f"ocr read failed: {exc}")

    details = _visible_text_summary(
        rows, max_results, sources,
        frontmost_app=frontmost_app, front_window=front_window, warnings=warnings,
    )
    text = _action_text(
        "read_text",
        f"Text count: {details['text_count']}",
        f"Visible text: {json.dumps(details['texts'], ensure_ascii=False)}",
    )
    if warnings:
        text += f"\nWarnings: {json.dumps(warnings, ensure_ascii=False)}"
    if screenshot is not None and bool_arg(args, "screenshot", False):
        text += f"\nScreenshot: {screenshot}"
    if not rows and warnings and len(warnings) >= len(sources):
        outcome = err(text, "read text failed", details=details)
    else:
        outcome = ok(text, f"read {details['text_count']} visible text item(s)", details=details)
    if denied and not outcome["ok"]:
        outcome["observation_permissions"] = denied
    if screenshot is not None:
        outcome["screenshot"] = str(screenshot)
        if bool_arg(args, "include_screenshot", bool_arg(args, "screenshot", False)):
            outcome["screenshot_path"] = str(screenshot)
    return outcome


def _parse_text_match_source(args):
    source = str(args.get("source") or "any").strip().lower()
    if source not in {"any", "accessibility", "ocr"}:
        raise RuntimeError("source must be any/accessibility/ocr")
    return source, int_arg(args, "occurrence", 1, 1, 20)


def _resolve_text_match(args, state_dir, action_name, source, occurrence):
    _require_accessibility_permission(action_name)
    find_args = dict(args)
    find_args["max_results"] = max(occurrence, int_arg(args, "max_results", 20, 1, 100))
    find_args["screenshot"] = False
    found = find_text(find_args, state_dir)
    if not found.get("ok"):
        return None, None, found
    details = found.get("details") if isinstance(found.get("details"), dict) else {}
    raw_matches = details.get("matches") if isinstance(details.get("matches"), list) else []
    matches = [
        match
        for match in raw_matches
        if isinstance(match, dict) and (source == "any" or str(match.get("source") or "").lower() == source)
    ]
    if len(matches) < occurrence:
        return None, None, err(
            _action_text(
                action_name,
                f"Query: {details.get('text') or args.get('text')}",
                f"Occurrence: {occurrence}",
                f"Source: {source}",
                f"Matches: {json.dumps(matches, ensure_ascii=False)}",
            ),
            f"text match occurrence {occurrence} was not found",
            details={**details, "source": source, "occurrence": occurrence, "filtered_match_count": len(matches)},
        )
    return details, matches[occurrence - 1], None


def _point_text_action(args, state_dir, *, macos_action, action_name, point_noun, verb_label, display_verb, forward_keys, handler):
    ensure_macos(macos_action)
    source, occurrence = _parse_text_match_source(args)
    offset_x = element_offset(args, "offset_x")
    offset_y = element_offset(args, "offset_y")
    details, target, error_outcome = _resolve_text_match(args, state_dir, action_name, source, occurrence)
    if error_outcome is not None:
        return error_outcome
    try:
        x = float(target.get("center_x")) + offset_x
        y = float(target.get("center_y")) + offset_y
    except (TypeError, ValueError) as exc:
        raise RuntimeError(f"matched text has no usable {point_noun} point") from exc
    sub_args = {key: args.get(key) for key in forward_keys if args.get(key) is not None}
    sub_args.update({"x": x, "y": y})
    result = handler(sub_args, state_dir)
    header = (
        f"Computer action: {action_name}\n"
        f"Query: {details.get('text') or args.get('text')}\n"
        f"{verb_label}: {x:g},{y:g}\n"
        f"Target: {json.dumps(target, ensure_ascii=False)}"
    )
    result["text"] = _prepend_result_header(result, header, skip_if_empty=True)
    result["display"] = f"{display_verb} {target.get('text') or details.get('text')}"
    result["details"] = {
        "target_text": target, "text": details.get("text"), "source": source, "occurrence": occurrence,
        "x": x, "y": y, "offset_x": offset_x, "offset_y": offset_y,
        "match_count": details.get("match_count") or 0, "warnings": details.get("warnings") or [],
    }
    return result


def click_text(args, state_dir):
    return _point_text_action(
        args,
        state_dir,
        macos_action="click text",
        action_name="click_text",
        point_noun="click",
        verb_label="Clicked",
        display_verb="clicked text",
        forward_keys=("button", "clicks", "modifiers", "wait_after_ms", "screenshot"),
        handler=click,
    )


def select_text(args, state_dir):
    ensure_macos("select text")
    source, occurrence = _parse_text_match_source(args)
    start_offset_x = element_offset_default(args, "start_offset_x", 2.0)
    end_offset_x = element_offset_default(args, "end_offset_x", -2.0)
    offset_y = element_offset(args, "offset_y")
    duration_ms = int_arg(args, "duration_ms", 350, 0, 10000)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    details, target, error_outcome = _resolve_text_match(args, state_dir, "select_text", source, occurrence)
    if error_outcome is not None:
        return error_outcome
    x, y, width, height = _extract_positive_rect(target, "text", "selection bounds")
    start_x = x + start_offset_x
    end_x = x + width + end_offset_x
    if abs(end_x - start_x) < 1:
        start_x, end_x = x, x + width
    if start_x > end_x:
        start_x, end_x = end_x, start_x
    line_y = y + height / 2 + offset_y
    selected = drag({
        "start_x": start_x, "start_y": line_y, "end_x": end_x, "end_y": line_y,
        "duration_ms": duration_ms, "wait_after_ms": wait_after_ms,
        "modifiers": args.get("modifiers"), "screenshot": args.get("screenshot", True),
    }, state_dir)
    if not selected.get("ok"):
        selected["details"] = {
            **(selected.get("details") if isinstance(selected.get("details"), dict) else {}),
            "target_text": target, "source": source, "occurrence": occurrence,
        }
        return selected
    header = _action_text(
        "select_text",
        f"Query: {details.get('text') or args.get('text')}",
        f"From: {start_x:g},{line_y:g}",
        f"To: {end_x:g},{line_y:g}",
        f"Target: {json.dumps(target, ensure_ascii=False)}",
    )
    selected["text"] = _prepend_result_header(selected, header, skip_if_empty=True)
    selected["display"] = f"selected text {target.get('text') or details.get('text')}"
    selected["details"] = {
        "target_text": target, "text": details.get("text"), "source": source, "occurrence": occurrence,
        "selection_start": {"x": start_x, "y": line_y}, "selection_end": {"x": end_x, "y": line_y},
        "start_offset_x": start_offset_x, "end_offset_x": end_offset_x, "offset_y": offset_y,
        "duration_ms": duration_ms, "wait_after_ms": wait_after_ms,
        "match_count": details.get("match_count") or 0, "warnings": details.get("warnings") or [],
    }
    return selected


def move_to_text(args, state_dir):
    return _point_text_action(
        args,
        state_dir,
        macos_action="move to text",
        action_name="move_to_text",
        point_noun="move",
        verb_label="Moved",
        display_verb="moved to text",
        forward_keys=("wait_after_ms", "screenshot"),
        handler=move_mouse,
    )


def assert_text(args, state_dir):
    expected_exists = bool_arg(args, "exists", True)
    outcome = find_text(args, state_dir)
    details = outcome.get("details")
    if not isinstance(details, dict):
        return outcome
    found = int(details.get("match_count") or 0) > 0
    details = {**details, "exists": expected_exists, "found": found}
    text = _action_text(
        "assert_text",
        f"Query: {details.get('text')}",
        f"Exists: {str(expected_exists).lower()}",
        f"Found: {str(found).lower()}",
        f"Matches: {json.dumps(details.get('matches') or [], ensure_ascii=False)}",
    )
    if details.get("warnings"):
        text += f"\nWarnings: {json.dumps(details.get('warnings'), ensure_ascii=False)}"
    result = (
        ok(text, "text condition matched", details=details)
        if found == expected_exists
        else err(text, f"expected text found={str(expected_exists).lower()}", details=details)
    )
    if outcome.get("screenshot"):
        result["screenshot"] = outcome.get("screenshot")
        if "screenshot_path" in outcome:
            result["screenshot_path"] = outcome["screenshot_path"]
    return result


def wait_for_text(args, state_dir):
    timeout_ms = int_arg(args, "timeout_ms", 5000, 0, 60000)
    interval_ms = int_arg(args, "interval_ms", 500, 100, 5000)
    expected_exists = bool_arg(args, "exists", True)

    def _probe(_attempts):
        attempt_args = dict(args)
        attempt_args["screenshot"] = False
        last = assert_text(attempt_args, state_dir)
        return (not isinstance(last.get("details"), dict)) or bool(last.get("ok")), last

    matched, last, attempts, elapsed_ms = _poll_until(timeout_ms, interval_ms, _probe)
    if matched and not isinstance(last.get("details"), dict):
        return last
    raw_details = last.get("details") if isinstance(last, dict) and isinstance(last.get("details"), dict) else {}
    details = {
        **raw_details,
        "attempts": attempts,
        "elapsed_ms": elapsed_ms,
        "timeout_ms": timeout_ms,
        "interval_ms": interval_ms,
    }
    query = details.get("text") if matched else str(args.get("text") or "").strip()
    matches_label = "Matches" if matched else "Last matches"
    text = _action_text(
        "wait_for_text",
        f"Query: {query}",
        f"Exists: {str(expected_exists).lower()}",
        f"Attempts: {attempts}",
        f"{matches_label}: {json.dumps(details.get('matches') or [], ensure_ascii=False)}",
    )
    return (
        ok(text, "text condition matched", details=details)
        if matched
        else err(text, f'timed out waiting for text "{query}"', details=details)
    )


def screenshot_signature(path):
    data = Path(path).read_bytes()
    return {
        "sha256": hashlib.sha256(data).hexdigest(),
        "byte_count": len(data),
        "pixel_size": png_dimensions(path),
    }


def stable_screenshot_args(args):
    return _extract_screenshot_args(args, timeout_sec=int_arg(args, "timeout_sec", 20, 1, 120))


def wait_for_stable_screenshot(args, state_dir):
    timeout_ms = int_arg(args, "timeout_ms", 5000, 0, 60000)
    stable_ms = int_arg(args, "stable_ms", 1000, 100, 10000)
    interval_ms = int_arg(args, "interval_ms", 500, 100, 5000)
    screenshot_args = stable_screenshot_args(args)
    deadline = time.monotonic() + (timeout_ms / 1000)
    attempts = 0
    last_signature = None
    last_changed_at = time.monotonic()
    last_path = None

    while True:
        attempts += 1
        path = take_screenshot(screenshot_args, state_dir)
        now = time.monotonic()
        signature = screenshot_signature(path)
        last_path = path
        if last_signature is None or signature.get("sha256") != last_signature.get("sha256"):
            last_signature = signature
            last_changed_at = now
        stable_for_ms = int(max(0, (now - last_changed_at) * 1000))
        if stable_for_ms >= stable_ms or now >= deadline:
            return {
                "stable": stable_for_ms >= stable_ms,
                "attempts": attempts,
                "stable_for_ms": stable_for_ms,
                "timeout_ms": timeout_ms,
                "stable_ms": stable_ms,
                "interval_ms": interval_ms,
                "screenshot": str(last_path),
                "signature": last_signature or {},
                "screenshot_pixel_size": png_dimensions(last_path) if last_path else {},
            }
        time.sleep(min(interval_ms / 1000, max(0, deadline - now)))


def wait_for_desktop(args, state_dir):
    duration_ms = int_arg(args, "duration_ms", 1000, 0, 30000)
    until_stable = bool_arg(args, "until_stable", False)
    if duration_ms:
        time.sleep(duration_ms / 1000)
    stable = wait_for_stable_screenshot(args, state_dir) if until_stable else None
    text = (
        "Computer action: wait\n"
        f"Waited ms: {duration_ms}\n"
        f"Screen size: {screen_size() or '(unknown)'}"
    )
    if stable is not None:
        text += f"\nStability: {json.dumps(stable, ensure_ascii=False)}"
    display = "waited for stable desktop" if stable and stable.get("stable") else "waited for desktop"
    result = ok(text, display)
    if stable and stable.get("screenshot") and bool_arg(args, "include_screenshot", bool_arg(args, "screenshot", True)):
        result["screenshot_path"] = stable["screenshot"]
        result["text"] += f"\nScreenshot: {stable['screenshot']}"
        return result
    return _after_action(result)


def parse_accessibility_snapshot(output, limit):
    lines = [line for line in str(output or "").splitlines() if line.strip()]
    if not lines:
        return {}, []
    header = (lines[0].split("\t") + ["", ""])[:2]
    meta = {"frontmost_app": header[0], "front_window": header[1]}
    elements = []
    for raw_line in lines[1:]:
        parts = (raw_line.split("\t") + [""] * 10)[:10]
        try:
            index = int(parts[0])
        except (TypeError, ValueError):
            index = len(elements) + 1
        item = {
            "index": index,
            "role": parts[1],
            "title": parts[2],
            "description": parts[3],
        }
        if parts[4]:
            item["value"] = parts[4]
        if parts[5]:
            item["enabled"] = parts[5].strip().lower() == "true"
        if parts[6]:
            try:
                item.update(_parse_bounds_csv(parts[6], include_center=True))
            except (TypeError, ValueError):
                item["bounds"] = parts[6]
        if parts[7]:
            actions = [action.strip() for action in parts[7].split(",") if action.strip()]
            if actions:
                item["actions"] = actions
        if parts[8]:
            item["focused"] = parts[8].strip().lower() == "true"
        if parts[9]:
            item["selected"] = parts[9].strip().lower() == "true"
        elements.append({key: value for key, value in item.items() if value not in ("", None)})
        if len(elements) >= limit:
            break
    return meta, elements


ACCESSIBILITY_SNAPSHOT_MAX_BYTES = 16 * 1024


def _trim_accessibility_elements_to_budget(elements, max_bytes=ACCESSIBILITY_SNAPSHOT_MAX_BYTES):
    trimmed = []
    used_bytes = 2  # "[]"
    for element in elements:
        encoded = json.dumps(element, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        extra = len(encoded) + (1 if trimmed else 0)
        if trimmed and used_bytes + extra > max_bytes:
            return trimmed, True
        trimmed.append(element)
        used_bytes += extra
    return trimmed, False


def accessibility_snapshot(args, state_dir):
    ensure_macos("accessibility snapshot")
    meta, all_elements = accessibility_snapshot_elements(args)
    elements, truncated = _trim_accessibility_elements_to_budget(all_elements)
    lines = [
        f"Frontmost app: {meta.get('frontmost_app') or '(unknown)'}",
        f"Front window: {meta.get('front_window') or ''}",
        f"Elements: {json.dumps(elements, ensure_ascii=False, separators=(',', ':'))}",
        f"Screen size: {screen_size() or '(unknown)'}",
    ]
    if truncated:
        lines.append(f"Truncated: showing {len(elements)} of {len(all_elements)} elements (size budget)")
    text = _action_text("accessibility_snapshot", *lines)
    return ok(
        text,
        f"captured {len(elements)} accessibility elements",
        details={
            "frontmost_app": meta.get("frontmost_app") or "",
            "front_window": meta.get("front_window") or "",
            "elements": elements,
            "total_elements": len(all_elements),
            "truncated": truncated,
        },
    )


def accessibility_snapshot_elements(args):
    _require_accessibility_permission("accessibility snapshot")
    limit = int_arg(args, "max_elements", 80, 1, 500)
    timeout_sec = int_arg(args, "timeout_sec", 10, 1, 30)
    include_values = bool_arg(args, "include_values", False)
    include_actions = bool_arg(args, "include_actions", False)
    include_state = bool_arg(args, "include_state", False)
    include_values_script = "true" if include_values else "false"
    include_actions_script = "true" if include_actions else "false"
    include_state_script = "true" if include_state else "false"
    script = f'''
on cleanText(valueToClean)
    try
        set textValue to valueToClean as text
    on error
        return ""
    end try
    set previousDelimiters to AppleScript's text item delimiters
    set AppleScript's text item delimiters to {{tab, linefeed, return}}
    set textParts to text items of textValue
    set AppleScript's text item delimiters to " "
    set textValue to textParts as text
    set AppleScript's text item delimiters to previousDelimiters
    if (length of textValue) > 160 then set textValue to text 1 thru 160 of textValue
    return textValue
end cleanText

on joinTextValues(valueList)
    set previousDelimiters to AppleScript's text item delimiters
    set AppleScript's text item delimiters to ","
    set joinedText to valueList as text
    set AppleScript's text item delimiters to previousDelimiters
    return joinedText
end joinTextValues

set maxItems to {limit}
set includeValues to {include_values_script}
set includeActions to {include_actions_script}
set includeState to {include_state_script}
set previousDelimiters to AppleScript's text item delimiters
set AppleScript's text item delimiters to linefeed
set outputRows to {{}}
set appName to ""
set windowName to ""
tell application "System Events"
    set frontProc to first application process whose frontmost is true
    set appName to name of frontProc
    try
        set windowName to my cleanText(name of window 1 of frontProc)
    end try
    set elementsList to entire contents of frontProc
    set elementIndex to 0
    repeat with uiElement in elementsList
        if (count of outputRows) is greater than or equal to maxItems then exit repeat
        set roleText to ""
        set titleText to ""
        set descriptionText to ""
        set valueText to ""
        set enabledText to ""
        set boundsText to ""
        set actionsText to ""
        set focusedText to ""
        set selectedText to ""
        try
            set roleText to my cleanText(role of uiElement)
        end try
        try
            set titleText to my cleanText(name of uiElement)
        end try
        try
            set descriptionText to my cleanText(description of uiElement)
        end try
        if includeValues then
            try
                set valueText to my cleanText(value of uiElement)
            end try
        end if
        try
            set enabledText to enabled of uiElement as text
        end try
        try
            set elementPosition to position of uiElement
            set elementSize to size of uiElement
            set boundsText to ((item 1 of elementPosition) as text) & "," & ((item 2 of elementPosition) as text) & "," & ((item 1 of elementSize) as text) & "," & ((item 2 of elementSize) as text)
        end try
        if includeActions then
            try
                set actionNames to {{}}
                repeat with actionItem in actions of uiElement
                    try
                        set end of actionNames to my cleanText(name of actionItem)
                    end try
                end repeat
                if (count of actionNames) > 0 then set actionsText to my joinTextValues(actionNames)
            end try
        end if
        if includeState then
            try
                set focusedText to focused of uiElement as text
            end try
            try
                set selectedText to selected of uiElement as text
            end try
        end if
        if roleText is not "" or titleText is not "" or descriptionText is not "" or valueText is not "" or boundsText is not "" then
            set elementIndex to elementIndex + 1
            set end of outputRows to (elementIndex as text) & tab & roleText & tab & titleText & tab & descriptionText & tab & valueText & tab & enabledText & tab & boundsText & tab & actionsText & tab & focusedText & tab & selectedText
        end if
    end repeat
end tell
set outputText to appName & tab & windowName
if (count of outputRows) > 0 then set outputText to outputText & linefeed & (outputRows as text)
set AppleScript's text item delimiters to previousDelimiters
return outputText
'''
    output = run_osascript(script, timeout=timeout_sec)
    meta, elements = parse_accessibility_snapshot(output, limit)
    return meta, elements


def app_services():
    path = _framework_path("ApplicationServices")
    if not path:
        raise RuntimeError("ApplicationServices framework is unavailable")
    return ctypes.CDLL(path)


def cf_release(ptr):
    try:
        cf = ctypes.CDLL(ctypes.util.find_library("CoreFoundation") or "CoreFoundation")
        cf.CFRelease.argtypes = [ctypes.c_void_p]
        cf.CFRelease(ptr)
    except Exception:
        pass


_BUTTON_EVENTS = {"left": (0, 1, 2), "right": (1, 3, 4), "middle": (2, 25, 26)}


def button_events(button):
    value = str(button or "left").lower()
    if value not in _BUTTON_EVENTS:
        raise RuntimeError("button must be left/right/middle")
    return _BUTTON_EVENTS[value]


MOUSE_MODIFIER_FLAGS = {
    "Shift": 1 << 17, "Control": 1 << 18, "Alt": 1 << 19,
    "Option": 1 << 19, "Meta": 1 << 20, "Command": 1 << 20,
}
MOUSE_MODIFIER_ALIASES = {"Alt": "Option", "Meta": "Command"}


def mouse_modifier_flags(raw_modifiers):
    if raw_modifiers is None or raw_modifiers == "":
        return 0, []
    labels, values = _parse_modifiers(raw_modifiers, MOUSE_MODIFIER_FLAGS, min_count=0, max_count=4)
    flags = 0
    for bit in values:
        flags |= bit
    return flags, labels


def coord(args, key):
    return float_arg(args, key, MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE)


def element_offset(args, key):
    try:
        raw = args.get(key)
        value = float(0 if raw is None or raw == "" else raw)
    except (TypeError, ValueError) as exc:
        raise RuntimeError(f"{key} must be a number") from exc
    if value < MIN_ELEMENT_OFFSET or value > MAX_ELEMENT_OFFSET:
        raise RuntimeError(f"{key} must be between {MIN_ELEMENT_OFFSET} and {MAX_ELEMENT_OFFSET}")
    return value


def element_offset_default(args, key, default):
    return element_offset(args, key) if _has_arg(args, key) else default


def _post_cg_event(cg, event, err_msg, *, flags=0, click_count=0):
    if not event:
        raise RuntimeError(err_msg)
    cg.CGEventPost.argtypes = [ctypes.c_uint32, ctypes.c_void_p]
    try:
        if flags:
            cg.CGEventSetFlags.argtypes = [ctypes.c_void_p, ctypes.c_uint64]
            cg.CGEventSetFlags(event, flags)
        if click_count > 0:
            set_integer = getattr(cg, "CGEventSetIntegerValueField", None)
            if set_integer is not None:
                set_integer.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_int64]
                set_integer(event, CG_MOUSE_EVENT_CLICK_STATE_FIELD, int(click_count))
        cg.CGEventPost(0, event)
    finally:
        cf_release(event)


def post_mouse(cg, event_type, point, button, flags=0, click_count=0):
    _require_accessibility_permission("mouse input")
    cg.CGEventCreateMouseEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint32, CGPoint, ctypes.c_uint32]
    cg.CGEventCreateMouseEvent.restype = ctypes.c_void_p
    event = cg.CGEventCreateMouseEvent(None, event_type, point, button)
    _post_cg_event(cg, event, "failed to create mouse event", flags=flags, click_count=click_count)


def _click_point(x, y, *, clicks=1, button=0, down=1, up=2, modifier_flags=0):
    cg = app_services()
    point = CGPoint(x, y)
    for click_index in range(1, clicks + 1):
        post_mouse(cg, down, point, button, modifier_flags, click_count=click_index)
        post_mouse(cg, up, point, button, modifier_flags, click_count=click_index)
        time.sleep(0.08)


def post_keyboard(cg, key_code, pressed):
    _require_accessibility_permission("keyboard input")
    cg.CGEventCreateKeyboardEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint16, ctypes.c_bool]
    cg.CGEventCreateKeyboardEvent.restype = ctypes.c_void_p
    event = cg.CGEventCreateKeyboardEvent(None, key_code, bool(pressed))
    _post_cg_event(cg, event, "failed to create keyboard event")


def current_position():
    ensure_macos("cursor position")
    cg = app_services()
    cg.CGEventCreate.argtypes = [ctypes.c_void_p]
    cg.CGEventCreate.restype = ctypes.c_void_p
    cg.CGEventGetLocation.argtypes = [ctypes.c_void_p]
    cg.CGEventGetLocation.restype = CGPoint
    event = cg.CGEventCreate(None)
    if not event:
        raise RuntimeError("failed to read mouse position")
    try:
        point = cg.CGEventGetLocation(event)
    finally:
        cf_release(event)
    return float(point.x), float(point.y)


def get_position(args, state_dir):
    x, y = current_position()
    text = (
        "Computer action: get_position\n"
        f"Cursor: {x:g},{y:g}\n"
        f"Screen size: {screen_size() or '(unknown)'}"
    )
    return ok(text, "read cursor position")


def move_mouse(args, state_dir):
    ensure_macos("move mouse")
    x = coord(args, "x")
    y = coord(args, "y")
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    post_mouse(app_services(), 5, CGPoint(x, y), 0)
    _sleep_ms(wait_after_ms)
    text = f"Computer action: move_mouse\nMoved: {x:g},{y:g}\nWait after ms: {wait_after_ms}"
    return _after_action(ok(text, "moved host mouse"))


def optional_mouse_point(args):
    has_x = _has_arg(args, "x")
    has_y = _has_arg(args, "y")
    if has_x != has_y:
        raise RuntimeError("x and y must be provided together")
    if has_x:
        return coord(args, "x"), coord(args, "y")
    return current_position()


def mouse_button_state(args, state_dir, pressed):
    ensure_macos("mouse down" if pressed else "mouse up")
    x, y = optional_mouse_point(args)
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    button, down, up = button_events(args.get("button"))
    modifier_flags, modifiers = mouse_modifier_flags(args.get("modifiers"))
    cg = app_services()
    point = CGPoint(x, y)
    post_mouse(cg, 5, point, button, modifier_flags)
    post_mouse(cg, down if pressed else up, point, button, modifier_flags)
    _sleep_ms(wait_after_ms)
    action = "mouse_down" if pressed else "mouse_up"
    state = "Pressed" if pressed else "Released"
    text = (
        f"Computer action: {action}\n"
        f"{state}: {x:g},{y:g}\n"
        f"Button: {str(args.get('button') or 'left').lower()}\n"
        f"Wait after ms: {wait_after_ms}"
    )
    if modifiers:
        text += f"\nModifiers: {', '.join(modifiers)}"
    return _after_action(ok(text, "pressed host mouse" if pressed else "released host mouse"))


def mouse_down(args, state_dir):
    return mouse_button_state(args, state_dir, True)


def mouse_up(args, state_dir):
    return mouse_button_state(args, state_dir, False)


def click(args, state_dir):
    ensure_macos("click")
    x = coord(args, "x")
    y = coord(args, "y")
    clicks = int_arg(args, "clicks", 1, 1, 3)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    button, down, up = button_events(args.get("button"))
    modifier_flags, modifiers = mouse_modifier_flags(args.get("modifiers"))
    _click_point(x, y, clicks=clicks, button=button, down=down, up=up, modifier_flags=modifier_flags)
    _sleep_ms(wait_after_ms)
    text = f"Computer action: click\nClicked: {x:g},{y:g}\nClicks: {clicks}"
    if modifiers:
        text += f"\nModifiers: {', '.join(modifiers)}"
    text += f"\nWait after ms: {wait_after_ms}"
    return _after_action(ok(text, "clicked host screen"))


def element_text_match(value, query, match_mode):
    text = str(value or "").strip().lower()
    if not text:
        return False
    query = query.lower()
    if match_mode == "exact":
        return text == query
    return query in text


def element_matches(element, query, role, match_mode):
    if role and role.lower() not in str(element.get("role") or "").lower():
        return False
    if not query:
        return False
    return any(
        element_text_match(element.get(field), query, match_mode)
        for field in ("title", "description", "value")
    )


def optional_element_index(args, key="index"):
    raw = args.get(key)
    if (raw is None or raw == "") and key == "index":
        raw = args.get("element_id")
    if raw is None or raw == "":
        return None
    try:
        value = int(raw)
    except (TypeError, ValueError):
        raise RuntimeError(f"{key} must be an integer")
    if value < 1 or value > 500:
        raise RuntimeError(f"{key} must be between 1 and 500")
    return value


def element_matches_target(element, query, index, role, match_mode):
    if role and role.lower() not in str(element.get("role") or "").lower():
        return False
    if index is not None:
        try:
            if int(element.get("index")) != index:
                return False
        except (TypeError, ValueError):
            return False
        if not query:
            return True
    return element_matches(element, query, "", match_mode)


def element_target_label(query, index):
    if query and index is not None:
        return f'"{query}" at index {index}'
    if index is not None:
        return f"index {index}"
    return f'"{query}"'


def _element_rect_floats(element):
    if not all(element.get(key) is not None for key in ("x", "y", "width", "height")):
        return None
    try:
        return tuple(float(element[key]) for key in ("x", "y", "width", "height"))
    except (TypeError, ValueError):
        return None


def element_center(element):
    if element.get("center_x") is not None and element.get("center_y") is not None:
        try:
            return float(element["center_x"]), float(element["center_y"])
        except (TypeError, ValueError):
            return None
    rect = _element_rect_floats(element)
    return (rect[0] + rect[2] / 2, rect[1] + rect[3] / 2) if rect is not None else None


def element_bounds(element):
    rect = _element_rect_floats(element)
    if rect is None or rect[2] <= 0 or rect[3] <= 0:
        return None
    return rect


def element_contains_point(element, x, y):
    bounds = element_bounds(element)
    if bounds is None:
        return None
    left, top, width, height = bounds
    right = left + width
    bottom = top + height
    if x < left or x > right or y < top or y > bottom:
        return None
    return width * height, {"x": left, "y": top, "width": width, "height": height}


def _resolve_element_at_point(x, y, max_elements, action_name, *, include_values=True, include_actions=True, include_state=True):
    meta, elements = accessibility_snapshot_elements({
        "max_elements": max_elements,
        "include_values": include_values,
        "include_actions": include_actions,
        "include_state": include_state,
    })
    matches = []
    for element in elements:
        contained = element_contains_point(element, x, y)
        if contained is None:
            continue
        area, bounds = contained
        matches.append({"area": area, "bounds": bounds, "element": element})
    matches.sort(key=lambda item: (float(item.get("area") or 0), int(item.get("element", {}).get("index") or 0)))
    if not matches:
        details = {
            "x": x, "y": y, "max_elements": max_elements,
            "candidate_elements": candidate_summary(elements),
            "frontmost_app": meta.get("frontmost_app"), "front_window": meta.get("front_window"),
        }
        return None, err(
            f"Computer action: {action_name}\nPoint: {x:g},{y:g}\nMatched element: none\n"
            f"Candidate elements: {json.dumps(details['candidate_elements'], ensure_ascii=False)}",
            f"no element at {x:g},{y:g}",
            details=details,
        )
    matched = matches[0]
    element = matched.get("element") or {}
    base_details = {
        "x": x, "y": y, "matched_element": element, "matched_bounds": matched.get("bounds") or {},
        "match_count": len(matches), "matches": matches[:10],
        "frontmost_app": meta.get("frontmost_app"), "front_window": meta.get("front_window"),
        "max_elements": max_elements,
    }
    return {"element": element, "matches": matches, "base_details": base_details}, None


def element_at(args, state_dir):
    ensure_macos("element at point")
    x, y = coord(args, "x"), coord(args, "y")
    max_elements = int_arg(args, "max_elements", 200, 1, 500)
    include_values = bool_arg(args, "include_values", True)
    include_actions = bool_arg(args, "include_actions", True)
    include_state = bool_arg(args, "include_state", True)
    resolved, error_outcome = _resolve_element_at_point(
        x, y, max_elements, "element_at",
        include_values=include_values, include_actions=include_actions, include_state=include_state,
    )
    if error_outcome is not None:
        return error_outcome
    element = resolved["element"]
    text = (
        f"Computer action: element_at\nPoint: {x:g},{y:g}\n"
        f"Matched element: {json.dumps(element, ensure_ascii=False)}\n"
        f"Matches: {json.dumps(resolved['matches'][:10], ensure_ascii=False)}"
    )
    return ok(
        text, f"found element at {x:g},{y:g}",
        details={**resolved["base_details"], "include_values": include_values, "include_actions": include_actions, "include_state": include_state},
    )


def press_at(args, state_dir):
    ensure_macos("press element at point")
    x, y = coord(args, "x"), coord(args, "y")
    max_elements = int_arg(args, "max_elements", 200, 1, 500)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    resolved, error_outcome = _resolve_element_at_point(x, y, max_elements, "press_at")
    if error_outcome is not None:
        return error_outcome
    element = resolved["element"]
    try:
        pressed_index = int(element.get("index"))
    except (TypeError, ValueError) as exc:
        raise RuntimeError("matched accessibility element has no stable index") from exc
    method = press_accessibility_element_by_index(pressed_index)
    _sleep_ms(wait_after_ms)
    text = (
        f"Computer action: press_at\nPoint: {x:g},{y:g}\nPressed index: {pressed_index}\n"
        f"Method: {method}\nMatched element: {json.dumps(element, ensure_ascii=False)}"
    )
    return _after_action(ok(
        text, f"pressed element at {x:g},{y:g}",
        details={**resolved["base_details"], "pressed_index": pressed_index, "method": method, "wait_after_ms": wait_after_ms},
    ))


def type_at(args, state_dir):
    ensure_macos("type at point")
    x, y = coord(args, "x"), coord(args, "y")
    text_value = _required_text_arg(args, "text", 10000)
    max_elements = int_arg(args, "max_elements", 200, 1, 500)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    paste_settle_ms = int_arg(args, "paste_settle_ms", DEFAULT_PASTE_SETTLE_MS, 0, 2000)
    paste, clear, press_enter = bool_arg(args, "paste", True), bool_arg(args, "clear", True), bool_arg(args, "press_enter", False)
    resolved, error_outcome = _resolve_element_at_point(x, y, max_elements, "type_at")
    if error_outcome is not None:
        return error_outcome
    element = resolved["element"]
    _, down, up = button_events("left")
    _click_point(x, y, clicks=1, button=0, down=down, up=up)
    _perform_text_input(text_value, clear=clear, paste=paste, paste_settle_ms=paste_settle_ms, press_enter=press_enter)
    _sleep_ms(wait_after_ms)
    text = (
        f"Computer action: type_at\nPoint: {x:g},{y:g}\nTyped characters: {len(text_value)}\n"
        f"Paste: {str(paste).lower()}\nClear: {str(clear).lower()}\nPress enter: {str(press_enter).lower()}\n"
        f"Matched element: {json.dumps(element, ensure_ascii=False)}"
    )
    return _after_action(ok(
        text, f"typed at {x:g},{y:g}",
        details={
            **resolved["base_details"], "typed_x": x, "typed_y": y, "typed_characters": len(text_value),
            "paste": paste, "paste_settle_ms": paste_settle_ms, "clear": clear,
            "press_enter": press_enter, "wait_after_ms": wait_after_ms,
        },
    ))


def scroll_at(args, state_dir):
    ensure_macos("scroll at point")
    x, y = coord(args, "x"), coord(args, "y")
    max_elements = int_arg(args, "max_elements", 200, 1, 500)
    resolved, error_outcome = _resolve_element_at_point(x, y, max_elements, "scroll_at")
    if error_outcome is not None:
        return error_outcome
    element = resolved["element"]
    result = scroll({**args, "x": x, "y": y}, state_dir)
    result["text"] = _prepend_result_header(
        result, f"Computer action: scroll_at\nPoint: {x:g},{y:g}\nMatched element: {json.dumps(element, ensure_ascii=False)}",
    )
    details = {**resolved["base_details"], "scrolled_x": x, "scrolled_y": y}
    result["details"] = {**result["details"], **details} if isinstance(result.get("details"), dict) else details
    result["display"] = f"scrolled at {x:g},{y:g}"
    return result


def element_point(element, offset_x=0, offset_y=0):
    center = element_center(element)
    if center is None:
        return None
    return center[0] + offset_x, center[1] + offset_y


def candidate_summary(elements):
    summary = []
    for element in elements[:12]:
        summary.append({
            key: element.get(key)
            for key in ("index", "role", "title", "description", "value", "enabled", "focused", "selected")
            if element.get(key) not in ("", None)
        })
    return summary


def _padded_region_screenshot_args(args, x, y, width, height, padding, timeout_sec):
    return {
        **args,
        "x": int(round(x - padding)),
        "y": int(round(y - padding)),
        "width": int(round(width + (padding * 2))),
        "height": int(round(height + (padding * 2))),
        "timeout_sec": timeout_sec,
    }


def _parse_element_target_query(args):
    query = _validated_str(args, "query", 200)
    index = optional_element_index(args)
    if not query and index is None:
        raise RuntimeError("query or index is required")
    return query, index, element_target_label(query, index)


def _parse_element_filter_args(args, *, include_occurrence=True):
    role = _validated_str(args, "role", 80)
    match_mode = _match_mode_arg(args)
    occurrence = int_arg(args, "occurrence", 1, 1, 20) if include_occurrence else 1
    max_elements = int_arg(args, "max_elements", 120, 1, 500)
    return role, match_mode, occurrence, max_elements


def _find_matching_element(
    elements,
    query,
    index,
    role,
    match_mode,
    occurrence,
    target_label,
    *,
    need_bounds=False,
    need_point=False,
    offset_x=0,
    offset_y=0,
    need_index=False,
    required_action=None,
    no_bounds_msg="matching accessibility element has no bounds",
    not_found_prefix="",
):
    matches = []
    unbounded = None
    first_without_action = None
    for element in elements:
        if not element_matches_target(element, query, index, role, match_mode):
            continue
        extra = None
        if required_action is not None:
            element_actions = element.get("actions") if isinstance(element.get("actions"), list) else []
            if required_action not in element_actions:
                if first_without_action is None:
                    first_without_action = element
                continue
            extra = element_actions
        if need_bounds:
            bounds = element_bounds(element)
            if bounds is None:
                if unbounded is None:
                    unbounded = element
                continue
            extra = bounds
        elif need_point:
            point = element_point(element, offset_x, offset_y)
            if point is None:
                if unbounded is None:
                    unbounded = element
                continue
            extra = point
        matches.append(element)
        if len(matches) < occurrence:
            continue
        if need_index:
            try:
                matched_index = int(element.get("index"))
            except (TypeError, ValueError) as exc:
                raise RuntimeError("matching accessibility element has no stable index") from exc
            extra = (matched_index, extra) if required_action is not None else matched_index
        return element, extra
    if first_without_action is not None:
        raise RuntimeError(f"matching accessibility element does not advertise {required_action}")
    if unbounded is not None:
        raise RuntimeError(no_bounds_msg)
    raise RuntimeError(f"no {not_found_prefix}accessibility element matched {target_label}")


def _resolve_element_target(
    args,
    action_name,
    *,
    before_filter=None,
    after_filter=None,
    include_actions=False,
    include_state=False,
    need_bounds=False,
    need_point=False,
    need_index=False,
    required_action=None,
):
    ensure_macos(action_name)
    query, index, target_label = _parse_element_target_query(args)
    before_val = before_filter() if before_filter else None
    role, match_mode, occurrence, max_elements = _parse_element_filter_args(args)
    after_val = after_filter() if after_filter else None
    offset_x, offset_y = (after_val["offset_x"], after_val["offset_y"]) if isinstance(after_val, dict) and "offset_x" in after_val else (0, 0)
    snap_args = {"max_elements": max_elements, "include_values": True}
    if include_actions:
        snap_args["include_actions"] = True
    if include_state:
        snap_args["include_state"] = True
    _, elements = accessibility_snapshot_elements(snap_args)
    element, extra = _find_matching_element(
        elements, query, index, role, match_mode, occurrence, target_label,
        need_bounds=need_bounds, need_point=need_point, offset_x=offset_x, offset_y=offset_y,
        need_index=need_index, required_action=before_val if required_action is True else required_action,
    )
    return {
        "target_label": target_label,
        "element": element,
        "extra": extra,
        "before": before_val,
        "after": after_val,
    }


def screenshot_element(args, state_dir):
    resolved = _resolve_element_target(
        args,
        "screenshot element",
        after_filter=lambda: {
            "padding": int_arg(args, "padding", 0, 0, 5000),
            "timeout_sec": int_arg(args, "timeout_sec", 20, 1, 120),
        },
        need_bounds=True,
    )
    target_label = resolved["target_label"]
    element = resolved["element"]
    x, y, width, height = resolved["extra"]
    padding = resolved["after"]["padding"]
    screenshot_args = _padded_region_screenshot_args(args, x, y, width, height, padding, resolved["after"]["timeout_sec"])
    result = screenshot_result(screenshot_args, state_dir, action="screenshot_element")
    result["text"] = _prepend_result_header(
        result,
        "Computer action: screenshot_element\n"
        f"Target element: {target_label}\n"
        f"Element bounds: {x:g},{y:g},{width:g},{height:g}\n"
        f"Padding: {padding}\n"
        f"Matched element: {json.dumps(element, ensure_ascii=False)}",
    )
    result["display"] = f"screenshot element {target_label}"
    return result


def screenshot_window(args, state_dir):
    ensure_macos("screenshot window")
    padding = int_arg(args, "padding", 0, 0, 5000)
    timeout_sec = int_arg(args, "timeout_sec", 20, 1, 120)
    matches, matched = find_window_match(args, state_dir)
    if matched.get("minimized") is True:
        raise RuntimeError("matched window is minimized; restore it before taking a window screenshot")
    x, y, width, height = _extract_positive_rect(matched, "window")
    screenshot_args = _padded_region_screenshot_args(args, x, y, width, height, padding, timeout_sec)
    result = screenshot_result(screenshot_args, state_dir, action="screenshot_window")
    result["text"] = _prepend_result_header(
        result,
        _action_text(
            "screenshot_window",
            f"Target window: {json.dumps(matched, ensure_ascii=False)}",
            f"Match count: {len(matches)}",
            f"Window bounds: {x:g},{y:g},{width:g},{height:g}",
            f"Padding: {padding}",
        ),
    )
    result["display"] = f"screenshot window {matched.get('app') or ''} {matched.get('title') or ''}".strip()
    return result


def click_element(args, state_dir):
    resolved = _resolve_element_target(
        args,
        "click element",
        after_filter=lambda: {
            "clicks": int_arg(args, "clicks", 1, 1, 3),
            "wait_after_ms": int_arg(args, "wait_after_ms", 500, 0, 5000),
            "offset_x": element_offset(args, "offset_x"),
            "offset_y": element_offset(args, "offset_y"),
            "button_events": button_events(args.get("button")),
            "modifiers": mouse_modifier_flags(args.get("modifiers")),
        },
        need_point=True,
    )
    opts = resolved["after"]
    target_label = resolved["target_label"]
    x, y = resolved["extra"]
    button, down, up = opts["button_events"]
    modifier_flags, modifiers = opts["modifiers"]
    _click_point(x, y, clicks=opts["clicks"], button=button, down=down, up=up, modifier_flags=modifier_flags)
    _sleep_ms(opts["wait_after_ms"])
    text = (
        "Computer action: click_element\n"
        f"Target: {target_label}\n"
        f"Clicked: {x:g},{y:g}\n"
        f"Offset: {opts['offset_x']:g},{opts['offset_y']:g}\n"
        f"Modifiers: {', '.join(modifiers) if modifiers else '(none)'}\n"
        f"Matched element: {json.dumps(resolved['element'], ensure_ascii=False)}"
    )
    return _after_action(ok(text, f"clicked element {target_label}"))


def _run_ax_element_by_index(index, body_script, default_result, preamble=""):
    if index < 1 or index > 500:
        raise RuntimeError("element index must be between 1 and 500")
    prefix = f"{preamble}\n" if preamble else ""
    script = f'''
set targetIndex to {index}
{prefix}tell application "System Events"
    set frontProc to first application process whose frontmost is true
    set elementIndex to 0
    repeat with uiElement in entire contents of frontProc
        set roleText to ""
        set titleText to ""
        set descriptionText to ""
        set valueText to ""
        set boundsText to ""
        try
            set roleText to role of uiElement as text
        end try
        try
            set titleText to name of uiElement as text
        end try
        try
            set descriptionText to description of uiElement as text
        end try
        try
            set valueText to value of uiElement as text
        end try
        try
            set elementPosition to position of uiElement
            set elementSize to size of uiElement
            set boundsText to ((item 1 of elementPosition) as text) & "," & ((item 2 of elementPosition) as text) & "," & ((item 1 of elementSize) as text) & "," & ((item 2 of elementSize) as text)
        end try
        if roleText is not "" or titleText is not "" or descriptionText is not "" or valueText is not "" or boundsText is not "" then
            set elementIndex to elementIndex + 1
            if elementIndex is targetIndex then
{body_script}
            end if
        end if
    end repeat
end tell
error "accessibility element index was not found"
'''
    return run_osascript(script, timeout=12).strip() or default_result


def press_accessibility_element_by_index(index):
    return _run_ax_element_by_index(
        index,
        '''                try
                    perform action "AXPress" of uiElement
                    return "AXPress"
                on error axError
                    try
                        click uiElement
                        return "click"
                    on error clickError
                        error axError & " | click fallback failed: " & clickError
                    end try
                end try''',
        "AXPress",
    )


def focus_accessibility_element_by_index(index):
    return _run_ax_element_by_index(
        index,
        '''                try
                    set focused of uiElement to true
                    return "AXFocused"
                on error focusError
                    try
                        perform action "AXRaise" of uiElement
                    end try
                    try
                        set focused of uiElement to true
                        return "AXRaise+AXFocused"
                    on error retryError
                        error focusError & " | retry failed: " & retryError
                    end try
                end try''',
        "AXFocused",
    )


def perform_accessibility_element_action_by_index(index, action):
    if index < 1 or index > 500:
        raise RuntimeError("element index must be between 1 and 500")
    if action not in ALLOWED_ELEMENT_ACTIONS:
        raise RuntimeError("action is not allowed")
    return _run_ax_element_by_index(
        index,
        f'''                perform action "{action}" of uiElement
                return "{action}"''',
        action,
    )


def set_accessibility_element_value_by_index(index, value, press_enter=False):
    should_press_return = "true" if press_enter else "false"
    return _run_ax_element_by_index(
        index,
        '''                try
                    set focused of uiElement to true
                end try
                try
                    set value of uiElement to newValue
                    if shouldPressReturn then key code 36
                    return "AXValue"
                on error valueError
                    error valueError
                end try''',
        "AXValue",
        preamble=f"set newValue to {applescript_string_expr(value)}\nset shouldPressReturn to {should_press_return}",
    )


def _run_indexed_element_action(args, state_dir, *, macos_action, action_name, index_label, display_verb, runner, include_state=False):
    resolved = _resolve_element_target(
        args,
        macos_action,
        after_filter=lambda: int_arg(args, "wait_after_ms", 500, 0, 5000),
        include_state=include_state,
        need_index=True,
    )
    target_label = resolved["target_label"]
    matched_index = resolved["extra"]
    method = runner(matched_index)
    _sleep_ms(resolved["after"])
    text = (
        f"Computer action: {action_name}\n"
        f"Target: {target_label}\n"
        f"{index_label}: {matched_index}\n"
        f"Method: {method}\n"
        f"Matched element: {json.dumps(resolved['element'], ensure_ascii=False)}"
    )
    return _after_action(ok(text, f"{display_verb} {target_label}"))


def press_element(args, state_dir):
    return _run_indexed_element_action(
        args, state_dir,
        macos_action="press element", action_name="press_element",
        index_label="Pressed index", display_verb="pressed element",
        runner=press_accessibility_element_by_index,
    )


def focus_element(args, state_dir):
    return _run_indexed_element_action(
        args, state_dir,
        macos_action="focus element", action_name="focus_element",
        index_label="Focused index", display_verb="focused element",
        runner=focus_accessibility_element_by_index,
        include_state=True,
    )


def perform_element_action(args, state_dir):
    def _validate_action():
        action = str(args.get("element_action") or args.get("action") or "").strip()
        if action not in ALLOWED_ELEMENT_ACTIONS:
            raise RuntimeError("action is invalid")
        return action

    resolved = _resolve_element_target(
        args,
        "perform element action",
        before_filter=_validate_action,
        after_filter=lambda: int_arg(args, "wait_after_ms", 500, 0, 5000),
        include_actions=True,
        need_index=True,
        required_action=True,
    )
    target_label = resolved["target_label"]
    action = resolved["before"]
    matched_index, element_actions = resolved["extra"]
    method = perform_accessibility_element_action_by_index(matched_index, action)
    _sleep_ms(resolved["after"])
    text = (
        "Computer action: perform_element_action\n"
        f"Target: {target_label}\n"
        f"Action: {action}\n"
        f"Matched index: {matched_index}\n"
        f"Method: {method}\n"
        f"Available actions: {', '.join(element_actions) if element_actions else '(none)'}\n"
        f"Matched element: {json.dumps(resolved['element'], ensure_ascii=False)}"
    )
    return _after_action(ok(text, f"performed {action} on element {target_label}"))


def set_element_value(args, state_dir):
    resolved = _resolve_element_target(
        args,
        "set element value",
        before_filter=lambda: _required_text_arg(args, "value", 10000),
        after_filter=lambda: {
            "wait_after_ms": int_arg(args, "wait_after_ms", 500, 0, 5000),
            "press_enter": bool_arg(args, "press_enter", False),
        },
        need_index=True,
    )
    target_label = resolved["target_label"]
    value = resolved["before"]
    opts = resolved["after"]
    matched_index = resolved["extra"]
    method = set_accessibility_element_value_by_index(matched_index, value, press_enter=opts["press_enter"])
    _sleep_ms(opts["wait_after_ms"])
    text = (
        "Computer action: set_element_value\n"
        f"Target: {target_label}\n"
        f"Matched index: {matched_index}\n"
        f"Value characters: {len(value)}\n"
        f"Press enter: {opts['press_enter']}\n"
        f"Method: {method}\n"
        f"Matched element: {json.dumps(resolved['element'], ensure_ascii=False)}"
    )
    return _after_action(ok(text, f"set element value {target_label}"))


def move_to_element(args, state_dir):
    resolved = _resolve_element_target(
        args,
        "move to element",
        after_filter=lambda: {
            "wait_after_ms": int_arg(args, "wait_after_ms", 250, 0, 5000),
            "offset_x": element_offset(args, "offset_x"),
            "offset_y": element_offset(args, "offset_y"),
        },
        need_point=True,
    )
    opts = resolved["after"]
    target_label = resolved["target_label"]
    x, y = resolved["extra"]
    post_mouse(app_services(), 5, CGPoint(x, y), 0)
    _sleep_ms(opts["wait_after_ms"])
    text = (
        "Computer action: move_to_element\n"
        f"Target: {target_label}\n"
        f"Moved: {x:g},{y:g}\n"
        f"Offset: {opts['offset_x']:g},{opts['offset_y']:g}\n"
        f"Matched element: {json.dumps(resolved['element'], ensure_ascii=False)}"
    )
    return _after_action(ok(text, f"moved to element {target_label}"))


def type_element(args, state_dir):
    resolved = _resolve_element_target(
        args,
        "type element",
        before_filter=lambda: _required_text_arg(args, "text", 10000),
        after_filter=lambda: {
            "wait_after_ms": int_arg(args, "wait_after_ms", 500, 0, 5000),
            "paste_settle_ms": int_arg(args, "paste_settle_ms", DEFAULT_PASTE_SETTLE_MS, 0, 2000),
            "offset_x": element_offset(args, "offset_x"),
            "offset_y": element_offset(args, "offset_y"),
            "paste": bool_arg(args, "paste", True),
            "clear": bool_arg(args, "clear", True),
            "press_enter": bool_arg(args, "press_enter", False),
        },
        need_point=True,
    )
    opts = resolved["after"]
    text_value = resolved["before"]
    target_label = resolved["target_label"]
    x, y = resolved["extra"]
    _, down, up = button_events("left")
    _click_point(x, y, clicks=1, button=0, down=down, up=up)
    _perform_text_input(
        text_value,
        clear=opts["clear"],
        paste=opts["paste"],
        paste_settle_ms=opts["paste_settle_ms"],
        press_enter=opts["press_enter"],
    )
    _sleep_ms(opts["wait_after_ms"])
    text = (
        "Computer action: type_element\n"
        f"Target: {target_label}\n"
        f"Focused: {x:g},{y:g}\n"
        f"Offset: {opts['offset_x']:g},{opts['offset_y']:g}\n"
        f"Typed characters: {len(text_value)}\n"
        f"Paste settle ms: {opts['paste_settle_ms']}\n"
        f"Wait after ms: {opts['wait_after_ms']}\n"
        f"Matched element: {json.dumps(resolved['element'], ensure_ascii=False)}"
    )
    return _after_action(ok(text, f"typed into element {target_label}"))


def _parse_element_assertion(args):
    query, index, target_label = _parse_element_target_query(args)
    role = _validated_str(args, "role", 80)
    match_mode = _match_mode_arg(args)
    value_contains = _validated_str(args, "value_contains", 200)
    expected_exists = bool_arg(args, "exists", True)
    expected_state = state_expectations(args)
    max_elements = int_arg(args, "max_elements", 120, 1, 500)
    return {
        "query": query,
        "index": index,
        "target_label": target_label,
        "role": role,
        "match_mode": match_mode,
        "value_contains": value_contains,
        "expected_exists": expected_exists,
        "expected_state": expected_state,
        "max_elements": max_elements,
    }


def _evaluate_element_assertion(spec):
    meta, elements = accessibility_snapshot_elements({
        "max_elements": spec["max_elements"],
        "include_values": True,
        "include_state": bool({"focused", "selected"} & set(spec["expected_state"].keys())),
    })
    target_matches = [
        element
        for element in elements
        if element_matches_target(element, spec["query"], spec["index"], spec["role"], spec["match_mode"])
    ]
    if spec["value_contains"]:
        needle = spec["value_contains"].lower()
        target_matches = [
            element for element in target_matches if needle in str(element.get("value") or "").lower()
        ]
    matches = [
        element for element in target_matches if element_matches_state_expectations(element, spec["expected_state"])
    ]
    return meta, elements, target_matches, matches


def _format_element_assertion_result(
    action_name,
    spec,
    meta,
    elements,
    target_matches,
    matches,
    *,
    matched,
    attempts=None,
    elapsed_ms=None,
    timeout_ms=None,
):
    target_label = spec["target_label"]
    expected_exists = spec["expected_exists"]
    expected_state = spec["expected_state"]
    frontmost = meta.get("frontmost_app") or "(unknown)"
    front_window = meta.get("front_window") or ""
    is_wait = attempts is not None
    if matched:
        state = ("appeared" if expected_exists else "disappeared") if is_wait else ("exists" if expected_exists else "does not exist")
        lines = [
            f"Computer action: {action_name}",
            f"Target: {target_label}",
            f"Expected exists: {str(expected_exists).lower()}",
            f"Expected state: {json.dumps(expected_state, ensure_ascii=False)}",
            f"State: {state}",
        ]
        if is_wait:
            lines.extend([f"Attempts: {attempts}", f"Elapsed ms: {elapsed_ms}"])
        lines.extend([
            f"Target match count: {len(target_matches)}",
            f"Match count: {len(matches)}",
            f"Frontmost app: {frontmost}",
            f"Front window: {front_window}",
            f"Matches: {json.dumps(matches[:10], ensure_ascii=False)}",
        ])
        display_verb = "waited for element" if is_wait else "asserted element"
        return ok("\n".join(lines), f"{display_verb} {target_label}")

    fail_display = "element wait timed out" if is_wait else "element assertion failed"
    lines = [f"Computer action: {action_name}"]
    if expected_exists:
        state_clause = f" with state {json.dumps(expected_state, ensure_ascii=False)}" if expected_state else ""
        if is_wait:
            lines.append(f"Timed out after {timeout_ms}ms waiting for accessibility element {target_label}{state_clause} to exist.")
            lines.append(f"Attempts: {attempts}")
        else:
            lines.append(f"Assertion failed: expected accessibility element {target_label}{state_clause} to exist but found none.")
        lines.extend([f"Frontmost app: {frontmost}", f"Front window: {front_window}"])
        if not is_wait:
            lines.append(f"Target matches: {json.dumps(target_matches[:10], ensure_ascii=False)}")
        lines.append(f"Candidates: {json.dumps(candidate_summary(elements), ensure_ascii=False)}")
        return err("\n".join(lines), fail_display)

    if is_wait:
        lines.append(f"Timed out after {timeout_ms}ms waiting for no accessibility element matching {target_label}.")
        lines.append(f"Attempts: {attempts}")
    else:
        lines.append(f"Assertion failed: expected no accessibility element matching {target_label} but found {len(matches)}.")
    lines.extend([
        f"Frontmost app: {frontmost}",
        f"Front window: {front_window}",
        f"Matches: {json.dumps(matches[:10], ensure_ascii=False)}",
    ])
    return err("\n".join(lines), fail_display)


def assert_element(args, state_dir):
    ensure_macos("assert element")
    spec = _parse_element_assertion(args)
    meta, elements, target_matches, matches = _evaluate_element_assertion(spec)
    return _format_element_assertion_result(
        "assert_element", spec, meta, elements, target_matches, matches,
        matched=bool(matches) == spec["expected_exists"],
    )


def wait_for_element(args, state_dir):
    ensure_macos("wait for element")
    spec = _parse_element_assertion(args)
    timeout_ms = int_arg(args, "timeout_ms", 5000, 0, 60000)
    interval_ms = int_arg(args, "interval_ms", 500, 100, 5000)

    def _probe(_attempts):
        outcome = _evaluate_element_assertion(spec)
        return bool(outcome[3]) == spec["expected_exists"], outcome

    matched, (last_meta, last_elements, target_matches, last_matches), attempts, elapsed_ms = _poll_until(
        timeout_ms, interval_ms, _probe,
    )
    return _format_element_assertion_result(
        "wait_for_element", spec, last_meta, last_elements, target_matches, last_matches,
        matched=matched, attempts=attempts, elapsed_ms=elapsed_ms, timeout_ms=timeout_ms,
    )


def dragged_event(button):
    if button == 0:
        return 6
    if button == 1:
        return 7
    return 27


def perform_mouse_drag(cg, start_x, start_y, end_x, end_y, button, down, up, duration_ms, modifier_flags):
    drag_event = dragged_event(button)
    start = CGPoint(start_x, start_y)
    end = CGPoint(end_x, end_y)
    steps = 2 if duration_ms <= 0 else max(2, min(80, int(duration_ms / 16) + 1))
    delay = 0 if duration_ms <= 0 else duration_ms / max(steps - 1, 1) / 1000
    post_mouse(cg, 5, start, button, modifier_flags)
    post_mouse(cg, down, start, button, modifier_flags)
    for index in range(1, steps):
        ratio = index / (steps - 1)
        point = CGPoint(start_x + (end_x - start_x) * ratio, start_y + (end_y - start_y) * ratio)
        post_mouse(cg, drag_event, point, button, modifier_flags)
        if delay:
            time.sleep(delay)
    post_mouse(cg, up, end, button, modifier_flags)


def drag(args, state_dir):
    ensure_macos("drag")
    start_x = coord(args, "start_x" if args.get("start_x") is not None else "x")
    start_y = coord(args, "start_y" if args.get("start_y") is not None else "y")
    end_x = coord(args, "end_x")
    end_y = coord(args, "end_y")
    duration_ms = int_arg(args, "duration_ms", 500, 0, 10000)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    button, down, up = button_events(args.get("button"))
    modifier_flags, modifiers = mouse_modifier_flags(args.get("modifiers"))
    perform_mouse_drag(app_services(), start_x, start_y, end_x, end_y, button, down, up, duration_ms, modifier_flags)
    _sleep_ms(wait_after_ms)
    text = (
        "Computer action: drag\n"
        f"From: {start_x:g},{start_y:g}\n"
        f"To: {end_x:g},{end_y:g}\n"
        f"Duration ms: {duration_ms}\n"
        f"Wait after ms: {wait_after_ms}\n"
        f"Modifiers: {', '.join(modifiers) if modifiers else '(none)'}"
    )
    return _after_action(ok(text, "dragged host mouse"))


def drag_element_target(args, elements, match_mode):
    has_target_x = args.get("target_x") is not None
    has_target_y = args.get("target_y") is not None
    has_target_offset_x = _has_arg(args, "target_offset_x")
    has_target_offset_y = _has_arg(args, "target_offset_y")
    target_query = str(args.get("target_query") or "").strip()
    target_index = optional_element_index(args, "target_index")
    if has_target_x or has_target_y:
        if has_target_x != has_target_y:
            raise RuntimeError("target_x and target_y must be provided together")
        if target_query or target_index is not None:
            raise RuntimeError("target coordinates cannot be combined with target_query or target_index")
        if has_target_offset_x or has_target_offset_y:
            raise RuntimeError("target_offset_x/target_offset_y can only be used with target elements")
        target_x = coord(args, "target_x")
        target_y = coord(args, "target_y")
        return target_x, target_y, None, f"{target_x:g},{target_y:g}", 0, 0
    if not target_query and target_index is None:
        raise RuntimeError("target_x/target_y or target_query/target_index is required")
    target_query = _validated_str(args, "target_query", 200)
    target_role = _validated_str(args, "target_role", 80)
    target_match_mode = _match_mode_arg(args, "target_match_mode", match_mode)
    target_occurrence = int_arg(args, "target_occurrence", 1, 1, 20)
    target_offset_x = element_offset(args, "target_offset_x")
    target_offset_y = element_offset(args, "target_offset_y")
    target_label = element_target_label(target_query, target_index)
    element, point = _find_matching_element(
        elements, target_query, target_index, target_role, target_match_mode, target_occurrence, target_label,
        need_point=True, offset_x=target_offset_x, offset_y=target_offset_y,
        no_bounds_msg=f"target accessibility element {target_label} has no bounds",
        not_found_prefix="target ",
    )
    return point[0], point[1], element, target_label, target_offset_x, target_offset_y


def drag_element(args, state_dir):
    ensure_macos("drag element")
    query, index, source_label = _parse_element_target_query(args)
    role, match_mode, occurrence, max_elements = _parse_element_filter_args(args)
    duration_ms = int_arg(args, "duration_ms", 500, 0, 10000)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    offset_x = element_offset(args, "offset_x")
    offset_y = element_offset(args, "offset_y")
    button, down, up = button_events(args.get("button"))
    modifier_flags, modifiers = mouse_modifier_flags(args.get("modifiers"))
    _, elements = accessibility_snapshot_elements({"max_elements": max_elements, "include_values": True})
    target_x, target_y, target_element, target_label, target_offset_x, target_offset_y = drag_element_target(args, elements, match_mode)
    element, (start_x, start_y) = _find_matching_element(
        elements, query, index, role, match_mode, occurrence, source_label,
        need_point=True, offset_x=offset_x, offset_y=offset_y,
    )
    perform_mouse_drag(app_services(), start_x, start_y, target_x, target_y, button, down, up, duration_ms, modifier_flags)
    _sleep_ms(wait_after_ms)
    text = (
        "Computer action: drag_element\n"
        f"Source: {source_label}\n"
        f"Target: {target_label}\n"
        f"From: {start_x:g},{start_y:g}\n"
        f"To: {target_x:g},{target_y:g}\n"
        f"Source offset: {offset_x:g},{offset_y:g}\n"
        f"Target offset: {target_offset_x:g},{target_offset_y:g}\n"
        f"Duration ms: {duration_ms}\n"
        f"Modifiers: {', '.join(modifiers) if modifiers else '(none)'}\n"
        f"Matched element: {json.dumps(element, ensure_ascii=False)}"
    )
    if target_element is not None:
        text += f"\nMatched target element: {json.dumps(target_element, ensure_ascii=False)}"
    return _after_action(ok(text, f"dragged element {source_label}"))


def _key_event_applescript(final_key, using):
    if final_key in KEY_CODES:
        return f'tell application "System Events" to key code {KEY_CODES[final_key]}{using}'
    if len(final_key) == 1 and (final_key.isalnum() or final_key in PUNCTUATION_KEYS):
        return f'tell application "System Events" to keystroke "{quote_applescript(final_key)}"{using}'
    raise RuntimeError("key is not supported")


def key_script(key):
    parts = str(key or "").split("+")
    final_key = normalize_key_name(parts[-1])
    modifiers = []
    for part in parts[:-1]:
        canonical = normalize_modifier_name(part)
        mapped = MODIFIERS.get(canonical) if canonical else None
        if not mapped:
            raise RuntimeError("key modifier is not supported")
        modifiers.append(mapped)
    using = f" using {{{', '.join(modifiers)}}}" if modifiers else ""
    return _key_event_applescript(final_key, using)


def press_key(args, state_dir):
    ensure_macos("press key")
    key = str(args.get("key") or "").strip()
    output = run_osascript(key_script(key), timeout=8)
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    _sleep_ms(wait_after_ms)
    text = _action_text("press_key", f"Pressed: {key}", f"Wait after ms: {wait_after_ms}", output=output)
    return _after_action(ok(text, f"pressed {key}"))


def hotkey_script(key, raw_modifiers):
    final_key = normalize_key_name(key)
    if not final_key:
        raise RuntimeError("key is required")
    if final_key in MODIFIERS:
        raise RuntimeError("key must be a non-modifier key")
    modifier_labels, modifier_values = _parse_modifiers(raw_modifiers, MODIFIERS, min_count=1, max_count=4)
    using = f" using {{{', '.join(modifier_values)}}}"
    return _key_event_applescript(final_key, using), final_key, modifier_labels


def hotkey(args, state_dir):
    ensure_macos("hotkey")
    raw_key = args.get("key")
    raw_modifiers = args.get("modifiers")
    if (raw_key is None or str(raw_key).strip() == "") and isinstance(args.get("keys"), list):
        keys_list = [str(item or "").strip() for item in args.get("keys") if str(item or "").strip()]
        if len(keys_list) >= 2:
            raw_modifiers = keys_list[:-1]
            raw_key = keys_list[-1]
        elif len(keys_list) == 1:
            raw_key = keys_list[0]
            raw_modifiers = raw_modifiers if raw_modifiers is not None else []
    script, key, modifiers = hotkey_script(raw_key, raw_modifiers)
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    output = run_osascript(script, timeout=8)
    _sleep_ms(wait_after_ms)
    text = _action_text(
        "hotkey", f"Key: {key}", f"Modifiers: {', '.join(modifiers)}", f"Wait after ms: {wait_after_ms}", output=output,
    )
    return _after_action(ok(text, f"pressed hotkey {'+'.join([*modifiers, key])}"))


def key_state_code(key):
    canonical = normalize_key_name(key)
    canonical = KEY_STATE_ALIASES.get(canonical, canonical)
    if canonical in MODIFIER_KEY_CODES:
        return MODIFIER_KEY_CODES[canonical], canonical
    if canonical in KEY_CODES:
        return KEY_CODES[canonical], canonical
    if len(canonical) == 1 and (canonical.isalnum() or canonical in PUNCTUATION_KEYS):
        code = ALPHANUMERIC_KEY_CODES.get(canonical.lower())
        if code is not None:
            return code, canonical
    raise RuntimeError("key is not supported")


def key_state(args, state_dir, pressed):
    ensure_macos("key down" if pressed else "key up")
    raw_key = str(args.get("key") or "").strip()
    if not raw_key:
        raise RuntimeError("key is required")
    key_code, key = key_state_code(raw_key)
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    post_keyboard(app_services(), key_code, pressed)
    _sleep_ms(wait_after_ms)
    action = "key_down" if pressed else "key_up"
    text = (
        f"Computer action: {action}\n"
        f"Key: {key}\n"
        f"Key code: {key_code}\n"
        f"Pressed: {str(pressed).lower()}\n"
        f"Wait after ms: {wait_after_ms}"
    )
    return _after_action(ok(text, f"{'pressed' if pressed else 'released'} key {key}"))


def key_down(args, state_dir):
    return key_state(args, state_dir, True)


def key_up(args, state_dir):
    return key_state(args, state_dir, False)


def type_text(args, state_dir):
    ensure_macos("type text")
    text_value = _required_text_arg(args, "text", 10000)
    paste = bool_arg(args, "paste", True)
    paste_settle_ms = int_arg(args, "paste_settle_ms", DEFAULT_PASTE_SETTLE_MS, 0, 2000)
    clear = bool_arg(args, "clear", False)
    press_enter = bool_arg(args, "press_enter", False)
    _perform_text_input(text_value, clear=clear, paste=paste, paste_settle_ms=paste_settle_ms, press_enter=press_enter)
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    _sleep_ms(wait_after_ms)
    result = (
        f"Computer action: type_text\nTyped characters: {len(text_value)}"
        f"\nPaste settle ms: {paste_settle_ms}"
        f"\nClear: {str(clear).lower()}"
        f"\nPress enter: {str(press_enter).lower()}"
        f"\nWait after ms: {wait_after_ms}"
    )
    return _after_action(ok(result, "typed into focused app"))


def read_clipboard_text():
    ensure_macos("clipboard")
    completed = _run_pb_tool("pbpaste")
    if completed.returncode != 0:
        detail = (completed.stderr or completed.stdout or "").strip()
        raise RuntimeError(detail or f"pbpaste exited with code {completed.returncode}")
    return completed.stdout


def write_clipboard_text(text):
    ensure_macos("clipboard")
    try:
        _run_pb_tool("pbcopy", input_text=text, check=True)
    except subprocess.CalledProcessError as exc:
        detail = (exc.stderr or exc.stdout or "").strip()
        raise RuntimeError(detail or f"pbcopy exited with code {exc.returncode}") from exc


def clip_text(text, max_chars):
    if len(text) <= max_chars:
        return text, False
    return text[:max_chars], True


def get_clipboard(args, state_dir):
    max_chars = int_arg(args, "max_chars", 4000, 1, 50000)
    text_value = read_clipboard_text()
    output, truncated = clip_text(text_value, max_chars)
    text = (
        "Computer action: get_clipboard\n"
        f"Clipboard characters: {len(text_value)}\n"
        f"Truncated: {str(truncated).lower()}\n"
        f"Text:\n{output}"
    )
    return ok(text, "read host clipboard")


def set_clipboard(args, state_dir):
    text_value = _required_text_arg(args, "text", 100000)
    write_clipboard_text(text_value)
    text = f"Computer action: set_clipboard\nClipboard characters: {len(text_value)}"
    return ok(text, "set host clipboard")


def copy_selection(args, state_dir):
    ensure_macos("copy selection")
    max_chars = int_arg(args, "max_chars", 4000, 1, 50000)
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    restore_clipboard = bool_arg(args, "restore_clipboard", True)
    old = read_clipboard_text()
    restore_error = ""
    try:
        run_osascript('tell application "System Events" to keystroke "c" using command down', timeout=8)
        _sleep_ms(wait_after_ms)
        selected = read_clipboard_text()
    finally:
        if restore_clipboard:
            try:
                write_clipboard_text(old)
            except Exception as exc:
                restore_error = str(exc)
    output, truncated = clip_text(selected, max_chars)
    text = (
        "Computer action: copy_selection\n"
        f"Copied characters: {len(selected)}\n"
        f"Restore clipboard: {str(restore_clipboard).lower()}\n"
        f"Truncated: {str(truncated).lower()}\n"
    )
    if restore_error:
        text += f"Restore warning: {restore_error}\n"
    text += f"Text:\n{output}"
    return ok(text, "copied selected text")


def clipboard_condition(args):
    expected = args.get("text")
    if not isinstance(expected, str):
        raise RuntimeError("text is required")
    match_mode = _match_mode_arg(args)
    if not expected and match_mode != "exact":
        raise RuntimeError("text is required unless match_mode is exact")
    expected_exists = bool_arg(args, "exists", True)
    max_chars = int_arg(args, "max_chars", 4000, 1, 50000)
    return expected, match_mode, expected_exists, max_chars


def clipboard_matches(value, expected, match_mode):
    return value == expected if match_mode == "exact" else expected in value


def clipboard_condition_text(action, value, output, truncated, found, expected, match_mode, expected_exists, extra=None):
    lines = [
        f"Computer action: {action}",
        f"Clipboard characters: {len(value)}",
        f"Output characters: {len(output)}",
        f"Truncated: {str(truncated).lower()}",
        f"Expected characters: {len(expected)}",
        f"Match mode: {match_mode}",
        f"Expected exists: {str(expected_exists).lower()}",
        f"Found: {str(found).lower()}",
    ]
    for key, raw_value in (extra or {}).items():
        lines.append(f"{key}: {raw_value}")
    lines.append(f"Text:\n{output}")
    return "\n".join(lines)


def assert_clipboard(args, state_dir):
    expected, match_mode, expected_exists, max_chars = clipboard_condition(args)
    value = read_clipboard_text()
    found = clipboard_matches(value, expected, match_mode)
    output, truncated = clip_text(value, max_chars)
    text = clipboard_condition_text(
        "assert_clipboard", value, output, truncated, found, expected, match_mode, expected_exists,
    )
    return ok(text, "asserted host clipboard") if found == expected_exists else err(text, "clipboard assertion failed")


def wait_for_clipboard(args, state_dir):
    expected, match_mode, expected_exists, max_chars = clipboard_condition(args)
    timeout_ms = int_arg(args, "timeout_ms", 5000, 0, 60000)
    interval_ms = int_arg(args, "interval_ms", 250, 100, 5000)

    def _probe(_attempts):
        value = read_clipboard_text()
        found = clipboard_matches(value, expected, match_mode)
        return found == expected_exists, (value, found)

    matched, (value, found), attempts, elapsed_ms = _poll_until(timeout_ms, interval_ms, _probe)
    output, truncated = clip_text(value, max_chars)
    extra = (
        {"Attempts": attempts, "Elapsed ms": elapsed_ms}
        if matched
        else {"Attempts": attempts, "Timeout ms": timeout_ms, "Interval ms": interval_ms}
    )
    text = clipboard_condition_text(
        "wait_for_clipboard", value, output, truncated, found, expected, match_mode, expected_exists, extra,
    )
    return ok(text, "waited for host clipboard") if matched else err(text, "clipboard wait timed out")


def scroll(args, state_dir):
    ensure_macos("scroll")
    _require_accessibility_permission("scroll input")
    has_delta = args.get("delta_x") is not None or args.get("delta_y") is not None
    dx = dy = 0
    if has_delta:
        dx = int_arg(args, "delta_x", 0, -5000, 5000)
        dy = int_arg(args, "delta_y", 0, -5000, 5000)
        if dy < 0:
            direction = "down"
        elif dy > 0:
            direction = "up"
        elif dx > 0:
            direction = "left"
        elif dx < 0:
            direction = "right"
        else:
            direction = "none"
        amount = max(abs(dx), abs(dy))
    else:
        direction = str(args.get("direction") or "down").lower()
        amount = int_arg(args, "amount", 600, 1, 5000)
        delta_map = {"down": (0, -amount), "up": (0, amount), "left": (amount, 0), "right": (-amount, 0)}
        if direction not in delta_map:
            raise RuntimeError("direction must be down/up/left/right")
        dx, dy = delta_map[direction]
    target_x = target_y = None
    if args.get("x") is not None or args.get("y") is not None:
        if args.get("x") is None or args.get("y") is None:
            raise RuntimeError("x and y must be provided together")
        target_x = coord(args, "x")
        target_y = coord(args, "y")
    wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
    modifier_flags, modifiers = mouse_modifier_flags(args.get("modifiers"))
    cg = app_services()
    if target_x is not None and target_y is not None:
        post_mouse(cg, 5, CGPoint(target_x, target_y), 0)
    cg.CGEventCreateScrollWheelEvent.restype = ctypes.c_void_p
    event = cg.CGEventCreateScrollWheelEvent(None, 0, 2, int(dy), int(dx))
    _post_cg_event(cg, event, "failed to create scroll event", flags=modifier_flags)
    text = f"Computer action: scroll\nDirection: {direction}\nAmount: {amount}\nDelta: {dx},{dy}"
    if target_x is not None and target_y is not None:
        text += f"\nTarget: {target_x:g},{target_y:g}"
    if modifiers:
        text += f"\nModifiers: {', '.join(modifiers)}"
    _sleep_ms(wait_after_ms)
    return _after_action(ok(text, f"scrolled {direction}"))


def scroll_element(args, state_dir):
    def _validate_scroll():
        offset_x, offset_y = element_offset(args, "offset_x"), element_offset(args, "offset_y")
        direction = str(args.get("direction") or "down").lower()
        if direction not in {"down", "up", "left", "right"}:
            raise RuntimeError("direction must be down/up/left/right")
        amount = int_arg(args, "amount", 600, 1, 5000)
        wait_after_ms = int_arg(args, "wait_after_ms", 250, 0, 5000)
        mouse_modifier_flags(args.get("modifiers"))
        return {"offset_x": offset_x, "offset_y": offset_y, "direction": direction, "amount": amount, "wait_after_ms": wait_after_ms}

    resolved = _resolve_element_target(args, "scroll element", after_filter=_validate_scroll, need_point=True)
    opts, target_label, (x, y) = resolved["after"], resolved["target_label"], resolved["extra"]
    result = scroll({**args, "direction": opts["direction"], "amount": opts["amount"], "wait_after_ms": opts["wait_after_ms"], "x": x, "y": y}, state_dir)
    result["text"] = _prepend_result_header(
        result,
        f"Computer action: scroll_element\nTarget element: {target_label}\nPoint: {x:g},{y:g}\n"
        f"Offset: {opts['offset_x']:g},{opts['offset_y']:g}\nMatched element: {json.dumps(resolved['element'], ensure_ascii=False)}",
    )
    result["display"] = f"scrolled element {target_label}"
    return result


def list_apps(args, state_dir):
    ensure_macos("list apps")
    include_background = bool_arg(args, "include_background", False)
    limit = int_arg(args, "max_apps", 100, 1, 500)
    include_background_script = "true" if include_background else "false"
    script = f"""
set previousDelimiters to AppleScript's text item delimiters
set AppleScript's text item delimiters to linefeed
set outputRows to {{}}
set includeBackground to {include_background_script}
set maxRows to {limit}
tell application "System Events"
    set frontName to ""
    try
        set frontName to name of first application process whose frontmost is true
    end try
    -- Filter inside System Events once instead of a round trip per background process.
    if includeBackground then
        set candidates to application processes
    else
        set candidates to (every application process whose visible is true)
    end if
    repeat with p in candidates
        if (count of outputRows) >= maxRows then exit repeat
        set procVisible to false
        set procFrontmost to false
        set appName to ""
        set bundleId to ""
        try
            set procVisible to visible of p
        end try
        if includeBackground or procVisible then
            try
                set appName to name of p
            end try
            try
                set bundleId to bundle identifier of p
            end try
            try
                set procFrontmost to frontmost of p
            end try
            if appName is not "" then
                set end of outputRows to appName & tab & bundleId & tab & (procVisible as text) & tab & (procFrontmost as text) & tab & frontName
            end if
        end if
    end repeat
end tell
set outputText to outputRows as text
set AppleScript's text item delimiters to previousDelimiters
return outputText
"""
    output = run_osascript(script, timeout=12)
    apps = []
    frontmost = ""
    for line in output.splitlines():
        parts = line.split("\t")
        if len(parts) < 4:
            continue
        if len(parts) >= 5 and parts[4]:
            frontmost = parts[4]
        apps.append({
            "index": len(apps) + 1,
            "name": parts[0],
            "bundle_identifier": parts[1],
            "visible": parts[2].strip().lower() in {"true", "1", "yes"},
            "frontmost": parts[3].strip().lower() in {"true", "1", "yes"},
        })
        if len(apps) >= limit:
            break
    if not frontmost:
        frontmost = next((app["name"] for app in apps if app.get("frontmost")), "")
    return _format_list_result("list_apps", "Apps", apps, frontmost, "apps")


def apps_from_list_result(listed):
    return _parse_list_result(listed, "Apps: ", strip_frontmost=True)


def app_query_parts(args):
    app_query = str(args.get("app") or "").strip()
    bundle_query = str(args.get("bundle_id") or "").strip()
    if app_query.startswith("id:") and not bundle_query:
        bundle_query = app_query[3:].strip()
        app_query = ""
    elif app_query.startswith("app:"):
        app_query = app_query[4:].strip()
    if not app_query and not bundle_query:
        raise RuntimeError("app or bundle_id is required")
    if app_query and (len(app_query) > 120 or "\n" in app_query or "\r" in app_query):
        raise RuntimeError("app is invalid")
    if bundle_query and (len(bundle_query) > 200 or "\n" in bundle_query or "\r" in bundle_query):
        raise RuntimeError("bundle_id is invalid")
    return app_query, bundle_query


def app_matches(app, app_query, bundle_query, match_mode):
    if app_query and not window_text_matches(app.get("name"), app_query, match_mode):
        return False
    if bundle_query and str(app.get("bundle_identifier") or "").casefold() != bundle_query.casefold():
        return False
    return True


def app_condition_state(args, state_dir):
    app_query, bundle_query = app_query_parts(args)
    match_mode = _match_mode_arg(args, normalize=False)
    expected_running = bool_arg(args, "running", True)
    visible_expected = args.get("visible")
    frontmost_expected = args.get("frontmost")
    max_apps = int_arg(args, "max_apps", 100, 1, 500)
    frontmost, apps = apps_from_list_result(
        list_apps({"include_background": True, "max_apps": max_apps}, state_dir)
    )
    matches = [
        app for app in apps
        if isinstance(app, dict) and app_matches(app, app_query, bundle_query, match_mode)
    ]
    matched = matches[0] if matches else None
    found = matched is not None
    visible_actual = bool(matched.get("visible")) if matched else None
    frontmost_actual = bool(matched.get("frontmost")) if matched else None
    visible_ok = visible_actual == visible_expected if found and isinstance(visible_expected, bool) else True
    frontmost_ok = frontmost_actual == frontmost_expected if found and isinstance(frontmost_expected, bool) else True
    condition_met = found == expected_running
    if expected_running and found:
        condition_met = condition_met and visible_ok and frontmost_ok
    return {
        "found": found, "condition_met": condition_met, "expected_running": expected_running,
        "app_query": app_query, "bundle_id_query": bundle_query, "match_mode": match_mode,
        "match_count": len(matches), "matched_app": matched or {}, "frontmost_app": frontmost,
        "visible_expected": visible_expected if isinstance(visible_expected, bool) else None,
        "visible_actual": visible_actual,
        "frontmost_expected": frontmost_expected if isinstance(frontmost_expected, bool) else None,
        "frontmost_actual": frontmost_actual, "candidate_apps": apps[:20],
    }


def _assert_state(macos_action, kind, state_fn, args, state_dir, prefix, *, indent=None):
    ensure_macos(macos_action)
    state = state_fn(args, state_dir)
    text = prefix + json.dumps(state, ensure_ascii=False, indent=indent)
    if not state.get("condition_met"):
        raise RuntimeError(f"expected {kind} condition was not met\n" + text)
    return ok(text, f"{kind} condition matched")


def _wait_for_state(macos_action, kind, state_fn, args, state_dir, prefix, *, indent=None):
    ensure_macos(macos_action)
    timeout_ms = int_arg(args, "timeout_ms", 5000, 0, 60000)
    interval_ms = int_arg(args, "interval_ms", 500, 100, 5000)
    started = time.monotonic()

    def _probe(attempts):
        state = state_fn(args, state_dir)
        state["attempts"] = attempts
        state["elapsed_ms"] = int((time.monotonic() - started) * 1000)
        return bool(state.get("condition_met")), state

    matched, last_state, _attempts, _elapsed_ms = _poll_until(timeout_ms, interval_ms, _probe)
    if matched:
        text = prefix + json.dumps(last_state, ensure_ascii=False, indent=indent)
        return ok(text, f"{kind} condition matched")
    raise RuntimeError(
        f"{kind} condition timed out after {timeout_ms}ms\n"
        + json.dumps(last_state, ensure_ascii=False)
    )


def assert_app(args, state_dir):
    return _assert_state("assert app", "app", app_condition_state, args, state_dir, "Computer action: assert_app\n", indent=2)


def wait_for_app(args, state_dir):
    return _wait_for_state("wait for app", "app", app_condition_state, args, state_dir, "Computer action: wait_for_app\n", indent=2)


def list_windows(args, state_dir):
    ensure_macos("list windows")
    _require_accessibility_permission("list windows")
    limit = int_arg(args, "max_windows", 30, 1, 200)
    script = """
set previousDelimiters to AppleScript's text item delimiters
set AppleScript's text item delimiters to linefeed
set outputRows to {}
tell application "System Events"
    set frontName to ""
    try
        set frontName to name of first application process whose frontmost is true
    end try
    repeat with p in (application processes whose visible is true)
        set appName to name of p
        set appWindowIndex to 0
        repeat with w in windows of p
            try
                set appWindowIndex to appWindowIndex + 1
                set windowName to name of w
                set windowPosition to position of w
                set windowSize to size of w
                set minimizedText to ""
                set fullScreenText to ""
                try
                    set minimizedText to value of attribute "AXMinimized" of w as text
                end try
                try
                    set fullScreenText to value of attribute "AXFullScreen" of w as text
                end try
                set end of outputRows to appName & tab & windowName & tab & (appWindowIndex as text) & tab & ((item 1 of windowPosition) as text) & "," & ((item 2 of windowPosition) as text) & "," & ((item 1 of windowSize) as text) & "," & ((item 2 of windowSize) as text) & tab & frontName & tab & minimizedText & tab & fullScreenText
            end try
        end repeat
    end repeat
end tell
set outputText to outputRows as text
set AppleScript's text item delimiters to previousDelimiters
return outputText
"""
    output = run_osascript(script, timeout=12)
    windows = []
    frontmost = ""
    for line in output.splitlines():
        parts = line.split("\t")
        if len(parts) < 3:
            continue
        app_window_index = None
        minimized_text = ""
        full_screen_text = ""
        if len(parts) >= 5:
            try:
                app_window_index = int(float(parts[2]))
            except (TypeError, ValueError):
                app_window_index = None
            bounds = parts[3]
            if parts[4]:
                frontmost = parts[4]
            if len(parts) >= 6:
                minimized_text = parts[5]
            if len(parts) >= 7:
                full_screen_text = parts[6]
        else:
            bounds = parts[2]
            if len(parts) >= 4 and parts[3]:
                frontmost = parts[3]
        item = {"index": len(windows) + 1, "app": parts[0], "title": parts[1]}
        if app_window_index is not None:
            item["app_window_index"] = app_window_index
        try:
            item.update(_parse_bounds_csv(bounds, include_center=False))
        except (TypeError, ValueError):
            item["bounds"] = bounds
        minimized = parse_optional_bool_text(minimized_text)
        if minimized is not None:
            item["minimized"] = minimized
        full_screen = parse_optional_bool_text(full_screen_text)
        if full_screen is not None:
            item["full_screen"] = full_screen
        windows.append(item)
        if len(windows) >= limit:
            break
    return _format_list_result("list_windows", "Windows", windows, frontmost, "windows")


def parse_optional_bool_text(value):
    normalized = str(value or "").strip().casefold()
    if normalized in {"true", "yes", "1"}:
        return True
    if normalized in {"false", "no", "0"}:
        return False
    return None


def window_text_matches(value, expected, match_mode):
    haystack = re.sub(r"\s+", " ", str(value or "")).strip().casefold()
    needle = re.sub(r"\s+", " ", str(expected or "")).strip().casefold()
    return haystack == needle if match_mode == "exact" else needle in haystack


_MACOS_APP_ALIAS_CACHE = {}


def _macos_app_name_aliases(app_name):
    cleaned = str(app_name or "").strip()
    if not cleaned:
        return []
    key = cleaned.casefold()
    cached = _MACOS_APP_ALIAS_CACHE.get(key)
    if cached is not None:
        return cached
    aliases = [cleaned]
    if is_macos():
        resolved = _macos_resolve_app_bundle(cleaned)
        if resolved:
            bundle_path = Path(resolved)
            for candidate in (bundle_path.stem,):
                if candidate and candidate.casefold() not in {a.casefold() for a in aliases}:
                    aliases.append(candidate)
            info_plist = bundle_path / "Contents" / "Info.plist"
            if info_plist.is_file():
                try:
                    with info_plist.open("rb") as fp:
                        info = plistlib.load(fp)
                    for field in ("CFBundleName", "CFBundleExecutable", "CFBundleDisplayName"):
                        val = str(info.get(field) or "").strip()
                        if val and val.casefold() not in {a.casefold() for a in aliases}:
                            aliases.append(val)
                except Exception:
                    pass
    _MACOS_APP_ALIAS_CACHE[key] = aliases
    return aliases


def _window_app_matches(window_app, expected_app, match_mode):
    if not expected_app:
        return True
    for candidate in _macos_app_name_aliases(expected_app):
        if window_text_matches(window_app, candidate, match_mode):
            return True
    return False


def _match_windows(args, state_dir, *, validate_lengths=False):
    index = optional_int_arg(args, "index", 1, 500)
    app = str(args.get("app") or "").strip()
    title = str(args.get("title") or args.get("window") or "").strip()
    if index is None and not app and not title:
        raise RuntimeError("app, title, or index is required")
    if validate_lengths:
        if len(app) > 120 or "\n" in app or "\r" in app:
            raise RuntimeError("app is invalid")
        if len(title) > 300 or "\n" in title or "\r" in title:
            raise RuntimeError("title is invalid")
    match_mode = _match_mode_arg(args, normalize=False)
    occurrence = int_arg(args, "occurrence", 1, 1, 20)
    max_windows = int_arg(args, "max_windows", 50, 1, 200)
    frontmost, windows = windows_from_list_result(list_windows({"max_windows": max_windows}, state_dir))
    matches = [
        window
        for window in windows
        if isinstance(window, dict)
        and (index is None or int(window.get("index") or 0) == index)
        and _window_app_matches(window.get("app"), app, match_mode)
        and (not title or window_text_matches(window.get("title"), title, match_mode))
    ]
    return frontmost, windows, matches, occurrence


def find_window_match(args, state_dir):
    _frontmost, _windows, matches, occurrence = _match_windows(args, state_dir, validate_lengths=True)
    if len(matches) < occurrence:
        raise RuntimeError("no visible window matched app/title/index")
    return matches, matches[occurrence - 1]


def windows_from_list_result(listed):
    return _parse_list_result(listed, "Windows: ", strip_frontmost=False)


def window_bounds_state(window, args):
    keys = ("x", "y", "width", "height")
    if not any(_has_arg(args, key) for key in keys):
        return True, {}
    if any(not _has_arg(args, key) for key in keys):
        raise RuntimeError("x, y, width, and height must be provided together")
    expected = {
        "x": int(round(float_arg(args, "x", MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE))),
        "y": int(round(float_arg(args, "y", MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE))),
        "width": int_arg(args, "width", 0, 1, 100000),
        "height": int_arg(args, "height", 0, 1, 100000),
    }
    tolerance = int_arg(args, "tolerance", 8, 0, 500)
    actual = {}
    for key in keys:
        try:
            actual[key] = int(float(window.get(key)))
        except (TypeError, ValueError):
            actual[key] = None
    deltas = {
        key: None if actual[key] is None else abs(int(actual[key]) - int(expected[key]))
        for key in keys
    }
    matched = all(delta is not None and delta <= tolerance for delta in deltas.values())
    return matched, {"expected": expected, "actual": actual, "tolerance": tolerance, "deltas": deltas}


def _check_optional_bool_attr(matched, args, key):
    expected = optional_bool_arg(args, key)
    if matched is not None and isinstance(expected, bool):
        actual = matched.get(key) if isinstance(matched.get(key), bool) else None
        return expected, actual, actual == expected
    return expected, None, True


def window_condition_state(args, state_dir):
    expected_exists = bool_arg(args, "exists", True)
    frontmost, windows, matches, occurrence = _match_windows(args, state_dir, validate_lengths=False)
    matched = matches[occurrence - 1] if len(matches) >= occurrence else None
    found = matched is not None
    focused_expected = args.get("focused")
    focused_actual = str(matched.get("app") or "") == frontmost if found and isinstance(focused_expected, bool) else None
    focused_ok = focused_actual == focused_expected if found and isinstance(focused_expected, bool) else True
    minimized_expected, minimized_actual, minimized_ok = _check_optional_bool_attr(matched, args, "minimized")
    full_screen_expected, full_screen_actual, full_screen_ok = _check_optional_bool_attr(matched, args, "full_screen")
    bounds_ok, bounds = window_bounds_state(matched, args) if found else (True, {})
    condition_met = found == expected_exists and (
        not (expected_exists and found) or (focused_ok and minimized_ok and full_screen_ok and bounds_ok)
    )
    return {
        "found": found, "condition_met": condition_met, "expected_exists": expected_exists,
        "match_count": len(matches), "matched_window": matched or {}, "frontmost_app": frontmost,
        "focused_expected": focused_expected if isinstance(focused_expected, bool) else None,
        "focused_actual": focused_actual,
        "minimized_expected": minimized_expected, "minimized_actual": minimized_actual,
        "full_screen_expected": full_screen_expected, "full_screen_actual": full_screen_actual,
        "bounds": bounds, "candidate_windows": windows[:20],
    }


def assert_window(args, state_dir):
    return _assert_state("assert window", "window", window_condition_state, args, state_dir, "Computer action: assert_window\nWindow condition: ")


def wait_for_window(args, state_dir):
    return _wait_for_state("wait for window", "window", window_condition_state, args, state_dir, "Computer action: wait_for_window\nWindow condition: ")


def _run_window_script(args, state_dir, body_script):
    matches, matched = find_window_match(args, state_dir)
    app_name = str(matched.get("app") or "").strip()
    if not app_name:
        raise RuntimeError("matched window did not include an app name")
    app_window_index = int(matched.get("app_window_index") or 1)
    script = f'''
tell application "System Events"
    tell application process "{quote_applescript(app_name)}"
        set frontmost to true
        set targetWindow to window {app_window_index}
{body_script}
    end tell
end tell
'''
    return matches, matched, app_name, run_osascript(script, timeout=12)


_WINDOW_ACTION_SCRIPTS = {
    "raise": '        perform action "AXRaise" of targetWindow\n        return "AXRaise"',
    "minimize": '''        try
            set value of attribute "AXMinimized" of targetWindow to true
            return "AXMinimized=true"
        on error minimizeError
            try
                perform action "AXPress" of button 2 of targetWindow
                return "AXMinimizeButton"
            on error buttonError
                error minimizeError & " | minimize button failed: " & buttonError
            end try
        end try''',
    "zoom": '''        try
            perform action "AXZoomWindow" of targetWindow
            return "AXZoomWindow"
        on error zoomError
            try
                perform action "AXPress" of button 3 of targetWindow
                return "AXZoomButton"
            on error buttonError
                error zoomError & " | zoom button failed: " & buttonError
            end try
        end try''',
    "enter_full_screen": '        set value of attribute "AXFullScreen" of targetWindow to true\n        return "AXFullScreen=true"',
    "exit_full_screen": '        set value of attribute "AXFullScreen" of targetWindow to false\n        return "AXFullScreen=false"',
    "toggle_full_screen": '''        set isFullScreen to false
        try
            set isFullScreen to value of attribute "AXFullScreen" of targetWindow as boolean
        end try
        if isFullScreen then
            set value of attribute "AXFullScreen" of targetWindow to false
            return "AXFullScreen=false"
        else
            set value of attribute "AXFullScreen" of targetWindow to true
            return "AXFullScreen=true"
        end if''',
}


def focus_window(args, state_dir):
    ensure_macos("focus window")
    matches, matched, app_name, output = _run_window_script(
        args, state_dir, '        try\n            perform action "AXRaise" of targetWindow\n        end try',
    )
    text = _action_text(
        "focus_window",
        f"Focused window: {json.dumps(matched, ensure_ascii=False)}",
        f"Match count: {len(matches)}",
        output=output,
    )
    return _after_action(ok(text, f"focused {app_name}"))


def set_window_bounds(args, state_dir):
    ensure_macos("set window bounds")
    target_x = int(round(float_arg(args, "x", MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE)))
    target_y = int(round(float_arg(args, "y", MIN_SCREEN_COORDINATE, MAX_SCREEN_COORDINATE)))
    width = int_arg(args, "width", 0, 1, 100000)
    height = int_arg(args, "height", 0, 1, 100000)
    matches, matched, app_name, output = _run_window_script(
        args,
        state_dir,
        '        try\n            perform action "AXRaise" of targetWindow\n        end try\n'
        f"        set position of targetWindow to {{{target_x}, {target_y}}}\n"
        f"        set size of targetWindow to {{{width}, {height}}}",
    )
    text = _action_text(
        "set_window_bounds",
        f"Window: {json.dumps(matched, ensure_ascii=False)}",
        f"Requested bounds: {target_x},{target_y},{width},{height}",
        f"Match count: {len(matches)}",
        output=output,
    )
    return _after_action(ok(text, f"set {app_name} window bounds"))


def perform_window_action(args, state_dir):
    ensure_macos("perform window action")
    action = str(args.get("window_action") or args.get("action") or "").strip()
    if action not in ALLOWED_WINDOW_ACTIONS:
        raise RuntimeError("action is invalid")
    matches, matched, app_name, raw_output = _run_window_script(args, state_dir, _WINDOW_ACTION_SCRIPTS[action])
    method = raw_output.strip() or action
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    _sleep_ms(wait_after_ms)
    text = _action_text(
        "perform_window_action",
        f"Action: {action}",
        f"Method: {method}",
        f"Window: {json.dumps(matched, ensure_ascii=False)}",
        f"Match count: {len(matches)}",
        f"Wait after ms: {wait_after_ms}",
    )
    return _after_action(ok(text, f"performed {action} on {app_name} window"))


def close_window(args, state_dir):
    ensure_macos("close window")
    matches, matched, app_name, output = _run_window_script(
        args,
        state_dir,
        '        try\n            perform action "AXRaise" of targetWindow\n        end try\n'
        '        try\n            perform action "AXClose" of targetWindow\n'
        '        on error\n            perform action "AXPress" of button 1 of targetWindow\n        end try',
    )
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    _sleep_ms(wait_after_ms)
    text = _action_text(
        "close_window",
        f"Closed window: {json.dumps(matched, ensure_ascii=False)}",
        f"Match count: {len(matches)}",
        f"Wait after ms: {wait_after_ms}",
        output=output,
    )
    return _after_action(ok(text, f"closed {app_name} window"))


def computer_app_name(args):
    return _validated_str(args, "app", 120, required=True)


def menu_path_arg(args):
    raw_path = args.get("menu_path")
    if not isinstance(raw_path, list):
        raise RuntimeError("menu_path must be an array")
    if len(raw_path) < 2 or len(raw_path) > 8:
        raise RuntimeError("menu_path must include 2 to 8 items")
    path = []
    for item in raw_path:
        label = str(item or "").strip()
        if not label or len(label) > 120 or "\n" in label or "\r" in label:
            raise RuntimeError("menu_path contains an invalid item")
        path.append(label)
    return path


def application_process_setup_script(app_name):
    quoted = quote_applescript(app_name)
    return f'''
set targetName to "{quoted}"
if targetName starts with "app:" then set targetName to text 5 thru -1 of targetName
if targetName starts with "id:" then
    set bundleId to text 4 thru -1 of targetName
    set targetProcess to first application process whose bundle identifier is bundleId
else
    set targetProcess to application process targetName
end if
'''


def menu_item_reference(menu_path):
    top = quote_applescript(menu_path[0])
    container = f'menu "{top}" of menu bar item "{top}" of menu bar 1'
    for item in menu_path[1:-1]:
        container = f'menu 1 of menu item "{quote_applescript(item)}" of {container}'
    return f'menu item "{quote_applescript(menu_path[-1])}" of {container}'


def optional_menu_label(args, key):
    raw_value = args.get(key)
    if raw_value is None or raw_value == "":
        return ""
    label = str(raw_value or "").strip()
    if not label or len(label) > 120 or "\n" in label or "\r" in label:
        raise RuntimeError(f"{key} is invalid")
    return label


def parse_menu_lines(output):
    items = []
    for line in str(output or "").splitlines():
        if not line.strip():
            continue
        parts = line.split("\t")
        if len(parts) < 5:
            continue
        try:
            depth = int(parts[0])
        except ValueError:
            depth = 0
        path = [part.strip() for part in parts[1].split(" > ") if part.strip()]
        if not path:
            continue
        items.append({
            "index": len(items) + 1,
            "depth": depth,
            "path": path,
            "path_text": " > ".join(path),
            "label": parts[2],
            "role": parts[3],
            "enabled": parts[4].strip().lower() in {"true", "1", "yes"},
        })
    return items


def list_menus(args, state_dir):
    ensure_macos("list menus")
    app_name = computer_app_name(args)
    top_menu = optional_menu_label(args, "top_menu")
    max_items = int_arg(args, "max_items", 120, 1, 500)
    script = f'''
on joinLines(items)
    set oldDelimiters to AppleScript's text item delimiters
    set AppleScript's text item delimiters to linefeed
    set joinedText to items as text
    set AppleScript's text item delimiters to oldDelimiters
    return joinedText
end joinLines

on appendMenuItems(theMenu, parentPath, itemDepth, itemLimit)
    set resultLines to {{}}
    if itemLimit <= 0 then return resultLines
    try
        repeat with menuItemRef in menu items of theMenu
            if (count of resultLines) >= itemLimit then exit repeat
            set itemTitle to ""
            try
                set itemTitle to name of menuItemRef as text
            end try
            if itemTitle is not "" then
                set itemRole to ""
                set itemEnabled to true
                try
                    set itemRole to role of menuItemRef as text
                end try
                try
                    set itemEnabled to enabled of menuItemRef
                end try
                set currentPath to parentPath & " > " & itemTitle
                set end of resultLines to (itemDepth as text) & tab & currentPath & tab & itemTitle & tab & itemRole & tab & (itemEnabled as text)
                try
                    set childLines to my appendMenuItems(menu 1 of menuItemRef, currentPath, itemDepth + 1, itemLimit - (count of resultLines))
                    repeat with childLine in childLines
                        set end of resultLines to contents of childLine
                        if (count of resultLines) >= itemLimit then exit repeat
                    end repeat
                end try
            end if
        end repeat
    end try
    return resultLines
end appendMenuItems

tell application "System Events"
    {application_process_setup_script(app_name)}
    set topFilter to "{quote_applescript(top_menu)}"
    set itemLimit to {max_items}
    set allLines to {{}}
    tell targetProcess
        set frontmost to true
        repeat with barItem in menu bar items of menu bar 1
            if (count of allLines) >= itemLimit then exit repeat
            set topTitle to name of barItem as text
            if topFilter is "" or topTitle is topFilter then
                set end of allLines to "0" & tab & topTitle & tab & topTitle & tab & "menu_bar" & tab & "true"
                try
                    set childLines to my appendMenuItems(menu 1 of barItem, topTitle, 1, itemLimit - (count of allLines))
                    repeat with childLine in childLines
                        set end of allLines to contents of childLine
                        if (count of allLines) >= itemLimit then exit repeat
                    end repeat
                end try
            end if
        end repeat
    end tell
    return my joinLines(allLines)
end tell
'''
    output = run_osascript(script, timeout=12)
    items = parse_menu_lines(output)
    summary = {
        "app": app_name,
        "top_menu": top_menu,
        "max_items": max_items,
        "truncated": len(items) >= max_items,
        "items": items,
    }
    text = "Computer action: list_menus\n" + json.dumps(summary, ensure_ascii=False, indent=2)
    return ok(text, f"listed {len(items)} menu items")


def select_menu(args, state_dir):
    ensure_macos("select menu")
    app_name = computer_app_name(args)
    menu_path = menu_path_arg(args)
    script = f'''
tell application "System Events"
    {application_process_setup_script(app_name)}
    tell targetProcess
        set frontmost to true
        click {menu_item_reference(menu_path)}
    end tell
end tell
'''
    output = run_osascript(script, timeout=12)
    text = _action_text("select_menu", f"App: {app_name}", f"Menu path: {' > '.join(menu_path)}", output=output)
    return _after_action(ok(text, f"selected {' > '.join(menu_path)}"))


def _macos_resolve_app_bundle(app_name):
    needle = app_name.strip().lower()
    if not needle:
        return None
    roots = [
        Path("/Applications"),
        Path("/System/Applications"),
        Path("/System/Applications/Utilities"),
        Path.home() / "Applications",
    ]
    partial = None
    for root in roots:
        if not root.is_dir():
            continue
        try:
            entries = sorted(root.iterdir())
        except Exception:
            continue
        for entry in entries:
            if entry.suffix.lower() != ".app":
                continue
            stem = entry.stem.lower()
            candidates = [stem]
            try:
                out = subprocess.run(
                    ["mdls", "-raw", "-name", "kMDItemDisplayName", str(entry)],
                    capture_output=True,
                    text=True,
                    timeout=1.5,
                ).stdout.strip()
                if out and out != "(null)":
                    candidates.append(out.removesuffix(".app").strip().lower())
            except Exception:
                pass
            if needle in candidates:
                return str(entry)
            if partial is None and any(needle in c or c in needle for c in candidates):
                partial = str(entry)
    return partial


def activate_app(args, state_dir):
    ensure_macos("activate app")
    app_name = computer_app_name(args)
    try:
        output = run_osascript(f"tell {target_expression(app_name)} to activate", timeout=12)
    except Exception:
        resolved = _macos_resolve_app_bundle(app_name)
        if not resolved:
            raise
        res = subprocess.run(["open", "-a", resolved], capture_output=True, text=True, timeout=12)
        if res.returncode != 0:
            raise RuntimeError(res.stderr.strip() or f"Failed to open {resolved}")
        output = resolved
    text = _action_text("activate_app", f"Activated: {app_name}", output=output)
    return _after_action(ok(text, f"activated {app_name}"))


def quit_app(args, state_dir):
    ensure_macos("quit app")
    app_name = computer_app_name(args)
    output = run_osascript(f"tell {target_expression(app_name)} to quit", timeout=12)
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    _sleep_ms(wait_after_ms)
    text = _action_text("quit_app", f"Quit requested: {app_name}", f"Wait after ms: {wait_after_ms}", output=output)
    return _after_action(ok(text, f"quit requested for {app_name}"))


def _parse_url_field(parsed, attr, prefix, label):
    try:
        return getattr(parsed, attr)
    except ValueError as exc:
        raise RuntimeError(f"{prefix} {label} is invalid: {exc}")


def open_item_target(args):
    target = str(args.get("target") or "").strip()
    if not target:
        raise RuntimeError("target is required")
    if len(target) > 2048 or "\0" in target or "\n" in target or "\r" in target:
        raise RuntimeError("target is invalid")
    parsed = urllib.parse.urlparse(target)
    if parsed.scheme:
        scheme = parsed.scheme.lower()
        if scheme not in {"http", "https", "file", "x-apple.systempreferences"}:
            raise RuntimeError("target URL scheme must be http, https, file, or x-apple.systempreferences")
        if scheme == "file":
            if parsed.username or parsed.password:
                raise RuntimeError("file URL credentials are not allowed")
            if _parse_url_field(parsed, "port", "file URL", "port") is not None:
                raise RuntimeError("file URL port is not allowed")
            host = (_parse_url_field(parsed, "hostname", "file URL", "host") or "").lower()
            if host and host != "localhost":
                raise RuntimeError("file URL host must be localhost")
            if parsed.params or parsed.query or parsed.fragment:
                raise RuntimeError("file URL cannot include params, query, or fragment")
            path = Path(urllib.parse.unquote(parsed.path or "")).expanduser()
            if not str(path) or any(ord(ch) < 32 or ord(ch) == 127 for ch in str(path)):
                raise RuntimeError("file URL path is invalid")
            if not path.is_absolute():
                raise RuntimeError("file URL path must be absolute")
            return {"input": target, "value": str(path), "kind": "path", "scheme": "file", "exists": path.exists()}
        if any(ch.isspace() for ch in target):
            raise RuntimeError("target URL cannot contain whitespace")
        if not _parse_url_field(parsed, "hostname", "target URL", "host"):
            raise RuntimeError("target URL host is required")
        if parsed.username or parsed.password:
            raise RuntimeError("target URL credentials are not allowed")
        _parse_url_field(parsed, "port", "target URL", "port")
        return {"input": target, "value": target, "kind": "url", "scheme": scheme}
    if target.startswith("-"):
        raise RuntimeError("target cannot start with '-'")
    path = Path(target).expanduser()
    if not path.is_absolute():
        path = Path.cwd() / path
    return {"input": target, "value": str(path), "kind": "path", "scheme": "", "exists": path.exists()}


def open_app_args(app_name):
    app_name = str(app_name or "").strip()
    if not app_name:
        return []
    if len(app_name) > 120 or "\n" in app_name or "\r" in app_name:
        raise RuntimeError("app is invalid")
    if app_name.startswith("id:"):
        bundle_id = app_name[3:].strip()
        if not bundle_id:
            raise RuntimeError("app bundle id is required")
        return ["-b", bundle_id]
    if app_name.startswith("app:"):
        app_name = app_name[4:].strip()
    if not app_name:
        raise RuntimeError("app is required")
    return ["-a", app_name]


def open_item(args, state_dir):
    ensure_macos("open item")
    target = open_item_target(args)
    app_name = str(args.get("app") or "").strip()
    reveal = bool_arg(args, "reveal", False)
    if reveal and target.get("kind") != "path":
        raise RuntimeError("reveal requires a file or directory path")
    if reveal and app_name:
        raise RuntimeError("reveal cannot be combined with app")
    target_value = str(target["value"])
    if target_value.startswith("-"):
        raise RuntimeError("target cannot start with '-'")
    command = ["open", *(["-R"] if reveal else open_app_args(app_name)), "--", target_value]
    completed = subprocess.run(command, capture_output=True, text=True, timeout=20, check=False)
    if completed.returncode != 0:
        raise RuntimeError((completed.stderr or completed.stdout or "open failed").strip())
    wait_after_ms = int_arg(args, "wait_after_ms", 500, 0, 5000)
    _sleep_ms(wait_after_ms)
    details = {
        "target": target["input"],
        "resolved_target": target["value"],
        "kind": target["kind"],
        "scheme": target.get("scheme") or "",
        "app": app_name,
        "reveal": reveal,
        "wait_after_ms": wait_after_ms,
    }
    if "exists" in target:
        details["exists"] = bool(target.get("exists"))
    text = "Computer action: open_item\n" + json.dumps(details, ensure_ascii=False, indent=2)
    return _after_action(ok(text, f"opened {target['input']}"))


def zoom_region(args, state_dir):
    region = args.get("region") if isinstance(args.get("region"), dict) else args
    try:
        x = int(round(float(region["x"])))
        y = int(round(float(region["y"])))
        w = int(round(float(region["width"])))
        h = int(round(float(region["height"])))
    except (KeyError, TypeError, ValueError):
        return err("zoom requires numeric region {x, y, width, height}")
    if w <= 0 or h <= 0 or w > 10000 or h > 10000:
        return err(f"invalid zoom region size: {w}x{h}")
    ensure_macos("zoom")
    _require_screen_recording()
    out_dir = Path(state_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    out_path = out_dir / f"computer-zoom-{int(time.time() * 1000)}.png"
    cmd = ["screencapture", "-x", "-R", f"{x},{y},{w},{h}", str(out_path)]
    completed = subprocess.run(cmd, capture_output=True, text=True, timeout=15)
    if completed.returncode != 0 or not out_path.is_file():
        detail = (completed.stderr or completed.stdout or "screencapture zoom failed").strip()
        return err(f"zoom capture failed: {detail}")
    return {
        "ok": True,
        "text": f"Captured zoom region ({x},{y},{w}x{h})\nScreenshot: {out_path}",
        "display": f"Zoom ({x},{y} {w}x{h})",
        "screenshot_path": str(out_path),
        "region": {"x": x, "y": y, "width": w, "height": h},
        "logical_width": float(w),
        "logical_height": float(h),
        "origin_x": float(x),
        "origin_y": float(y),
    }


_ACTION_ALIASES = {
    "screenshot": screenshot_result,
    "zoom": zoom_region,
    "wait": wait_for_desktop,
}
_ACTION_HANDLERS = {
    f"computer_{name}": _ACTION_ALIASES.get(name) or globals()[name]
    for name in COMPUTER_ACTIONS
    if name != "status"
}


def handle(payload):
    action = str(payload.get("action") or "")
    args = payload.get("args") or {}
    state_dir = str(payload.get("state_dir") or tempfile.gettempdir())
    if action == "computer_status":
        return computer_status()
    handler = _ACTION_HANDLERS.get(action)
    if handler is not None:
        return handler(args, state_dir)
    raise RuntimeError(f"unknown computer action: {action}")


def dispatch_with_post_observe(payload):
    args = payload.get("args") or {}
    action = payload.get("action")
    # Validate switches before dispatch. A failed observation must never replay an action.
    enabled = bool_arg(args, "include_screenshot", bool_arg(args, "screenshot", None))
    settle = int_arg(args, "settle_ms", 250 if enabled else 0, 0, 3000)
    result = handle(payload)
    automatic = result.pop("_observe_after", False)
    if result.get("screenshot_path"):
        if "logical_width" not in result:
            details = screen_details()
            if details:
                _apply_screen_rect_metadata(result, details, always_scale=False)
        return result
    if not result.get("ok") or action in ("computer_status", "computer_observe", "computer_screenshot", "computer_zoom"):
        return result
    if not (automatic if enabled is None else enabled):
        return result
    try:
        time.sleep(settle / 1000.0)
        capture = stable_screenshot_args(args) if action == "computer_wait" else {
            k: args[k] for k in ("display_id", "display_index") if k in args
        }
        shot = screenshot_result(capture, payload.get("state_dir") or tempfile.gettempdir())
        result["screenshot_path"] = shot["screenshot_path"]
        result["text"] += f"\nScreenshot: {shot['screenshot_path']}"
        result["post_action_screenshot"] = True
        for key in ("logical_width", "logical_height", "origin_x", "origin_y", "backing_scale"):
            if key in shot:
                result[key] = shot[key]
    except Exception as exc:
        result["post_action_screenshot"] = False
        result["screenshot_warning"] = str(exc)
        if isinstance(exc, ComputerPermissionError):
            result["observation_permission"] = exc.kind
    return result


def _process_request_text(raw_text):
    req_id = None
    try:
        payload = json.loads(raw_text)
        if isinstance(payload, dict):
            req_id = payload.get("req_id")
        result = dispatch_with_post_observe(payload)
    except ComputerPermissionError as exc:
        result = err(exc.kind)
        result["permission_required"] = exc.kind
    except Exception as exc:
        result = err(f"Computer tool failed: {exc}")
    if req_id is not None and isinstance(result, dict):
        result["req_id"] = req_id
    print(json.dumps(result, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    if "--serve" in sys.argv[1:]:
        for raw_line in sys.stdin:
            line = raw_line.strip()
            if line:
                _process_request_text(line)
    else:
        _process_request_text(sys.stdin.read() or "{}")
