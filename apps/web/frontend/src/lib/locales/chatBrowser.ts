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
    previewTitle: ['托管浏览器实时预览', 'Managed browser live preview', 'Live-Vorschau des verwalteten Browsers', 'Vista en vivo del navegador administrado', 'Aperçu en direct du navigateur géré', '管理ブラウザーのライブプレビュー', 'Предпросмотр управляемого браузера', '託管瀏覽器即時預覽', '관리형 브라우저 실시간 미리보기'],
    expand: ['展开', 'Expand', 'Vergrößern', 'Ampliar', 'Agrandir', '拡大', 'Развернуть', '展開', '펼치기'],
    collapse: ['收起', 'Collapse', 'Verkleinern', 'Reducir', 'Réduire', '閉じる', 'Свернуть', '收合', '접기'],
    native: ['浏览器 Host', 'Browser host', 'Browser-Host', 'Host del navegador', 'Hôte du navigateur', 'ブラウザー Host', 'Хост браузера', '瀏覽器 Host', '브라우저 호스트'],
    connected: ['已连接', 'Connected', 'Verbunden', 'Conectado', 'Connecté', '接続済み', 'Подключено', '已連線', '연결됨'],
    disconnected: ['未连接', 'Not connected', 'Nicht verbunden', 'Sin conexión', 'Non connecté', '未接続', 'Не подключено', '未連線', '연결 안 됨'],
    loading: ['正在检查连接…', 'Checking connection…', 'Verbindung wird geprüft…', 'Comprobando conexión…', 'Vérification de la connexion…', '接続を確認中…', 'Проверка подключения…', '正在檢查連線…', '연결 확인 중…'],
    loadFailed: ['无法获取浏览器连接状态，请重试。', 'Could not load browser connection status. Try again.', 'Browserstatus konnte nicht geladen werden. Erneut versuchen.', 'No se pudo cargar la conexión. Inténtalo de nuevo.', 'Impossible de charger la connexion. Réessayez.', '接続状態を取得できませんでした。再試行してください。', 'Не удалось загрузить состояние подключения. Повторите попытку.', '無法取得瀏覽器連線狀態，請重試。', '브라우저 연결 상태를 불러올 수 없습니다. 다시 시도하세요.'],
    extensionTitle: ['Chrome 扩展（Nola Native Browser Bridge）', 'Chrome Extension (Nola Native Browser Bridge)', 'Chrome-Erweiterung (Nola Native Browser Bridge)', 'Extensión de Chrome (Nola Native Browser Bridge)', 'Extension Chrome (Nola Native Browser Bridge)', 'Chrome 拡張機能（Nola Native Browser Bridge）', 'Расширение Chrome (Nola Native Browser Bridge)', 'Chrome 擴充功能（Nola Native Browser Bridge）', 'Chrome 확장 프로그램 (Nola Native Browser Bridge)'],
    extensionHint: ['从 Chrome 应用商店安装官方扩展，让 Nola 直接查看并操作你当前打开的浏览器标签页。', 'Install the official extension from the Chrome Web Store so Nola can inspect and operate your active browser tabs.', 'Installiere die offizielle Erweiterung aus dem Chrome Web Store, damit Nola deine aktiven Browser-Tabs prüfen und steuern kann.', 'Instala la extensión oficial desde Chrome Web Store para que Nola inspeccione y controle tus pestañas activas.', 'Installez l’extension officielle depuis le Chrome Web Store afin que Nola puisse consulter et piloter vos onglets actifs.', 'Chrome ウェブストアから公式拡張機能をインストールすると、Nola が開いているタブを直接確認・操作できます。', 'Установите официальное расширение из Интернет-магазина Chrome, чтобы Nola могла просматривать активные вкладки и управлять ими.', '從 Chrome 線上應用程式商店安裝官方擴充功能，讓 Nola 直接檢視並操作你目前開啟的瀏覽器分頁。', 'Chrome 웹 스토어에서 공식 확장 프로그램을 설치하면 Nola가 활성 브라우저 탭을 직접 확인하고 제어할 수 있습니다.'],
    installExtension: ['前往 Chrome 应用商店安装', 'Install from Chrome Web Store', 'Im Chrome Web Store installieren', 'Instalar desde Chrome Web Store', 'Installer depuis le Chrome Web Store', 'Chrome ウェブストアからインストール', 'Установить из Chrome Web Store', '前往 Chrome 線上商店安裝', 'Chrome 웹 스토어에서 설치'],
};

export const chatBrowserMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatBrowser.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
