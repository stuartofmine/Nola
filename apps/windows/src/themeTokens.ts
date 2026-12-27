// SPDX-License-Identifier: AGPL-3.0-only
// Canonical Liquid Obsidian & Porcelain surface tokens synchronized with shared/design-tokens/tokens.json.

export interface DesktopThemeTokens {
    readonly canvas: string;
    readonly surface: string;
    readonly surfaceSubtle: string;
    readonly surfaceElevated: string;
    readonly ink: string;
    readonly inkSecondary: string;
    readonly inkMuted: string;
    readonly border: string;
    readonly outline: string;
    readonly accent: string;
    readonly onAccent: string;
    readonly accentSubtle: string;
    readonly success: string;
    readonly warning: string;
    readonly danger: string;
    readonly info: string;
}

export const LIGHT_THEME_TOKENS: DesktopThemeTokens = {
    canvas: "#f6f6f8",
    surface: "#ffffff",
    surfaceSubtle: "#efeff2",
    surfaceElevated: "#ffffff",
    ink: "#111113",
    inkSecondary: "#45454e",
    inkMuted: "#565660",
    border: "#e5e5ea",
    outline: "#71717a",
    accent: "#18181b",
    onAccent: "#ffffff",
    accentSubtle: "#e8e8ed",
    success: "#166e43",
    warning: "#94540a",
    danger: "#b82525",
    info: "#2563eb",
};

export const DARK_THEME_TOKENS: DesktopThemeTokens = {
    canvas: "#000000",
    surface: "#1c1c1e",
    surfaceSubtle: "#1a1a1e",
    surfaceElevated: "#26262a",
    ink: "#f5f5f7",
    inkSecondary: "#b8b8c2",
    inkMuted: "#a8a8b4",
    border: "#323238",
    outline: "#71717a",
    accent: "#f5f5f7",
    onAccent: "#000000",
    accentSubtle: "#2a2a2d",
    success: "#58c98a",
    warning: "#e6b25e",
    danger: "#eb7a7a",
    info: "#6ca8ff",
};
