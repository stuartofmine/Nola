import type { Locale } from '../i18n';

const languages: readonly Locale[] = ["zh-Hans","en","de","es","fr","ja","ru","zh-Hant","ko","pt-BR","ar","it","hi","id"];
type Translations = readonly [string, string, string, string, string, string, string, string, string, string, string, string, string, string];
const entries: Record<string, Translations> = {
    "commandPalette.title": ["命令面板","Command Palette","Befehlspalette","Paleta de comandos","Palette de commandes","コマンドパレット","Палитра команд","命令面板","명령 팔레트","Paleta de comandos","لوحة الأوامر","Tavolozza comandi","कमांड पैलेट","Palet Perintah"],
    "commandPalette.search": ["搜索对话与命令","Search conversations and commands","Unterhaltungen und Befehle suchen","Buscar conversaciones y comandos","Rechercher des conversations et commandes","会話とコマンドを検索","Поиск диалогов и команд","搜尋對話與指令","대화 및 명령 검색","Pesquisar conversas e comandos","البحث في المحادثات والأوامر","Cerca conversazioni e comandi","वार्तालाप और कमांड खोजें","Cari percakapan dan perintah"],
    "commandPalette.conversations": ["对话","Conversations","Unterhaltungen","Conversaciones","Conversations","会話","Диалоги","對話","대화","Conversas","المحادثات","Conversazioni","बातचीत","Percakapan"],
    "commandPalette.noResults": ["没有匹配的对话或命令","No matching conversations or commands","Keine passenden Unterhaltungen oder Befehle","No hay conversaciones ni comandos coincidentes","Aucune conversation ni commande correspondante","一致する会話またはコマンドはありません","Нет подходящих бесед или команд","沒有相符的對話或指令","일치하는 대화 또는 명령이 없습니다","Nenhuma conversa ou comando correspondente","لا توجد محادثات أو أوامر مطابقة","Nessuna conversazione o comando corrispondente","कोई मेल खाने वाली बातचीत या कमांड नहीं","Tidak ada percakapan atau perintah yang cocok"],
    "commandPalette.focusComposer": ["聚焦输入栏","Focus Composer","Eingabefeld fokussieren","Enfocar editor","Activer le champ de saisie","入力欄にフォーカス","Перейти к полю ввода","聚焦輸入欄","작성기에 집중","Focar compositor","التركيز على محرر الرسائل","Focus su compositore","कंपोज़र पर फ़ोकस करें","Fokus pada Komposer"],
    "commandPalette.sectionActions": ["操作","Actions","Aktionen","Acciones","Actions","操作","Действия","操作","작업","Ações","إجراءات","Azioni","कार्रवाइयां","Tindakan"],
    "commandPalette.sectionView": ["视图","View","Ansicht","Vista","Affichage","表示","Вид","檢視","보기","Visualizar","عرض","Visualizza","देखें","Lihat"],
    "commandPalette.sectionDestinations": ["目标","Destinations","Ziele","Destinos","Destinations","移動先","Назначения","目標","대상","Destinos","الوجهات","Destinazioni","गंतव्य","Tujuan"],
};

export const commandPaletteMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    languages.map((language, index) => [language, Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]]))]),
) as Record<Locale, Record<string, string>>;
