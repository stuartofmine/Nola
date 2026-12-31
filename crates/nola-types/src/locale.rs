// SPDX-License-Identifier: AGPL-3.0-only
//! Canonical column order for localized text in the Rust core.

pub const LOCALE_CODES: [&str; 14] = [
    "en", "zh-Hans", "zh-Hant", "ja", "ko", "de", "es", "fr", "ru", "pt-BR", "ar", "it", "hi", "id",
];
pub const LOCALE_NAMES: [&str; 14] = [
    "English",
    "简体中文",
    "繁體中文",
    "日本語",
    "한국어",
    "Deutsch",
    "Español",
    "Français",
    "Русский",
    "Português (Brasil)",
    "العربية",
    "Italiano",
    "हिन्दी",
    "Bahasa Indonesia",
];

/// Look up a canonical locale code, falling back to the English column.
pub fn text_column(locale: &str) -> usize {
    LOCALE_CODES
        .iter()
        .position(|&code| code == locale)
        .unwrap_or(0)
}
