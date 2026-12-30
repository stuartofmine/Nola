import type { Locale } from '../i18n';

const languages: readonly Locale[] = ["zh-Hans","en","de","es","fr","ja","ru","zh-Hant","ko","pt-BR","ar","it","hi","id"];
type Translations = readonly [string, string, string, string, string, string, string, string, string, string, string, string, string, string];
const entries: Record<string, Translations> = {
    "modelDisplay.topP": ["核采样（Top P）","Top P","Top P","Top P","Top P","累積確率（Top P）","Top P","核取樣（Top P）","Top P","Top P","Top P","Top P","Top P","Top P"],
    "modelDisplay.topK": ["候选数量（Top K）","Top K","Top K","Top K","Top K","候補数（Top K）","Top K","候選數量（Top K）","Top K","Top K","Top K","Top K","Top K","Top K"],
    "modelDisplay.minP": ["最低概率（Min P）","Min P","Min P","Min P","Min P","最小確率（Min P）","Min P","最低機率（Min P）","Min P","Min P","Min P","Min P","Min P","Min P"],
    "modelDisplay.flashAttention": ["闪电注意力（Flash Attention）","Flash Attention","Flash Attention","Flash Attention","Flash Attention","フラッシュアテンション（Flash Attention）","Flash Attention","Flash Attention","Flash Attention","Flash Attention","Flash Attention","Flash Attention","Flash Attention","Flash Attention"],
    "modelDisplay.effort.none": ["不启用","None","Keine","Ninguno","Aucun","なし","Нет","無","없음","Nenhum","لا شيء","Nessuno","कोई नहीं","Tidak ada"],
    "modelDisplay.effort.minimal": ["极低","Minimal","Minimal","Mínimo","Minimal","最小","Минимальные","極低","최소","Mínimo","بسيط","Minimale","न्यूनतम","Minimal"],
    "modelDisplay.effort.low": ["低","Low","Niedrig","Bajo","Faible","低","Низкие","低","낮음","Baixo","منخفض","Basso","कम","Rendah"],
    "modelDisplay.effort.medium": ["中","Medium","Mittel","Medio","Moyen","中","Средние","中","보통","Médio","متوسط","Medio","मध्यम","Sedang"],
    "modelDisplay.effort.high": ["高","High","Hoch","Alto","Élevé","高","Высокие","高","높음","Alto","مرتفع","Alto","उच्च","Tinggi"],
    "modelDisplay.effort.xhigh": ["极高","Extra high","Sehr hoch","Muy alto","Très élevé","非常に高","Очень высокие","極高","매우 높음","Extra alto","مرتفع جدًا","Molto alto","अति उच्च","Ekstra tinggi"],
    "modelDisplay.effort.max": ["最高","Maximum","Maximum","Máximo","Maximum","最大","Максимальные","最高","최대","Máximo","الحد الأقصى","Massimo","अधिकतम","Maksimum"],
    "modelDisplay.effort.ultra": ["超高","Ultra","Ultra","Ultra","Ultra","ウルトラ","Ультра","超高","울트라","Ultra","فائق","Ultra","अल्ट्रा","Ultra"],
};

export const modelDisplayMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    languages.map((language, index) => [language, Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]]))]),
) as Record<Locale, Record<string, string>>;
