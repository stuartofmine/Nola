// SPDX-License-Identifier: Apache-2.0
import SwiftUI
#if os(macOS)
import AppKit
#endif

enum AppleAppearancePreference: String, CaseIterable {
    static let storageKey = "nola.appearance"
    case system, light, dark

    var colorScheme: ColorScheme? {
        switch self { case .system: nil; case .light: .light; case .dark: .dark }
    }

    var title: String {
        switch self {
        case .system: NSLocalizedString("appearance.system", value: "Follow System", comment: "Appearance preference")
        case .light: NSLocalizedString("appearance.light", value: "Light", comment: "Appearance preference")
        case .dark: NSLocalizedString("appearance.dark", value: "Dark", comment: "Appearance preference")
        }
    }

    #if os(macOS)
    @MainActor static func applyToApplication() {
        let preference = Self(rawValue: UserDefaults.standard.string(forKey: storageKey) ?? "system") ?? .system
        switch preference {
        case .system: NSApplication.shared.appearance = nil
        case .light: NSApplication.shared.appearance = NSAppearance(named: .aqua)
        case .dark: NSApplication.shared.appearance = NSAppearance(named: .darkAqua)
        }
    }
    #endif
}

struct AppleAppearancePicker: View {
    @AppStorage(AppleAppearancePreference.storageKey) private var preference = "system"

    var body: some View {
        Picker(NSLocalizedString("appearance.title", value: "Appearance", comment: "Appearance setting"), selection: $preference) {
            ForEach(AppleAppearancePreference.allCases, id: \.rawValue) { value in
                Text(value.title).tag(value.rawValue)
            }
        }
        .accessibilityIdentifier("settings.appearance")
        #if os(macOS)
        .onChange(of: preference) { _, _ in AppleAppearancePreference.applyToApplication() }
        #endif
    }
}

enum AppleReadingFontPreference: String, CaseIterable, Sendable {
    static let storageKey = "nola.reading_font"
    case system, serif, mono

    static var current: Self {
        Self(rawValue: UserDefaults.standard.string(forKey: storageKey) ?? "system") ?? .system
    }

    var swiftUIDesign: Font.Design {
        switch self {
        case .system: .default
        case .serif: .serif
        case .mono: .monospaced
        }
    }

    #if canImport(AppKit)
    func nsFont(size: CGFloat) -> NSFont {
        switch self {
        case .system:
            return NSFont.systemFont(ofSize: size)
        case .serif:
            let base = NSFont(name: "TimesNewRomanPSMT", size: size + 0.5)
                ?? NSFont(name: "Georgia", size: size)
                ?? NSFont.systemFont(ofSize: size)
            let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
            let cjkName: String
            if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") {
                cjkName = "STSongti-TC-Regular"
            } else if lang.hasPrefix("ja") {
                cjkName = "HiraMinProN-W3"
            } else if lang.hasPrefix("ko") {
                cjkName = "NanumMyeongjo"
            } else {
                cjkName = "STSongti-SC-Regular"
            }
            let cascade = NSFontDescriptor(name: cjkName, size: size + 0.5)
            let descriptor = base.fontDescriptor.addingAttributes([.cascadeList: [cascade]])
            return NSFont(descriptor: descriptor, size: size + 0.5) ?? base
        case .mono:
            return NSFont.monospacedSystemFont(ofSize: max(12, size - 1), weight: .regular)
        }
    }
    #endif

    #if canImport(UIKit)
    var uiFontDesign: UIFontDescriptor.SystemDesign {
        switch self {
        case .system: .default
        case .serif: .serif
        case .mono: .monospaced
        }
    }
    #endif

    static var pickerTitle: String {
        localizedText(
            key: "reading_font.title",
            zhHans: "正文字体", zhHant: "正文字體", en: "Reading Font",
            ja: "本文フォント", ko: "본문 글꼴", de: "Leseschrift",
            es: "Fuente de lectura", fr: "Police de lecture", ru: "Шрифт текста"
        )
    }

    static var uiPickerTitle: String {
        localizedText(
            key: "ui_font.title",
            zhHans: "界面字体", zhHant: "介面字體", en: "Interface Font",
            ja: "UIフォント", ko: "인터페이스 글꼴", de: "Oberflächenschrift",
            es: "Fuente de interfaz", fr: "Police d'interface", ru: "Шрифт интерфейса"
        )
    }

    var title: String {
        switch self {
        case .system:
            Self.localizedText(
                key: "reading_font.system",
                zhHans: "跟随系统（默认）", zhHant: "跟隨系統（預設）", en: "System (Default)",
                ja: "システム（デフォルト）", ko: "시스템(기본값)", de: "System (Standard)",
                es: "Sistema (predeterminado)", fr: "Système (par défaut)", ru: "Системный (по умолчанию)"
            )
        case .serif:
            Self.localizedText(
                key: "reading_font.serif",
                zhHans: "衬线体", zhHant: "襯線體", en: "Serif",
                ja: "明朝・セリフ", ko: "세리프", de: "Serifen",
                es: "Serif", fr: "Serif", ru: "С засечками"
            )
        case .mono:
            Self.localizedText(
                key: "reading_font.mono",
                zhHans: "等宽字体", zhHant: "等寬字體", en: "Monospace",
                ja: "等幅", ko: "고정폭", de: "Monospace",
                es: "Monoespaciada", fr: "Chasse fixe", ru: "Моноширинный"
            )
        }
    }

    private static func localizedText(
        key: String,
        zhHans: String, zhHant: String, en: String,
        ja: String, ko: String, de: String, es: String, fr: String, ru: String
    ) -> String {
        let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
        let fallback: String
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") {
            fallback = zhHant
        } else if lang.hasPrefix("zh") {
            fallback = zhHans
        } else if lang.hasPrefix("ja") {
            fallback = ja
        } else if lang.hasPrefix("ko") {
            fallback = ko
        } else if lang.hasPrefix("de") {
            fallback = de
        } else if lang.hasPrefix("es") {
            fallback = es
        } else if lang.hasPrefix("fr") {
            fallback = fr
        } else if lang.hasPrefix("ru") {
            fallback = ru
        } else {
            fallback = en
        }
        return NSLocalizedString(key, value: fallback, comment: "Reading font preference")
    }
}

struct AppleReadingFontPicker: View {
    @AppStorage(AppleReadingFontPreference.storageKey) private var preference = AppleReadingFontPreference.system.rawValue

    var body: some View {
        Picker(AppleReadingFontPreference.pickerTitle, selection: $preference) {
            ForEach(AppleReadingFontPreference.allCases, id: \.rawValue) { value in
                Text(value.title).tag(value.rawValue)
            }
        }
        .accessibilityIdentifier("settings.readingFont")
    }
}

enum AppleUIFontPreference: String, CaseIterable, Sendable {
    static let storageKey = "nola.ui_font"
    case system, serif, mono

    static var current: Self {
        Self(rawValue: UserDefaults.standard.string(forKey: storageKey) ?? "system") ?? .system
    }

    var swiftUIDesign: Font.Design {
        switch self {
        case .system: .default
        case .serif: .serif
        case .mono: .monospaced
        }
    }

    static var pickerTitle: String {
        AppleReadingFontPreference.uiPickerTitle
    }

    var title: String {
        (AppleReadingFontPreference(rawValue: rawValue) ?? .system).title
    }
}

struct AppleUIFontPicker: View {
    @AppStorage(AppleUIFontPreference.storageKey) private var preference = AppleUIFontPreference.system.rawValue

    var body: some View {
        Picker(AppleUIFontPreference.pickerTitle, selection: $preference) {
            ForEach(AppleUIFontPreference.allCases, id: \.rawValue) { value in
                Text(value.title).tag(value.rawValue)
            }
        }
        .accessibilityIdentifier("settings.uiFont")
    }
}

nonisolated enum AppleRemoteHostTimeoutPreference {
    static let storageKey = "nola.host.connect_timeout_sec"
    static let options: [Int] = [5, 10, 15, 30]
    static let defaultSeconds: Int = 10

    static var currentSeconds: TimeInterval {
        let raw = UserDefaults.standard.integer(forKey: storageKey)
        return TimeInterval(options.contains(raw) ? raw : defaultSeconds)
    }

    static var pickerTitle: String {
        let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return "宿主機連線逾時" }
        if lang.hasPrefix("zh") { return "宿主机连接超时" }
        if lang.hasPrefix("ja") { return "ホスト接続タイムアウト" }
        if lang.hasPrefix("ko") { return "호스트 연결 시간 초과" }
        if lang.hasPrefix("de") { return "Host-Verbindungs-Timeout" }
        if lang.hasPrefix("es") { return "Tiempo de espera del Host" }
        if lang.hasPrefix("fr") { return "Délai de connexion à l’hôte" }
        if lang.hasPrefix("ru") { return "Таймаут подключения к хосту" }
        return "Host Connection Timeout"
    }
}

struct AppleRemoteHostTimeoutPicker: View {
    @AppStorage(AppleRemoteHostTimeoutPreference.storageKey) private var seconds = AppleRemoteHostTimeoutPreference.defaultSeconds

    var body: some View {
        Picker(AppleRemoteHostTimeoutPreference.pickerTitle, selection: $seconds) {
            ForEach(AppleRemoteHostTimeoutPreference.options, id: \.self) { sec in
                Text("\(sec)s").tag(sec)
            }
        }
        .accessibilityIdentifier("settings.hostConnectTimeout")
    }
}
