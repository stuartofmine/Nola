// SPDX-License-Identifier: Apache-2.0
import SwiftUI

enum IOSWorkspaceDestination: String, CaseIterable, Identifiable, Hashable {
    case knowledge, sources, memory, plans, records, models, settings
    var id: String { rawValue }
    init?(page: Int) {
        switch page { case 0: self = .sources; case 1: self = .memory; case 2: self = .plans; case 3: self = .records; default: return nil }
    }
    var title: String {
        self == .knowledge
            ? NSLocalizedString("information.knowledge", value: "Knowledge points", comment: "Information destination")
            : NSLocalizedString("workspace.\(rawValue)", comment: "Workspace destination")
    }
    var informationTitle: String {
        switch self {
        case .sources: NSLocalizedString("data_sources.title", value: "Data Sources", comment: "Information destination")
        case .memory: NSLocalizedString("information.memory", value: "Long-term memory", comment: "Information destination")
        case .records: NSLocalizedString("information.activity", value: "Activity", comment: "Information destination")
        default: title
        }
    }
    var informationDetail: String {
        switch self {
        case .knowledge: NSLocalizedString("information.knowledge.detail", value: "Conversation insights, with their sources preserved", comment: "Information entry detail")
        case .sources: NSLocalizedString("information.sources.detail", value: "Documents, connections, and access policies", comment: "Information entry detail")
        case .memory: NSLocalizedString("information.memory.detail", value: "Categories, evidence, and confidence", comment: "Information entry detail")
        case .plans: NSLocalizedString("information.plans.detail", value: "Schedules, status, and run history", comment: "Information entry detail")
        case .records: NSLocalizedString("information.activity.detail", value: "Items needing a response and execution records", comment: "Information entry detail")
        default: ""
        }
    }
    var iconAsset: String {
        switch self { case .knowledge: "nola-file"; case .sources: "nola-folder"; case .memory: "nola-person"; case .plans: "nola-calendar"; case .records: "nola-clock"; case .models: "nola-models"; case .settings: "nola-settings" }
    }
    var symbol: String {
        switch self { case .knowledge: "lightbulb"; case .sources: "folder"; case .memory: "brain"; case .plans: "calendar"; case .records: "bell"; case .models: "cpu"; case .settings: "gearshape" }
    }
}

struct IOSWorkspaceManagementContent: View {
    let destination: IOSWorkspaceDestination
    var initialDirectory: [IOSConversationDirectoryEntry]? = nil
    var notificationKey: String? = nil
    var notificationRequestID: UUID? = nil
    var onModelConfigured: ((ModelInfo) -> Void)? = nil

    var body: some View {
        Group {
            switch destination {
            case .knowledge: IOSKnowledgePointsView(initialDirectory: initialDirectory)
            case .sources: DataSourcesView()
            case .memory: PersonalIntelligenceDashboardView(embedded: true)
            case .plans: ScheduledActionsView(embedded: true)
            case .records:
                if notificationKey != nil || notificationRequestID != nil {
                    NotificationCenterView(initialDeepLinkKey: notificationKey, ownsNavigationStack: false, deepLinkRequestID: notificationRequestID)
                } else {
                    IOSConversationActivityView()
                }
            case .models: ModelsView(ownsNavigationStack: false, onConfigured: onModelConfigured)
            case .settings: SettingsView(ownsNavigationStack: false)
            }
        }
        .navigationTitle(destination.informationTitle)
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct IOSWorkspaceManagementSheet: View {
    let destination: IOSWorkspaceDestination
    let notificationKey: String?
    var onModelConfigured: ((ModelInfo) -> Void)? = nil
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Group {
            if destination == .models {
                ModelsView(onConfigured: onModelConfigured)
            } else {
                NavigationStack {
                    IOSWorkspaceManagementContent(destination: destination, notificationKey: notificationKey, onModelConfigured: onModelConfigured)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button(L10n.close) { dismiss() }.frame(minHeight: 44).accessibilityIdentifier("workspace.management.close")
                            }
                        }
                }
            }
        }
        .presentationDragIndicator(.visible)
    }
}

struct IOSInformationNavigationRequest: Identifiable, Equatable {
    let id = UUID()
    let destination: IOSWorkspaceDestination
    var notificationKey: String? = nil
}

// MARK: - Monochrome Obsidian / Porcelain Hub Design Helpers

enum IOSHubPalette {
    static func canvas(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(red: 9 / 255, green: 9 / 255, blue: 11 / 255) : Color(red: 246 / 255, green: 246 / 255, blue: 247 / 255)
    }
    static func primaryText(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(red: 244 / 255, green: 244 / 255, blue: 245 / 255) : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255)
    }
    static func secondaryText(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(red: 161 / 255, green: 161 / 255, blue: 170 / 255) : Color(red: 113 / 255, green: 113 / 255, blue: 122 / 255)
    }
    static func tertiaryText(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(red: 113 / 255, green: 113 / 255, blue: 122 / 255) : Color(red: 161 / 255, green: 161 / 255, blue: 170 / 255)
    }
    static func hairline(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.09) : Color.black.opacity(0.07)
    }
    static func nestedFill(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.035) : Color.black.opacity(0.025)
    }
    static func nestedBorder(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.06)
    }
    static func tagFill(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.06)
    }
    static func activePillFill(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.14) : Color.white.opacity(0.96)
    }
    static let greenDot = Color(red: 34 / 255, green: 197 / 255, blue: 94 / 255)
    static let amberDot = Color(red: 245 / 255, green: 158 / 255, blue: 11 / 255)
    static let redDot = Color(red: 239 / 255, green: 68 / 255, blue: 68 / 255)
    static func amberText(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(red: 251 / 255, green: 191 / 255, blue: 36 / 255) : Color(red: 180 / 255, green: 83 / 255, blue: 9 / 255)
    }
    static func amberBorder(_ scheme: ColorScheme) -> Color {
        amberDot.opacity(scheme == .dark ? 0.34 : 0.38)
    }
}

struct IOSHubGlassModifier<S: InsettableShape>: ViewModifier {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    let shape: S
    let accentBorder: Color?
    let showShadow: Bool

    func body(content: Content) -> some View {
        let border = accentBorder ?? (colorScheme == .dark ? Color.white.opacity(0.105) : Color.black.opacity(0.075))
        if reduceTransparency {
            content
                .background {
                    shape.fill(colorScheme == .dark ? Color(red: 22 / 255, green: 22 / 255, blue: 26 / 255) : Color.white)
                }
                .overlay { shape.strokeBorder(border, lineWidth: 0.75).allowsHitTesting(false) }
        } else {
            content
                .background {
                    if colorScheme == .dark {
                        shape.fill(
                            LinearGradient(
                                colors: [Color.white.opacity(0.055), Color.white.opacity(0.022)],
                                startPoint: .top,
                                endPoint: .bottom
                            )
                        )
                    } else {
                        shape.fill(Color.white.opacity(0.88))
                    }
                }
                .overlay {
                    shape.strokeBorder(border, lineWidth: 0.75).allowsHitTesting(false)
                }
                .shadow(
                    color: showShadow ? Color.black.opacity(colorScheme == .dark ? 0.28 : 0.04) : .clear,
                    radius: showShadow ? (colorScheme == .dark ? 12 : 8) : 0,
                    x: 0,
                    y: showShadow ? (colorScheme == .dark ? 5 : 2) : 0
                )
        }
    }
}

extension View {
    func hubGlass<S: InsettableShape>(in shape: S, accentBorder: Color? = nil, showShadow: Bool = true) -> some View {
        modifier(IOSHubGlassModifier(shape: shape, accentBorder: accentBorder, showShadow: showShadow))
    }
}

struct IOSHubSectionHeader: View {
    @Environment(\.colorScheme) private var colorScheme
    let title: String
    var dotColor: Color? = nil

    var body: some View {
        HStack(spacing: 7) {
            Circle()
                .fill(dotColor ?? IOSHubPalette.secondaryText(colorScheme))
                .frame(width: 6.5, height: 6.5)
                .accessibilityHidden(true)
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 4)
        .padding(.top, 4)
        .accessibilityAddTraits(.isHeader)
    }
}

private enum IOSHubL10n {
    private static var langIndex: Int {
        let lang = (Locale.preferredLanguages.first ?? "en").lowercased()
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") || lang.hasPrefix("zh-mo") { return 1 }
        if lang.hasPrefix("zh") { return 0 }
        if lang.hasPrefix("ja") { return 3 }
        if lang.hasPrefix("ko") { return 4 }
        if lang.hasPrefix("de") { return 5 }
        if lang.hasPrefix("es") { return 6 }
        if lang.hasPrefix("fr") { return 7 }
        if lang.hasPrefix("ru") { return 8 }
        return 2
    }

    static func text(_ zhHans: String, _ zhHant: String, _ en: String, _ ja: String, _ ko: String, _ de: String, _ es: String, _ fr: String, _ ru: String) -> String {
        let table = [zhHans, zhHant, en, ja, ko, de, es, fr, ru]
        return table[langIndex]
    }

    // Information Hub
    static var searchPlaceholder: String {
        text("搜索数据源、记忆、知识点...", "搜尋資料來源、記憶、知識點...", "Search sources, memory, knowledge...", "データソース・記憶・知識を検索...", "데이터 소스, 기억, 지식 검색...", "Quellen, Erinnerungen, Wissen suchen...", "Buscar fuentes, memoria, conocimiento...", "Rechercher sources, mémoire, savoirs...", "Поиск источников, памяти, знаний...")
    }
    static var addDataSource: String {
        text("添加数据源", "新增資料來源", "Add Data Source", "データソースを追加", "데이터 소스 추가", "Datenquelle hinzufügen", "Añadir fuente de datos", "Ajouter une source", "Добавить источник")
    }
    static var openMemory: String {
        text("打开长期记忆", "開啟長期記憶", "Open Long-term Memory", "長期記憶を開く", "장기 기억 열기", "Langzeitgedächtnis öffnen", "Abrir memoria a largo plazo", "Ouvrir la mémoire", "Открыть память")
    }
    static var sourcesAndConnections: String {
        text("数据源与连接", "資料來源與連線", "Data Sources & Connections", "データソースと接続", "데이터 소스 및 연결", "Datenquellen & Verbindungen", "Fuentes y conexiones", "Sources et connexions", "Источники и подключения")
    }
    static func connectedCount(_ n: Int) -> String {
        String(format: text("%d 个已连接", "%d 個已連線", "%d connected", "%d 件接続済み", "%d개 연결됨", "%d verbunden", "%d conectadas", "%d connectées", "Подключено: %d"), n)
    }
    static var pairHostTitle: String {
        text("配对宿主机", "配對宿主持端", "Pair Execution Host", "ホストをペアリング", "호스트 페어링", "Host koppeln", "Vincular host", "Associer un hôte", "Подключить хост")
    }
    static var pairHostSubtitle: String {
        text("连接 Mac 或 Linux 宿主机以访问工作区", "連線 Mac 或 Linux 宿主持端以存取工作區", "Connect a Mac or Linux host for workspace access", "Mac / Linux ホストに接続してワークスペースを利用", "Mac 또는 Linux 호스트에 연결해 작업 공간 접근", "Mac- oder Linux-Host für Workspace-Zugriff verbinden", "Conecta un host Mac o Linux para acceder a espacios", "Connecter un hôte Mac ou Linux pour les espaces", "Подключите хост Mac или Linux для доступа")
    }
    static var hostConnected: String {
        text("已连接", "已連線", "Connected", "接続済み", "연결됨", "Verbunden", "Conectado", "Connecté", "Подключено")
    }
    static var hostOffline: String {
        text("未连通", "未連線", "Unreachable", "未接続", "연결 끊김", "Nicht erreichbar", "Sin conexión", "Hors ligne", "Недоступен")
    }
    static var statusSynced: String {
        text("同步正常", "同步正常", "Synced", "同期済み", "동기화됨", "Synchronisiert", "Sincronizado", "Synchronisé", "Синхронизировано")
    }
    static var statusNeedsAuth: String {
        text("需重新授权", "需重新授權", "Needs attention", "要確認", "확인 필요", "Prüfung nötig", "Requiere atención", "À vérifier", "Требует проверки")
    }
    static var statusDisabled: String {
        text("已停用", "已停用", "Off", "オフ", "꺼짐", "Aus", "Desactivado", "Désactivé", "Выкл")
    }
    static var noDataSourcesHint: String {
        text("添加首个数据源以丰富 Nola 的上下文", "新增首個資料來源以豐富 Nola 的背景資訊", "Add your first data source to enrich context", "最初のデータソースを追加", "첫 데이터 소스를 추가하세요", "Erste Datenquelle hinzufügen", "Añade tu primera fuente de datos", "Ajouter une première source", "Добавьте первый источник данных")
    }
    static var recentHighlights: String {
        text("近期沉淀", "近期沉澱", "Recent Highlights", "最近の蓄積", "최근 기록", "Neueste Einträge", "Destacados recientes", "Récemment enregistré", "Недавние записи")
    }
    static var viewAll: String {
        text("全部", "全部", "All", "すべて", "전체", "Alle", "Todo", "Tout", "Все")
    }
    static var tagMemory: String {
        text("记忆", "記憶", "Memory", "記憶", "기억", "Speicher", "Memoria", "Mémoire", "Память")
    }
    static var tagKnowledge: String {
        text("知识", "知識", "Knowledge", "知識", "지식", "Wissen", "Conoc.", "Savoir", "Знания")
    }
    static var tagSource: String {
        text("数据", "資料", "Source", "データ", "소스", "Quelle", "Fuente", "Source", "Источник")
    }

    // Activity Hub
    static var segmentAll: String {
        text("全部", "全部", "All", "すべて", "전체", "Alle", "Todo", "Tout", "Все")
    }
    static var segmentAttention: String {
        text("待处理", "待處理", "Attention", "要対応", "대기 중", "Offen", "Pendiente", "À traiter", "Внимание")
    }
    static var segmentRunning: String {
        text("运行中", "執行中", "Running", "実行中", "실행 중", "Aktiv", "En curso", "En cours", "В работе")
    }
    static var segmentAutomation: String {
        text("自动化", "自動化", "Automation", "自動化", "자동화", "Automation", "Automat.", "Automat.", "Автомат.")
    }
    static var sectionNeedsAttention: String {
        text("待你处理", "待你處理", "Needs Your Attention", "対応が必要", "확인이 필요함", "Ihre Aktion erforderlich", "Requiere tu atención", "Action requise", "Требует вашего участия")
    }
    static var sectionRunning: String {
        text("正在运行", "正在執行", "Running Now", "実行中", "실행 중", "Läuft gerade", "En ejecución", "En cours", "Выполняется")
    }
    static var sectionBriefings: String {
        text("例行汇报", "例行彙報", "Routine Briefings", "定期レポート", "정기 브리핑", "Routineberichte", "Informes periódicos", "Rapports réguliers", "Регулярные сводки")
    }
    static var manageRules: String {
        text("管理规则", "管理規則", "Manage Rules", "ルール管理", "규칙 관리", "Regeln verwalten", "Gestionar reglas", "Gérer les règles", "Правила")
    }
    static func itemCount(_ n: Int) -> String {
        String(format: text("%d 项", "%d 項", "%d", "%d 件", "%d건", "%d", "%d", "%d", "%d"), n)
    }
    static var tagBriefing: String {
        text("早报", "早報", "Brief", "早報", "브리핑", "Bericht", "Resumen", "Brief", "Сводка")
    }
    static var tagDigest: String {
        text("汇报", "彙報", "Report", "報告", "보고", "Report", "Informe", "Rapport", "Отчёт")
    }
    static var tagFocus: String {
        text("关注", "關注", "Focus", "注目", "관심", "Fokus", "Interés", "Suivi", "Важно")
    }
    static var runningFallbackSubtitle: String {
        text("正在执行任务", "正在執行任務", "Running task", "タスクを実行中", "작업 실행 중", "Aufgabe läuft", "Ejecutando tarea", "Tâche en cours", "Выполнение задачи")
    }
    static var detailsButton: String {
        text("查看详情", "查看詳情", "Details", "詳細", "상세", "Details", "Detalles", "Détails", "Подробнее")
    }
    static var reviewButton: String {
        text("立即处理", "立即處理", "Review", "確認する", "검토", "Prüfen", "Revisar", "Examiner", "Проверить")
    }
    static var upcomingPlans: String {
        text("即将执行的计划", "即將執行的排程", "Upcoming Schedules", "今後のスケジュール", "예정된 일정", "Anstehende Pläne", "Próximas tareas", "Planifications à venir", "Ближайшие задачи")
    }
    static var justNow: String {
        text("刚刚", "剛剛", "Now", "たった今", "방금", "Jetzt", "Ahora", "À l'instant", "Сейчас")
    }
    static var yesterday: String {
        text("昨天", "昨天", "Yesterday", "昨日", "어제", "Gestern", "Ayer", "Hier", "Вчера")
    }

    static func inlineActionLabel(_ actionID: String) -> String {
        switch actionID {
        case "merge_branch": return text("批准合入", "核准合併", "Approve & Merge", "承認してマージ", "승인 및 병합", "Genehmigen", "Aprobar", "Approuver", "Слить")
        case "discard_branch": return text("丢弃", "捨棄", "Discard", "破棄", "삭제", "Verwerfen", "Descartar", "Abandonner", "Удалить")
        case "mark_read": return text("标为已读", "標為已讀", "Mark Read", "既読", "읽음", "Gelesen", "Leído", "Lu", "Прочитано")
        case "approve": return text("允许", "允許", "Allow", "許可", "허용", "Erlauben", "Permitir", "Autoriser", "Разрешить")
        case "deny": return text("拒绝", "拒絕", "Deny", "拒否", "거부", "Ablehnen", "Rechazar", "Refuser", "Отклонить")
        default: return text("打开会话", "開啟對話", "Open", "開く", "열기", "Öffnen", "Abrir", "Ouvrir", "Открыть")
        }
    }
}

private enum IOSHubTimeFormat {
    static func compact(from date: Date, now: Date = Date()) -> String {
        let delta = max(0, now.timeIntervalSince(date))
        if delta < 60 { return IOSHubL10n.justNow }
        if delta < 3600 { return "\(Int(delta / 60))m" }
        if delta < 86400 {
            if Calendar.current.isDateInToday(date) {
                return "\(Int(delta / 3600))h"
            }
            return IOSHubL10n.yesterday
        }
        if Calendar.current.isDateInYesterday(date) { return IOSHubL10n.yesterday }
        let comps = Calendar.current.dateComponents([.month, .day], from: date)
        if let m = comps.month, let d = comps.day {
            return String(format: "%02d/%02d", m, d)
        }
        return ""
    }

    static func briefingTime(from date: Date, now: Date = Date()) -> String {
        let delta = max(0, now.timeIntervalSince(date))
        if delta < 60 { return IOSHubL10n.justNow }
        if Calendar.current.isDateInToday(date) {
            if delta < 3 * 3600 {
                return delta < 3600 ? "\(Int(delta / 60))m" : "\(Int(delta / 3600))h"
            }
            let comps = Calendar.current.dateComponents([.hour, .minute], from: date)
            return String(format: "%02d:%02d", comps.hour ?? 0, comps.minute ?? 0)
        }
        return compact(from: date, now: now)
    }

    static func elapsed(since date: Date, now: Date = Date()) -> String {
        let total = max(0, Int(now.timeIntervalSince(date)))
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%02d:%02d", m, s)
    }
}

private struct IOSInformationSummary: Sendable {
    var knowledgeCount = 0
    var memoryCount = 0
    var dataSourceCount = 0
    var connectedSourceCount = 0
    var attentionSourceCount = 0
    var lastUpdatedAt: Date?
}

private struct IOSHubSourceItem: Identifiable, Sendable {
    let id: String
    let name: String
    let kindRaw: String
    let isEnabled: Bool
    let needsAttention: Bool
    let isSynced: Bool
    let lastReadAt: Date?
}

private struct IOSHubMemoryItem: Identifiable, Sendable {
    let id: String
    let title: String
    let snippet: String
    let tags: [String]
    let updatedAt: Date
}

private enum IOSHubHighlightKind: Sendable {
    case memory, knowledge, source

    var tag: String {
        switch self {
        case .memory: return IOSHubL10n.tagMemory
        case .knowledge: return IOSHubL10n.tagKnowledge
        case .source: return IOSHubL10n.tagSource
        }
    }
    var destination: IOSWorkspaceDestination {
        switch self {
        case .memory: return .memory
        case .knowledge: return .knowledge
        case .source: return .sources
        }
    }
}

private struct IOSHubHighlight: Identifiable, Sendable {
    let id: String
    let kind: IOSHubHighlightKind
    let title: String
    let updatedAt: Date
    let conversationCanonicalID: String?
}

struct IOSInformationView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var directory: [IOSConversationDirectoryEntry] = []
    @State private var sources: [IOSHubSourceItem] = []
    @State private var memories: [IOSHubMemoryItem] = []
    @State private var pairedHost: IOSPairedHostProfile?
    @State private var latestHighlight: IOSHubHighlight?
    @State private var summary = IOSInformationSummary()
    @State private var directoryLoadedAt: Date?
    @State private var directoryError: String?
    @State private var searchText = ""
    @Binding var path: [IOSWorkspaceDestination]
    @Binding var pendingRequests: [IOSInformationNavigationRequest]
    var rootFooter: AnyView? = nil
    @State private var activeRequest: IOSInformationNavigationRequest?
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }

    private var trimmedQuery: String { searchText.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var filteredSources: [IOSHubSourceItem] {
        guard !trimmedQuery.isEmpty else { return [] }
        return sources.filter {
            $0.name.localizedStandardContains(trimmedQuery) || $0.kindRaw.localizedStandardContains(trimmedQuery)
        }
    }

    private var filteredMemories: [IOSHubMemoryItem] {
        guard !trimmedQuery.isEmpty else { return [] }
        return memories.filter {
            $0.title.localizedStandardContains(trimmedQuery)
                || $0.snippet.localizedStandardContains(trimmedQuery)
                || $0.tags.contains { $0.localizedStandardContains(trimmedQuery) }
        }
    }

    private var filteredKnowledge: [IOSConversationDirectoryEntry] {
        guard !trimmedQuery.isEmpty else { return [] }
        return directory.filter { conv in
            guard !conv.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
            let title = IOSConversationTitlePresentationPolicy.displayTitle(
                conv.title, conversationID: conv.id.uuidString, fallback: L10n.chatConversationDefaultTitle
            )
            return title.localizedStandardContains(trimmedQuery) || conv.knowledgePoints.localizedStandardContains(trimmedQuery)
        }
    }

    var body: some View {
        let canvas = IOSHubPalette.canvas(colorScheme)
        NavigationStack(path: $path) {
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if horizontalSizeClass != .compact {
                            HStack(alignment: .center) {
                                IOSWorkspacePageHeading(title: String(localized: "navigation.library"), titleRowHeight: 56)
                                    .accessibilityIdentifier("information.heading")
                                Spacer(minLength: 12)
                                quickAddMenuButton
                            }
                        }

                        searchCapsule

                        if let directoryError {
                            HStack(spacing: 10) {
                                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(IOSHubPalette.redDot)
                                Text(directoryError).font(.footnote).foregroundStyle(IOSHubPalette.secondaryText(colorScheme)).lineLimit(2)
                                Spacer()
                                Button("common.retry") { Task { await loadSummary(force: true) } }
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                            }
                            .padding(14)
                            .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), accentBorder: IOSHubPalette.redDot.opacity(0.35), showShadow: false)
                        }

                        if !trimmedQuery.isEmpty {
                            unifiedSearchResults
                        } else {
                            if summary.attentionSourceCount > 0 {
                                Button { activeRequest = nil; path.append(.sources) } label: {
                                    HStack(spacing: 10) {
                                        Circle().fill(IOSHubPalette.amberDot).frame(width: 7, height: 7)
                                        Text(String(format: String(localized: "information.hero.attentionSources"), summary.attentionSourceCount))
                                            .font(.subheadline.weight(.medium))
                                            .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                            .multilineTextAlignment(.leading)
                                        Spacer()
                                        Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                                    }
                                    .padding(.horizontal, 14).padding(.vertical, 12)
                                    .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), accentBorder: IOSHubPalette.amberBorder(colorScheme), showShadow: false)
                                }
                                .buttonStyle(NolaPressableButtonStyle())
                                .accessibilityIdentifier("information.hero.attention")
                            }

                            dataSourcesHeroCard
                            compactStatCardsRow

                            if let highlight = latestHighlight {
                                recentHighlightSection(highlight)
                            }
                        }
                    }
                    .padding(.horizontal, pageInset).padding(.top, 10).padding(.bottom, DesignTokens.pageBottomInset)
                    .frame(maxWidth: DesignTokens.pageMaxWidth).frame(maxWidth: .infinity)
                }
                .modifier(IOSWorkspaceTopEdge())
                .scrollContentBackground(.hidden)
                .background(canvas.ignoresSafeArea())
                if let rootFooter { rootFooter }
            }
            .navigationTitle("")
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(canvas, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
            .toolbar {
                if horizontalSizeClass == .compact {
                    IOSWorkspaceToolbarHeading(title: String(localized: "navigation.library"), identifier: "information.heading")
                    if #available(iOS 26.0, *) {
                        ToolbarItem(placement: .topBarTrailing) { quickAddMenuButton }.sharedBackgroundVisibility(.hidden)
                    } else {
                        ToolbarItem(placement: .topBarTrailing) { quickAddMenuButton }
                    }
                }
            }
            .navigationDestination(for: IOSWorkspaceDestination.self) { item in
                IOSWorkspaceManagementContent(
                    destination: item,
                    initialDirectory: directoryLoadedAt == nil ? nil : directory,
                    notificationKey: item == .records ? activeRequest?.notificationKey : nil,
                    notificationRequestID: item == .records ? activeRequest?.id : nil
                )
            }
        }
        .task { await loadSummary(force: false) }
        .refreshable { await loadSummary(force: true) }
        .onAppear {
            pairedHost = IOSPairedHostRoster.activeProfile() ?? IOSPairedHostRoster.loadProfiles().first
            consumePendingRequest()
        }
        .onChange(of: pendingRequests) { _, _ in consumePendingRequest() }
        .onChange(of: path) { _, next in if next.isEmpty { activeRequest = nil; consumePendingRequest() } }
    }

    private var quickAddMenuButton: some View {
        Menu {
            Button {
                activeRequest = nil
                path.append(.sources)
            } label: {
                Label(IOSHubL10n.addDataSource, systemImage: "folder.badge.plus")
            }
            Button {
                activeRequest = nil
                path.append(.memory)
            } label: {
                Label(IOSHubL10n.openMemory, systemImage: "person.text.rectangle")
            }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                .frame(width: 34, height: 34)
                .hubGlass(in: Circle(), showShadow: false)
                .frame(width: 44, height: 44)
                .contentShape(Circle())
        }
        .accessibilityLabel(IOSHubL10n.addDataSource)
        .accessibilityIdentifier("information.quickAdd")
    }

    private var searchCapsule: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                .accessibilityHidden(true)
            TextField(
                text: $searchText,
                prompt: Text(IOSHubL10n.searchPlaceholder).foregroundColor(IOSHubPalette.secondaryText(colorScheme))
            ) {
                Text(IOSHubL10n.searchPlaceholder)
            }
            .textFieldStyle(.plain)
            .font(.subheadline)
            .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
            .accessibilityIdentifier("information.search")
            if !searchText.isEmpty {
                Button { searchText = "" } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("common.clear"))
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 40)
        .hubGlass(in: Capsule(), showShadow: false)
    }

    private var dataSourcesHeroCard: some View {
        let totalConnected = summary.connectedSourceCount + (pairedHost?.isReachable != false && pairedHost != nil ? 1 : 0)
        let displayedSources = Array(sources.prefix(4))
        return VStack(alignment: .leading, spacing: 12) {
            // Card Header
            HStack(spacing: 8) {
                Image(systemName: "display")
                    .font(.system(size: 15, weight: .regular))
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                    .accessibilityHidden(true)
                Text(IOSHubL10n.sourcesAndConnections)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                Spacer(minLength: 8)
                Button { activeRequest = nil; path.append(.sources) } label: {
                    HStack(spacing: 4) {
                        Text(IOSHubL10n.connectedCount(totalConnected))
                            .font(.caption.weight(.medium))
                            .monospacedDigit()
                            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                    }
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("information.sources")
            }

            // Paired Host Row
            Button { activeRequest = nil; path.append(.models) } label: {
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer")
                        .font(.system(size: 17, weight: .regular))
                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        .frame(width: 24, height: 24)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 6) {
                            Text(pairedHost?.displayName ?? IOSHubL10n.pairHostTitle)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                .lineLimit(1)
                            if let host = pairedHost {
                                Circle()
                                    .fill(host.isReachable == false ? IOSHubPalette.amberDot : IOSHubPalette.greenDot)
                                    .frame(width: 7, height: 7)
                            }
                        }
                        Text(hostSubtitle(for: pairedHost))
                            .font(.caption)
                            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                            .lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                }
                .padding(.horizontal, 14).padding(.vertical, 12)
                .background(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .fill(IOSHubPalette.nestedFill(colorScheme))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(IOSHubPalette.nestedBorder(colorScheme), lineWidth: 0.6)
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(NolaPressableButtonStyle())
            .accessibilityIdentifier("information.host")

            // Compact Single-line Data Source Rows
            VStack(spacing: 0) {
                if displayedSources.isEmpty {
                    Button { activeRequest = nil; path.append(.sources) } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "plus.circle")
                                .font(.system(size: 14, weight: .regular))
                                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                            Text(IOSHubL10n.noDataSourcesHint)
                                .font(.footnote)
                                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                .lineLimit(1)
                            Spacer(minLength: 8)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                        }
                        .padding(.horizontal, 14)
                        .frame(minHeight: 46)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                } else {
                    ForEach(displayedSources) { source in
                        Button { activeRequest = nil; path.append(.sources) } label: {
                            HStack(spacing: 10) {
                                Circle()
                                    .fill(sourceDotColor(for: source))
                                    .frame(width: 7, height: 7)
                                Text(source.name)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                    .lineLimit(1)
                                Spacer(minLength: 8)
                                Text(sourceStatusLabel(for: source))
                                    .font(.caption.weight(source.needsAttention ? .medium : .regular))
                                    .foregroundStyle(source.needsAttention ? IOSHubPalette.amberText(colorScheme) : IOSHubPalette.secondaryText(colorScheme))
                                    .lineLimit(1)
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                            }
                            .padding(.horizontal, 14)
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        if source.id != displayedSources.last?.id {
                            Rectangle()
                                .fill(IOSHubPalette.hairline(colorScheme))
                                .frame(height: 0.5)
                                .padding(.leading, 31)
                                .accessibilityHidden(true)
                        }
                    }
                }
            }
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(IOSHubPalette.nestedFill(colorScheme))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(IOSHubPalette.nestedBorder(colorScheme), lineWidth: 0.6)
            )
        }
        .padding(16)
        .hubGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private var compactStatCardsRow: some View {
        let columns = [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)]
        return LazyVGrid(columns: columns, spacing: 12) {
            statCard(
                destination: .memory,
                icon: "person",
                title: IOSWorkspaceDestination.memory.informationTitle,
                count: summary.memoryCount,
                identifier: "information.memory"
            )
            statCard(
                destination: .knowledge,
                icon: "doc.text",
                title: IOSWorkspaceDestination.knowledge.informationTitle,
                count: summary.knowledgeCount,
                identifier: "information.knowledge"
            )
        }
    }

    private func statCard(destination: IOSWorkspaceDestination, icon: String, title: String, count: Int, identifier: String) -> some View {
        Button { activeRequest = nil; path.append(destination) } label: {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 7) {
                    Image(systemName: icon)
                        .font(.system(size: 14, weight: .regular))
                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        .accessibilityHidden(true)
                    Text(title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                        .lineLimit(1)
                }
                HStack(alignment: .firstTextBaseline) {
                    Text(count, format: .number)
                        .font(.system(size: 28, weight: .bold))
                        .monospacedDigit()
                        .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .hubGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(NolaPressableButtonStyle())
        .accessibilityIdentifier(identifier)
    }

    private func recentHighlightSection(_ highlight: IOSHubHighlight) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(IOSHubL10n.recentHighlights)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                Spacer()
                Button {
                    activeRequest = nil
                    path.append(highlight.kind.destination)
                } label: {
                    HStack(spacing: 3) {
                        Text(IOSHubL10n.viewAll)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                    }
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 2)

            Button {
                if let canonicalID = highlight.conversationCanonicalID {
                    NotificationCenter.default.post(name: .nolaOpenChatTab, object: canonicalID)
                } else {
                    activeRequest = nil
                    path.append(highlight.kind.destination)
                }
            } label: {
                HStack(spacing: 10) {
                    Text(highlight.kind.tag)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        .padding(.horizontal, 7).padding(.vertical, 3)
                        .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    Text(highlight.title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                        .lineLimit(1)
                    Spacer(minLength: 6)
                    Text(IOSHubTimeFormat.compact(from: highlight.updatedAt))
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 48)
                .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .contentShape(Rectangle())
            }
            .buttonStyle(NolaPressableButtonStyle())
            .accessibilityIdentifier("information.recentHighlight")
        }
    }

    @ViewBuilder
    private var unifiedSearchResults: some View {
        let matchedSources = filteredSources
        let matchedMemories = filteredMemories
        let matchedKnowledge = filteredKnowledge
        if matchedSources.isEmpty && matchedMemories.isEmpty && matchedKnowledge.isEmpty {
            ContentUnavailableView.search(text: searchText)
                .padding(.vertical, 32)
        } else {
            VStack(alignment: .leading, spacing: 16) {
                if !matchedSources.isEmpty {
                    searchGroupSection(title: IOSWorkspaceDestination.sources.informationTitle) {
                        ForEach(matchedSources) { source in
                            Button { activeRequest = nil; path.append(.sources) } label: {
                                HStack(spacing: 10) {
                                    Circle().fill(sourceDotColor(for: source)).frame(width: 7, height: 7)
                                    Text(source.name).font(.subheadline.weight(.medium)).foregroundStyle(IOSHubPalette.primaryText(colorScheme)).lineLimit(1)
                                    Spacer(minLength: 8)
                                    Text(sourceStatusLabel(for: source)).font(.caption).foregroundStyle(source.needsAttention ? IOSHubPalette.amberText(colorScheme) : IOSHubPalette.secondaryText(colorScheme))
                                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                                }
                                .padding(.horizontal, 14).frame(minHeight: 46).contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            if source.id != matchedSources.last?.id {
                                Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 31)
                            }
                        }
                    }
                }
                if !matchedMemories.isEmpty {
                    searchGroupSection(title: IOSWorkspaceDestination.memory.informationTitle) {
                        ForEach(matchedMemories.prefix(8)) { item in
                            Button { activeRequest = nil; path.append(.memory) } label: {
                                HStack(spacing: 10) {
                                    Text(IOSHubL10n.tagMemory)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                        .padding(.horizontal, 6).padding(.vertical, 2)
                                        .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(item.title).font(.subheadline.weight(.medium)).foregroundStyle(IOSHubPalette.primaryText(colorScheme)).lineLimit(1)
                                        if !item.snippet.isEmpty && item.snippet != item.title {
                                            Text(item.snippet).font(.caption).foregroundStyle(IOSHubPalette.secondaryText(colorScheme)).lineLimit(1)
                                        }
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                                }
                                .padding(.horizontal, 14).padding(.vertical, 10).contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            if item.id != matchedMemories.prefix(8).last?.id {
                                Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 14)
                            }
                        }
                    }
                }
                if !matchedKnowledge.isEmpty {
                    searchGroupSection(title: IOSWorkspaceDestination.knowledge.informationTitle) {
                        ForEach(matchedKnowledge.prefix(8)) { conv in
                            let displayTitle = IOSConversationTitlePresentationPolicy.displayTitle(
                                conv.title, conversationID: conv.id.uuidString, fallback: L10n.chatConversationDefaultTitle
                            )
                            Button {
                                NotificationCenter.default.post(name: .nolaOpenChatTab, object: conv.canonicalID)
                            } label: {
                                HStack(spacing: 10) {
                                    Text(IOSHubL10n.tagKnowledge)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                        .padding(.horizontal, 6).padding(.vertical, 2)
                                        .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(displayTitle).font(.subheadline.weight(.medium)).foregroundStyle(IOSHubPalette.primaryText(colorScheme)).lineLimit(1)
                                        Text(conv.knowledgePoints).font(.caption).foregroundStyle(IOSHubPalette.secondaryText(colorScheme)).lineLimit(1)
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                                }
                                .padding(.horizontal, 14).padding(.vertical, 10).contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            if conv.id != matchedKnowledge.prefix(8).last?.id {
                                Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 14)
                            }
                        }
                    }
                }
            }
        }
    }

    private func searchGroupSection<Content: View>(title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                .padding(.horizontal, 4)
            VStack(spacing: 0) { content() }
                .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), showShadow: false)
        }
    }

    private func hostSubtitle(for host: IOSPairedHostProfile?) -> String {
        guard let host else { return IOSHubL10n.pairHostSubtitle }
        var parts: [String] = [host.isReachable == false ? IOSHubL10n.hostOffline : IOSHubL10n.hostConnected]
        if let transport = host.lastTransport ?? host.baseURL.map(IOSPairedHostRoster.transportLabel(for:)), !transport.isEmpty {
            parts.append(transport)
        }
        if let ws = host.lastWorkspaceRoot, !ws.isEmpty {
            parts.append(IOSPairedHostRoster.abbreviateWorkspacePath(ws))
        }
        return parts.joined(separator: " · ")
    }

    private func sourceDotColor(for source: IOSHubSourceItem) -> Color {
        if source.needsAttention { return IOSHubPalette.amberDot }
        if source.isEnabled && source.isSynced { return IOSHubPalette.greenDot }
        if source.isEnabled { return IOSHubPalette.greenDot.opacity(0.65) }
        return IOSHubPalette.tertiaryText(colorScheme)
    }

    private func sourceStatusLabel(for source: IOSHubSourceItem) -> String {
        if source.needsAttention { return IOSHubL10n.statusNeedsAuth }
        if !source.isEnabled { return IOSHubL10n.statusDisabled }
        if let lastRead = source.lastReadAt { return IOSHubTimeFormat.compact(from: lastRead) }
        return IOSHubL10n.statusSynced
    }

    private func loadSummary(force: Bool) async {
        pairedHost = IOSPairedHostRoster.activeProfile() ?? IOSPairedHostRoster.loadProfiles().first
        guard force || directoryLoadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        let runtime = container.applicationRuntime
        do {
            let result: ([IOSConversationDirectoryEntry], [IOSHubSourceItem], [IOSHubMemoryItem], IOSHubHighlight?, IOSInformationSummary) = try await Task.detached {
                let dir = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
                let knowledgeEntries = dir.filter { !$0.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                let active = runtime.intelligenceSnapshot()?.projectedActiveMemories
                let rawMemories = (try? runtime.listMemories())?.filter { $0.deletedAtMs == nil } ?? []
                let rawSources = (try? runtime.listDataSources())?.filter { $0.deletedAtMs == nil } ?? []

                let mappedSources: [IOSHubSourceItem] = rawSources.map { src in
                    let authBad = src.authorization.state == .denied || src.authorization.state == .restricted
                    let valBad = src.validation.status == .failed
                    let readBad = src.readState.status == .denied || src.readState.status == .failed
                    let neverReadAttention = src.defaultEnabled && src.lastSuccessfulReadAtMs == nil && src.lifecycle != .ready
                    let isActiveSource = src.defaultEnabled && src.lifecycle != .disabled
                    let needsAttention = isActiveSource && (authBad || valBad || readBad || neverReadAttention)
                    let isSynced = src.defaultEnabled && !needsAttention && (src.lastSuccessfulReadAtMs != nil || src.lifecycle == .ready)
                    let lastRead = src.lastSuccessfulReadAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
                    return IOSHubSourceItem(
                        id: src.id,
                        name: src.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? src.kind.rawValue : src.name,
                        kindRaw: src.kind.rawValue,
                        isEnabled: src.defaultEnabled && src.lifecycle != .disabled,
                        needsAttention: needsAttention,
                        isSynced: isSynced,
                        lastReadAt: lastRead
                    )
                }.sorted { lhs, rhs in
                    if lhs.needsAttention != rhs.needsAttention { return lhs.needsAttention }
                    if lhs.isEnabled != rhs.isEnabled { return lhs.isEnabled }
                    return (lhs.lastReadAt ?? .distantPast) > (rhs.lastReadAt ?? .distantPast)
                }

                let mappedMemories: [IOSHubMemoryItem] = rawMemories.map { mem in
                    let rawSummary = mem.record.summary?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    let rawContent = mem.record.content.trimmingCharacters(in: .whitespacesAndNewlines)
                    let title = rawSummary.isEmpty ? rawContent : rawSummary
                    return IOSHubMemoryItem(
                        id: mem.id,
                        title: title,
                        snippet: rawContent,
                        tags: mem.record.tags,
                        updatedAt: Date(timeIntervalSince1970: Double(mem.updatedAtMs) / 1000.0)
                    )
                }.sorted { $0.updatedAt > $1.updatedAt }

                var candidates: [IOSHubHighlight] = []
                if let latestMem = mappedMemories.first, !latestMem.title.isEmpty {
                    candidates.append(IOSHubHighlight(id: "mem:\(latestMem.id)", kind: .memory, title: latestMem.title, updatedAt: latestMem.updatedAt, conversationCanonicalID: nil))
                }
                if let latestKnow = knowledgeEntries.max(by: { $0.lastActiveAt < $1.lastActiveAt }) {
                    let title = latestKnow.title.trimmingCharacters(in: .whitespacesAndNewlines)
                    let resolvedTitle = title.isEmpty ? latestKnow.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines) : title
                    if !resolvedTitle.isEmpty {
                        candidates.append(IOSHubHighlight(id: "know:\(latestKnow.canonicalID)", kind: .knowledge, title: resolvedTitle, updatedAt: latestKnow.lastActiveAt, conversationCanonicalID: latestKnow.canonicalID))
                    }
                }
                if let latestSrc = mappedSources.compactMap({ s in s.lastReadAt.map { (s, $0) } }).max(by: { $0.1 < $1.1 }) {
                    candidates.append(IOSHubHighlight(id: "src:\(latestSrc.0.id)", kind: .source, title: latestSrc.0.name, updatedAt: latestSrc.1, conversationCanonicalID: nil))
                }
                let highlight = candidates.max(by: { $0.updatedAt < $1.updatedAt })

                let latestDates = [
                    knowledgeEntries.map(\.lastActiveAt).max(),
                    mappedMemories.first?.updatedAt,
                    mappedSources.compactMap(\.lastReadAt).max()
                ].compactMap { $0 }

                let summary = IOSInformationSummary(
                    knowledgeCount: knowledgeEntries.count,
                    memoryCount: active?.count ?? mappedMemories.count,
                    dataSourceCount: mappedSources.count,
                    connectedSourceCount: mappedSources.filter { $0.isEnabled && !$0.needsAttention }.count,
                    attentionSourceCount: mappedSources.filter(\.needsAttention).count,
                    lastUpdatedAt: latestDates.max()
                )
                return (dir, mappedSources, mappedMemories, highlight, summary)
            }.value
            try Task.checkCancellation()
            directory = result.0
            sources = result.1
            memories = result.2
            latestHighlight = result.3
            summary = result.4
            directoryLoadedAt = Date()
            directoryError = nil
        } catch is CancellationError { }
        catch { directoryError = error.localizedDescription }
    }

    private func consumePendingRequest() {
        guard path.isEmpty, let request = pendingRequests.first else { return }
        activeRequest = request
        path.append(request.destination)
        pendingRequests.removeFirst()
    }
}

@MainActor
private enum IOSKnowledgePointsCache { static var directory: [IOSConversationDirectoryEntry]? }

private struct IOSKnowledgePointsView: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @State private var conversations: [IOSConversationDirectoryEntry]
    @State private var hasLoaded: Bool
    @State private var loadError: String?
    @State private var searchText = ""
    @State private var expandedIDs: Set<UUID> = []
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }

    init(initialDirectory: [IOSConversationDirectoryEntry]?) {
        let seeded = initialDirectory ?? IOSKnowledgePointsCache.directory
            ?? (IOSConversationDirectoryCache.directorySnapshot != nil ? IOSConversationDirectoryCache.conversations : nil)
        _conversations = State(initialValue: Self.savedKnowledge(in: seeded ?? []))
        _hasLoaded = State(initialValue: seeded != nil)
    }

    private static func savedKnowledge(in directory: [IOSConversationDirectoryEntry]) -> [IOSConversationDirectoryEntry] {
        directory.filter { !$0.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    private var filteredConversations: [IOSConversationDirectoryEntry] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return conversations }
        return conversations.filter { conv in
            IOSConversationTitlePresentationPolicy.displayTitle(conv.title, conversationID: conv.id.uuidString, fallback: L10n.chatConversationDefaultTitle)
                .localizedStandardContains(query) || conv.knowledgePoints.localizedStandardContains(query)
        }
    }

    var body: some View {
        List {
            if let loadError {
                Text(loadError).foregroundStyle(.secondary).listRowBackground(DesignTokens.backgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
                Button(String(localized: "common.retry")) { Task { await reload() } }
                    .frame(minHeight: 44).listRowBackground(DesignTokens.backgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
            } else if !hasLoaded {
                ProgressView().frame(maxWidth: .infinity).padding(.vertical, 24).listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
            } else if conversations.isEmpty {
                Text(NSLocalizedString("information.knowledge.empty", value: "No conversation knowledge points yet.", comment: "Empty knowledge list"))
                    .foregroundStyle(.secondary).padding(.vertical, 20).listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
            } else if filteredConversations.isEmpty {
                ContentUnavailableView.search(text: searchText).listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
            }
            ForEach(filteredConversations) { conversation in
                let isExpanded = Binding<Bool>(
                    get: { expandedIDs.contains(conversation.id) },
                    set: { if $0 { expandedIDs.insert(conversation.id) } else { expandedIDs.remove(conversation.id) } }
                )
                NolaCard {
                    DisclosureGroup(isExpanded: isExpanded) {
                        VStack(alignment: .leading, spacing: 10) {
                            ChatMarkdownView(content: conversation.knowledgePoints).textSelection(.enabled).padding(.top, 6)
                            Button {
                                dismiss()
                                NotificationCenter.default.post(name: .nolaOpenChatTab, object: conversation.canonicalID)
                            } label: {
                                Label(NSLocalizedString("information.knowledge.open_conversation", value: "Open conversation", comment: "Open source conversation from knowledge point"), systemImage: "bubble.left")
                                    .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.actionColor).frame(minHeight: 44)
                            }
                            .buttonStyle(.borderless)
                        }
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(IOSConversationTitlePresentationPolicy.displayTitle(conversation.title, conversationID: conversation.id.uuidString, fallback: L10n.chatConversationDefaultTitle))
                                .font(.body.weight(.semibold)).foregroundStyle(DesignTokens.contentColor).lineLimit(2)
                            if !expandedIDs.contains(conversation.id) {
                                Text(conversation.knowledgePoints).font(.caption).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                            }
                            Text(conversation.lastActiveAt, format: .dateTime.month().day()).font(.caption2).foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                }
                .listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
                .listRowInsets(EdgeInsets(top: 6, leading: pageInset, bottom: 6, trailing: pageInset))
            }
        }
        .listStyle(.plain).scrollContentBackground(.hidden)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .searchable(text: $searchText, prompt: Text(NSLocalizedString("information.knowledge.search", value: "Search knowledge points", comment: "Search knowledge points")))
        .task { await reload() }
        .refreshable { await reload() }
        .accessibilityIdentifier("information.knowledge.list")
    }

    private func reload() async {
        let runtime = container.applicationRuntime
        do {
            let loaded = try await Task.detached { try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime) }.value
            try Task.checkCancellation()
            IOSKnowledgePointsCache.directory = loaded
            conversations = Self.savedKnowledge(in: loaded); hasLoaded = true; loadError = nil
        } catch is CancellationError { }
        catch { hasLoaded = true; loadError = error.localizedDescription }
    }
}

struct IOSWorkspaceTopEdge: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) { content.scrollEdgeEffectHidden(true, for: .top) } else { content }
    }
}

struct IOSWorkspaceToolbarHeading: ToolbarContent {
    let title: String
    let identifier: String
    private var heading: some View {
        Text(title).font(.system(size: 24, weight: .semibold)).fixedSize(horizontal: true, vertical: false)
            .foregroundStyle(DesignTokens.contentColor).accessibilityAddTraits(.isHeader).accessibilityIdentifier(identifier)
    }

    var body: some ToolbarContent {
        if #available(iOS 26.0, *) {
            ToolbarItem(placement: .topBarLeading) { heading }.sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .topBarLeading) { heading }
        }
    }
}

struct IOSWorkspacePageHeading: View {
    let title: String
    var subtitle: String? = nil
    var titleRowHeight: CGFloat? = nil
    @ScaledMetric(relativeTo: .title) private var titleLineSpacing: CGFloat = 2

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title).font(.title2.weight(.semibold)).lineSpacing(titleLineSpacing)
                .foregroundStyle(DesignTokens.contentColor).frame(minHeight: titleRowHeight, alignment: .leading).accessibilityAddTraits(.isHeader)
            if let subtitle {
                Text(subtitle).font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private enum IOSActivityHubSegment: String, CaseIterable, Identifiable {
    case all, attention, running, automation
    var id: String { rawValue }
    func query(after cursor: AppleActivityCursor?) -> AppleActivityQuery {
        AppleActivityQuery(source: self == .automation ? "background" : nil,
            needs_response: self == .attention, query: "", cursor: cursor, limit: 40,
            section: self == .running || self == .attention ? rawValue : nil)
    }
    var title: String {
        switch self {
        case .all: return IOSHubL10n.segmentAll
        case .attention: return IOSHubL10n.segmentAttention
        case .running: return IOSHubL10n.segmentRunning
        case .automation: return IOSHubL10n.segmentAutomation
        }
    }
}

struct IOSConversationActivityView: View {
    var isRootTab = false
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @EnvironmentObject private var container: ServiceContainer
    @State private var selectedSegment: IOSActivityHubSegment = .all
    @State private var entries: [AppleActivityEntry] = []
    @State private var cursor: AppleActivityCursor?
    @State private var queuedPlans: [AppleTodayQueuedInstance] = []
    @State private var loadedAt: Date?
    @State private var loadRevision = 0
    @State private var isLoading = false
    @State private var isLoadingMore = false
    @State private var loadError: String?
    @State private var actionError: String?
    @State private var selectedEntry: AppleActivityEntry?
    @State private var showScheduledActions = false
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }

    private var attentionEntries: [AppleActivityEntry] {
        entries.filter { $0.section == "attention" }
    }

    private var runningEntries: [AppleActivityEntry] {
        entries.filter { $0.section == "running" }
    }

    private var briefingEntries: [AppleActivityEntry] {
        entries.filter { $0.section == "outcome" }
    }

    var body: some View {
        let canvas = IOSHubPalette.canvas(colorScheme)
        VStack(spacing: 0) {
            if isRootTab && horizontalSizeClass != .compact {
                HStack(alignment: .center) {
                    IOSWorkspacePageHeading(title: String(localized: "information.activity"), titleRowHeight: 56)
                        .accessibilityIdentifier("activity.heading")
                    Spacer(minLength: 12)
                    topBarActionButtons
                }
                .padding(.horizontal, pageInset).padding(.vertical, 4)
            }

            segmentPillBar
                .padding(.horizontal, pageInset)
                .padding(.top, 8)
                .padding(.bottom, 10)

            if let loadError {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(IOSHubPalette.redDot)
                    Text(loadError).font(.footnote).foregroundStyle(IOSHubPalette.secondaryText(colorScheme)).lineLimit(2)
                    Spacer()
                    Button(NSLocalizedString("common.retry", value: "Retry", comment: "Retry")) {
                        Task { await reloadAll(force: true) }
                    }
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                    .accessibilityIdentifier("activity.retry")
                }
                .padding(12)
                .hubGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), accentBorder: IOSHubPalette.redDot.opacity(0.35), showShadow: false)
                .padding(.horizontal, pageInset).padding(.bottom, 8)
            }

            if let actionError {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(IOSHubPalette.redDot)
                    Text(actionError).font(.footnote).foregroundStyle(IOSHubPalette.redDot).frame(maxWidth: .infinity, alignment: .leading)
                    Button { self.actionError = nil } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                    }
                    .buttonStyle(.plain)
                }
                .padding(12)
                .hubGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), accentBorder: IOSHubPalette.redDot.opacity(0.35), showShadow: false)
                .padding(.horizontal, pageInset).padding(.bottom, 8)
            }

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 18) {
                    switch selectedSegment {
                    case .all:
                        if attentionEntries.isEmpty && runningEntries.isEmpty && briefingEntries.isEmpty && !isLoading {
                            emptyStateCard
                        } else {
                            if !attentionEntries.isEmpty {
                                attentionSection(attentionEntries)
                            }
                            if !runningEntries.isEmpty {
                                runningSection(runningEntries)
                            }
                            if !briefingEntries.isEmpty {
                                briefingsSection(briefingEntries)
                            }
                        }
                    case .attention:
                        if attentionEntries.isEmpty && !isLoading {
                            emptyStateCard
                        } else {
                            attentionSection(attentionEntries)
                        }
                    case .running:
                        if runningEntries.isEmpty && !isLoading {
                            emptyStateCard
                        } else {
                            runningSection(runningEntries)
                        }
                    case .automation:
                        automationSegmentContent
                    }

                    if cursor != nil {
                        Button { Task { await loadMore() } } label: {
                            Text("activity.loadMore")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                .frame(maxWidth: .infinity, minHeight: 42)
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        .hubGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), showShadow: false)
                        .disabled(isLoading || isLoadingMore)
                        .accessibilityIdentifier("activity.loadMore")
                    }
                }
                .padding(.horizontal, pageInset)
                .padding(.top, 4)
                .padding(.bottom, DesignTokens.pageBottomInset)
                .frame(maxWidth: DesignTokens.pageMaxWidth)
                .frame(maxWidth: .infinity)
            }
            .modifier(IOSWorkspaceTopEdge())
            .refreshable { await reloadAll(force: true) }
            .overlay(alignment: .bottom) {
                if (isLoading && entries.isEmpty) || isLoadingMore {
                    ProgressView()
                        .padding(10)
                        .hubGlass(in: Capsule(), showShadow: true)
                        .padding(12)
                        .accessibilityIdentifier("activity.loading")
                }
            }
        }
        .background(canvas.ignoresSafeArea())
        .navigationTitle(isRootTab ? "" : String(localized: "information.activity"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(canvas, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            if isRootTab && horizontalSizeClass == .compact {
                IOSWorkspaceToolbarHeading(title: String(localized: "information.activity"), identifier: "activity.heading")
                if #available(iOS 26.0, *) {
                    ToolbarItem(placement: .topBarTrailing) { topBarActionButtons }.sharedBackgroundVisibility(.hidden)
                } else {
                    ToolbarItem(placement: .topBarTrailing) { topBarActionButtons }
                }
            }
        }
        .navigationDestination(isPresented: $showScheduledActions) {
            ScheduledActionsView(embedded: true)
                .navigationTitle(IOSWorkspaceDestination.plans.informationTitle)
                .navigationBarTitleDisplayMode(.inline)
        }
        .sheet(item: $selectedEntry) { entry in
            let runtime = container.applicationRuntime
            NavigationStack {
                AppleActivityDetailView(
                    entry: entry,
                    load: { target in try await Task.detached { try IOSWorkspaceReadFacts.activityDetail(runtime: runtime, entry: target) }.value },
                    openSource: { openConversation($0) },
                    canOpenSource: { UUID(uuidString: $0) != nil }
                )
            }
        }
        .task(id: selectedSegment) { await reloadAll(force: false) }
        .onDisappear { loadRevision &+= 1; isLoading = false; isLoadingMore = false }
    }

    private var topBarActionButtons: some View {
        HStack(spacing: 8) {
            Button { showScheduledActions = true } label: {
                Image(systemName: "calendar")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                    .frame(width: 34, height: 34)
                    .hubGlass(in: Circle(), showShadow: false)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text("workspace.plans"))
            .accessibilityIdentifier("activity.plans")

            Button { Task { await reloadAll(force: true) } } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                    .frame(width: 34, height: 34)
                    .hubGlass(in: Circle(), showShadow: false)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .disabled(isLoading)
            .accessibilityLabel(Text("activity.refresh"))
            .accessibilityIdentifier("activity.refresh")
        }
    }

    private func selectSegment(_ segment: IOSActivityHubSegment) {
        guard selectedSegment != segment else { return }
        loadRevision &+= 1
        entries = []
        cursor = nil
        loadedAt = nil
        loadError = nil
        isLoadingMore = false
        isLoading = true
        withAnimation(.snappy(duration: 0.18)) { selectedSegment = segment }
    }

    private var segmentPillBar: some View {
        HStack(spacing: 4) {
            ForEach(IOSActivityHubSegment.allCases) { segment in
                let isSelected = selectedSegment == segment
                let badgeCount: Int = switch segment {
                case .attention: attentionEntries.count
                case .running: runningEntries.count
                default: 0
                }
                Button {
                    selectSegment(segment)
                } label: {
                    HStack(spacing: 4) {
                        Text(segment.title)
                            .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                            .lineLimit(1)
                            .minimumScaleFactor(0.82)
                        if badgeCount > 0 {
                            Text(badgeCount, format: .number)
                                .font(.system(size: 12, weight: .medium))
                                .monospacedDigit()
                                .foregroundStyle(isSelected ? IOSHubPalette.primaryText(colorScheme) : IOSHubPalette.secondaryText(colorScheme))
                        }
                    }
                    .foregroundStyle(isSelected ? IOSHubPalette.primaryText(colorScheme) : IOSHubPalette.secondaryText(colorScheme))
                    .frame(maxWidth: .infinity, minHeight: 34)
                    .background {
                        if isSelected {
                            Capsule()
                                .fill(IOSHubPalette.activePillFill(colorScheme))
                                .overlay {
                                    Capsule().strokeBorder(IOSHubPalette.hairline(colorScheme), lineWidth: 0.5)
                                }
                                .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.25 : 0.05), radius: 3, y: 1)
                        }
                    }
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isSelected ? .isSelected : [])
                .accessibilityIdentifier("activity.source.\(segment.rawValue)")
            }
        }
        .padding(3)
        .hubGlass(in: Capsule(), showShadow: false)
    }

    // MARK: Priority 1 — Needs Your Attention

    private func attentionSection(_ items: [AppleActivityEntry]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 7) {
                Circle().fill(IOSHubPalette.amberDot).frame(width: 7, height: 7)
                Text(IOSHubL10n.sectionNeedsAttention)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                Spacer()
                Text(IOSHubL10n.itemCount(items.count))
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
            }
            .padding(.horizontal, 2)

            ForEach(items) { entry in
                attentionCard(entry)
            }
        }
    }

    private func attentionCard(_ entry: AppleActivityEntry) -> some View {
        let canJump = !entry.conversation_id.isEmpty && UUID(uuidString: entry.conversation_id) != nil
        let isFailed = entry.status == "failed" || entry.status == "error"
        let borderColor = isFailed ? IOSHubPalette.redDot.opacity(0.40) : IOSHubPalette.amberBorder(colorScheme)
        return VStack(alignment: .leading, spacing: 12) {
            Button { selectedEntry = entry } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 8)
                        Text(IOSHubTimeFormat.compact(from: entry.date))
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                    }
                    let subtitle = attentionSubtitle(for: entry)
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.footnote)
                            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            HStack(spacing: 10) {
                if let actions = entry.actions, !actions.isEmpty {
                    ForEach(actions) { action in
                        let isPrimary = action.style == "primary"
                        let isDestructive = action.style == "destructive"
                        if action.id == "open_conversation" ? canJump : true {
                            Button {
                                if action.id == "open_conversation" {
                                    openConversation(entry.conversation_id)
                                } else {
                                    Task { await executeAction(action, for: entry) }
                                }
                            } label: {
                                Text(IOSHubL10n.inlineActionLabel(action.id))
                                    .font(.subheadline.weight(isPrimary ? .semibold : .medium))
                                    .foregroundStyle(
                                        isPrimary
                                            ? (colorScheme == .dark ? Color(red: 9 / 255, green: 9 / 255, blue: 11 / 255) : Color.white)
                                            : (isDestructive ? IOSHubPalette.redDot : IOSHubPalette.primaryText(colorScheme))
                                    )
                                    .padding(.horizontal, isPrimary ? 18 : 14)
                                    .frame(minHeight: 36)
                                    .background {
                                        if isPrimary {
                                            Capsule().fill(colorScheme == .dark ? Color.white : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255))
                                        } else {
                                            Capsule()
                                                .fill(IOSHubPalette.tagFill(colorScheme))
                                                .overlay { Capsule().strokeBorder(IOSHubPalette.hairline(colorScheme), lineWidth: 0.6) }
                                        }
                                    }
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                        }
                    }
                } else {
                    Button {
                        if canJump { openConversation(entry.conversation_id) }
                        else { selectedEntry = entry }
                    } label: {
                        Text(IOSHubL10n.reviewButton)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(colorScheme == .dark ? Color(red: 9 / 255, green: 9 / 255, blue: 11 / 255) : Color.white)
                            .padding(.horizontal, 18)
                            .frame(minHeight: 36)
                            .background(Capsule().fill(colorScheme == .dark ? Color.white : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255)))
                    }
                    .buttonStyle(NolaPressableButtonStyle())

                    Button { selectedEntry = entry } label: {
                        Text(IOSHubL10n.detailsButton)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                            .padding(.horizontal, 14)
                            .frame(minHeight: 36)
                            .background(
                                Capsule()
                                    .fill(IOSHubPalette.tagFill(colorScheme))
                                    .overlay { Capsule().strokeBorder(IOSHubPalette.hairline(colorScheme), lineWidth: 0.6) }
                            )
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                }
                Spacer(minLength: 0)
            }
        }
        .padding(16)
        .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), accentBorder: borderColor)
        .accessibilityIdentifier("activity.run.\(entry.run_id)")
    }

    private func attentionSubtitle(for entry: AppleActivityEntry) -> String {
        var parts: [String] = []
        if let routing = entry.routingPillText, !routing.isEmpty { parts.append(routing) }
        if let branch = entry.branch, !branch.isEmpty { parts.append(branch) }
        if !entry.displaySummary.isEmpty { parts.append(entry.displaySummary) }
        return parts.joined(separator: " · ")
    }

    // MARK: Priority 2 — Running

    private func runningSection(_ items: [AppleActivityEntry]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 7) {
                Circle().fill(IOSHubPalette.greenDot).frame(width: 7, height: 7)
                Text(IOSHubL10n.sectionRunning)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                Spacer()
                Text(IOSHubL10n.itemCount(items.count))
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
            }
            .padding(.horizontal, 2)

            ForEach(items) { entry in
                let canJump = !entry.conversation_id.isEmpty && UUID(uuidString: entry.conversation_id) != nil
                Button {
                    if canJump { openConversation(entry.conversation_id) }
                    else { selectedEntry = entry }
                } label: {
                    HStack(spacing: 12) {
                        ZStack {
                            Circle().fill(IOSHubPalette.greenDot.opacity(0.22)).frame(width: 18, height: 18)
                            Circle().fill(IOSHubPalette.greenDot).frame(width: 8, height: 8)
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                .lineLimit(1)
                            Text(entry.displaySummary.isEmpty ? (entry.routingPillText ?? IOSHubL10n.runningFallbackSubtitle) : entry.displaySummary)
                                .font(.caption)
                                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                .lineLimit(1)
                        }
                        Spacer(minLength: 8)
                        TimelineView(.periodic(from: .now, by: 1.0)) { _ in
                            Text(IOSHubTimeFormat.elapsed(since: entry.date))
                                .font(.caption.weight(.medium))
                                .monospacedDigit()
                                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        }
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                    }
                    .padding(.horizontal, 14).padding(.vertical, 14)
                    .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                    .contentShape(Rectangle())
                }
                .buttonStyle(NolaPressableButtonStyle())
                .accessibilityIdentifier("activity.run.\(entry.run_id)")
            }
        }
    }

    // MARK: Priority 3 — Routine Briefings

    private func briefingsSection(_ items: [AppleActivityEntry]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(IOSHubL10n.sectionBriefings)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                Spacer()
                Button { showScheduledActions = true } label: {
                    HStack(spacing: 3) {
                        Text(IOSHubL10n.manageRules)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                    }
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("activity.manageRules")
            }
            .padding(.horizontal, 2)

            VStack(spacing: 0) {
                ForEach(items) { entry in
                    Button { selectedEntry = entry } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Text(briefingTag(for: entry))
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                .padding(.horizontal, 7).padding(.vertical, 3)
                                .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                .padding(.top, 1)

                            VStack(alignment: .leading, spacing: 4) {
                                HStack(alignment: .firstTextBaseline, spacing: 6) {
                                    Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                        .lineLimit(1)
                                    Spacer(minLength: 4)
                                    Text(IOSHubTimeFormat.briefingTime(from: entry.date))
                                        .font(.caption)
                                        .monospacedDigit()
                                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                    Image(systemName: "chevron.right")
                                        .font(.system(size: 10, weight: .semibold))
                                        .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                                }
                                if !entry.displaySummary.isEmpty {
                                    Text(entry.displaySummary)
                                        .font(.caption)
                                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                        .lineLimit(1)
                                }
                            }
                        }
                        .padding(.horizontal, 14).padding(.vertical, 13)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                    .accessibilityIdentifier("activity.run.\(entry.run_id)")

                    if entry.id != items.last?.id {
                        Rectangle()
                            .fill(IOSHubPalette.hairline(colorScheme))
                            .frame(height: 0.5)
                            .padding(.leading, 14)
                            .accessibilityHidden(true)
                    }
                }
            }
            .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
    }

    private func briefingTag(for entry: AppleActivityEntry) -> String {
        let src = entry.source.lowercased()
        let kind = (entry.action_kind ?? "").lowercased()
        if src == "scheduled" || kind.contains("brief") || kind.contains("morning") {
            return IOSHubL10n.tagBriefing
        }
        if src == "background" || src == "automation" {
            return IOSHubL10n.tagDigest
        }
        return IOSHubL10n.tagFocus
    }

    // MARK: Automation Segment

    @ViewBuilder
    private var automationSegmentContent: some View {
        if !queuedPlans.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(IOSHubL10n.upcomingPlans)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                    Spacer()
                    Button { showScheduledActions = true } label: {
                        HStack(spacing: 3) {
                            Text(IOSHubL10n.manageRules)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                        }
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 2)

                VStack(spacing: 0) {
                    ForEach(queuedPlans, id: \.occurrence_id) { plan in
                        Button { showScheduledActions = true } label: {
                            HStack(spacing: 10) {
                                Image(systemName: "calendar")
                                    .font(.system(size: 14, weight: .regular))
                                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                Text(plan.title ?? String(localized: "workspace.plans"))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                                    .lineLimit(1)
                                Spacer(minLength: 8)
                                Text(Date(timeIntervalSince1970: Double(plan.scheduled_for_ms) / 1000), format: .dateTime.month().day().hour().minute())
                                    .font(.caption)
                                    .monospacedDigit()
                                    .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(IOSHubPalette.tertiaryText(colorScheme))
                            }
                            .padding(.horizontal, 14)
                            .frame(minHeight: 46)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        if plan.occurrence_id != queuedPlans.last?.occurrence_id {
                            Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 38)
                        }
                    }
                }
                .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            }
        }

        if !attentionEntries.isEmpty { attentionSection(attentionEntries) }
        if !runningEntries.isEmpty { runningSection(runningEntries) }
        if !briefingEntries.isEmpty { briefingsSection(briefingEntries) }
        if entries.isEmpty && queuedPlans.isEmpty && !isLoading && loadError == nil {
            emptyStateCard
        }
    }

    private var emptyStateCard: some View {
        VStack(spacing: 12) {
            Image(systemName: "checkmark.circle")
                .font(.system(size: 26, weight: .regular))
                .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
            Text(
                selectedSegment == .attention
                    ? "activity.emptyResponse"
                    : (selectedSegment == .all ? "information.activity.empty" : "activity.emptyFiltered")
            )
            .font(.subheadline)
            .foregroundStyle(IOSHubPalette.secondaryText(colorScheme))
            .multilineTextAlignment(.center)
            if selectedSegment != .all {
                Button("activity.resetFilters") { selectSegment(.all) }
                    .buttonStyle(.plain)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(IOSHubPalette.primaryText(colorScheme))
                    .padding(.horizontal, 14).padding(.vertical, 8)
                    .hubGlass(in: Capsule(), showShadow: false)
                    .accessibilityIdentifier("activity.resetFilters")
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 40)
        .padding(.horizontal, 20)
    }

    // MARK: Actions & Loading

    private func openConversation(_ id: String) {
        if UUID(uuidString: id) != nil {
            NotificationCenter.default.post(name: .nolaOpenChatTab, object: id)
        }
    }

    private func executeAction(_ action: AppleActivityAction, for entry: AppleActivityEntry) async {
        let runtime = container.applicationRuntime
        let command: AgentCoreJSONValue?
        switch action.id {
        case "merge_branch":
            let wid = action.target_id ?? entry.work_id ?? ""
            command = wid.isEmpty ? nil : .object(["type": .string("orchestration_merge"), "work_id": .string(wid)])
        case "discard_branch":
            let wid = action.target_id ?? entry.work_id ?? ""
            command = wid.isEmpty ? nil : .object(["type": .string("orchestration_discard"), "work_id": .string(wid)])
        case "mark_read":
            let nid = action.target_id ?? entry.notification_id ?? ""
            command = nid.isEmpty ? nil : .object(["type": .string("notifications_mark_read"), "id": .string(nid)])
        default:
            command = nil
        }
        guard let command else { return }
        actionError = nil
        do {
            _ = try await Task.detached { try runtime.executeAgentCommand(command) }.value
            await reloadAll(force: true)
        } catch is CancellationError { }
        catch { actionError = error.localizedDescription }
    }

    private func reloadAll(force: Bool) async {
        guard force || loadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        guard !Task.isCancelled else { return }
        loadRevision &+= 1
        let revision = loadRevision
        let runtime = container.applicationRuntime
        let query = selectedSegment.query(after: nil)
        let includePlans = selectedSegment == .automation
        isLoading = true
        isLoadingMore = false
        defer { if revision == loadRevision { isLoading = false } }
        do {
            let result: (AppleActivityPage, [AppleTodayQueuedInstance]) = try await Task.detached {
                let page = try IOSWorkspaceReadFacts.activity(
                    runtime: runtime,
                    query: query
                )
                let plans = includePlans ? try IOSWorkspaceReadFacts.snapshot(runtime: runtime).queued_instances : []
                return (page, plans.sorted { $0.scheduled_for_ms < $1.scheduled_for_ms })
            }.value
            try Task.checkCancellation()
            guard revision == loadRevision else { return }
            entries = result.0.entries
            cursor = result.0.next_cursor
            queuedPlans = result.1
            loadedAt = Date()
            loadError = nil
        } catch is CancellationError { }
        catch { if revision == loadRevision && !Task.isCancelled { loadError = error.localizedDescription } }
    }

    private func loadMore() async {
        guard let nextCursor = cursor, !isLoading, !isLoadingMore else { return }
        let query = selectedSegment.query(after: nextCursor)
        let revision = loadRevision
        let runtime = container.applicationRuntime
        isLoadingMore = true
        defer { if revision == loadRevision { isLoadingMore = false } }
        do {
            let page = try await Task.detached {
                try IOSWorkspaceReadFacts.activity(
                    runtime: runtime,
                    query: query
                )
            }.value
            try Task.checkCancellation()
            guard revision == loadRevision else { return }
            var seen = Set(entries.map(\.id))
            entries.append(contentsOf: page.entries.filter { seen.insert($0.id).inserted })
            cursor = page.next_cursor
        } catch is CancellationError { }
        catch { if revision == loadRevision && !Task.isCancelled { loadError = error.localizedDescription } }
    }
}
