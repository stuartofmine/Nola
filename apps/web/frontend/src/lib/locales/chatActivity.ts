import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    pause: ['暂停', 'Pause', 'Pausieren', 'Pausar', 'Suspendre', '一時停止', 'Приостановить', '暫停', '일시 중지'],
    resume: ['继续', 'Resume', 'Fortsetzen', 'Reanudar', 'Reprendre', '再開', 'Продолжить', '繼續', '재개'],
    unknown: ['状态未知', 'Unknown status', 'Status unbekannt', 'Estado desconocido', 'État inconnu', '状態不明', 'Состояние неизвестно', '狀態未知', '상태 알 수 없음'],
    goalPaused: ['已暂停', 'Paused', 'Pausiert', 'En pausa', 'En pause', '一時停止中', 'Приостановлена', '已暫停', '일시 중지됨'],
    goalNeeds_user: ['等待用户', 'Needs input', 'Eingabe erforderlich', 'Requiere intervención', 'Intervention requise', 'ユーザーの入力待ち', 'Требуется ввод', '等待使用者', '응답 필요'],
};

export const chatActivityMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatActivity.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
