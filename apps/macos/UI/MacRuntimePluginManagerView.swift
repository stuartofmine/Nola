// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

struct MacRuntimePluginManagerView: View {
    private typealias Profile = MacDesktopPluginLibrary.Profile
    private typealias Package = MacDesktopPluginLibrary.Package
    let library: MacDesktopPluginLibrary?
    let libraryError: String?
    let openPage: (MacDesktopPluginPage) -> Void
    let openPairedHost: () -> Void
    let openingPairedHost: Bool

    private struct Removal: Identifiable {
        let profile: Profile
        let package: Package
        var id: String { profile.id + ":" + package.id }
    }
    @Environment(\.desktopPluginClient) private var client
    @State private var configuring: Package?
    @State private var adding = false
    @State private var source = ""
    @State private var destination: String?
    @State private var updateTarget: Removal?
    @State private var removal: Removal?
    @State private var updating = false
    @State private var failure: String?
    private var profiles: [Profile] { library?.profiles ?? [] }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 8) {
                Text("Installed plugins").font(.title2.weight(.semibold))
                Spacer()
                Button {
                    failure = nil
                    adding = true
                } label: { Label(String(localized: "Add plugin"), systemImage: "plus") }
                .buttonStyle(.nolaProminent)
                .disabled(updating || library == nil)
                .accessibilityIdentifier("workspace.plugins.add")
                Menu {
                    Button(String(localized: "Refresh")) { refresh() }
                    Button(String(localized: "Manage on paired Host"), action: openPairedHost).disabled(openingPairedHost)
                } label: {
                    Image(systemName: "ellipsis").frame(width: 26, height: 26)
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .accessibilityLabel(String(localized: "More"))
            }
            if let failure, !adding { errorMessage(failure) }
            if let libraryError { errorMessage(libraryError) }
            if let library {
                if library.profiles.allSatisfy({ $0.packages.isEmpty && $0.error == nil }) {
                    MacEmptyState(
                        LocalizedStringKey(String(localized: "No plugins installed")),
                        description: LocalizedStringKey(String(localized: "Install runtime plugins from a package name or local folder to extend Nola.")),
                        symbol: "puzzlepiece.extension"
                    ) {
                        Button {
                            failure = nil
                            adding = true
                        } label: {
                            Label(String(localized: "Add plugin"), systemImage: "plus")
                        }
                        .buttonStyle(.nolaProminent)
                        .disabled(updating)
                    }
                    .frame(maxWidth: .infinity, minHeight: 220)
                } else {
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(profiles) { profile in
                            ForEach(profile.packages) { package in
                                packageRow(package, in: profile)
                            }
                            if let error = profile.error {
                                MacInlineNotice(message: profile.title + " · " + error, kind: .failure)
                            }
                        }
                    }
                }
            } else if libraryError == nil {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(String(localized: "Loading…"))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 12)
            }
            if updating && !adding {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(String(localized: "Loading…"))
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 6)
            }
        }
        .sheet(item: $configuring) { package in
            MacPluginConfigurationSheet(
                pluginID: package.id,
                fallbackTitle: package.displayName,
                port: .shared,
                openPage: { page in
                    configuring = nil
                    openPage(page)
                },
                saved: refresh
            )
        }
        .sheet(isPresented: $adding) {
            MacAddPluginSheet(profiles: profiles, source: $source, destination: $destination, updating: updating, failure: failure ?? libraryError, refresh: refresh,
                cancel: { adding = false; failure = nil },
                install: { mutate($0, action: "install", source: $1) })
        }
        .onChange(of: adding) { _, isAdding in
            if !isAdding { failure = nil }
        }
        .alert(item: $updateTarget) { item in
            Alert(title: Text(String(localized: "plugin_bundle_update")), message: Text(String(localized: "plugin_bundle_reauthorize") + "\n" + item.package.source),
                  primaryButton: .default(Text(String(localized: "plugin_bundle_update"))) { mutate(item.profile, action: "update", source: item.package.id) },
                  secondaryButton: .cancel())
        }
        .alert(item: $removal) { item in
            Alert(title: Text(String(localized: "Remove")), message: Text(verbatim: item.package.source + "\n" + item.profile.title),
                  primaryButton: .destructive(Text(String(localized: "Remove"))) { mutate(item.profile, action: "remove", source: item.package.id) },
                  secondaryButton: .cancel())
        }
    }

    private static func localizedPluginText(
        zhHans: String, zhHant: String, en: String, ja: String, ko: String,
        de: String, es: String, fr: String, ru: String,
        ptBR: String, ar: String, it: String, hi: String, id: String
    ) -> String {
        let lang = Locale.preferredLanguages.first?.lowercased() ?? "en"
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return zhHant }
        if lang.hasPrefix("zh") { return zhHans }
        if lang.hasPrefix("ja") { return ja }
        if lang.hasPrefix("ko") { return ko }
        if lang.hasPrefix("de") { return de }
        if lang.hasPrefix("es") { return es }
        if lang.hasPrefix("fr") { return fr }
        if lang.hasPrefix("ru") { return ru }
        if lang.hasPrefix("pt") { return ptBR }
        if lang.hasPrefix("ar") { return ar }
        if lang.hasPrefix("it") { return it }
        if lang.hasPrefix("hi") { return hi }
        if lang.hasPrefix("id") || lang.hasPrefix("in") { return id }
        return en
    }

    private func packageRow(_ package: Package, in profile: Profile) -> some View {
        let openUILabel = Self.localizedPluginText(
            zhHans: "打开界面", zhHant: "開啟介面", en: "Open UI", ja: "UI を開く", ko: "UI 열기",
            de: "UI öffnen", es: "Abrir interfaz", fr: "Ouvrir l’interface", ru: "Открыть UI", ptBR: "Abrir UI", ar: "فتح الواجهة", it: "Apri UI", hi: "UI खोलें", id: "Buka UI"
        )
        let detailsLabel = Self.localizedPluginText(
            zhHans: "详情", zhHant: "詳情", en: "Details", ja: "詳細", ko: "세부 정보",
            de: "Details", es: "Detalles", fr: "Détails", ru: "Подробнее", ptBR: "Detalhes", ar: "التفاصيل", it: "Dettagli", hi: "विवरण", id: "Detail"
        )
        return HStack(alignment: .center, spacing: 12) {
            Button {
                if let firstPage = package.pages.first, package.enabled != false {
                    openPage(MacDesktopPluginPage(id: firstPage.id, title: firstPage.title, package: package.source))
                } else {
                    configuring = package
                }
            } label: {
                HStack(alignment: .center, spacing: 12) {
                    Image(systemName: package.pages.isEmpty ? "puzzlepiece.extension" : "rectangle.on.rectangle")
                        .foregroundStyle(package.pages.isEmpty ? .secondary : MacDesignColor.brand)
                        .frame(width: 24, height: 30)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: package.pages.first?.title ?? package.displayName)
                            .font(.headline)
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                        HStack(spacing: 6) {
                            Text(verbatim: profile.title)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            if let version = package.version, !version.isEmpty {
                                Text(verbatim: "· v" + version)
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(.secondary)
                            } else if package.pages.first != nil && package.displayName != package.pages.first?.title {
                                Text(verbatim: "· " + package.displayName)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            if package.pages.count > 1 {
                                Text(verbatim: "· \(package.pages.count) UI")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        let needsSetup = package.enabled != false && (package.mcpPausedForConfig == true || package.needsConfiguration == true)
                        let badges = package.capabilityBadges
                        if needsSetup || !badges.isEmpty {
                            HStack(spacing: 6) {
                                if package.enabled != false && package.mcpPausedForConfig == true {
                                    Text(verbatim: Self.localizedPluginText(
                                        zhHans: "待配置 · MCP 已暂停", zhHant: "待設定 · MCP 已暫停", en: "Setup required · MCP paused",
                                        ja: "要設定・MCP 一時停止中", ko: "설정 필요 · MCP 일시 중지됨",
                                        de: "Einrichtung nötig · MCP pausiert", es: "Configuración pendiente · MCP en pausa",
                                        fr: "Configuration requise · MCP en pause", ru: "Требуется настройка · MCP на паузе", ptBR: "Configuração necessária · MCP pausado", ar: "الإعداد مطلوب · تم إيقاف MCP مؤقتاً", it: "Configurazione richiesta · MCP in pausa", hi: "सेटअप आवश्यक है · MCP रोका गया", id: "Pengaturan diperlukan · MCP dijeda"
                                    ))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(MacDesignColor.warning)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 2)
                                    .background(MacDesignColor.warning.opacity(0.14), in: Capsule())
                                } else if needsSetup {
                                    Text(verbatim: Self.localizedPluginText(
                                        zhHans: "待配置", zhHant: "待設定", en: "Setup required",
                                        ja: "要設定", ko: "설정 필요",
                                        de: "Einrichtung nötig", es: "Configuración pendiente",
                                        fr: "Configuration requise", ru: "Требуется настройка", ptBR: "Configuração necessária", ar: "الإعداد مطلوب", it: "Configurazione richiesta", hi: "सेटअप आवश्यक है", id: "Pengaturan diperlukan"
                                    ))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(MacDesignColor.warning)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 2)
                                    .background(MacDesignColor.warning.opacity(0.14), in: Capsule())
                                }
                                ForEach(badges, id: \.self) { chip in
                                    Text(verbatim: chip)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 7)
                                        .padding(.vertical, 2)
                                        .background(MacDesignColor.subtleFill, in: Capsule())
                                }
                            }
                        }
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier(package.pages.first.map { "workspace.plugins.open." + $0.id } ?? ("workspace.plugins.inspect." + package.id))

            if let firstPage = package.pages.first, package.enabled != false {
                Button {
                    openPage(MacDesktopPluginPage(id: firstPage.id, title: firstPage.title, package: package.source))
                } label: {
                    Label(openUILabel, systemImage: "macwindow")
                }
                .buttonStyle(MacActionButtonStyle())
                .disabled(updating)
                .accessibilityIdentifier("workspace.plugins.openButton." + firstPage.id)
            }
            Button(package.configurable == true ? String(localized: "plugin_bundle_setup") : detailsLabel) {
                configuring = package
            }
            .buttonStyle(MacActionButtonStyle())
            .disabled(updating || (package.configurable == true && package.enabled == false))
            .accessibilityIdentifier("workspace.plugins.configure." + package.id)
            if let enabled = package.enabled, let id = package.pluginID {
                Toggle(String(localized: "plugin_bundle_enabled"), isOn: Binding(
                    get: { enabled },
                    set: { mutate(profile, action: $0 ? "enable" : "disable", source: id) }))
                    .toggleStyle(.switch).labelsHidden().disabled(updating)
            }
            Menu {
                if package.pages.count > 1, package.enabled != false {
                    ForEach(package.pages) { page in
                        Button {
                            openPage(MacDesktopPluginPage(id: page.id, title: page.title, package: package.source))
                        } label: {
                            Label(page.title, systemImage: "macwindow")
                        }
                    }
                    Divider()
                }
                if let links = package.links {
                    let safeLinks = links.filter { link in
                        guard let scheme = link.url.scheme?.lowercased() else { return false }
                        return ["http", "https"].contains(scheme)
                    }
                    if !safeLinks.isEmpty {
                        ForEach(Array(safeLinks.enumerated()), id: \.offset) { _, link in
                            Link(destination: link.url) {
                                Label(link.title + " · " + (link.url.host ?? ""), systemImage: "arrow.up.right.square")
                            }
                        }
                        Divider()
                    }
                }
                Button(String(localized: "plugin_bundle_setup")) { configuring = package }
                    .disabled(updating || (package.configurable == true && package.enabled == false))
                if package.configurable == true {
                    Button(String(localized: "plugin_bundle_update")) { updateTarget = Removal(profile: profile, package: package) }
                        .disabled(updating)
                }
                Button(String(localized: "Remove"), role: .destructive) { removal = Removal(profile: profile, package: package) }
                    .disabled(updating)
            } label: { Image(systemName: "ellipsis").frame(width: 28, height: 28) }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel(String(localized: "More") + " · " + package.source)
        }
        .padding(16)
        .macPanel(cornerRadius: MacDesignTokens.Radius.card)
    }

    private func errorMessage(_ message: String) -> some View {
        Text(verbatim: message).font(.callout).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
    }

    private func refresh() {
        MacExtensionsCatalogLoader.invalidateSharedCache()
        NotificationCenter.default.post(name: .macDesktopPluginsChanged, object: nil)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
        NotificationCenter.default.post(name: .nolaMacPersistentDataDidChange, object: nil)
    }

    private func mutate(_ profile: Profile, action: String, source input: String) {
        guard !updating else { return }
        updating = true
        failure = nil
        Task { @MainActor in
            defer { updating = false; refresh() }
            do {
                _ = try await client.manage(runtime: profile.runtime, profile: profile.profile, action: action, source: input)
                if action == "install" { source = ""; adding = false }
            } catch { failure = error.localizedDescription }
        }
    }
}

struct MacAddPluginSheet: View {
    typealias Profile = MacDesktopPluginLibrary.Profile
    let profiles: [Profile]
    @Binding var source: String
    @Binding var destination: String?
    let updating: Bool
    let failure: String?
    let refresh: () -> Void
    let cancel: () -> Void
    let install: (Profile, String) -> Void
    private static let autoDestinationID = "__auto__"
    private static let autoProfile = Profile(runtime: "auto", profile: "auto", available: true, packages: [], error: nil)
    private var selected: Profile? {
        if destination == nil || destination == Self.autoDestinationID {
            return Self.autoProfile
        }
        return profiles.first { $0.id == destination } ?? Self.autoProfile
    }
    private var installableSource: String { source.trimmingCharacters(in: .whitespacesAndNewlines) }

    private static func localized(
        zhHans: String, zhHant: String, en: String, ja: String, ko: String,
        de: String, es: String, fr: String, ru: String,
        ptBR: String, ar: String, it: String, hi: String, id: String
    ) -> String {
        let lang = Locale.preferredLanguages.first?.lowercased() ?? "en"
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return zhHant }
        if lang.hasPrefix("zh") { return zhHans }
        if lang.hasPrefix("ja") { return ja }
        if lang.hasPrefix("ko") { return ko }
        if lang.hasPrefix("de") { return de }
        if lang.hasPrefix("es") { return es }
        if lang.hasPrefix("fr") { return fr }
        if lang.hasPrefix("ru") { return ru }
        if lang.hasPrefix("pt") { return ptBR }
        if lang.hasPrefix("ar") { return ar }
        if lang.hasPrefix("it") { return it }
        if lang.hasPrefix("hi") { return hi }
        if lang.hasPrefix("id") || lang.hasPrefix("in") { return id }
        return en
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(Self.localized(
                    zhHans: "检索并安装插件", zhHant: "檢索並安裝外掛", en: "Search & install plugin",
                    ja: "プラグインを検索してインストール", ko: "플러그인 검색 및 설치",
                    de: "Plugin suchen & installieren", es: "Buscar e instalar plugin",
                    fr: "Rechercher et installer une extension", ru: "Поиск и установка плагина", ptBR: "Pesquisar e instalar plugin", ar: "البحث عن ملحق وتثبيته", it: "Cerca e installa plugin", hi: "प्लगइन खोजें और इंस्टॉल करें", id: "Cari & pasang plugin"
                ))
                .font(.title2.weight(.semibold))
                Text(Self.localized(
                    zhHans: "输入插件包名、GitHub 仓库链接或选择本地目录，Nola 会自动检索、下载并安装兼容插件，无需额外安装外部 CLI。",
                    zhHant: "輸入外掛套件名稱、GitHub 儲存庫連結或選擇本機目錄，Nola 會自動檢索、下載並安裝相容外掛，無需額外安裝外部 CLI。",
                    en: "Enter a package name, GitHub repository URL, or local folder. Nola automatically searches, downloads, and installs compatible plugins without any external CLI.",
                    ja: "パッケージ名、GitHub リポジトリ URL、またはローカルフォルダを入力すると、Nola が自動で検索・ダウンロードしてインストールします（外部 CLI 不要）。",
                    ko: "패키지 이름, GitHub 저장소 URL 또는 로컬 폴더를 입력하면 Nola가 자동으로 검색·다운로드하여 설치합니다(외부 CLI 불필요).",
                    de: "Paketnamen, GitHub-URL oder lokalen Ordner eingeben. Nola sucht, lädt und installiert kompatible Plugins automatisch ohne externe CLI.",
                    es: "Introduce un nombre de paquete, URL de GitHub o carpeta local. Nola busca, descarga e instala plugins compatibles automáticamente sin CLI externa.",
                    fr: "Saisissez un nom de paquet, une URL GitHub ou un dossier local. Nola recherche, télécharge et installe automatiquement les extensions compatibles sans CLI externe.",
                    ru: "Введите имя пакета, URL репозитория GitHub или локальную папку. Nola автоматически найдёт, скачает и установит совместимый плагин без внешнего CLI.",
                    ptBR: "Digite o nome do pacote, a URL do repositório GitHub ou uma pasta local. O Nola pesquisa, baixa e instala plugins compatíveis automaticamente sem CLI externa.",
                    ar: "أدخل اسم الحزمة أو رابط مستودع GitHub أو مجلدًا محليًا. يبحث Nola عن الإضافات المتوافقة ويحمّلها ويثبّتها تلقائيًا دون الحاجة لأي CLI خارجي.",
                    it: "Inserisci un nome pacchetto, un URL repository GitHub o una cartella locale. Nola cerca, scarica e installa automaticamente i plugin compatibili senza CLI esterna.",
                    hi: "पैकेज नाम, GitHub रिपॉजिटरी URL या स्थानीय फ़ोल्डर दर्ज करें। Nola बिना किसी बाहरी CLI के संगत प्लगइन स्वतः खोजकर डाउनलोड और इंस्टॉल करता है।",
                    id: "Masukkan nama paket, URL repositori GitHub, atau folder lokal. Nola otomatis mencari, mengunduh, dan memasang plugin yang kompatibel tanpa CLI eksternal."
                ))
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }

            VStack(alignment: .leading, spacing: 6) {
                let sourceLabel = Self.localized(
                    zhHans: "插件名称、仓库地址或本地路径", zhHant: "外掛名稱、儲存庫位址或本機路徑",
                    en: "Plugin name, repository URL, or local path",
                    ja: "プラグイン名、リポジトリ URL、またはローカルパス", ko: "플러그인 이름, 저장소 URL 또는 로컬 경로",
                    de: "Plugin-Name, Repository-URL oder lokaler Pfad", es: "Nombre del plugin, URL o ruta local",
                    fr: "Nom du plugin, URL du dépôt ou chemin local", ru: "Имя плагина, URL или локальный путь", ptBR: "Nome do plugin, URL do repositório ou caminho local", ar: "اسم الإضافة أو عنوان URL للمستودع أو المسار المحلي", it: "Nome del plugin, URL del repository o percorso locale", hi: "प्लगइन नाम, रिपॉजिटरी URL या स्थानीय पथ", id: "Nama plugin, URL repositori, atau jalur lokal"
                )
                Text(sourceLabel).font(.headline)
                HStack(spacing: 8) {
                    TextField(
                        sourceLabel,
                        text: $source,
                        prompt: Text(verbatim: "@scope/plugin · https://github.com/org/plugin · /path/to/plugin")
                    )
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("workspace.plugins.source")
                    Button(String(localized: "Choose Folder")) {
                        let panel = NSOpenPanel()
                        panel.canChooseDirectories = true
                        panel.canChooseFiles = false
                        panel.allowsMultipleSelection = false
                        if panel.runModal() == .OK, let folder = panel.url { source = folder.path }
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
            }

            LabeledContent(Self.localized(
                zhHans: "兼容格式", zhHant: "相容格式", en: "Plugin format",
                ja: "プラグイン形式", ko: "플러그인 형식",
                de: "Plugin-Format", es: "Formato de plugin",
                fr: "Format d’extension", ru: "Формат плагина", ptBR: "Formato do plugin", ar: "تنسيق الإضافة", it: "Formato del plugin", hi: "प्लगइन फ़ॉर्मैट", id: "Format plugin"
            )) {
                Picker(String(localized: "Runtime"), selection: Binding(get: { destination ?? Self.autoDestinationID }, set: { destination = $0 })) {
                    Text(verbatim: Self.localized(
                        zhHans: "自动识别（推荐）", zhHant: "自動識別（推薦）", en: "Auto-detect (Recommended)",
                        ja: "自動検出（推奨）", ko: "자동 감지(권장)",
                        de: "Automatisch erkennen (Empfohlen)", es: "Detección automática (Recomendado)",
                        fr: "Détection automatique (Recommandé)", ru: "Автоопределение (рекомендуется)",
                        ptBR: "Detecção automática (Recomendado)", ar: "اكتشاف تلقائي (موصى به)",
                        it: "Rilevamento automatico (Consigliato)", hi: "स्वतः पहचानें (अनुशंसित)", id: "Deteksi otomatis (Disarankan)"
                    )).tag(Self.autoDestinationID)
                    ForEach(profiles) { Text(verbatim: $0.title).tag($0.id) }
                }
                .labelsHidden()
                .fixedSize()
                .accessibilityIdentifier("workspace.plugins.destination")
            }

            if let error = selected?.error {
                Text(verbatim: error).font(.callout).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
            }
            if let failure {
                Text(verbatim: failure).font(.callout).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
            }

            if updating {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(Self.localized(
                        zhHans: "正在检索、下载并安装插件及依赖，请稍候…",
                        zhHant: "正在檢索、下載並安裝外掛與相依套件，請稍候…",
                        en: "Searching, downloading, and installing plugin & dependencies…",
                        ja: "プラグインと依存関係を検索・ダウンロード・インストール中…",
                        ko: "플러그인 및 종속성을 검색·다운로드·설치하는 중…",
                        de: "Plugin und Abhängigkeiten werden gesucht, geladen und installiert…",
                        es: "Buscando, descargando e instalando el plugin y sus dependencias…",
                        fr: "Recherche, téléchargement et installation de l’extension et de ses dépendances…",
                        ru: "Поиск, загрузка и установка плагина и зависимостей…", ptBR: "Pesquisando, baixando e instalando plugin e dependências…", ar: "جارٍ البحث عن الإضافة والتبعيات وتنزيلها وتثبيتها…", it: "Ricerca, download e installazione di plugin e dipendenze…", hi: "प्लगइन और डिपेंडेंसी खोज रहा है, डाउनलोड कर रहा है और इंस्टॉल कर रहा है…", id: "Mencari, mengunduh, dan memasang plugin & dependensi…"
                    ))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                }
            } else {
                MacInlineNotice(
                    message: String(localized: "This package can run code on your Mac."),
                    kind: .warning
                )
            }

            HStack {
                Spacer()
                Button(String(localized: "Cancel"), action: cancel)
                    .buttonStyle(MacActionButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("workspace.plugins.cancelAdd")
                Button(updating
                    ? Self.localized(
                        zhHans: "正在检索并安装…", zhHant: "正在檢索並安裝…", en: "Installing…",
                        ja: "インストール中…", ko: "설치 중…",
                        de: "Wird installiert…", es: "Instalando…",
                        fr: "Installation…", ru: "Установка…", ptBR: "Instalando…", ar: "جارٍ التثبيت…", it: "Installazione…", hi: "इंस्टॉल हो रहा है…", id: "Menginstal…"
                    )
                    : Self.localized(
                        zhHans: "检索并安装", zhHant: "檢索並安裝", en: "Search & install",
                        ja: "検索してインストール", ko: "검색 및 설치",
                        de: "Suchen & installieren", es: "Buscar e instalar",
                        fr: "Rechercher et installer", ru: "Найти и установить", ptBR: "Pesquisar e instalar", ar: "البحث والتثبيت", it: "Cerca e installa", hi: "खोजें और इंस्टॉल करें", id: "Cari & pasang"
                    )
                ) {
                    if let selected { install(selected, installableSource) }
                }
                .buttonStyle(.nolaProminent)
                .keyboardShortcut(.defaultAction)
                .disabled(installableSource.isEmpty || selected?.available != true || selected?.error != nil)
                .accessibilityIdentifier("workspace.plugins.confirmInstall")
            }
        }
        .disabled(updating)
        .interactiveDismissDisabled(updating)
        .padding(24)
        .frame(width: 480)
        .background(MacDesignColor.canvas)
    }

}

struct MacPluginConfigurationSheet: View {
    let pluginID: String
    var fallbackTitle: String? = nil
    let port: MacApplicationPort
    var openPage: ((MacDesktopPluginPage) -> Void)? = nil
    let saved: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var config: MacPluginConfiguration?
    @State private var values: [String: AppleCoreJSONValue] = [:]
    @State private var failure: String?
    @State private var saving = false

    private static func localized(
        zhHans: String, zhHant: String, en: String, ja: String, ko: String,
        de: String, es: String, fr: String, ru: String,
        ptBR: String, ar: String, it: String, hi: String, id: String
    ) -> String {
        let lang = Locale.preferredLanguages.first?.lowercased() ?? "en"
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return zhHant }
        if lang.hasPrefix("zh") { return zhHans }
        if lang.hasPrefix("ja") { return ja }
        if lang.hasPrefix("ko") { return ko }
        if lang.hasPrefix("de") { return de }
        if lang.hasPrefix("es") { return es }
        if lang.hasPrefix("fr") { return fr }
        if lang.hasPrefix("ru") { return ru }
        if lang.hasPrefix("pt") { return ptBR }
        if lang.hasPrefix("ar") { return ar }
        if lang.hasPrefix("it") { return it }
        if lang.hasPrefix("hi") { return hi }
        if lang.hasPrefix("id") || lang.hasPrefix("in") { return id }
        return en
    }

    private var hasEditableConfiguration: Bool {
        guard let config else { return false }
        return !config.settings.isEmpty || !config.providers.isEmpty || !config.data_sources.isEmpty
    }

    var body: some View {
        let displayTitle = config?.plugin?.name?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            ? (config?.plugin?.name ?? pluginID)
            : (fallbackTitle ?? pluginID)
        let runtimeBadge: String? = switch config?.plugin?.runtime?.lowercased() {
        case "nola": "Nola"
        case "dsh": "DeepSeek Harness"
        case "pi": "Pi"
        default: config?.plugin?.runtime
        }
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .center, spacing: 8) {
                Text(verbatim: displayTitle).font(.title2.bold())
                if let version = config?.plugin?.version, !version.isEmpty {
                    Text(verbatim: "v" + version).font(.callout.monospacedDigit()).foregroundStyle(.secondary)
                }
                if let runtimeBadge {
                    Text(verbatim: runtimeBadge)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 8).padding(.vertical, 2)
                        .background(MacDesignColor.subtleFill, in: Capsule())
                }
                Spacer(minLength: 0)
            }
            if let config {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if config.mcp_paused_for_config == true {
                            MacInlineNotice(
                                message: Self.localized(
                                    zhHans: "待配置 · MCP 已暂停。请先填写下方必填配置并应用，以启动该插件的 MCP 服务。",
                                    zhHant: "待設定 · MCP 已暫停。請先填寫下方必填設定並套用，以啟動此外掛的 MCP 服務。",
                                    en: "Setup required · MCP paused. Complete and apply the required configuration below to start this plugin's MCP servers.",
                                    ja: "要設定・MCP 一時停止中。下の必須設定を入力して適用すると MCP サーバーが起動します。",
                                    ko: "설정 필요 · MCP 일시 중지됨. 아래 필수 설정을 입력하고 적용하면 MCP 서버가 시작됩니다.",
                                    de: "Einrichtung nötig · MCP pausiert. Fülle die erforderlichen Felder unten aus, um die MCP-Server zu starten.",
                                    es: "Configuración pendiente · MCP en pausa. Completa y aplica los campos obligatorios para iniciar los servidores MCP.",
                                    fr: "Configuration requise · MCP en pause. Remplissez et appliquez les champs requis ci-dessous pour démarrer les serveurs MCP.",
                                    ru: "Требуется настройка · MCP на паузе. Заполните и примените обязательные поля ниже, чтобы запустить MCP-серверы.", ptBR: "Configuração necessária · MCP pausado. Conclua e aplique a configuração obrigatória abaixo para iniciar os servidores MCP deste plugin.", ar: "الإعداد مطلوب · تم إيقاف MCP مؤقتاً. أكمل الإعداد المطلوب أدناه وطبّقه لبدء خوادم MCP الخاصة بهذه الإضافة.", it: "Configurazione richiesta · MCP in pausa. Completa e applica la configurazione richiesta di seguito per avviare i server MCP di questo plugin.", hi: "सेटअप आवश्यक है · MCP रोका गया। इस प्लगइन के MCP सर्वर शुरू करने के लिए नीचे दिया आवश्यक कॉन्फ़िगरेशन पूरा करें और लागू करें।", id: "Pengaturan diperlukan · MCP dijeda. Lengkapi dan terapkan konfigurasi yang diperlukan di bawah ini untuk menjalankan server MCP plugin ini."
                                ),
                                kind: .warning
                            )
                        }
                        if let hooksCount = config.hooks_count, hooksCount > 0 {
                            VStack(alignment: .leading, spacing: 6) {
                                Text(verbatim: "Hooks · \(hooksCount)").font(.headline)
                                Text(verbatim: config.hooks_active == true
                                    ? Self.localized(
                                        zhHans: "插件生命周期 Hook 已激活。", zhHant: "外掛生命週期 Hook 已啟用。",
                                        en: "Plugin lifecycle hooks are active.",
                                        ja: "プラグインのライフサイクル Hook は有効です。", ko: "플러그인 수명 주기 Hook이 활성화되었습니다.",
                                        de: "Plugin-Lifecycle-Hooks sind aktiv.", es: "Los hooks de ciclo de vida del plugin están activos.",
                                        fr: "Les hooks de cycle de vie de l’extension sont actifs.", ru: "Хуки жизненного цикла плагина активны.", ptBR: "Os hooks de ciclo de vida do plugin estão ativos.", ar: "خطافات دورة حياة الإضافة نشطة.", it: "Gli hook del ciclo di vita del plugin sono attivi.", hi: "प्लगइन लाइफसाइकल Hook सक्रिय हैं।", id: "Hook siklus hidup plugin aktif."
                                    )
                                    : Self.localized(
                                        zhHans: "请在「设置 → 生命周期 Hook」中启用插件 Hook 以生效。",
                                        zhHant: "請在「設定 → 生命週期 Hook」中啟用外掛 Hook 以生效。",
                                        en: "Enable plugin hooks in Settings → Lifecycle Hooks to activate.",
                                        ja: "設定 → ライフサイクル Hook でプラグイン Hook を有効化してください。",
                                        ko: "설정 → 수명 주기 Hook에서 플러그인 Hook을 활성화하세요.",
                                        de: "Aktiviere Plugin-Hooks unter Einstellungen → Lifecycle-Hooks.",
                                        es: "Activa los hooks de plugins en Ajustes → Hooks de ciclo de vida.",
                                        fr: "Activez les hooks d’extension dans Paramètres → Hooks de cycle de vie.",
                                        ru: "Включите хуки плагинов в Настройки → Хуки жизненного цикла.", ptBR: "Ative os hooks de plugin em Configurações → Hooks do ciclo de vida para ativar.", ar: "فعّل خطافات الإضافات في الإعدادات ← خطافات دورة الحياة للتنشيط.", it: "Attiva gli hook dei plugin in Impostazioni → Hook del ciclo di vita per attivare.", hi: "सक्रिय करने के लिए सेटिंग्स → लाइफसाइकल Hooks में प्लगइन Hooks सक्षम करें।", id: "Aktifkan hook plugin di Pengaturan → Hook Siklus Hidup untuk mengaktifkan."
                                    )
                                )
                                .font(.callout)
                                .foregroundStyle(config.hooks_active == true ? MacDesignColor.success : .secondary)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(14)
                            .macPanel(cornerRadius: 12)
                        }
                        if let pages = config.pages, !pages.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                Text(Self.localized(
                                    zhHans: "插件界面", zhHant: "外掛介面", en: "Plugin UI", ja: "プラグイン UI", ko: "플러그인 UI",
                                    de: "Plugin-Oberfläche", es: "Interfaz del plugin", fr: "Interface d’extension", ru: "Интерфейс плагина", ptBR: "UI do plugin", ar: "واجهة الإضافة", it: "UI del plugin", hi: "प्लगइन UI", id: "UI Plugin"
                                )).font(.headline)
                                ForEach(pages) { page in
                                    HStack {
                                        Label(page.title, systemImage: "macwindow").font(.body)
                                        Spacer(minLength: 8)
                                        if let openPage {
                                            Button(Self.localized(
                                                zhHans: "打开界面", zhHant: "開啟介面", en: "Open UI", ja: "UI を開く", ko: "UI 열기",
                                                de: "UI öffnen", es: "Abrir interfaz", fr: "Ouvrir l’interface", ru: "Открыть UI", ptBR: "Abrir UI", ar: "فتح الواجهة", it: "Apri UI", hi: "UI खोलें", id: "Buka UI"
                                            )) {
                                                openPage(MacDesktopPluginPage(id: page.id, title: page.title, package: displayTitle))
                                            }
                                            .buttonStyle(.nolaProminent)
                                        }
                                    }
                                    .padding(12)
                                    .macPanel(cornerRadius: 10)
                                }
                            }
                        }
                        if let skills = config.skills, !skills.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                Text(String(localized: "Skills")).font(.headline)
                                VStack(alignment: .leading, spacing: 8) {
                                    ForEach(skills) { skill in
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(verbatim: skill.name).font(.body.weight(.medium))
                                            if let desc = skill.description, !desc.isEmpty {
                                                Text(verbatim: desc).font(.callout).foregroundStyle(.secondary)
                                            }
                                        }
                                    }
                                }
                                .frame(maxWidth: .infinity, alignment: .leading).padding(14).macPanel(cornerRadius: 12)
                            }
                        }
                        let targets = config.providers + config.data_sources + (config.mcp_servers ?? [])
                        if !targets.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                ForEach(targets.indices, id: \.self) { i in
                                    let target = targets[i]
                                    Text(verbatim: target.name).font(.headline)
                                    Text(verbatim: target.endpoint ?? target.location ?? target.target ?? "")
                                        .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading).padding(14).macPanel(cornerRadius: 12)
                        }
                        if !config.requires.isEmpty { Text(verbatim: config.requires.joined(separator: " · ")) }
                        ForEach(config.settings, id: \.key) { field in
                            control(field, stored: config.stored.contains(field.key))
                        }
                        if !hasEditableConfiguration && (config.pages?.isEmpty ?? true) && (config.skills?.isEmpty ?? true) && targets.isEmpty {
                            Text(Self.localized(
                                zhHans: "该插件无需额外配置，启用后即可在对话中自动使用。",
                                zhHant: "此外掛無需額外設定，啟用後即可在對話中自動使用。",
                                en: "This plugin requires no extra configuration and is ready to use when enabled.",
                                ja: "このプラグインは追加設定不要で、有効化すればそのまま利用できます。",
                                ko: "이 플러그인은 추가 설정이 필요 없으며 활성화하면 바로 사용할 수 있습니다.",
                                de: "Dieses Plugin benötigt keine zusätzliche Konfiguration und ist sofort einsatzbereit.",
                                es: "Este plugin no requiere configuración adicional y está listo para usarse al activarlo.",
                                fr: "Cette extension ne nécessite aucune configuration supplémentaire et est prête dès son activation.",
                                ru: "Этому плагину не требуется дополнительная настройка — он готов к работе сразу после включения.", ptBR: "Este plugin não requer configuração extra e fica pronto para uso ao ser ativado.", ar: "لا يتطلب هذا المكوّن الإضافي أي إعدادات إضافية وهو جاهز للاستخدام عند تفعيله.", it: "Questo plugin non richiede configurazioni aggiuntive ed è pronto all'uso una volta abilitato.", hi: "इस प्लगइन को किसी अतिरिक्त कॉन्फ़िगरेशन की आवश्यकता नहीं है और सक्षम होने पर यह उपयोग के लिए तैयार है।", id: "Plugin ini tidak memerlukan konfigurasi tambahan dan siap digunakan saat diaktifkan."
                            ))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        }
                    }.padding(4)
                }
                if hasEditableConfiguration {
                    Text(String(localized: "plugin_bundle_notice"))
                        .foregroundStyle(.secondary)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else if failure == nil { ProgressView() }
            if let failure { Text(verbatim: failure).foregroundStyle(MacDesignColor.danger).textSelection(.enabled) }
            HStack {
                Spacer()
                Button(hasEditableConfiguration ? String(localized: "Cancel") : String(localized: "Done")) { dismiss() }
                    .keyboardShortcut(.cancelAction).disabled(saving)
                if hasEditableConfiguration {
                    Button(String(localized: "plugin_bundle_apply")) {
                        guard let config else { return }
                        saving = true
                        Task { await request(revision: config.revision) }
                    }.buttonStyle(.nolaProminent).disabled(config == nil || saving)
                }
            }
        }
        .padding(24).frame(width: 520, height: 540)
        .interactiveDismissDisabled(saving)
        .task { await request(revision: nil) }
    }

    @ViewBuilder
    private func control(_ field: MacPluginConfiguration.Field, stored: Bool) -> some View {
        let key = field.key
        let title = (field.label ?? key) + (field.required == true ? " *" : "")
        let binding = Binding(get: { values[key]?.journalString ?? "" }, set: { values[key] = .string($0) })
        switch field.type {
        case "boolean":
            Toggle(title, isOn: Binding(get: { values[key]?.journalBool ?? false }, set: { values[key] = .bool($0) }))
        case "select":
            Picker(title, selection: binding) {
                Text("—").tag("")
                ForEach(field.options ?? [], id: \.self) { Text(verbatim: $0).tag($0) }
            }
        default:
            VStack(alignment: .leading) {
                Text(verbatim: title)
                if field.type == "secret" {
                    SecureField(stored ? String(localized: "plugin_bundle_stored") : "", text: binding)
                } else {
                    TextField(String(), text: binding).accessibilityLabel(title)
                }
            }.textFieldStyle(.roundedBorder)
        }
    }

    private func request(revision: String?) async {
        defer { saving = false }
        do {
            let result = try await Task.detached { [port, pluginID, values] in
                try port.pluginConfiguration(pluginID, revision: revision, values: values)
            }.value
            config = result
            values = result.values
            if revision != nil { saved(); dismiss() }
        } catch { failure = error.localizedDescription }
    }
}

struct MacPluginOrigin: View {
    let resourceID: String
    @State private var showing = false

    var body: some View {
        let parts = resourceID.replacingOccurrences(of: "managed-mcp:plugin:", with: "plugin:").split(separator: ":")
        if parts.count >= 3, parts[0] == "plugin" {
            let id = String(parts[1])
            Button { showing = true } label: {
                Label(id, systemImage: "puzzlepiece.extension").font(.caption).lineLimit(1)
            }
            .help(String(localized: "plugin_bundle_setup"))
            .sheet(isPresented: $showing) {
                MacPluginConfigurationSheet(pluginID: id, port: .shared) {
                    NotificationCenter.default.post(name: .macDesktopPluginsChanged, object: nil)
                }
            }
        }
    }
}
