import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    title: ['会话数据源', 'Conversation data sources', 'Datenquellen der Unterhaltung', 'Fuentes de la conversación', 'Sources de la conversation', '会話のデータソース', 'Источники данных диалога', '對話資料來源', '대화 데이터 소스'],
    scope: ['只改变本会话；全局阻止和读取权限仍然有效。', 'Changes apply only to this conversation; global blocks and read permissions still apply.', 'Änderungen gelten nur für diese Unterhaltung; globale Sperren und Leserechte bleiben bestehen.', 'Los cambios solo afectan a esta conversación; los bloqueos globales y permisos de lectura siguen vigentes.', 'Les changements ne concernent que cette conversation ; les blocages globaux et droits de lecture restent applicables.', '変更はこの会話だけに適用されます。全体のブロックと読み取り権限は維持されます。', 'Изменения касаются только этого диалога; глобальные запреты и права чтения сохраняются.', '變更僅套用於此對話；全域封鎖與讀取權限仍然有效。', '변경 사항은 이 대화에만 적용됩니다. 전역 차단 및 읽기 권한은 그대로 유지됩니다.'],
    refresh: ['刷新', 'Refresh', 'Aktualisieren', 'Actualizar', 'Actualiser', '更新', 'Обновить', '重新整理', '새로고침'],
    loading: ['正在读取数据源…', 'Loading data sources…', 'Datenquellen werden geladen…', 'Cargando fuentes…', 'Chargement des sources…', 'データソースを読み込み中…', 'Загрузка источников…', '正在載入資料來源…', '데이터 소스를 불러오는 중…'],
    empty: ['还没有可用的数据源。可在数据中心添加并验证。', 'No data sources yet. Add and verify one in Data Center.', 'Noch keine Datenquellen. Im Datenzentrum hinzufügen und prüfen.', 'Aún no hay fuentes. Añádelas y verifícalas en el Centro de datos.', 'Aucune source pour le moment. Ajoutez-en et vérifiez-les dans le Centre de données.', 'データソースはまだありません。データセンターで追加・検証できます。', 'Источников пока нет. Добавьте и проверьте их в центре данных.', '尚無可用的資料來源。可在資料中心新增並驗證。', '아직 데이터 소스가 없습니다. 데이터 센터에서 추가하고 검증하세요.'],
    manage: ['打开数据中心', 'Open Data Center', 'Datenzentrum öffnen', 'Abrir Centro de datos', 'Ouvrir le Centre de données', 'データセンターを開く', 'Открыть центр данных', '開啟資料中心', '데이터 센터 열기'],
    inherit: ['继承全局策略', 'Inherit global policy', 'Globale Richtlinie übernehmen', 'Heredar política global', 'Hériter de la règle globale', '全体設定を継承', 'Наследовать общую политику', '繼承全域原則', '전역 정책 상속'],
    enable: ['本会话启用', 'Enable for this conversation', 'Für diese Unterhaltung aktivieren', 'Activar para esta conversación', 'Activer pour cette conversation', 'この会話で有効', 'Включить для этого диалога', '此對話啟用', '이 대화에서 사용'],
    disable: ['本会话关闭', 'Disable for this conversation', 'Für diese Unterhaltung deaktivieren', 'Desactivar para esta conversación', 'Désactiver pour cette conversation', 'この会話で無効', 'Отключить для этого диалога', '此對話停用', '이 대화에서 사용 안 함'],
    saving: ['正在保存…', 'Saving…', 'Wird gespeichert…', 'Guardando…', 'Enregistrement…', '保存中…', 'Сохранение…', '正在儲存…', '저장 중…'],
    loadFailed: ['无法读取会话数据源；请重试。', 'Could not load conversation data sources. Try again.', 'Datenquellen konnten nicht geladen werden. Bitte erneut versuchen.', 'No se pudieron cargar las fuentes. Inténtalo de nuevo.', 'Impossible de charger les sources. Réessayez.', '会話のデータソースを読み込めません。再試行してください。', 'Не удалось загрузить источники. Повторите попытку.', '無法載入對話資料來源，請重試。', '대화 데이터 소스를 불러올 수 없습니다. 다시 시도하세요.'],
    ready: ['可读取', 'Ready to read', 'Lesebereit', 'Lista para leer', 'Prête à lire', '読み取り可能', 'Готов к чтению', '可讀取', '읽기 가능'],
    blocked: ['全局已阻止', 'Globally blocked', 'Global gesperrt', 'Bloqueada globalmente', 'Bloquée globalement', '全体設定でブロック中', 'Глобально заблокирован', '全域已封鎖', '전역 차단됨'],
};

export const chatDataSourceMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatDataSources.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
