#!/usr/bin/env python3
"""Audit localization-key, locale coverage, and obvious untranslated UI copy.

This is intentionally a contract check, not a translation-quality judge. It
prevents a localized UI helper from silently falling back to English because a
key never entered a catalog or because one supported locale was omitted.
"""

from __future__ import annotations

import argparse
import ast
import collections
import html
import json
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAC_LOCALES = (
    "ar",
    "de",
    "es",
    "fr",
    "hi",
    "id",
    "it",
    "ja",
    "ko",
    "pt-BR",
    "ru",
    "zh-Hans",
    "zh-Hant",
)
IOS_LOCALES = MAC_LOCALES
CLI_LOCALES = ("en", "zh-Hans", "zh-Hant", "de", "es", "fr", "ja", "ko", "ru", "pt-BR", "ar", "it", "hi", "id")
WEB_LOCALES = ("zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru", "pt-BR", "ar", "it", "hi", "id")
WINDOWS_LOCALES = ("en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru", "pt-BR", "ar", "it", "hi", "id")

SWIFT_KEY_PATTERNS = (
    re.compile(r'String\(localized:\s*"([^"\\]+)"(?!\s*\+)'),
    re.compile(r'NSLocalizedString\(\s*"([^"\\]+)"(?!\s*\+)'),
    # The Apple clients also wrap NSLocalizedString in tr(key, fallback).
    re.compile(r'\btr\(\s*"([a-z][a-z0-9_]*(?:\.[a-z0-9_]+)+)"\s*,'),
    re.compile(r'LocalizedStringKey\(\s*"([^"\\]+)"(?!\s*\+)'),
    re.compile(
        r'\b(?:Text|Label|Button|Toggle|Picker|Section|GroupBox|Menu|Link|TextField|SecureField|ContentUnavailableView|SettingsLink|LabeledContent|ShareLink|ProgressView)\(\s*"([^"\\]+)"(?!\s*\+)'
    ),
    re.compile(r'\.(?:navigationTitle|help|accessibilityLabel|accessibilityHint)\(\s*"([^"\\]+)"(?!\s*\+)'),
    re.compile(r'\b[A-Za-z][A-Za-z0-9]*Text\(\s*"([^"\\]+)"\s*,'),
    re.compile(r'\b[A-Za-z][A-Za-z0-9_]*Text\(\s*"([^"\\]+)"\s*,'),
)

NONLOCALIZED_SWIFT_LITERALS = {
    "-",
    "·",
    "•",
    "Nola",
    "0",
    "0.7",
    "4096",
    "512",
    "https://example.com/mcp",
    "0.00 ... 2.00",
    "0.10 ... 1.50",
    "16 ... 1024 tokens",
    "512 ... 32768 tokens",
    "4096 ... 32768 tokens",
    "nola web --host 0.0.0.0 --port 5001",
}

RAW_RUNTIME_LOCALIZATION_PATTERNS = (
    re.compile(r'return\s+\.failure\(\s*"'),
    re.compile(r'\bpanel\.(?:title|message|prompt)\s*=\s*"'),
    re.compile(
        r'\b(?:Text|Label|Button)\s*\([^,\n]*\?\s*"(?!Nola"|CODE"|\")(?=[A-Za-z])'
    ),
    re.compile(r'\.help\s*\([^\n]*(?:\?|\?\?)\s*"(?!\")(?=[A-Za-z])'),
)

SIMPLIFIED_CHINESE_MARKERS = (
    "错误",
    "复制",
    "路径",
    "没有",
    "暂无",
    "项目",
    "内容",
    "打开",
    "应用",
    "测试",
    "这里",
    "通过",
    "生产",
    "链路",
    "耗时",
    "服务",
    "修复",
    "请",
    "解压",
    "然后",
    "页面",
    "所选",
    "显示",
    "编辑",
    "参数",
    "主机",
    "三个",
    "什么",
    "简洁",
    "要点",
    "说明",
)


def audit_raw_runtime_localization(name: str, root: Path) -> list[str]:
    """Reject strings that bypass localization in runtime and AppKit sinks."""
    failures: list[str] = []
    for path in root.rglob("*.swift"):
        source = path.read_text(encoding="utf-8")
        for line_number, line in enumerate(source.splitlines(), start=1):
            if any(pattern.search(line) for pattern in RAW_RUNTIME_LOCALIZATION_PATTERNS):
                failures.append(
                    f"{name}: {path.relative_to(root)}:{line_number}: raw runtime string bypasses localization"
                )
    return failures


def swift_keys(root: Path) -> set[str]:
    keys: set[str] = set()
    for path in root.rglob("*.swift"):
        source = path.read_text(encoding="utf-8")
        for pattern in SWIFT_KEY_PATTERNS:
            keys.update(pattern.findall(source))
    return {
        key
        for key in keys
        if "\\(" not in key
        and "%@" not in key
        and key not in NONLOCALIZED_SWIFT_LITERALS
    }


def apple_catalog_tables(root: Path) -> dict[str, dict]:
    tables: dict[str, dict] = {}
    for path in root.glob("*.xcstrings"):
        payload = json.loads(path.read_text(encoding="utf-8"))
        tables[path.stem] = payload.get("strings", {})
    strings_entry = re.compile(
        r'^\s*"((?:\\.|[^"\\])*)"\s*=\s*"((?:\\.|[^"\\])*)"\s*;\s*$',
        re.MULTILINE,
    )
    for path in root.glob("*.lproj/*.strings"):
        entries = tables.setdefault(path.stem, {})
        locale = path.parent.name.removesuffix(".lproj")
        source = path.read_text(encoding="utf-8")
        for raw_key, raw_value in strings_entry.findall(source):
            # Decode escapes without reinterpreting non-ASCII UTF-8 as Latin-1.
            # All project .strings files use JSON-compatible quotes and escapes.
            key = json.loads(f'"{raw_key}"')
            value = json.loads(f'"{raw_value}"')
            entry = entries.setdefault(key, {})
            entry.setdefault("localizations", {})[locale] = {
                "stringUnit": {"state": "translated", "value": value}
            }
    return tables


def audit_apple_catalog_integrity(
    name: str,
    catalog_root: Path,
    locales: tuple[str, ...],
) -> list[str]:
    """Reject incomplete catalogs and ambiguous duplicate translations.

    Merging catalogs into one dictionary is useful for source-key coverage, but
    it used to hide missing values: a complete entry in Chat.xcstrings could
    overwrite an incomplete entry in Localizable.xcstrings. Xcode can compile
    both tables, so each table must be independently complete and duplicate
    keys must resolve to the same user-facing copy.
    """
    failures: list[str] = []
    occurrences: dict[str, list[tuple[Path, dict]]] = collections.defaultdict(list)
    for path in sorted(catalog_root.glob("*.xcstrings")):
        payload = json.loads(path.read_text(encoding="utf-8"))
        for key, entry in payload.get("strings", {}).items():
            if not key.strip():
                failures.append(f"{name}: {path.name}: empty localization key")
                continue
            if "\\(" in key:
                failures.append(f"{name}: {path.name}: Swift interpolation source used as a catalog key: {key}")
            occurrences[key].append((path, entry))
            for locale in locales:
                if translated_value(entry, locale) is None:
                    failures.append(f"{name}: {path.name}: {key}: missing {locale}")

    strings_entry = re.compile(
        r'^\s*"((?:\\.|[^"\\])*)"\s*=\s*"((?:\\.|[^"\\])*)"\s*;\s*$',
        re.MULTILINE,
    )
    for path in sorted(catalog_root.glob("*.lproj/*.strings")):
        values_by_key: dict[str, set[str]] = collections.defaultdict(set)
        for key, value in strings_entry.findall(path.read_text(encoding="utf-8")):
            values_by_key[key].add(value)
        for key, values in sorted(values_by_key.items()):
            if len(values) > 1:
                failures.append(
                    f"{name}: {path.relative_to(catalog_root)}: conflicting duplicate key: {key}"
                )

    for key, entries in sorted(occurrences.items()):
        if len(entries) < 2:
            continue
        for locale in locales:
            values = {
                value
                for _, entry in entries
                if (value := translated_value(entry, locale)) is not None
            }
            if len(values) > 1:
                tables = ", ".join(path.name for path, _ in entries)
                failures.append(
                    f"{name}: conflicting {locale} translation for {key}: {tables}"
                )
    return failures


def audit_apple_info_strings(name: str, root: Path, locales: tuple[str, ...]) -> list[str]:
    """The words of the system's permission dialogs: every language says why Nola asks."""
    keys = lambda locale: set(apple_strings_keys(root / f"{locale}.lproj/InfoPlist.strings"))
    english = keys("en")
    return [
        f"{name}: InfoPlist.strings: {key}: missing {locale}"
        for locale in locales
        for key in sorted(english - keys(locale))
    ]


def apple_strings_keys(path: Path) -> list[str]:
    source = path.read_text(encoding="utf-8") if path.exists() else ""
    return re.findall(r'^\s*"((?:\\.|[^"\\])*)"\s*=', source, re.MULTILINE)


def audit_apple_catalog_routing(
    name: str,
    source_root: Path,
    catalog_root: Path,
) -> list[str]:
    """Ensure explicit String Catalog calls resolve against the right table.

    A merged-key coverage check can pass even when a key exists only in
    Chat.xcstrings but the call omits `table: "Chat"`. At runtime that lookup
    uses Localizable and exposes the raw key. Validate each literal
    `String(localized:)` call against its actual table instead.
    """
    failures: list[str] = []
    tables: dict[str, set[str]] = {}
    for path in catalog_root.glob("*.xcstrings"):
        payload = json.loads(path.read_text(encoding="utf-8"))
        tables[path.stem] = set(payload.get("strings", {}))
    # .strings and .xcstrings compile to the same runtime table. Prefer the
    # source-language table; translations alone must not mask a missing key.
    for path in catalog_root.glob("en.lproj/*.strings"):
        tables.setdefault(path.stem, set()).update(apple_strings_keys(path))
    default_keys = tables.get("Localizable", set())
    call_pattern = re.compile(
        r'String\(localized:\s*"([^"\\]+)"(?P<arguments>[^)]*)\)',
        re.MULTILINE,
    )
    table_pattern = re.compile(r'table:\s*"([^"\\]+)"')
    for path in source_root.rglob("*.swift"):
        source = path.read_text(encoding="utf-8")
        for match in call_pattern.finditer(source):
            key = match.group(1)
            table_match = table_pattern.search(match.group("arguments"))
            table = table_match.group(1) if table_match else "Localizable"
            available = tables.get(table)
            line = source.count("\n", 0, match.start()) + 1
            if available is None:
                failures.append(
                    f"{name}: {path.relative_to(source_root)}:{line}: missing catalog table {table}"
                )
            elif key not in available:
                failures.append(
                    f"{name}: {path.relative_to(source_root)}:{line}: {key}: missing from {table}.xcstrings"
                )
            elif table == "Localizable" and key not in default_keys:
                failures.append(
                    f"{name}: {path.relative_to(source_root)}:{line}: {key}: default lookup cannot resolve"
                )
    return failures


def translated_value(entry: dict, locale: str) -> str | None:
    unit = entry.get("localizations", {}).get(locale, {}).get("stringUnit", {})
    if unit.get("state") != "translated":
        return None
    value = unit.get("value")
    return value if isinstance(value, str) and value.strip() else None


APPLE_FORMAT_PATTERN = re.compile(
    r"%(?:\d+\$)?[-+#0 ']*\d*(?:\.\d+)?(?:hh|h|ll|l|j|z|t|L)?[@a-zA-Z%]"
)
STRUCTURED_LOCALIZATION_KEY = re.compile(
    r"^[a-z][a-z0-9_]*(?:\.[a-z0-9_]+)+$"
)


def apple_placeholders(value: str) -> list[tuple[int, str]]:
    """Compare argument positions and types even when a language reorders them."""
    arguments = []
    next_position = 1
    for token in APPLE_FORMAT_PATTERN.findall(value):
        if token == "%%":
            continue
        conversion = re.search(r"(?:hh|h|ll|l|j|z|t|L)?[@a-zA-Z]$", token)
        if conversion is None:
            continue
        explicit = re.match(r"%(\d+)\$", token)
        if explicit:
            position = int(explicit.group(1))
        else:
            position = next_position
            next_position += 1
        arguments.append((position, conversion.group(0)))
    return sorted(arguments)


STABLE_UI_TERMS = {
    "64K",
    "A2UI",
    "Anthropic Messages",
    "Apple Silicon (Metal)",
    "App ID",
    "Chat Completions",
    "Chrome",
    "DSH",
    "Feishu (WebSocket)",
    "Flash Attention",
    "Git",
    "Hugging Face",
    "Lark",
    "Lark (WebSocket)",
    "Min P",
    "ModelFit · CC BY 4.0",
    "Playwright",
    "QuickJS",
    "SQLite",
    "Shell",
    "Telegram",
    "WeChat iLink",
    "WebSocket",
    "Webhook",
    "WhatsApp",
    "iLink QR",
    "JSON",
    "MLX",
    "MCP",
    "ModelScope",
    "Nola",
    "Nola CLI",
    "Nola for Mac",
    "OK",
    "PROMPT",
    "Responses",
    "RSS / Atom",
    "Top K",
    "Top P",
    "URL",
    "Wiki",
    "WeCom",
    "Web",
    "Health Connect",
    "HIIT",
    "gpt-4o",
    "API",
    "HTML",
    "HTTP",
    "ID",
    "RSS",
    "UUID",
    "bpm",
    "esc",
    "kcal",
    "km",
    "min",
    "ms",
    "nola",
}


def obviously_untranslated(source: str, localized: str, locale: str) -> bool:
    if source.casefold() != localized.casefold():
        return False
    if re.search(r"https?://|^[%0-9$@./:_ -]+$", source):
        return False
    # Literal example paths, mailbox addresses, and host:port endpoints.
    if re.fullmatch(r"~?/(?:[\w.-]+/)+[\w.-]+|(?:[\w.-]+@)?[\w.-]+\.\w+:\d+|[\w.-]+@[\w.-]+\.\w+", source):
        return False
    without_formats = APPLE_FORMAT_PATTERN.sub("", source)
    if not re.search(r"[A-Za-z]", without_formats):
        return False
    if without_formats.strip(" ·/()") in STABLE_UI_TERMS:
        return False
    if re.fullmatch(
        r"(?:API|HTTP|HTTPS|JSON|HTML|RSS|UUID|ID)(?:\s*/\s*(?:API|HTTP|HTTPS|JSON|HTML|RSS|UUID|ID))*",
        source,
    ):
        return False
    if re.fullmatch(r"(?:%[^ ]+\s+)?(?:tokens?|bpm|kcal|km|min)", source):
        return False
    if re.fullmatch(r"[a-z]{2}(?:-[A-Za-z]+)?(?:,\s*[a-z]{2}(?:-[A-Za-z]+)?)*…?", source):
        return False
    if re.fullmatch(r"[A-Za-z_]+/[A-Za-z_]+", source):
        return False
    if source in {"model-name"}:
        return False
    # Product names, technical controls, and measurement units intentionally
    # remain stable across locales.
    if source in STABLE_UI_TERMS or source == "Quick Look":
        return False
    # Short English fallbacks are especially visible in CJK secondary pages.
    # The previous five-word threshold let entire labels such as "Not
    # downloaded" and "OpenAI-compatible provider" ship untranslated.
    if locale in {"ar", "hi", "ja", "ko", "zh-Hans", "zh-Hant"}:
        return bool(re.search(r"[A-Za-z]{2,}", source))
    return len(re.findall(r"[A-Za-z]+", source)) >= 5


def audit_apple(
    name: str,
    source_root: Path,
    catalog_root: Path,
    locales: tuple[str, ...],
    quality: bool,
) -> list[str]:
    failures = audit_apple_catalog_integrity(name, catalog_root, locales)
    failures.extend(audit_apple_catalog_routing(name, source_root, catalog_root))
    failures.extend(audit_raw_runtime_localization(name, source_root))
    keys = swift_keys(source_root)
    tables = apple_catalog_tables(catalog_root)
    catalog_keys = {key for entries in tables.values() for key in entries}
    if name == "ios":
        for key in sorted(key for key in catalog_keys if key.startswith("mac.")):
            failures.append(f"{name}: Mac-only key leaked into iOS resources: {key}")
    for key in sorted(keys - catalog_keys):
        failures.append(f"{name}: missing catalog key: {key}")
    for table, entries in sorted(tables.items()):
        for key, entry in sorted(entries.items()):
            english_value = translated_value(entry, "en")
            if english_value is None:
                if STRUCTURED_LOCALIZATION_KEY.fullmatch(key):
                    failures.append(f"{name}: {table}: {key}: missing English source")
                    continue
                source_value = key
            else:
                source_value = english_value
            if source_value == key and STRUCTURED_LOCALIZATION_KEY.fullmatch(key):
                failures.append(f"{name}: {table}: {key}: internal key leaked into English UI")
            for locale in locales:
                value = translated_value(entry, locale)
                if value is None:
                    failures.append(f"{name}: {table}: {key}: missing {locale}")
                elif apple_placeholders(source_value) != apple_placeholders(value):
                    failures.append(f"{name}: {table}: {key}: placeholder mismatch in {locale}")
                elif locale == "zh-Hant" and any(
                    marker in value for marker in SIMPLIFIED_CHINESE_MARKERS
                ):
                    failures.append(f"{name}: {table}: {key}: simplified Chinese leaked into zh-Hant")
                elif quality and (
                    (key.startswith("autogen.") and value == key)
                    or obviously_untranslated(source_value, value, locale)
                ):
                    failures.append(f"{name}: {table}: {key}: untranslated {locale}")
    return failures


def android_strings(directory: Path) -> set[str]:
    return {
        node.attrib["name"]
        for path in directory.glob("*.xml")
        for node in ET.parse(path).getroot()
        if node.tag in {"string", "plurals", "string-array"} and "name" in node.attrib
    }


ANDROID_FORMAT_PATTERN = re.compile(r"%(?:\d+\$)?[A-Za-z%]")


def android_string_values(directory: Path) -> dict[str, str]:
    return {
        node.attrib["name"]: "".join(node.itertext())
        for path in directory.glob("*.xml")
        for node in ET.parse(path).getroot()
        if node.tag == "string" and "name" in node.attrib
    }


def android_placeholders(value: str) -> list[str]:
    placeholders: list[str] = []
    for token in ANDROID_FORMAT_PATTERN.findall(value):
        if token == "%%":
            continue
        placeholders.append(token[-1])
    return sorted(placeholders)


def audit_android(quality: bool = False) -> list[str]:
    resources = ROOT / "apps/android/app/src/main/res"
    # Texts are spread over several files; a language must have those of all of them.
    default_path = resources / "values"
    if not (default_path / "strings.xml").exists():
        return ["android: missing values/strings.xml"]
    default = android_strings(default_path)
    default_values = android_string_values(default_path)
    failures: list[str] = []
    locale_dirs = {
        "ar": "values-ar",
        "de": "values-de",
        "es": "values-es",
        "fr": "values-fr",
        "hi": "values-hi",
        "id": "values-in",
        "it": "values-it",
        "ja": "values-ja",
        "ko": "values-ko",
        "pt-BR": "values-b+pt+BR",
        "ru": "values-ru",
        "zh-Hans": "values-zh",
        "zh-Hant": "values-zh-rTW",
    }
    for locale, directory in locale_dirs.items():
        path = resources / directory
        if not (path / "strings.xml").exists():
            failures.append(f"android: missing locale resource: {locale} ({directory})")
            continue
        localized = android_strings(path)
        localized_values = android_string_values(path)
        for key in sorted(default - localized):
            failures.append(f"android: {key}: missing {locale}")
        for key in sorted(default & localized):
            if android_placeholders(default_values.get(key, "")) != android_placeholders(
                localized_values.get(key, "")
            ):
                failures.append(f"android: {key}: placeholder mismatch in {locale}")
            elif quality and obviously_untranslated(
                default_values.get(key, ""), localized_values.get(key, ""), locale
            ):
                failures.append(f"android: {key}: untranslated {locale}")
    return failures


def rust_match_strings(source: str, function_name: str) -> dict[str, str]:
    match = re.search(
        rf"fn {re.escape(function_name)}\(message: Message\).*?"
        r"\{\s*match message \{(.*?)\n\s*\}\n\}",
        source,
        re.DOTALL,
    )
    if match is None:
        return {}
    body = match.group(1)
    positions = [
        (item.start(), item.group(1))
        for item in re.finditer(r"Message::(\w+)\s*=>", body)
    ]
    values: dict[str, str] = {}
    for index, (start, key) in enumerate(positions):
        end = positions[index + 1][0] if index + 1 < len(positions) else len(body)
        literal = re.search(r'"(?:\\.|[^"\\])*"', body[start:end], re.DOTALL)
        if literal is None:
            continue
        try:
            values[key] = ast.literal_eval(literal.group(0))
        except (SyntaxError, ValueError):
            continue
    return values


def audit_cli(quality: bool) -> list[str]:
    tui_path = ROOT / "crates/nola-app/src/tui.rs"
    cli_path = ROOT / "crates/nola-app/src/cli.rs"
    if not tui_path.exists():
        return ["cli: missing crates/nola-app/src/tui.rs"]
    if not cli_path.exists():
        return ["cli: missing crates/nola-app/src/cli.rs"]
    i18n_candidates = (ROOT / "crates/nola-app/src/i18n.rs", tui_path)
    source_path = next((path for path in i18n_candidates if path.exists() and "pub enum Message" in path.read_text(encoding="utf-8")), None)
    if source_path is None:
        return []
    source = source_path.read_text(encoding="utf-8")
    enum_match = re.search(r"pub enum Message\s*\{(.*?)\n\}", source, re.DOTALL)
    if enum_match is None:
        return []
    variants = set(
        re.findall(r"^\s*([A-Z][A-Za-z0-9_]*)\s*,", enum_match.group(1), re.MULTILINE)
    )
    failures: list[str] = []
    english = rust_match_strings(source, "en")
    for missing in sorted(variants - english.keys()):
        failures.append(f"cli: en: missing Message::{missing}")
    for locale in CLI_LOCALES:
        if locale == "en":
            continue
        function_name = locale.lower().replace("-", "_")
        values = rust_match_strings(source, function_name)
        for missing in sorted(variants - values.keys()):
            failures.append(f"cli: {function_name}: missing Message::{missing}")
        if re.search(
            rf"fn {function_name}\(message: Message\).*?_\s*=>\s*en\(message\)",
            source,
            re.DOTALL,
        ):
            failures.append(f"cli: {function_name}: English fallback is not allowed")
        if quality:
            for key in sorted(variants & values.keys() & english.keys()):
                if obviously_untranslated(english[key], values[key], locale):
                    failures.append(f"cli: {function_name}: Message::{key}: untranslated")
                if locale == "zh-Hant":
                    for marker in SIMPLIFIED_CHINESE_MARKERS:
                        if marker in values[key]:
                            failures.append(
                                f"cli: {function_name}: Message::{key}: contains simplified Chinese marker {marker!r}"
                            )
                            break
    return failures


PLACEHOLDER_PATTERN = re.compile(
    r"https?://[^\s|)]*|%\([^)]+\)[A-Za-z]|%[A-Za-z]|\{[^{}]+\}"
)


def web_placeholders(value: str) -> list[str]:
    """Compare semantic placeholders rather than HTML serialization details."""
    decoded = html.unescape(value)
    return sorted(
        token.rstrip(".,;!?。；！？")
        for token in PLACEHOLDER_PATTERN.findall(decoded)
    )


def web_runtime_snapshot() -> dict:
    result = subprocess.run(
        ["node", "--experimental-strip-types", str(Path(__file__).with_name("web_localization_snapshot.mjs")), str(ROOT)],
        capture_output=True, text=True, check=True, timeout=60,
    )
    return json.loads(result.stdout)


def audit_runtime_catalog(catalog: dict, source_name: str, quality: bool, known: set[str]) -> list[str]:
    failures = []
    if not isinstance(catalog, dict) or not isinstance(catalog.get("en"), dict) or not catalog["en"]:
        failures.append(f"{source_name}: missing nonempty English source")
        return failures
    english = catalog["en"]
    if set(catalog) != set(WEB_LOCALES):
        failures.append(f"{source_name}: locale set differs from supportedLocales")
    for key in english:
        if key in known:
            failures.append(f"{source_name}: duplicate registered key: {key}")
        if not key.strip():
            failures.append(f"{source_name}: empty localization key")
    known.update(english)
    for locale in WEB_LOCALES:
        values = catalog.get(locale)
        if not isinstance(values, dict):
            failures.append(f"{source_name}: missing {locale}")
            continue
        for key in sorted(english.keys() - values.keys()):
            failures.append(f"{source_name}: {key}: missing {locale}")
        for key in sorted(values.keys() - english.keys()):
            failures.append(f"{source_name}: {key}: unexpected key in {locale}")
        for key in sorted(english.keys() & values.keys()):
            source, localized = english[key], values[key]
            if not isinstance(source, str) or not source.strip() or not isinstance(localized, str) or not localized.strip():
                failures.append(f"{source_name}: {key}: empty or invalid {locale}")
                continue
            if web_placeholders(source) != web_placeholders(localized):
                failures.append(f"{source_name}: {key}: placeholder mismatch in {locale}")
            if quality and locale != "en" and not key.endswith(".placeholder") and obviously_untranslated(source, localized, locale):
                failures.append(f"{source_name}: {key}: untranslated {locale}")
    return failures


def audit_bot_editor(quality: bool) -> list[str]:
    """Check native call sites in addition to the shipped Web registry."""
    source_name = "shared/localization/bot-editor.json"
    catalog = json.loads((ROOT / source_name).read_text(encoding="utf-8"))
    known: set[str] = set()
    failures = audit_runtime_catalog(catalog, source_name, quality, known)
    # The native clients use the short keys. Dynamic color names are the only
    # runtime suffixes, so check the full palette even without literal calls.
    keys = {"color." + name for name in "red orange yellow green teal blue purple pink".split()}
    call = re.compile(
        r'(?:\bbotCopy|\b(?:AppleBotText|BotEditorStrings|rememberBotEditorStrings)\([^()\n]*\))'
        r'\(\s*(?:[^"\n]*\?\s*)?"([\w.]+)"'
    )
    for folder, glob in (("apps/macos", "*.swift"), ("apps/ios", "*.swift"),
                         ("apps/android/app/src/main/java", "*.kt"), ("shared/apple", "*.swift")):
        for path in (ROOT / folder).rglob(glob):
            if any(part in {"build", ".build", "DerivedData"} for part in path.parts):
                continue
            content = path.read_text(encoding="utf-8")
            if not any(tag in content for tag in ("botCopy", "BotEditorStrings", "AppleBotText", "BotEditorViewModel")):
                continue
            keys.update(call.findall(content))
            if path.name == "BotEditorViewModel.kt":
                keys.update(re.findall(r'\berrorKey\s*=\s*"(\w+)"', content))
    for name in sorted(keys):
        if f"botEditor.{name}" not in known:
            failures.append(f"{source_name}: unregistered native key {name}")
    return failures


def audit_worker_pairing(quality: bool) -> list[str]:
    """Pairing instructions and permissions must match on the host and on the receiving device."""
    source = "shared/localization/worker-pairing.json"
    known: set[str] = set()
    failures = audit_runtime_catalog(json.loads((ROOT / source).read_text(encoding="utf-8")), source, quality, known)
    # Model and capability pickers build labels from the host's validated enum values.
    keys = {f"{name}{suffix}" for name in ("host", "worker", "delegated") for suffix in ("Note", "Model")}
    keys.update(("defaultCap", "headlessCap", "guiCap", "pairGuideWindows", "pairGuideLinux", "pairGuideMac"))
    call = re.compile(r'\b(?:workerLabel|AppleWorkerText\(locale\)|workerCopy)\(\s*"([\w.]+)"')
    for folder, glob in (("apps/macos", "*.swift"), ("apps/ios", "*.swift"),
                         ("apps/android/app/src/main/java", "*.kt"), ("shared/apple", "*.swift")):
        for path in (ROOT / folder).rglob(glob):
            if not any(part in {"build", ".build", "DerivedData"} for part in path.parts):
                keys.update(call.findall(path.read_text(encoding="utf-8")))
    for name in sorted(keys):
        if f"verifyRuntime.{name}" not in known:
            failures.append(f"{source}: unregistered native key {name}")
    return failures


def audit_permissions(quality: bool) -> list[str]:
    """Core, the terminal and every app name modes, tools and data ranges with the same words."""
    source = "shared/localization/permissions.json"
    known: set[str] = set()
    failures = audit_runtime_catalog(json.loads((ROOT / source).read_text(encoding="utf-8")), source, quality, known)
    # A key that ends with a dot gets its last part from a value that Core sends.
    call = re.compile(r'\b(?:words|ApplePermissionText\(\.current\))\(\s*"([\w.]+)["$]')
    keys: set[str] = set()
    for folder, glob in (("shared/apple", "*.swift"), ("apps/android/app/src/main/java", "*.kt")):
        for path in (ROOT / folder).rglob(glob):
            text = path.read_text(encoding="utf-8")
            if "ApplePermissionText" in text or "PermissionStrings" in text:
                keys.update(call.findall(text))
    for name in sorted(keys):
        key = f"securityPolicy.{name}"
        if key not in known and not (name.endswith(".") and any(other.startswith(key) for other in known)):
            failures.append(f"{source}: unregistered native key {key}")
    return failures


def audit_model_choice(quality: bool) -> list[str]:
    """The list beside the message field and the model switches read the same in every app."""
    return audit_shared_words("model-choice.json", "modelChoice", r"choiceCopy|choiceWords|(?:AppleModelChoiceText|(?:remember)?ModelChoiceStrings)\([^()\n]*\)", quality)


def audit_answering(quality: bool) -> list[str]:
    """How Nola answers reads the same in the settings of every app."""
    return audit_shared_words("answering.json", "answering", r"(?:AppleAnsweringText|(?:remember)?AnsweringStrings)\([^()\n]*\)", quality)


def audit_notices(quality: bool) -> list[str]:
    """What may interrupt the person reads the same in the settings of every app."""
    return audit_shared_words("notices.json", "notice", r"(?:AppleNoticeText|(?:remember)?NoticeStrings)\([^()\n]*\)", quality)


def audit_skills(quality: bool) -> list[str]:
    """Restoring built-in Skills reads the same in every app."""
    return audit_shared_words("skills.json", "skills", r"(?:AppleSkillWords|(?:remember)?SkillWords)\([^()\n]*\)", quality)


def audit_shared_words(name: str, prefix: str, reader: str, quality: bool) -> list[str]:
    source = f"shared/localization/{name}"
    known: set[str] = set()
    failures = audit_runtime_catalog(json.loads((ROOT / source).read_text(encoding="utf-8")), source, quality, known)
    call = re.compile(rf'\b(?:{reader})\(\s*"(\w+)"')
    # Some views give the reader a short name first.
    named = re.compile(rf"\b(?:let|val)\s+(\w+)\s*=\s*(?:{reader})(?![\w(])")
    for folder, glob in (("apps/macos", "*.swift"), ("apps/ios", "*.swift"),
                         ("apps/android/app/src/main/java", "*.kt"), ("shared/apple", "*.swift")):
        for path in (ROOT / folder).rglob(glob):
            if any(part in {"build", ".build", "DerivedData"} for part in path.parts):
                continue
            text = path.read_text(encoding="utf-8")
            used = call.findall(text)
            for short in set(named.findall(text)):
                used += re.findall(rf'\b{short}\(\s*"(\w+)"', text)
            failures.extend(f"{source}: unregistered native key {key}" for key in used if f"{prefix}.{key}" not in known)
    return failures


def audit_relay_pairing(quality: bool) -> list[str]:
    """Distributed relay pairing labels stay synchronized across all 14 locales."""
    source = "shared/localization/relay-pairing.json"
    known: set[str] = set()
    failures = audit_runtime_catalog(json.loads((ROOT / source).read_text(encoding="utf-8")), source, quality, known)
    call = re.compile(r'\b(?:relayLabel|AppleRelayText\(locale\))\(\s*"([\w.]+)"')
    keys: set[str] = set()
    for folder, glob in (("apps/macos", "*.swift"), ("apps/ios", "*.swift"), ("shared/apple", "*.swift")):
        for path in (ROOT / folder).rglob(glob):
            if any(part in {"build", ".build", "DerivedData"} for part in path.parts):
                continue
            keys.update(call.findall(path.read_text(encoding="utf-8")))
    for name in sorted(keys):
        # Match AppleRelayText.callAsFunction, which accepts a full path or a short relay label.
        key = name if "." in name else f"relay.{name}"
        if key not in known:
            failures.append(f"{source}: unregistered native key {key}")
    return failures


def audit_web_snapshot(snapshot: dict, quality: bool) -> list[str]:
    """Audit the actual runtime registry and current Svelte/TypeScript source."""
    failures: list[str] = []
    if snapshot.get("locales") != list(WEB_LOCALES):
        failures.append("web: runtime supportedLocales must match the configured 14 locales")
    for duplicate in snapshot.get("duplicateKeys", []):
        failures.append(f"web: {duplicate['file']}: duplicate catalog source key {duplicate['key']}")
    catalogs = snapshot.get("catalogs")
    if not isinstance(catalogs, list) or not catalogs:
        return failures + ["web: runtime messageCatalogs is empty or invalid"]
    known: set[str] = set()
    for index, catalog in enumerate(catalogs):
        failures.extend(audit_runtime_catalog(catalog, f"web: catalog {index}", quality, known))
    source_keys = snapshot.get("sourceKeys")
    if not isinstance(source_keys, list) or not source_keys or not snapshot.get("sourceFiles"):
        failures.append("web: current Svelte/TypeScript source key audit is empty")
    else:
        for occurrence in source_keys:
            if occurrence["key"] not in known:
                failures.append(f"web: {occurrence['file']}: unregistered source key {occurrence['key']}")
    return failures


def audit_web(quality: bool) -> list[str]:
    try:
        return audit_web_snapshot(web_runtime_snapshot(), quality)
    except (OSError, subprocess.SubprocessError, ValueError, TypeError, KeyError) as error:
        return [f"web: current runtime catalog/source audit unavailable: {type(error).__name__}: {error}"]


def windows_runtime_snapshot() -> dict:
    i18n_path = ROOT / "apps/windows/src/i18n.ts"
    script = (
        "import { pathToFileURL } from 'node:url';"
        "const mod = await import(pathToFileURL(process.argv[1]).href);"
        "const locales = ['en','zh-Hans','zh-Hant','ja','ko','de','es','fr','ru','pt-BR','ar','it','hi','id'];"
        "const aliases = {'en-US':'en','zh-CN':'zh-Hans','zh-TW':'zh-Hant','zh-HK':'zh-Hant','ja-JP':'ja','ko-KR':'ko','de-DE':'de','es-ES':'es','fr-FR':'fr','ru-RU':'ru','pt-BR':'pt-BR','pt-PT':'pt-BR','ar-SA':'ar','it-IT':'it','hi-IN':'hi','id-ID':'id','in-ID':'id'};"
        "const catalogs = Object.fromEntries(locales.map(l => [l, mod.stringsFor(l)]));"
        "const resolvedAliases = Object.fromEntries(Object.keys(aliases).map(a => [a, mod.stringsFor(a)]));"
        "process.stdout.write(JSON.stringify({ catalogs, aliases: resolvedAliases, expectedAliases: aliases }));"
    )
    result = subprocess.run(
        ["node", "--experimental-strip-types", "--input-type=module", "-e", script, str(i18n_path)],
        capture_output=True, text=True, check=True, timeout=60,
    )
    return json.loads(result.stdout)


def audit_windows(quality: bool = False) -> list[str]:
    windows_src = ROOT / "apps/windows/src"
    i18n_path = windows_src / "i18n.ts"
    if not i18n_path.exists():
        return ["windows: missing apps/windows/src/i18n.ts"]

    source = i18n_path.read_text(encoding="utf-8")
    type_match = re.search(r"export type DesktopStrings\s*=\s*\{(.*?)\n\};", source, re.DOTALL)
    if type_match is None:
        return ["windows: DesktopStrings type definition not found"]
    declared_keys = set(re.findall(r"^\s*([A-Za-z][A-Za-z0-9_]*)\s*:\s*string\s*;", type_match.group(1), re.MULTILINE))
    if not declared_keys:
        return ["windows: DesktopStrings has no string keys"]

    failures: list[str] = []
    for ts_file in sorted(windows_src.glob("*.ts")):
        content = ts_file.read_text(encoding="utf-8")
        for used_key in re.findall(r"\bstrings\.([A-Za-z][A-Za-z0-9_]*)\b", content):
            if used_key not in declared_keys:
                failures.append(f"windows: {ts_file.name}: unknown DesktopStrings key strings.{used_key}")

    tauri_src = ROOT / "apps/windows/src-tauri/src"
    if tauri_src.is_dir():
        for rs_file in sorted(tauri_src.glob("*.rs")):
            content = rs_file.read_text(encoding="utf-8")
            for used_key in re.findall(r'\b(?:native::)?label\(\s*"([A-Za-z][A-Za-z0-9_]*)"\s*\)', content):
                if used_key not in declared_keys:
                    failures.append(f"windows: src-tauri/src/{rs_file.name}: unknown DesktopStrings key label(\"{used_key}\")")

    try:
        snapshot = windows_runtime_snapshot()
    except (OSError, subprocess.SubprocessError, ValueError, TypeError, KeyError) as error:
        return failures + [f"windows: runtime i18n audit unavailable: {type(error).__name__}: {error}"]

    catalogs = snapshot.get("catalogs", {})
    english = catalogs.get("en")
    if not isinstance(english, dict):
        return failures + ["windows: missing en catalog"]

    for locale in WINDOWS_LOCALES:
        values = catalogs.get(locale)
        if not isinstance(values, dict):
            failures.append(f"windows: missing {locale} catalog")
            continue
        for missing in sorted(declared_keys - values.keys()):
            failures.append(f"windows: {missing}: missing {locale}")
        for extra in sorted(values.keys() - declared_keys):
            failures.append(f"windows: {extra}: unexpected key in {locale}")
        for key in sorted(declared_keys & values.keys()):
            val = values[key]
            if not isinstance(val, str) or not val.strip():
                failures.append(f"windows: {key}: empty value in {locale}")
                continue
            if locale == "zh-Hant" and any(marker in val for marker in SIMPLIFIED_CHINESE_MARKERS):
                failures.append(f"windows: {key}: simplified Chinese leaked into zh-Hant")
            if quality and locale != "en" and isinstance(english.get(key), str):
                if obviously_untranslated(english[key], val, locale):
                    failures.append(f"windows: {key}: untranslated {locale}")
        if locale != "en" and values == english:
            failures.append(f"windows: {locale}: fell back to English catalog")
        elif locale != "en":
            allowed_cognates = {("it", "file")}
            non_brand = [k for k in declared_keys if k != "appName" and (locale, k) not in allowed_cognates]
            same_count = sum(1 for k in non_brand if values.get(k) == english.get(k))
            if non_brand and same_count > 0:
                untranslated_keys = ", ".join(sorted(k for k in non_brand if values.get(k) == english.get(k)))
                failures.append(f"windows: {locale}: keys identical to English ({untranslated_keys})")

    aliases = snapshot.get("aliases", {})
    expected_aliases = snapshot.get("expectedAliases", {})
    for alias, target_locale in expected_aliases.items():
        if aliases.get(alias) != catalogs.get(target_locale):
            failures.append(f"windows: locale alias {alias!r} did not resolve to {target_locale}")

    return failures


def audit_tool_names(catalog: dict, required: set[str]) -> list[str]:
    labels = catalog["labels"]
    aliases = catalog["aliases"]
    failures = []
    for identifier, translations in labels.items():
        for locale in CLI_LOCALES:
            value = translations.get(locale)
            if not isinstance(value, str) or not value.strip() or value == identifier:
                failures.append(f"tool names: {identifier}: missing display name in {locale}")
    for alias, target in aliases.items():
        if target not in labels or alias in labels:
            failures.append(f"tool names: invalid alias {alias} -> {target}")
    for identifier in sorted(required):
        if aliases.get(identifier, identifier) not in labels:
            failures.append(f"tool names: unregistered display name for {identifier}")
    return failures


def audit_tool_summaries() -> list[str]:
    """Core summaries share numbered capture slots across native clients and Web."""
    path = "shared/localization/tool-summaries.json"
    catalog = json.loads((ROOT / path).read_text(encoding="utf-8"))
    failures = []
    for tool, entries in catalog.items():
        for index, entry in enumerate(entries):
            source = f"{path} {tool}[{index}]"
            pattern = entry["pattern"]
            try:
                groups = re.compile(pattern).groups
            except re.error as exc:
                failures.append(f"{source} invalid pattern {exc}")
                continue
            if not pattern.startswith("^") or not pattern.endswith("$") or groups > 9:
                failures.append(f"{source} expected an anchored pattern with at most nine captures")
            expected = [str(number) for number in range(1, groups + 1)]
            for locale in CLI_LOCALES:
                label = entry["labels"].get(locale)
                if not isinstance(label, str) or not label.strip():
                    failures.append(f"{source} missing {locale}")
                elif sorted(re.findall(r"\{([^{}]*)\}", label)) != expected:
                    failures.append(f"{source} capture mismatch in {locale}")
    return failures


def audit_shipped_tool_names() -> list[str]:
    catalog = json.loads((ROOT / "shared/localization/tool-names.json").read_text(encoding="utf-8"))
    host_ids: set[str] = set()
    for tools_dir in (ROOT / "crates/nola-tools/src", ROOT / "crates/nola-modules/src", ROOT / "crates/nola-app/src"):
        if not tools_dir.is_dir():
            return [f"tool names: missing v2 tools directory {tools_dir.relative_to(ROOT)}"]
        for path in sorted(tools_dir.rglob("*.rs")):
            source = path.read_text(encoding="utf-8")
            for match in re.finditer(r'ToolSchema\s*\{[^}]*?name:\s*"([\w.-]+)"', source, re.DOTALL):
                host_ids.add(match.group(1).lower().replace("-", "_"))
    # Offered in a model test and never run, so nobody sees its name.
    host_ids.discard("nola_connection_check")
    roles_path = ROOT / "crates/nola-modules/src/expert_roles.rs"
    if not roles_path.is_file():
        return ["tool names: missing crates/nola-modules/src/expert_roles.rs"]
    expert_tools: set[str] = set()
    for tools_block in re.findall(r'&\[("[^\]]*")\]', roles_path.read_text(encoding="utf-8")):
        expert_tools.update(re.findall(r'"([\w.-]+)"', tools_block))
    # What a phone does for a chat is named in Core, not in the apps.
    device_ids = {
        name
        for path in ("crates/nola-app/src/device_bridge.rs", "crates/nola-types/src/conversation_access.rs")
        for name in re.findall(r'"(device_[a-z_]+)"', (ROOT / path).read_text(encoding="utf-8"))
        if name not in {"device_bridge", "device_tools"} and not name.startswith("device_tool_")
    }
    if not host_ids or not device_ids or not expert_tools:
        return ["tool names: shipped catalog contains no declarations"]
    return audit_tool_names(catalog, host_ids | expert_tools | device_ids)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--platform",
        choices=("all", "mac", "ios", "android", "cli", "web", "windows"),
        default="all",
    )
    parser.add_argument("--max-errors", type=int, default=200)
    parser.add_argument(
        "--quality",
        action="store_true",
        help="also reject sentence-like localized values copied from English",
    )
    args = parser.parse_args()

    failures = audit_shipped_tool_names()
    failures.extend(audit_tool_summaries())
    if args.platform in {"all", "mac", "ios", "android", "web", "windows"}:
        failures.extend(audit_bot_editor(args.quality))
        failures.extend(audit_worker_pairing(args.quality))
        failures.extend(audit_relay_pairing(args.quality))
        failures.extend(audit_permissions(args.quality))
        failures.extend(audit_model_choice(args.quality))
        failures.extend(audit_answering(args.quality))
        failures.extend(audit_notices(args.quality))
        failures.extend(audit_skills(args.quality))
    if args.platform in {"all", "mac"}:
        failures.extend(
            audit_apple("mac", ROOT / "apps/macos", ROOT / "apps/macos", MAC_LOCALES, args.quality)
        )
        failures.extend(audit_apple_info_strings("mac", ROOT / "apps/macos/Resources", MAC_LOCALES))
    if args.platform in {"all", "ios"}:
        failures.extend(audit_apple("ios", ROOT / "apps/ios", ROOT / "apps/ios", IOS_LOCALES, args.quality))
        failures.extend(audit_apple_info_strings("ios", ROOT / "apps/ios/Resources", IOS_LOCALES))
    if args.platform in {"all", "android"}:
        failures.extend(audit_android(args.quality))
    if args.platform in {"all", "cli"}:
        failures.extend(audit_cli(args.quality))
    if args.platform in {"all", "web"}:
        failures.extend(audit_web(args.quality))
    if args.platform in {"all", "windows"}:
        failures.extend(audit_windows(args.quality))

    if failures:
        print(f"localization coverage failed: {len(failures)} issue(s)", file=sys.stderr)
        for failure in failures[: max(0, args.max_errors)]:
            print(f"- {failure}", file=sys.stderr)
        if len(failures) > args.max_errors:
            print(
                f"- ... {len(failures) - args.max_errors} more (raise --max-errors)",
                file=sys.stderr,
            )
        return 1

    audited_scope = "all configured platforms" if args.platform == "all" else args.platform
    print(f"localization coverage passed for {audited_scope}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
