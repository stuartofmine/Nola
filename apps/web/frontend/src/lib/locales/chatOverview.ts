import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    cacheDiagnostic: ['请求缓存诊断', 'Request cache diagnostics', 'Anfrage-Cache-Diagnose', 'Diagnóstico de caché de la solicitud', 'Diagnostic du cache de requête', 'リクエストキャッシュ診断', 'Диагностика кэша запроса', '請求快取診斷', '요청 캐시 진단'],
    request: ['请求', 'Request', 'Anfrage', 'Solicitud', 'Requête', 'リクエスト', 'Запрос', '請求', '요청'],
    attempt: ['物理尝试', 'Physical attempt', 'Physischer Versuch', 'Intento físico', 'Tentative physique', '物理試行', 'Физическая попытка', '實體嘗試', '실제 시도'],
    cacheRate: ['缓存命中率（会话累计）', 'Cache hit rate (conversation total)', 'Cache-Trefferrate (Gespräch gesamt)', 'Aciertos de caché (total de conversación)', 'Taux de cache (total de la conversation)', 'キャッシュ命中率（会話全体）', 'Попадания в кэш (весь диалог)', '快取命中率（對話累計）', '캐시 적중률(대화 누적)'],
    cacheUnknown: ['未知（未上报）', 'Unknown (not reported)', 'Unbekannt (nicht gemeldet)', 'Desconocido (sin datos)', 'Inconnu (non signalé)', '不明（未報告）', 'Неизвестно (нет данных)', '未知（未回報）', '알 수 없음(보고되지 않음)'],
    cacheReported: ['已上报请求', 'Reported requests', 'Gemeldete Anfragen', 'Solicitudes con datos', 'Requêtes avec données', '報告済みリクエスト', 'Запросы с данными', '已回報請求', '보고된 요청'],
    cacheCoverage: ['上报覆盖率', 'Reporting coverage', 'Meldeabdeckung', 'Cobertura de datos', 'Couverture des données', '報告率', 'Доля запросов с данными', '回報涵蓋率', '보고 비율'],
    cacheUnreported: ['未上报请求', 'Unreported requests', 'Nicht gemeldete Anfragen', 'Solicitudes sin datos', 'Requêtes sans données', '未報告リクエスト', 'Запросы без данных', '未回報請求', '미보고 요청'],
    cacheUnavailable: ['统计读取失败', 'Usage unavailable', 'Statistik nicht verfügbar', 'Estadísticas no disponibles', 'Statistiques indisponibles', '統計を読み込めません', 'Статистика недоступна', '無法取得統計資料', '사용량 통계를 불러올 수 없음'],
    title: ['概览', 'Overview', 'Übersicht', 'Resumen', 'Vue d’ensemble', '概要', 'Обзор', '概覽', '개요'],
    running: ['运行中', 'Running', 'Läuft', 'En ejecución', 'En cours', '実行中', 'Выполняется', '執行中', '실행 중'],
    ready: ['就绪', 'Ready', 'Bereit', 'Listo', 'Prêt', '準備完了', 'Готово', '就緒', '준비됨'],
    localHost: ['本地 Host', 'Local Host', 'Lokaler Host', 'Host local', 'Hôte local', 'ローカル Host', 'Локальный Host', '本機 Host', '로컬 Host'],
    automatic: ['自动选择模型', 'Automatic model', 'Automatisches Modell', 'Modelo automático', 'Modèle automatique', 'モデルを自動選択', 'Автоматическая модель', '自動選擇模型', '자동 모델 선택'],
    context: ['上下文', 'Context', 'Kontext', 'Contexto', 'Contexte', 'コンテキスト', 'Контекст', '上下文', '컨텍스트'],
    estimated: ['Core 标记为估计值', 'Marked estimated by Core', 'Von Core als Schätzung markiert', 'Core lo marca como estimado', 'Marqué comme estimé par Core', 'Core による推定値', 'Core отмечает как оценку', '由 Core 標記為估計值', 'Core에서 추정치로 표시됨'],
    lastRun: ['上次运行记录', 'Last recorded run', 'Letzter aufgezeichneter Lauf', 'Última ejecución registrada', 'Dernière exécution enregistrée', '前回の実行記録', 'Последний записанный запуск', '上次執行紀錄', '최근 기록된 실행'],
    notRecorded: ['尚无可核实的运行占用', 'No verified run usage yet', 'Noch keine verifizierte Laufnutzung', 'Aún no hay uso verificado de la ejecución', 'Aucune utilisation d’exécution vérifiée pour le moment', '検証済みの実行使用量はまだありません', 'Пока нет подтверждённых данных об использовании', '尚無可驗證的執行用量', '아직 확인된 실행 사용량이 없습니다'],
    externalUnit: ['外部执行单元的上下文由该单元管理', 'Context is managed by the external execution unit', 'Kontext wird von der externen Ausführungseinheit verwaltet', 'El contexto lo gestiona la unidad de ejecución externa', 'Le contexte est géré par l’unité d’exécution externe', 'コンテキストは外部実行ユニットが管理します', 'Контекстом управляет внешняя исполнительная среда', '上下文由外部執行單元管理', '컨텍스트는 외부 실행 단위에서 관리합니다'],
    loading: ['正在读取上下文…', 'Loading context…', 'Kontext wird geladen…', 'Cargando contexto…', 'Chargement du contexte…', 'コンテキストを読み込み中…', 'Загрузка контекста…', '正在載入上下文…', '컨텍스트를 불러오는 중…'],
    loadFailed: ['无法读取上下文。', 'Could not load context.', 'Kontext konnte nicht geladen werden.', 'No se pudo cargar el contexto.', 'Impossible de charger le contexte.', 'コンテキストを読み込めません。', 'Не удалось загрузить контекст.', '無法載入上下文。', '컨텍스트를 불러올 수 없습니다.'],
    retry: ['重试', 'Retry', 'Erneut versuchen', 'Reintentar', 'Réessayer', '再試行', 'Повторить', '重試', '다시 시도'],
};

export const chatOverviewMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatOverview.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
