// SPDX-License-Identifier: AGPL-3.0-only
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
            let targetSize = size + 0.5
            let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
            let cjkNames: [String]
            if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") {
                cjkNames = ["STSongti-TC-Regular", "HiraMinProN-W3", "AppleMyungjo"]
            } else if lang.hasPrefix("ja") {
                cjkNames = ["HiraMinProN-W3", "STSongti-SC-Regular", "AppleMyungjo"]
            } else if lang.hasPrefix("ko") {
                cjkNames = ["NanumMyeongjo", "AppleMyungjo", "STSongti-SC-Regular"]
            } else {
                cjkNames = ["STSongti-SC-Regular", "HiraMinProN-W3", "AppleMyungjo"]
            }
            let cascade = cjkNames.compactMap { NSFont(name: $0, size: targetSize)?.fontDescriptor }
            if let base = NSFont(name: "TimesNewRomanPSMT", size: targetSize)
                ?? NSFont(name: "Georgia", size: targetSize) {
                let descriptor = cascade.isEmpty
                    ? base.fontDescriptor
                    : base.fontDescriptor.addingAttributes([.cascadeList: cascade])
                return NSFont(descriptor: descriptor, size: targetSize) ?? base
            }
            if let cjkFallback = cjkNames.lazy.compactMap({ NSFont(name: $0, size: targetSize) }).first {
                return cjkFallback
            }
            return NSFont.systemFont(ofSize: size)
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

    func uiFont(
        size: CGFloat,
        weight: UIFont.Weight = .regular,
        traits: UIFontDescriptor.SymbolicTraits = []
    ) -> UIFont {
        switch self {
        case .system:
            let base = UIFont.systemFont(ofSize: size, weight: weight)
            guard !traits.isEmpty else { return base }
            var combined = base.fontDescriptor.symbolicTraits
            combined.formUnion(traits)
            if let desc = base.fontDescriptor.withSymbolicTraits(combined) {
                return UIFont(descriptor: desc, size: size)
            }
            return base
        case .serif:
            let targetSize = size + 0.5
            let isBold = weight.rawValue >= UIFont.Weight.semibold.rawValue || traits.contains(.traitBold)
            let isItalic = traits.contains(.traitItalic)
            let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
            let cjkNames: [String]
            if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") {
                cjkNames = isBold
                    ? ["STSongti-TC-Bold", "STSongti-TC-Regular", "HiraMinProN-W6", "HiraMinProN-W3", "AppleMyungjo"]
                    : ["STSongti-TC-Regular", "HiraMinProN-W3", "AppleMyungjo"]
            } else if lang.hasPrefix("ja") {
                cjkNames = isBold
                    ? ["HiraMinProN-W6", "HiraMinProN-W3", "STSongti-SC-Bold", "STSongti-SC-Regular", "AppleMyungjo"]
                    : ["HiraMinProN-W3", "STSongti-SC-Regular", "AppleMyungjo"]
            } else if lang.hasPrefix("ko") {
                cjkNames = isBold
                    ? ["AppleMyungjo", "STSongti-SC-Bold", "STSongti-SC-Regular"]
                    : ["AppleMyungjo", "STSongti-SC-Regular", "HiraMinProN-W3"]
            } else {
                cjkNames = isBold
                    ? ["STSongti-SC-Bold", "STSongti-SC-Regular", "HiraMinProN-W6", "HiraMinProN-W3", "AppleMyungjo"]
                    : ["STSongti-SC-Regular", "HiraMinProN-W3", "AppleMyungjo"]
            }
            let cascade = cjkNames.compactMap { UIFont(name: $0, size: targetSize)?.fontDescriptor }
            let latinCandidates: [String]
            if isBold && isItalic {
                latinCandidates = ["TimesNewRomanPS-BoldItalicMT", "Georgia-BoldItalic", "TimesNewRomanPS-BoldMT", "Georgia-Bold", "TimesNewRomanPSMT", "Georgia"]
            } else if isBold {
                latinCandidates = ["TimesNewRomanPS-BoldMT", "Georgia-Bold", "TimesNewRomanPSMT", "Georgia"]
            } else if isItalic {
                latinCandidates = ["TimesNewRomanPS-ItalicMT", "Georgia-Italic", "TimesNewRomanPSMT", "Georgia"]
            } else {
                latinCandidates = ["TimesNewRomanPSMT", "Georgia"]
            }
            if let base = latinCandidates.lazy.compactMap({ UIFont(name: $0, size: targetSize) }).first {
                let descriptor = cascade.isEmpty
                    ? base.fontDescriptor
                    : base.fontDescriptor.addingAttributes([.cascadeList: cascade])
                return UIFont(descriptor: descriptor, size: targetSize)
            }
            if let cjkFallback = cjkNames.lazy.compactMap({ UIFont(name: $0, size: targetSize) }).first {
                return cjkFallback
            }
            return UIFont.systemFont(ofSize: size, weight: weight)
        case .mono:
            let targetSize = max(12, size - 1)
            let base = UIFont.monospacedSystemFont(ofSize: targetSize, weight: weight)
            guard !traits.isEmpty else { return base }
            var combined = base.fontDescriptor.symbolicTraits
            combined.formUnion(traits)
            if let desc = base.fontDescriptor.withSymbolicTraits(combined) {
                return UIFont(descriptor: desc, size: targetSize)
            }
            return base
        }
    }

    func swiftUIFont(size: CGFloat, weight: UIFont.Weight = .regular) -> Font {
        Font(uiFont(size: size, weight: weight))
    }
    #endif

    static var pickerTitle: String {
        localizedText(
            key: "reading_font.title",
            zhHans: "正文字体", zhHant: "正文字體", en: "Reading Font",
            ja: "本文フォント", ko: "본문 글꼴", de: "Leseschrift",
            es: "Fuente de lectura", fr: "Police de lecture", ru: "Шрифт текста",
            ptBR: "Fonte de leitura", ar: "خط القراءة", it: "Font di lettura", hi: "पठन फ़ॉन्ट", id: "Font Bacaan"
        )
    }

    static var uiPickerTitle: String {
        localizedText(
            key: "ui_font.title",
            zhHans: "界面字体", zhHant: "介面字體", en: "Interface Font",
            ja: "UIフォント", ko: "인터페이스 글꼴", de: "Oberflächenschrift",
            es: "Fuente de interfaz", fr: "Police d'interface", ru: "Шрифт интерфейса",
            ptBR: "Fonte da interface", ar: "خط الواجهة", it: "Font interfaccia", hi: "इंटरफ़ेस फ़ॉन्ट", id: "Font Antarmuka"
        )
    }

    var title: String {
        switch self {
        case .system:
            Self.localizedText(
                key: "reading_font.system",
                zhHans: "跟随系统（默认）", zhHant: "跟隨系統（預設）", en: "System (Default)",
                ja: "システム（デフォルト）", ko: "시스템(기본값)", de: "System (Standard)",
                es: "Sistema (predeterminado)", fr: "Système (par défaut)", ru: "Системный (по умолчанию)",
                ptBR: "Sistema (Padrão)", ar: "النظام (افتراضي)", it: "Sistema (Predefinito)", hi: "सिस्टम (डिफ़ॉल्ट)", id: "Sistem (Default)"
            )
        case .serif:
            Self.localizedText(
                key: "reading_font.serif",
                zhHans: "衬线体", zhHant: "襯線體", en: "Serif",
                ja: "明朝・セリフ", ko: "세리프", de: "Serifen",
                es: "Serif", fr: "Serif", ru: "С засечками",
                ptBR: "Serifa", ar: "سيريف", it: "Serif", hi: "सेरिफ़", id: "Serif"
            )
        case .mono:
            Self.localizedText(
                key: "reading_font.mono",
                zhHans: "等宽字体", zhHant: "等寬字體", en: "Monospace",
                ja: "等幅", ko: "고정폭", de: "Monospace",
                es: "Monoespaciada", fr: "Chasse fixe", ru: "Моноширинный",
                ptBR: "Monoespaçada", ar: "أحادي العرض", it: "Monospazio", hi: "मोनोस्पेस", id: "Monospace"
            )
        }
    }

    private static func localizedText(
        key: String,
        zhHans: String, zhHant: String, en: String,
        ja: String, ko: String, de: String, es: String, fr: String, ru: String,
        ptBR: String, ar: String, it: String, hi: String, id: String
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
        } else if lang.hasPrefix("pt") {
            fallback = ptBR
        } else if lang.hasPrefix("ar") {
            fallback = ar
        } else if lang.hasPrefix("it") {
            fallback = it
        } else if lang.hasPrefix("hi") {
            fallback = hi
        } else if lang.hasPrefix("id") || lang.hasPrefix("in") {
            fallback = id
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
        if lang.hasPrefix("pt") { return "Tempo limite de conexão do Host" }
        if lang.hasPrefix("ar") { return "مهلة اتصال المضيف" }
        if lang.hasPrefix("it") { return "Timeout connessione host" }
        if lang.hasPrefix("hi") { return "होस्ट कनेक्शन टाइमआउट" }
        if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Batas Waktu Koneksi Host" }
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

nonisolated enum AppleFontScalePreference: String, CaseIterable, Sendable {
    static let storageKey = "nola.font_scale"
    case small, standard, large, extraLarge

    static var current: Self {
        Self(rawValue: UserDefaults.standard.string(forKey: storageKey) ?? Self.standard.rawValue) ?? .standard
    }

    var multiplier: CGFloat {
        switch self {
        case .small: 0.90
        case .standard: 1.00
        case .large: 1.12
        case .extraLarge: 1.25
        }
    }

    static var pickerTitle: String {
        let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return "字體大小" }
        if lang.hasPrefix("zh") { return "字体大小" }
        if lang.hasPrefix("ja") { return "文字サイズ" }
        if lang.hasPrefix("ko") { return "글자 크기" }
        if lang.hasPrefix("de") { return "Schriftgröße" }
        if lang.hasPrefix("es") { return "Tamaño de fuente" }
        if lang.hasPrefix("fr") { return "Taille de police" }
        if lang.hasPrefix("ru") { return "Размер шрифта" }
        if lang.hasPrefix("pt") { return "Tamanho da fonte" }
        if lang.hasPrefix("ar") { return "حجم الخط" }
        if lang.hasPrefix("it") { return "Dimensione carattere" }
        if lang.hasPrefix("hi") { return "फ़ॉन्ट आकार" }
        if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Ukuran Font" }
        return "Font Size"
    }

    var title: String {
        let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
        let isZhHant = lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk")
        let isZh = !isZhHant && lang.hasPrefix("zh")
        switch self {
        case .small:
            if isZhHant { return "小" }
            if isZh { return "小" }
            if lang.hasPrefix("ja") { return "小" }
            if lang.hasPrefix("ko") { return "작게" }
            if lang.hasPrefix("de") { return "Klein" }
            if lang.hasPrefix("es") { return "Pequeño" }
            if lang.hasPrefix("fr") { return "Petite" }
            if lang.hasPrefix("ru") { return "Мелкий" }
            if lang.hasPrefix("pt") { return "Pequena" }
            if lang.hasPrefix("ar") { return "صغير" }
            if lang.hasPrefix("it") { return "Piccolo" }
            if lang.hasPrefix("hi") { return "छोटा" }
            if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Kecil" }
            return "Small"
        case .standard:
            if isZhHant { return "標準（預設）" }
            if isZh { return "标准（默认）" }
            if lang.hasPrefix("ja") { return "標準（デフォルト）" }
            if lang.hasPrefix("ko") { return "보통 (기본값)" }
            if lang.hasPrefix("de") { return "Standard" }
            if lang.hasPrefix("es") { return "Estándar" }
            if lang.hasPrefix("fr") { return "Standard" }
            if lang.hasPrefix("ru") { return "Обычный" }
            if lang.hasPrefix("pt") { return "Padrão" }
            if lang.hasPrefix("ar") { return "قياسي" }
            if lang.hasPrefix("it") { return "Standard" }
            if lang.hasPrefix("hi") { return "मानक" }
            if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Standar" }
            return "Standard"
        case .large:
            if isZhHant { return "大" }
            if isZh { return "大" }
            if lang.hasPrefix("ja") { return "大" }
            if lang.hasPrefix("ko") { return "크게" }
            if lang.hasPrefix("de") { return "Groß" }
            if lang.hasPrefix("es") { return "Grande" }
            if lang.hasPrefix("fr") { return "Grande" }
            if lang.hasPrefix("ru") { return "Крупный" }
            if lang.hasPrefix("pt") { return "Grande" }
            if lang.hasPrefix("ar") { return "كبير" }
            if lang.hasPrefix("it") { return "Grande" }
            if lang.hasPrefix("hi") { return "बड़ा" }
            if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Besar" }
            return "Large"
        case .extraLarge:
            if isZhHant { return "特大" }
            if isZh { return "特大" }
            if lang.hasPrefix("ja") { return "特大" }
            if lang.hasPrefix("ko") { return "매우 크게" }
            if lang.hasPrefix("de") { return "Sehr groß" }
            if lang.hasPrefix("es") { return "Muy grande" }
            if lang.hasPrefix("fr") { return "Très grande" }
            if lang.hasPrefix("ru") { return "Очень крупный" }
            if lang.hasPrefix("pt") { return "Extra grande" }
            if lang.hasPrefix("ar") { return "كبير جدًا" }
            if lang.hasPrefix("it") { return "Molto grande" }
            if lang.hasPrefix("hi") { return "अतिरिक्त बड़ा" }
            if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Sangat Besar" }
            return "Extra Large"
        }
    }
}

struct AppleFontScalePicker: View {
    @AppStorage(AppleFontScalePreference.storageKey) private var preference = AppleFontScalePreference.standard.rawValue

    var body: some View {
        Picker(AppleFontScalePreference.pickerTitle, selection: $preference) {
            ForEach(AppleFontScalePreference.allCases, id: \.rawValue) { value in
                Text(value.title).tag(value.rawValue)
            }
        }
        .accessibilityIdentifier("settings.fontSize")
    }
}
