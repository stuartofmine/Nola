// SPDX-License-Identifier: AGPL-3.0-only
//! The colour of a Bot or an expert. Core chooses it, so one identity looks the
//! same on every device. The values live in `shared/design-tokens/tokens.json`.

/// Every colour a user can choose, in the order of the pickers.
pub const IDENTITY_COLORS: [&str; 8] = ["red", "orange", "yellow", "green", "teal", "blue", "purple", "pink"];

/// The chosen colour, or one that always belongs to this id.
pub fn identity_color(chosen: Option<&str>, id: &str) -> &'static str {
    // Names that earlier versions of the Web app saved.
    let name = match chosen.map(|name| name.trim().to_ascii_lowercase()).as_deref() {
        Some("indigo" | "slate") => "blue",
        Some("violet") => "purple",
        Some("emerald") => "green",
        Some("amber") => "orange",
        Some("rose") => "pink",
        Some(name) => IDENTITY_COLORS.into_iter().find(|known| *known == name).unwrap_or(""),
        None => "",
    };
    if !name.is_empty() { return name; }
    let hash = id.bytes().fold(5381_i64, |hash, byte| hash.wrapping_mul(33).wrapping_add(byte.into()));
    IDENTITY_COLORS[(hash.unsigned_abs() % IDENTITY_COLORS.len() as u64) as usize]
}
