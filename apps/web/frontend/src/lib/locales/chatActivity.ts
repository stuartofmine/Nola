import type { Locale } from '../i18n';

const languages: readonly Locale[] = ["zh-Hans","en","de","es","fr","ja","ru","zh-Hant","ko","pt-BR","ar","it","hi","id"];
type Translations = readonly [string, string, string, string, string, string, string, string, string, string, string, string, string, string];
const entries: Record<string, Translations> = {
    "chatActivity.pause": ["暂停","Pause","Pausieren","Pausar","Suspendre","一時停止","Приостановить","暫停","일시 중지","Pausar","إيقاف مؤقت","Pausa","रोकें","Jeda"],
    "chatActivity.resume": ["继续","Resume","Fortsetzen","Reanudar","Reprendre","再開","Продолжить","繼續","재개","Retomar","استئناف","Riprendi","जारी रखें","Lanjutkan"],
    "chatActivity.unknown": ["状态未知","Unknown status","Status unbekannt","Estado desconocido","État inconnu","状態不明","Состояние неизвестно","狀態未知","상태 알 수 없음","Status desconhecido","وضع غير معروف","Stato sconosciuto","अज्ञात स्थिति","Status tidak dikenal"],
    "chatActivity.goalPaused": ["已暂停","Paused","Pausiert","En pausa","En pause","一時停止中","Приостановлена","已暫停","일시 중지됨","Pausado","متوقف مؤقتًا","In pausa","रोका गया","Dijeda"],
    "chatActivity.goalNeeds_user": ["等待用户","Needs input","Eingabe erforderlich","Requiere intervención","Intervention requise","ユーザーの入力待ち","Требуется ввод","等待使用者","응답 필요","Aguardando entrada","يتطلب إدخالاً","Richiede input","इनपुट की ज़रूरत है","Perlu masukan"],
};

export const chatActivityMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    languages.map((language, index) => [language, Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]]))]),
) as Record<Locale, Record<string, string>>;
