import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    writeFailed: ['操作结果未确认；请刷新后核对。', 'The action was not confirmed. Refresh to check its state.', 'Aktion nicht bestätigt. Bitte aktualisieren und Status prüfen.', 'No se confirmó la acción. Actualiza para comprobar el estado.', 'L’action n’a pas été confirmée. Actualisez pour vérifier son état.', '操作結果を確認できません。更新して状態を確認してください。', 'Действие не подтверждено. Обновите данные и проверьте состояние.', '操作結果未確認；請重新整理後檢視狀態。', '작업이 확인되지 않았습니다. 새로고침하여 상태를 확인하세요.'],
    pause: ['暂停', 'Pause', 'Pausieren', 'Pausar', 'Suspendre', '一時停止', 'Приостановить', '暫停', '일시 중지'],
    resume: ['继续', 'Resume', 'Fortsetzen', 'Reanudar', 'Reprendre', '再開', 'Продолжить', '繼續', '재개'],
    unknown: ['状态未知', 'Unknown status', 'Status unbekannt', 'Estado desconocido', 'État inconnu', '状態不明', 'Состояние неизвестно', '狀態未知', '상태 알 수 없음'],
    goalPaused: ['已暂停', 'Paused', 'Pausiert', 'En pausa', 'En pause', '一時停止中', 'Приостановлена', '已暫停', '일시 중지됨'],
    goalNeeds_user: ['等待用户', 'Needs input', 'Eingabe erforderlich', 'Requiere intervención', 'Intervention requise', 'ユーザーの入力待ち', 'Требуется ввод', '等待使用者', '응답 필요'],
    tracePending: ['待运行', 'Pending', 'Ausstehend', 'Pendiente', 'En attente', '保留中', 'Ожидает', '待執行', '실행 대기'],
};

export const chatActivityMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatActivity.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
