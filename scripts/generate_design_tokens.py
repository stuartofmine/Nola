#!/usr/bin/env python3
"""Generate unified cross-platform button, identity color and reply motion tokens from shared/design-tokens/tokens.json.

Single source of truth for macOS, iOS, Android, and Web/Windows button surfaces,
borders, foregrounds, hover/pressed/disabled states, choice pills and chat reply transitions.

Usage:
    python3 scripts/generate_design_tokens.py          # regenerate platform bindings
    python3 scripts/generate_design_tokens.py --check  # verify zero drift + WCAG contrast + hygiene
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOKENS_PATH = ROOT / "shared/design-tokens/tokens.json"

APPLE_OUT = ROOT / "shared/apple/Presentation/AppleGeneratedButtonTokens.swift"
ANDROID_OUT = ROOT / "apps/android/app/src/main/java/com/nola/ui/components/NolaGeneratedButtonTokens.kt"
WEB_OUT = ROOT / "apps/web/frontend/src/generated-button-tokens.css"
APPLE_IDENTITY_OUT = ROOT / "shared/apple/Presentation/AppleIdentityColor.swift"
ANDROID_IDENTITY_OUT = ROOT / "apps/android/app/src/main/java/com/nola/ui/components/NolaIdentityColor.kt"
WEB_IDENTITY_OUT = ROOT / "apps/web/frontend/src/lib/identityColors.ts"
CORE_IDENTITY = ROOT / "crates/nola-types/src/identity_color.rs"

HEX_RE = re.compile(r"^#([0-9A-Fa-f]{6})$")
RGBA_RE = re.compile(
    r"^rgba\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*([0-9]*\.?[0-9]+)\s*\)$"
)


def parse_color(spec: str) -> tuple[int, int, int, float]:
    spec = spec.strip()
    m = HEX_RE.match(spec)
    if m:
        h = m.group(1)
        return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16), 1.0
    m = RGBA_RE.match(spec)
    if m:
        return int(m.group(1)), int(m.group(2)), int(m.group(3)), float(m.group(4))
    raise ValueError(f"Unsupported color format in tokens.json: {spec!r}")


def composite_over(fg: tuple[int, int, int, float], bg: tuple[int, int, int]) -> tuple[float, float, float]:
    r, g, b, a = fg
    br, bgc, bb = bg
    return (
        r * a + br * (1.0 - a),
        g * a + bgc * (1.0 - a),
        b * a + bb * (1.0 - a),
    )


def rel_luminance(rgb: tuple[float, float, float]) -> float:
    def ch(c: float) -> float:
        s = c / 255.0
        return s / 12.92 if s <= 0.03928 else ((s + 0.055) / 1.055) ** 2.4

    r, g, b = rgb
    return 0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)


def contrast_ratio(fg_rgb: tuple[float, float, float], bg_rgb: tuple[float, float, float]) -> float:
    l1 = rel_luminance(fg_rgb)
    l2 = rel_luminance(bg_rgb)
    hi, lo = max(l1, l2), min(l1, l2)
    return (hi + 0.05) / (lo + 0.05)


def swift_color(spec: str) -> str:
    r, g, b, a = parse_color(spec)
    rf, gf, bf = r / 255.0, g / 255.0, b / 255.0
    if a == 0.0:
        return "Color.clear"
    if a == 1.0:
        return f"Color(red: {rf:.4f}, green: {gf:.4f}, blue: {bf:.4f})"
    return f"Color(red: {rf:.4f}, green: {gf:.4f}, blue: {bf:.4f}, opacity: {a:.4f})"


def kotlin_color(spec: str) -> str:
    r, g, b, a = parse_color(spec)
    if a == 0.0:
        return "Color.Transparent"
    ai = max(0, min(255, round(a * 255)))
    return f"Color(0x{ai:02X}{r:02X}{g:02X}{b:02X})"


def verify_button_contrast(tokens: dict) -> list[str]:
    errors: list[str] = []
    buttons = tokens["controls"]["button"]
    for mode in ("light", "dark"):
        surface = parse_color(tokens["color"][mode]["surface"])[:3]
        palette = buttons[mode]
        for variant in ("primary", "secondary", "destructive", "destructiveProminent"):
            v = palette[variant]
            bg = composite_over(parse_color(v["fill"]), surface)
            fg = composite_over(parse_color(v["foreground"]), tuple(round(c) for c in bg))
            ratio = contrast_ratio(fg, bg)
            if ratio < 4.5:
                errors.append(
                    f"WCAG AA contrast failure: button.{mode}.{variant} "
                    f"foreground {v['foreground']} on fill {v['fill']} = {ratio:.2f}:1 (< 4.5:1)"
                )
        choice = palette["choice"]
        for label, fk, bk in (
            ("unselected", "foreground", "fill"),
            ("selected", "selectedForeground", "selectedFill"),
        ):
            bg = composite_over(parse_color(choice[bk]), surface)
            fg = composite_over(parse_color(choice[fk]), tuple(round(c) for c in bg))
            ratio = contrast_ratio(fg, bg)
            if ratio < 4.5:
                errors.append(
                    f"WCAG AA contrast failure: button.{mode}.choice.{label} = {ratio:.2f}:1 (< 4.5:1)"
                )
    return errors


def check_button_hygiene() -> list[str]:
    errors: list[str] = []
    macos_dir = ROOT / "apps/macos"
    for swift_file in sorted(macos_dir.rglob("*.swift")):
        text = swift_file.read_text(encoding="utf-8")
        for idx, line in enumerate(text.splitlines(), start=1):
            if ".buttonStyle(.borderedProminent)" in line:
                rel = swift_file.relative_to(ROOT)
                errors.append(
                    f"{rel}:{idx}: forbidden .buttonStyle(.borderedProminent) on macOS "
                    "(renders white-on-white in Dark Mode); use .buttonStyle(.nolaProminent) "
                    "or .buttonStyle(.nolaDestructiveProminent)"
                )
    web_dir = ROOT / "apps/web/frontend/src"
    for web_file in sorted(web_dir.rglob("*")):
        if web_file.suffix not in (".css", ".svelte", ".ts"):
            continue
        text = web_file.read_text(encoding="utf-8")
        for idx, line in enumerate(text.splitlines(), start=1):
            if "[data-theme=" in line:
                rel = web_file.relative_to(ROOT)
                errors.append(
                    f"{rel}:{idx}: forbidden [data-theme=...] selector; "
                    "use :root[data-appearance='dark']"
                )
    return errors


def reply_motion(motion: dict, target: str) -> str:
    lines = []
    for name, value in motion.items():
        duration = name.endswith("Ms")
        if duration and not (type(value) is int and value > 0):
            raise ValueError(f"Expected positive milliseconds for {name}")
        if not duration and not (0 < value <= 1):
            raise ValueError(f"Expected a fraction for {name}")
        if target == "apple":
            key = name.removesuffix("Ms")
            lines.append(f"    static let {key} = {value / 1000 if duration else value}")
        elif target == "android":
            lines.append(f"    const val {name} = {value}{'' if duration else 'f'}")
        else:
            key = re.sub(r"[A-Z]", lambda m: "-" + m[0].lower(), name.removesuffix("Ms"))
            lines.append(f"    --reply-{key}: {value}{'ms' if duration else ''};")
    return "\n".join(lines)


def render_apple(buttons: dict, motion: dict) -> str:
    def render_variant(v: dict, indent: str) -> str:
        return (
            f"{indent}AppleButtonVariantTokens(\n"
            f"{indent}    fill: {swift_color(v['fill'])},\n"
            f"{indent}    hoverFill: {swift_color(v['hoverFill'])},\n"
            f"{indent}    pressedFill: {swift_color(v['pressedFill'])},\n"
            f"{indent}    disabledFill: {swift_color(v['disabledFill'])},\n"
            f"{indent}    border: {swift_color(v['border'])},\n"
            f"{indent}    hoverBorder: {swift_color(v['hoverBorder'])},\n"
            f"{indent}    disabledBorder: {swift_color(v['disabledBorder'])},\n"
            f"{indent}    foreground: {swift_color(v['foreground'])},\n"
            f"{indent}    disabledForeground: {swift_color(v['disabledForeground'])}\n"
            f"{indent})"
        )

    def render_ghost(g: dict, indent: str) -> str:
        return (
            f"{indent}AppleGhostButtonTokens(\n"
            f"{indent}    fill: {swift_color(g['fill'])},\n"
            f"{indent}    hoverFill: {swift_color(g['hoverFill'])},\n"
            f"{indent}    pressedFill: {swift_color(g['pressedFill'])},\n"
            f"{indent}    foreground: {swift_color(g['foreground'])},\n"
            f"{indent}    disabledForeground: {swift_color(g['disabledForeground'])}\n"
            f"{indent})"
        )

    def render_choice(c: dict, indent: str) -> str:
        return (
            f"{indent}AppleChoiceButtonTokens(\n"
            f"{indent}    fill: {swift_color(c['fill'])},\n"
            f"{indent}    selectedFill: {swift_color(c['selectedFill'])},\n"
            f"{indent}    border: {swift_color(c['border'])},\n"
            f"{indent}    selectedBorder: {swift_color(c['selectedBorder'])},\n"
            f"{indent}    foreground: {swift_color(c['foreground'])},\n"
            f"{indent}    selectedForeground: {swift_color(c['selectedForeground'])}\n"
            f"{indent})"
        )

    def render_palette(mode: str) -> str:
        p = buttons[mode]
        return (
            f"    public static let {mode} = AppleButtonPalette(\n"
            f"        primary:\n{render_variant(p['primary'], '            ')},\n"
            f"        secondary:\n{render_variant(p['secondary'], '            ')},\n"
            f"        destructive:\n{render_variant(p['destructive'], '            ')},\n"
            f"        destructiveProminent:\n{render_variant(p['destructiveProminent'], '            ')},\n"
            f"        ghost:\n{render_ghost(p['ghost'], '            ')},\n"
            f"        choice:\n{render_choice(p['choice'], '            ')}\n"
            f"    )"
        )

    return f"""// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

import SwiftUI

nonisolated enum NolaReplyMotion {{
{reply_motion(motion, "apple")}
}}

public struct AppleButtonVariantTokens: Sendable {{
    public let fill: Color
    public let hoverFill: Color
    public let pressedFill: Color
    public let disabledFill: Color
    public let border: Color
    public let hoverBorder: Color
    public let disabledBorder: Color
    public let foreground: Color
    public let disabledForeground: Color
}}

public struct AppleGhostButtonTokens: Sendable {{
    public let fill: Color
    public let hoverFill: Color
    public let pressedFill: Color
    public let foreground: Color
    public let disabledForeground: Color
}}

public struct AppleChoiceButtonTokens: Sendable {{
    public let fill: Color
    public let selectedFill: Color
    public let border: Color
    public let selectedBorder: Color
    public let foreground: Color
    public let selectedForeground: Color
}}

public struct AppleButtonPalette: Sendable {{
    public let primary: AppleButtonVariantTokens
    public let secondary: AppleButtonVariantTokens
    public let destructive: AppleButtonVariantTokens
    public let destructiveProminent: AppleButtonVariantTokens
    public let ghost: AppleGhostButtonTokens
    public let choice: AppleChoiceButtonTokens
}}

public enum AppleButtonTokens {{
{render_palette('light')}

{render_palette('dark')}

    public static func palette(for colorScheme: ColorScheme) -> AppleButtonPalette {{
        colorScheme == .dark ? dark : light
    }}
}}
"""


def render_android(buttons: dict, motion: dict) -> str:
    def render_variant(v: dict, indent: str) -> str:
        return (
            f"{indent}NolaButtonVariantTokens(\n"
            f"{indent}    fill = {kotlin_color(v['fill'])},\n"
            f"{indent}    hoverFill = {kotlin_color(v['hoverFill'])},\n"
            f"{indent}    pressedFill = {kotlin_color(v['pressedFill'])},\n"
            f"{indent}    disabledFill = {kotlin_color(v['disabledFill'])},\n"
            f"{indent}    border = {kotlin_color(v['border'])},\n"
            f"{indent}    hoverBorder = {kotlin_color(v['hoverBorder'])},\n"
            f"{indent}    disabledBorder = {kotlin_color(v['disabledBorder'])},\n"
            f"{indent}    foreground = {kotlin_color(v['foreground'])},\n"
            f"{indent}    disabledForeground = {kotlin_color(v['disabledForeground'])},\n"
            f"{indent})"
        )

    def render_ghost(g: dict, indent: str) -> str:
        return (
            f"{indent}NolaGhostButtonTokens(\n"
            f"{indent}    fill = {kotlin_color(g['fill'])},\n"
            f"{indent}    hoverFill = {kotlin_color(g['hoverFill'])},\n"
            f"{indent}    pressedFill = {kotlin_color(g['pressedFill'])},\n"
            f"{indent}    foreground = {kotlin_color(g['foreground'])},\n"
            f"{indent}    disabledForeground = {kotlin_color(g['disabledForeground'])},\n"
            f"{indent})"
        )

    def render_choice(c: dict, indent: str) -> str:
        return (
            f"{indent}NolaChoiceButtonTokens(\n"
            f"{indent}    fill = {kotlin_color(c['fill'])},\n"
            f"{indent}    selectedFill = {kotlin_color(c['selectedFill'])},\n"
            f"{indent}    border = {kotlin_color(c['border'])},\n"
            f"{indent}    selectedBorder = {kotlin_color(c['selectedBorder'])},\n"
            f"{indent}    foreground = {kotlin_color(c['foreground'])},\n"
            f"{indent}    selectedForeground = {kotlin_color(c['selectedForeground'])},\n"
            f"{indent})"
        )

    def render_palette(mode: str) -> str:
        p = buttons[mode]
        return (
            f"    val {mode}: NolaButtonPalette = NolaButtonPalette(\n"
            f"        primary =\n{render_variant(p['primary'], '            ')},\n"
            f"        secondary =\n{render_variant(p['secondary'], '            ')},\n"
            f"        destructive =\n{render_variant(p['destructive'], '            ')},\n"
            f"        destructiveProminent =\n{render_variant(p['destructiveProminent'], '            ')},\n"
            f"        ghost =\n{render_ghost(p['ghost'], '            ')},\n"
            f"        choice =\n{render_choice(p['choice'], '            ')},\n"
            f"    )"
        )

    return f"""// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

package com.nola.ui.components

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color

internal object NolaReplyMotion {{
{reply_motion(motion, "android")}
}}

@Immutable
data class NolaButtonVariantTokens(
    val fill: Color,
    val hoverFill: Color,
    val pressedFill: Color,
    val disabledFill: Color,
    val border: Color,
    val hoverBorder: Color,
    val disabledBorder: Color,
    val foreground: Color,
    val disabledForeground: Color,
)

@Immutable
data class NolaGhostButtonTokens(
    val fill: Color,
    val hoverFill: Color,
    val pressedFill: Color,
    val foreground: Color,
    val disabledForeground: Color,
)

@Immutable
data class NolaChoiceButtonTokens(
    val fill: Color,
    val selectedFill: Color,
    val border: Color,
    val selectedBorder: Color,
    val foreground: Color,
    val selectedForeground: Color,
)

@Immutable
data class NolaButtonPalette(
    val primary: NolaButtonVariantTokens,
    val secondary: NolaButtonVariantTokens,
    val destructive: NolaButtonVariantTokens,
    val destructiveProminent: NolaButtonVariantTokens,
    val ghost: NolaGhostButtonTokens,
    val choice: NolaChoiceButtonTokens,
)

object NolaButtonTokens {{
{render_palette('light')}

{render_palette('dark')}

    fun palette(isDark: Boolean): NolaButtonPalette = if (isDark) dark else light
}}
"""


def verify_identity_colors(colors: dict) -> list[str]:
    """Core names the colours. The values must stay readable with a white initial."""
    declared = re.search(r"IDENTITY_COLORS: \[&str; \d+\] = \[([^\]]+)\]", CORE_IDENTITY.read_text(encoding="utf-8"))
    names = re.findall(r'"(\w+)"', declared.group(1)) if declared else []
    errors = [] if names == list(colors) else [f"identityColor must list {names}, in the order of {CORE_IDENTITY.name}"]
    white, black = (255.0, 255.0, 255.0), (0.0, 0.0, 0.0)
    for name, color in colors.items():
        solid, dark = (parse_color(color["accent"][mode])[:3] for mode in ("light", "dark"))
        if contrast_ratio(white, solid) < 4.5:
            errors.append(f"identityColor.{name}: a white initial needs 4.5:1 on {color['accent']['light']}")
        if contrast_ratio(dark, black) < 4.5:
            errors.append(f"identityColor.{name}: {color['accent']['dark']} needs 4.5:1 on black")
    return errors


def render_identity_apple(colors: dict) -> str:
    def table(kind: str, mode: str) -> str:
        return "\n".join(f"        case .{name}: 0x{color[kind][mode].lstrip('#')}" for name, color in colors.items())

    return f"""// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

import SwiftUI

/// The colour of a Bot or an expert. Core names it; this file only holds its values.
nonisolated enum AppleIdentityColor: String, CaseIterable, Identifiable, Sendable {{
    case {", ".join(colors)}
    var id: String {{ rawValue }}
    var localizationKey: String {{ "expert.color.\\(rawValue)" }}

    /// Older hosts send no colour or a name that this app does not know.
    init(core name: String?) {{ self = name.flatMap(Self.init(rawValue:)) ?? .blue }}

    /// For text, symbols and tints on a page.
    func accent(_ scheme: ColorScheme) -> Color {{ Self.color(scheme == .dark ? darkAccentHex : solidHex) }}
    /// Below a white initial. It is the same in light and dark.
    var solid: Color {{ Self.color(solidHex) }}
    /// Behind a whole reply.
    func fill(_ scheme: ColorScheme) -> Color {{ Self.color(scheme == .dark ? darkBubbleHex : lightBubbleHex) }}

    private static func color(_ hex: UInt32) -> Color {{
        Color(red: Double((hex >> 16) & 255) / 255, green: Double((hex >> 8) & 255) / 255, blue: Double(hex & 255) / 255)
    }}
    private var solidHex: UInt32 {{
        switch self {{
{table("accent", "light")}
        }}
    }}
    private var darkAccentHex: UInt32 {{
        switch self {{
{table("accent", "dark")}
        }}
    }}
    private var lightBubbleHex: UInt32 {{
        switch self {{
{table("bubble", "light")}
        }}
    }}
    private var darkBubbleHex: UInt32 {{
        switch self {{
{table("bubble", "dark")}
        }}
    }}
}}
"""


def render_identity_android(colors: dict) -> str:
    def hex_long(spec: str) -> str:
        return f"0xFF{spec.lstrip('#')}"

    rows = ",\n".join(
        f'    {name.capitalize()}("{name}", R.string.expert_color_{name}, '
        + ", ".join(hex_long(color[kind][mode]) for kind in ("accent", "bubble") for mode in ("light", "dark")) + ")"
        for name, color in colors.items()
    )
    return f"""// SPDX-License-Identifier: AGPL-3.0-only
// GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
// Regenerate via: python3 scripts/generate_design_tokens.py

package com.nola.ui.components

import androidx.annotation.StringRes
import androidx.compose.ui.graphics.Color
import com.nola.R

/** The colour of a Bot or an expert. Core names it; this file only holds its values. */
internal enum class NolaIdentityColor(
    val key: String, @StringRes val label: Int,
    private val solidArgb: Long, private val darkAccentArgb: Long, private val lightBubbleArgb: Long, private val darkBubbleArgb: Long,
) {{
{rows};

    /** For text, icons and tints on a page. */
    fun accent(dark: Boolean): Color = Color(if (dark) darkAccentArgb else solidArgb)
    /** Below a white initial. It is the same in light and dark. */
    val solid: Color get() = Color(solidArgb)
    /** Behind a whole reply. */
    fun bubble(dark: Boolean): Color = Color(if (dark) darkBubbleArgb else lightBubbleArgb)

    companion object {{
        /** Older hosts send no colour or a name that this app does not know. */
        fun fromCore(name: String?): NolaIdentityColor = entries.firstOrNull {{ it.key == name }} ?: Blue
    }}
}}
"""


def render_identity_web(colors: dict) -> str:
    names = ", ".join(f"'{name}'" for name in colors)
    return f"""// Generated by scripts/generate_design_tokens.py from shared/design-tokens/tokens.json
/** Every colour of a Bot or an expert. Core names the colour of each one. */
export const identityColors = [{names}] as const;
export type IdentityColor = typeof identityColors[number];

/** Older hosts send no colour or a name that this app does not know. */
const known = (name?: string | null): IdentityColor => identityColors.find(color => color === name) ?? 'blue';
/** For text, icons and tints on a page. */
export const identityAccent = (name?: string | null) => `var(--identity-${{known(name)}})`;
/** Below a white initial. It is the same in light and dark. */
export const identitySolid = (name?: string | null) => `var(--identity-${{known(name)}}-solid)`;
/** Behind a whole reply. */
export const identityBubble = (name?: string | null) => `var(--identity-${{known(name)}}-bubble)`;
"""


def identity_vars(colors: dict, mode: str, indent: str) -> str:
    lines = [f"{indent}--identity-{name}-solid: {color['accent']['light']};" for name, color in colors.items()] if mode == "light" else []
    for name, color in colors.items():
        lines.append(f"{indent}--identity-{name}: {color['accent'][mode]};")
        lines.append(f"{indent}--identity-{name}-bubble: {color['bubble'][mode]};")
    return "\n".join(lines)


def render_web(buttons: dict, motion: dict, identity: dict) -> str:
    def emit_vars(p: dict, indent: str) -> str:
        lines: list[str] = []
        mapping = [
            ("primary", "primary"),
            ("secondary", "secondary"),
            ("destructive", "destructive"),
            ("destructiveProminent", "destructive-prominent"),
        ]
        for key, css_name in mapping:
            v = p[key]
            lines.extend(
                [
                    f"{indent}--btn-{css_name}-fill: {v['fill']};",
                    f"{indent}--btn-{css_name}-hover-fill: {v['hoverFill']};",
                    f"{indent}--btn-{css_name}-pressed-fill: {v['pressedFill']};",
                    f"{indent}--btn-{css_name}-disabled-fill: {v['disabledFill']};",
                    f"{indent}--btn-{css_name}-border: {v['border']};",
                    f"{indent}--btn-{css_name}-hover-border: {v['hoverBorder']};",
                    f"{indent}--btn-{css_name}-disabled-border: {v['disabledBorder']};",
                    f"{indent}--btn-{css_name}-fg: {v['foreground']};",
                    f"{indent}--btn-{css_name}-disabled-fg: {v['disabledForeground']};",
                ]
            )
        g = p["ghost"]
        lines.extend(
            [
                f"{indent}--btn-ghost-fill: {g['fill']};",
                f"{indent}--btn-ghost-hover-fill: {g['hoverFill']};",
                f"{indent}--btn-ghost-pressed-fill: {g['pressedFill']};",
                f"{indent}--btn-ghost-fg: {g['foreground']};",
                f"{indent}--btn-ghost-disabled-fg: {g['disabledForeground']};",
            ]
        )
        c = p["choice"]
        lines.extend(
            [
                f"{indent}--btn-choice-fill: {c['fill']};",
                f"{indent}--btn-choice-selected-fill: {c['selectedFill']};",
                f"{indent}--btn-choice-border: {c['border']};",
                f"{indent}--btn-choice-selected-border: {c['selectedBorder']};",
                f"{indent}--btn-choice-fg: {c['foreground']};",
                f"{indent}--btn-choice-selected-fg: {c['selectedForeground']};",
            ]
        )
        return "\n".join(lines)

    light_vars = emit_vars(buttons["light"], "    ") + "\n" + identity_vars(identity, "light", "    ")
    dark_vars = emit_vars(buttons["dark"], "    ") + "\n" + identity_vars(identity, "dark", "    ")
    media_dark_vars = emit_vars(buttons["dark"], "        ") + "\n" + identity_vars(identity, "dark", "        ")
    return f"""/* GENERATED FROM shared/design-tokens/tokens.json — DO NOT EDIT BY HAND.
 * Regenerate via: python3 scripts/generate_design_tokens.py
 */

:root {{
{reply_motion(motion, "web")}
{light_vars}
}}

@media (prefers-color-scheme: dark) {{
    :root:not([data-appearance='light']) {{
{media_dark_vars}
    }}
}}

:root[data-appearance='dark'] {{
{dark_vars}
}}
"""


def main() -> int:
    check_mode = "--check" in sys.argv[1:]
    tokens = json.loads(TOKENS_PATH.read_text(encoding="utf-8"))
    buttons = tokens["controls"]["button"]

    contrast_errors = verify_button_contrast(tokens)
    hygiene_errors = check_button_hygiene()
    identity = tokens["identityColor"]
    all_errors = contrast_errors + hygiene_errors + verify_identity_colors(identity)
    if all_errors:
        for err in all_errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    motion = tokens["motion"]["reply"]
    outputs = {
        WEB_OUT.parent / "lib/replyMotion.ts": (
            "// Generated by scripts/generate_design_tokens.py from shared/design-tokens/tokens.json\n"
            f"export const replyMotion = {json.dumps(motion, indent=4)} as const;\n"
        ),
        APPLE_OUT: render_apple(buttons, motion),
        ANDROID_OUT: render_android(buttons, motion),
        WEB_OUT: render_web(buttons, motion, identity),
        APPLE_IDENTITY_OUT: render_identity_apple(identity),
        ANDROID_IDENTITY_OUT: render_identity_android(identity),
        WEB_IDENTITY_OUT: render_identity_web(identity),
    }

    if check_mode:
        drifted: list[Path] = []
        for path, expected in outputs.items():
            actual = path.read_text(encoding="utf-8") if path.exists() else None
            if actual != expected:
                drifted.append(path)
        if drifted:
            for p in drifted:
                print(
                    f"DRIFT: {p.relative_to(ROOT)} is out of sync with shared/design-tokens/tokens.json. "
                    "Run: python3 scripts/generate_design_tokens.py",
                    file=sys.stderr,
                )
            return 1
        print(
            "Button, identity color and reply motion tokens match on Apple, Android, and Web. "
            "All WCAG AA contrast and dark mode checks passed."
        )
        return 0

    for path, content in outputs.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")
    print(
        "Generated button, identity color and reply motion tokens for Apple, Android, and Web from shared/design-tokens/tokens.json "
        "(all WCAG AA contrast & Dark Mode hygiene checks passed)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
