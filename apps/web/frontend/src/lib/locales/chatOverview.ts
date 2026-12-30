import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    request: ['请求', 'Request', 'Anfrage', 'Solicitud', 'Requête', 'リクエスト', 'Запрос', '請求', '요청'],
    attempt: ['物理尝试', 'Physical attempt', 'Physischer Versuch', 'Intento físico', 'Tentative physique', '物理試行', 'Физическая попытка', '實體嘗試', '실제 시도'],
    title: ['概览', 'Overview', 'Übersicht', 'Resumen', 'Vue d’ensemble', '概要', 'Обзор', '概覽', '개요'],
    running: ['运行中', 'Running', 'Läuft', 'En ejecución', 'En cours', '実行中', 'Выполняется', '執行中', '실행 중'],
    ready: ['就绪', 'Ready', 'Bereit', 'Listo', 'Prêt', '準備完了', 'Готово', '就緒', '준비됨'],
    localHost: ['本地 Host', 'Local Host', 'Lokaler Host', 'Host local', 'Hôte local', 'ローカル Host', 'Локальный Host', '本機 Host', '로컬 Host'],
    automatic: ['自动选择模型', 'Automatic model', 'Automatisches Modell', 'Modelo automático', 'Modèle automatique', 'モデルを自動選択', 'Автоматическая модель', '自動選擇模型', '자동 모델 선택'],
    context: ['上下文', 'Context', 'Kontext', 'Contexto', 'Contexte', 'コンテキスト', 'Контекст', '上下文', '컨텍스트'],
    estimated: ['Core 标记为估计值', 'Marked estimated by Core', 'Von Core als Schätzung markiert', 'Core lo marca como estimado', 'Marqué comme estimé par Core', 'Core による推定値', 'Core отмечает как оценку', '由 Core 標記為估計值', 'Core에서 추정치로 표시됨'],
    loading: ['正在读取上下文…', 'Loading context…', 'Kontext wird geladen…', 'Cargando contexto…', 'Chargement du contexte…', 'コンテキストを読み込み中…', 'Загрузка контекста…', '正在載入上下文…', '컨텍스트를 불러오는 중…'],
    loadFailed: ['无法读取上下文。', 'Could not load context.', 'Kontext konnte nicht geladen werden.', 'No se pudo cargar el contexto.', 'Impossible de charger le contexte.', 'コンテキストを読み込めません。', 'Не удалось загрузить контекст.', '無法載入上下文。', '컨텍스트를 불러올 수 없습니다.'],
    retry: ['重试', 'Retry', 'Erneut versuchen', 'Reintentar', 'Réessayer', '再試行', 'Повторить', '重試', '다시 시도'],
};

export const chatOverviewMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatOverview.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
