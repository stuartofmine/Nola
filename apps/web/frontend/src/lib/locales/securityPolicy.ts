// SPDX-License-Identifier: AGPL-3.0-only
import type { Locale } from '../i18n';

const languages: readonly Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
type Translations = readonly [string, string, string, string, string, string, string, string, string];

const entries: Record<string, Translations> = {
    'settings.category.permissions': ['权限与数据', 'Permissions & Data', 'Berechtigungen & Daten', 'Permisos y datos', 'Permissions et données', '権限とデータ', 'Права и данные', '權限與資料', '권한 및 데이터'],

    // Changing the mode of one conversation
    'chatPermissionMode.saved': ['权限已保存', 'Permissions saved', 'Berechtigungen gespeichert', 'Permisos guardados', 'Autorisations enregistrées', '権限を保存しました', 'Разрешения сохранены', '已儲存權限', '권한이 저장되었습니다'],
    'chatPermissionMode.active': ['当前任务已生效', 'Active for the running task', 'Für laufende Aufgabe aktiv', 'Activos para la tarea actual', 'Actives pour la tâche en cours', '実行中のタスクに適用済み', 'Действует для текущей задачи', '已套用於目前任務', '실행 중인 작업에 적용됨'],

    // Per-Conversation Capability Access Overrides (ConversationInspector)
    'conversationAccess.title': ['会话访问权限', 'Conversation access', 'Zugriff im Chat', 'Acceso del chat', 'Accès de la conversation', '会話のアクセス権', 'Доступ в чате', '對話存取權限', '대화 접근 권한'],
    'conversationAccess.inherited': ['继承全局', 'Inherited', 'Geerbt', 'Heredado', 'Hérité', 'グローバル継承', 'По умолчанию', '繼承全域', '전역 상속'],
    'conversationAccess.overridden': ['已自定义', 'Custom', 'Angepasst', 'Personalizado', 'Personnalisé', 'カスタム', 'Изменено', '已自訂', '사용자 지정'],
    'conversationAccess.reset': ['恢复默认', 'Reset', 'Zurücksetzen', 'Restablecer', 'Réinitialiser', 'リセット', 'Сбросить', '恢復預設', '초기화'],
    'conversationAccess.hint': ['仅限本次会话，仍受全局权限限制。', 'Changes apply only to this chat. Global restrictions still apply.', 'Nur für diesen Chat. Globale Einschränkungen gelten weiterhin.', 'Solo para este chat. Se mantienen las restricciones globales.', 'Ces réglages concernent cette conversation. Les restrictions globales restent en vigueur.', 'この会話にのみ適用されます。全体の制限は引き続き有効です。', 'Только для этого чата. Общие ограничения остаются в силе.', '僅限此對話，仍受全域權限限制。', '이 대화에만 적용되며 전체 제한은 유지됩니다.'],
    'conversationAccess.saveError': ['更新当前会话权限失败，请重试。', 'Could not update session access overrides. Please try again.', 'Sitzungszugriff konnte nicht aktualisiert werden. Bitte erneut versuchen.', 'No se pudieron actualizar las anulaciones de acceso. Inténtalo de nuevo.', 'Impossible de mettre à jour les surcharges d’accès. Veuillez réessayer.', 'セッション権限の更新に失敗しました。もう一度お試しください。', 'Не удалось обновить права доступа сессии. Повторите попытку.', '更新目前對話權限失敗，請重試。', '세션 권한 재정의를 업데이트하지 못했습니다. 다시 시도하세요.'],
    'conversationAccess.group.web': ['联网', 'Web', 'Web', 'Web', 'Web', 'Web', 'Веб', '聯網', '웹'],
    'conversationAccess.group.memory': ['记忆', 'Memory', 'Speicher', 'Memoria', 'Mémoire', 'メモリ', 'Память', '記憶', '메모리'],
    'conversationAccess.group.files': ['文件', 'Files', 'Dateien', 'Archivos', 'Fichiers', 'ファイル', 'Файлы', '檔案', '파일'],
    'conversationAccess.group.clipboard': ['剪贴板', 'Clipboard', 'Zwischenablage', 'Portapapeles', 'Presse-papiers', 'クリップボード', 'Буфер обмена', '剪貼簿', '클립보드'],
    'conversationAccess.group.location': ['位置', 'Location', 'Standort', 'Ubicación', 'Position', '位置情報', 'Геолокация', '位置', '위치'],
    'conversationAccess.group.calendar': ['日历', 'Calendar', 'Kalender', 'Calendario', 'Calendrier', 'カレンダー', 'Календарь', '行事曆', '캘린더'],
};

export const securityPolicyMessages = Object.fromEntries(
    languages.map((language, index) => [
        language,
        Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]])),
    ]),
) as Record<Locale, Record<string, string>>;
