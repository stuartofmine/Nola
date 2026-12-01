import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    title: ['浏览器', 'Browser', 'Browser', 'Navegador', 'Navigateur', 'ブラウザー', 'Браузер', '瀏覽器', '브라우저'],
    refresh: ['刷新', 'Refresh', 'Aktualisieren', 'Actualizar', 'Actualiser', '更新', 'Обновить', '重新整理', '새로고침'],
    managed: ['托管浏览器', 'Managed browser', 'Verwalteter Browser', 'Navegador administrado', 'Navigateur géré', '管理ブラウザー', 'Управляемый браузер', '託管瀏覽器', '관리형 브라우저'],
    active: ['已连接', 'Connected', 'Verbunden', 'Conectado', 'Connecté', '接続済み', 'Подключено', '已連線', '연결됨'],
    available: ['可用', 'Available', 'Verfügbar', 'Disponible', 'Disponible', '利用可能', 'Доступно', '可用', '사용 가능'],
    pages: ['会话页面', 'Conversation pages', 'Konversationsseiten', 'Páginas de la conversación', 'Pages de la conversation', '会話のページ', 'Страницы беседы', '對話頁面', '대화 페이지'],
    untitled: ['未命名页面', 'Untitled page', 'Unbenannte Seite', 'Página sin título', 'Page sans titre', '無題のページ', 'Страница без названия', '未命名頁面', '제목 없는 페이지'],
    noPages: ['已加载的消息中没有浏览器页面记录。', 'No browser pages were found in the loaded messages.', 'In den geladenen Nachrichten wurden keine Browserseiten gefunden.', 'No hay páginas del navegador en los mensajes cargados.', 'Aucune page de navigateur dans les messages chargés.', '読み込んだメッセージにブラウザーページはありません。', 'В загруженных сообщениях нет страниц браузера.', '已載入的訊息中沒有瀏覽器頁面紀錄。', '불러온 메시지에서 브라우저 페이지를 찾을 수 없습니다.'],
    previewPending: ['已加载的浏览器活动中没有可用预览。', 'No preview is available in the loaded browser activity.', 'In den geladenen Browseraktivitäten ist keine Vorschau verfügbar.', 'No hay vista previa disponible en la actividad cargada.', 'Aucun aperçu n’est disponible dans l’activité chargée.', '読み込まれたブラウザー操作にはプレビューがありません。', 'В загруженных действиях браузера нет предпросмотра.', '已載入的瀏覽器活動中沒有可用的預覽。', '불러온 브라우저 활동에 사용 가능한 미리보기가 없습니다.'],
    previewUnavailable: ['此预览只在运行浏览器的本机可用。', 'This preview is available only on the machine running the browser.', 'Diese Vorschau ist nur auf dem Rechner mit dem Browser verfügbar.', 'Esta vista previa solo está disponible en el equipo que ejecuta el navegador.', 'Cet aperçu est disponible uniquement sur l’ordinateur qui exécute le navigateur.', 'このプレビューはブラウザーを実行しているマシンでのみ利用できます。', 'Предпросмотр доступен только на компьютере, где запущен браузер.', '此預覽僅在執行瀏覽器的本機上可用。', '이 미리보기는 브라우저가 실행 중인 기기에서만 사용할 수 있습니다.'],
    previewTitle: ['托管浏览器实时预览', 'Managed browser live preview', 'Live-Vorschau des verwalteten Browsers', 'Vista en vivo del navegador administrado', 'Aperçu en direct du navigateur géré', '管理ブラウザーのライブプレビュー', 'Предпросмотр управляемого браузера', '託管瀏覽器即時預覽', '관리형 브라우저 실시간 미리보기'],
    expand: ['展开', 'Expand', 'Vergrößern', 'Ampliar', 'Agrandir', '拡大', 'Развернуть', '展開', '펼치기'],
    collapse: ['收起', 'Collapse', 'Verkleinern', 'Reducir', 'Réduire', '閉じる', 'Свернуть', '收合', '접기'],
    switchFailed: ['无法切换浏览器页面，请刷新后重试。', 'Could not switch browser page. Refresh and try again.', 'Browserseite konnte nicht gewechselt werden. Bitte aktualisieren und erneut versuchen.', 'No se pudo cambiar de página. Actualiza e inténtalo de nuevo.', 'Impossible de changer de page. Actualisez puis réessayez.', 'ブラウザーページを切り替えられませんでした。更新して再試行してください。', 'Не удалось переключить страницу браузера. Обновите и повторите попытку.', '無法切換瀏覽器頁面，請重新整理後再試。', '브라우저 페이지를 전환할 수 없습니다. 새로고침한 후 다시 시도하세요.'],
    native: ['浏览器 Host', 'Browser host', 'Browser-Host', 'Host del navegador', 'Hôte du navigateur', 'ブラウザー Host', 'Хост браузера', '瀏覽器 Host', '브라우저 호스트'],
    connected: ['已连接', 'Connected', 'Verbunden', 'Conectado', 'Connecté', '接続済み', 'Подключено', '已連線', '연결됨'],
    disconnected: ['未连接', 'Not connected', 'Nicht verbunden', 'Sin conexión', 'Non connecté', '未接続', 'Не подключено', '未連線', '연결 안 됨'],
    loading: ['正在检查连接…', 'Checking connection…', 'Verbindung wird geprüft…', 'Comprobando conexión…', 'Vérification de la connexion…', '接続を確認中…', 'Проверка подключения…', '正在檢查連線…', '연결 확인 중…'],
    loadFailed: ['无法获取浏览器连接状态，请重试。', 'Could not load browser connection status. Try again.', 'Browserstatus konnte nicht geladen werden. Erneut versuchen.', 'No se pudo cargar la conexión. Inténtalo de nuevo.', 'Impossible de charger la connexion. Réessayez.', '接続状態を取得できませんでした。再試行してください。', 'Не удалось загрузить состояние подключения. Повторите попытку.', '無法取得瀏覽器連線狀態，請重試。', '브라우저 연결 상태를 불러올 수 없습니다. 다시 시도하세요.'],
};

export const chatBrowserMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatBrowser.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
