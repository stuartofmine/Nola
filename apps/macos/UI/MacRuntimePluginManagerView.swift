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
            MacPluginConfigurationSheet(pluginID: package.id, port: .shared, saved: refresh)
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
                  primaryButton: .destructive(Text(String(localized: "Remove"))) { mutate(item.profile, action: "remove", source: item.package.source) },
                  secondaryButton: .cancel())
        }
    }

    private func packageRow(_ package: Package, in profile: Profile) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: package.pages.isEmpty ? "puzzlepiece.extension" : "rectangle.on.rectangle")
                .foregroundStyle(.secondary).frame(width: 24, height: 30)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                if package.pages.isEmpty {
                    Text(verbatim: package.source).font(.headline).textSelection(.enabled)
                    Text(verbatim: profile.title).font(.caption).foregroundStyle(.secondary)
                } else {
                    ForEach(package.pages) { page in
                        Button {
                            openPage(MacDesktopPluginPage(id: page.id, title: page.title, package: package.source))
                        } label: {
                            Text(verbatim: page.title).font(.headline).lineLimit(2)
                                .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                                .padding(.horizontal, 6).contentShape(Rectangle())
                        }
                        .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: false))
                        .accessibilityIdentifier("workspace.plugins.open." + page.id)
                    }
                    Text(verbatim: package.source + " · " + profile.title)
                        .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                        .padding(.horizontal, 6)
                }
            }
            Spacer(minLength: 0)
            if package.configurable == true {
                Button(String(localized: "plugin_bundle_setup")) { configuring = package }
                    .disabled(updating || package.enabled == false)
            }
            if let enabled = package.enabled, let id = package.pluginID {
                Toggle(String(localized: "plugin_bundle_enabled"), isOn: Binding(
                    get: { enabled },
                    set: { mutate(profile, action: $0 ? "enable" : "disable", source: id) }))
                    .toggleStyle(.switch).labelsHidden().disabled(updating)
            }
            Menu {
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
        NotificationCenter.default.post(name: .macDesktopPluginsChanged, object: nil)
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
    private var selected: Profile? {
        profiles.first { $0.id == destination } ?? profiles.first { $0.available && $0.error == nil } ?? profiles.first
    }
    private var installableSource: String { source.trimmingCharacters(in: .whitespacesAndNewlines) }

    private static func localized(
        zhHans: String, zhHant: String, en: String, ja: String, ko: String,
        de: String, es: String, fr: String, ru: String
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
        return en
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(Self.localized(
                    zhHans: "检索并安装插件", zhHant: "檢索並安裝外掛", en: "Search & install plugin",
                    ja: "プラグインを検索してインストール", ko: "플러그인 검색 및 설치",
                    de: "Plugin suchen & installieren", es: "Buscar e instalar plugin",
                    fr: "Rechercher et installer une extension", ru: "Поиск и установка плагина"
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
                    ru: "Введите имя пакета, URL репозитория GitHub или локальную папку. Nola автоматически найдёт, скачает и установит совместимый плагин без внешнего CLI."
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
                    fr: "Nom du plugin, URL du dépôt ou chemin local", ru: "Имя плагина, URL или локальный путь"
                )
                Text(sourceLabel).font(.headline)
                HStack(spacing: 8) {
                    TextField(
                        sourceLabel,
                        text: $source,
                        prompt: Text(verbatim: "dsh-ppt · @scope/package · https://github.com/org/repo")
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
                fr: "Format d’extension", ru: "Формат плагина"
            )) {
                Picker(String(localized: "Runtime"), selection: Binding(get: { selected?.id ?? "" }, set: { destination = $0 })) {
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
                        ru: "Поиск, загрузка и установка плагина и зависимостей…"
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
                        fr: "Installation…", ru: "Установка…"
                    )
                    : Self.localized(
                        zhHans: "检索并安装", zhHant: "檢索並安裝", en: "Search & install",
                        ja: "検索してインストール", ko: "검색 및 설치",
                        de: "Suchen & installieren", es: "Buscar e instalar",
                        fr: "Rechercher et installer", ru: "Найти и установить"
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
    let port: MacApplicationPort
    let saved: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var config: MacPluginConfiguration?
    @State private var values: [String: AppleCoreJSONValue] = [:]
    @State private var failure: String?
    @State private var saving = false

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(String(localized: "plugin_bundle_setup") + " · " + pluginID).font(.title2.bold())
            if let config {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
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
                        Text(String(localized: "plugin_bundle_notice")).foregroundStyle(.secondary).font(.callout)
                    }.padding(4)
                }
            } else if failure == nil { ProgressView() }
            if let failure { Text(verbatim: failure).foregroundStyle(MacDesignColor.danger).textSelection(.enabled) }
            HStack {
                Spacer()
                Button(String(localized: "Cancel")) { dismiss() }.keyboardShortcut(.cancelAction).disabled(saving)
                Button(String(localized: "plugin_bundle_apply")) {
                    guard let config else { return }
                    saving = true
                    Task { await request(revision: config.revision) }
                }.buttonStyle(.nolaProminent).disabled(config == nil || saving)
            }
        }
        .padding(24).frame(width: 500, height: 520)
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
