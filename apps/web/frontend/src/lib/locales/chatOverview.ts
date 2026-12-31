import type { Locale } from '../i18n';

const languages: readonly Locale[] = ["zh-Hans","en","de","es","fr","ja","ru","zh-Hant","ko","pt-BR","ar","it","hi","id"];
type Translations = readonly [string, string, string, string, string, string, string, string, string, string, string, string, string, string];
const entries: Record<string, Translations> = {
    "chatOverview.localHost": ["本地 Host","Local Host","Lokaler Host","Host local","Hôte local","ローカル Host","Локальный Host","本機 Host","로컬 Host","Host local","مضيف محلي","Host locale","लोकल होस्ट","Host Lokal"],
    "chatOverview.context": ["上下文","Context","Kontext","Contexto","Contexte","コンテキスト","Контекст","上下文","컨텍스트","Contexto","السياق","Contesto","संदर्भ","Konteks"],
    "chatOverview.retry": ["重试","Retry","Erneut versuchen","Reintentar","Réessayer","再試行","Повторить","重試","다시 시도","Tentar novamente","إعادة المحاولة","Riprova","पुनः प्रयास करें","Coba lagi"],
};

export const chatOverviewMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    languages.map((language, index) => [language, Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]]))]),
) as Record<Locale, Record<string, string>>;
