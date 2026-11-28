// SPDX-License-Identifier: Apache-2.0
// Canonical Monochrome Obsidian & Porcelain surface tokens synchronized with shared/design-tokens/tokens.json.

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
    canvas: "#fafafb",
    surface: "#ffffff",
    surfaceSubtle: "#f3f3f6",
    surfaceElevated: "#ffffff",
    ink: "#111113",
    inkSecondary: "#52525b",
    inkMuted: "#63636e",
    border: "#e4e4e9",
    outline: "#71717a",
    accent: "#18181b",
    onAccent: "#ffffff",
    accentSubtle: "#ebebf0",
    success: "#166e43",
    warning: "#94540a",
    danger: "#b82525",
    info: "#2d5da8",
};

export const DARK_THEME_TOKENS: DesktopThemeTokens = {
    canvas: "#0b0b0d",
    surface: "#141418",
    surfaceSubtle: "#19191f",
    surfaceElevated: "#222229",
    ink: "#f5f5f7",
    inkSecondary: "#a1a1aa",
    inkMuted: "#8e8e98",
    border: "#27272e",
    outline: "#7c7c87",
    accent: "#f5f5f7",
    onAccent: "#0b0b0d",
    accentSubtle: "#202027",
    success: "#58c98a",
    warning: "#e6b25e",
    danger: "#eb7a7a",
    info: "#7baee8",
};
