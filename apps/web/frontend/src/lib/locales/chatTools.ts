import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    title: ['工具与连接', 'Tools and connections', 'Werkzeuge und Verbindungen', 'Herramientas y conexiones', 'Outils et connexions', 'ツールと接続', 'Инструменты и подключения', '工具與連線', '도구 및 연결'],
    refresh: ['刷新', 'Refresh', 'Aktualisieren', 'Actualizar', 'Actualiser', '更新', 'Обновить', '重新整理', '새로고침'],
    loading: ['正在检查工具状态…', 'Checking tool status…', 'Werkzeugstatus wird geprüft…', 'Comprobando herramientas…', 'Vérification des outils…', 'ツールの状態を確認中…', 'Проверка инструментов…', '正在檢查工具狀態…', '도구 상태 확인 중…'],
    loadFailed: ['部分工具状态无法获取，请重试。', 'Some tool status could not be loaded. Try again.', 'Ein Teil des Werkzeugstatus konnte nicht geladen werden. Erneut versuchen.', 'No se pudo cargar parte del estado. Inténtalo de nuevo.', 'Certains états n’ont pas pu être chargés. Réessayez.', '一部の状態を取得できませんでした。再試行してください。', 'Не удалось загрузить часть состояний. Повторите попытку.', '部分工具狀態無法取得，請重試。', '일부 도구 상태를 불러올 수 없습니다. 다시 시도하세요.'],
    catalog: ['工具目录', 'Tool catalog', 'Werkzeugkatalog', 'Catálogo de herramientas', 'Catalogue des outils', 'ツールカタログ', 'Каталог инструментов', '工具目錄', '도구 카탈로그'],
    catalogCount: ['{count} 项', '{count} entries', '{count} Einträge', '{count} elementos', '{count} entrées', '{count} 件', '{count} записей', '{count} 項', '{count}개'],
    browser: ['浏览器连接', 'Browser connection', 'Browserverbindung', 'Conexión del navegador', 'Connexion du navigateur', 'ブラウザー接続', 'Подключение браузера', '瀏覽器連線', '브라우저 연결'],
    connected: ['已连接', 'Connected', 'Verbunden', 'Conectado', 'Connecté', '接続済み', 'Подключено', '已連線', '연결됨'],
    disconnected: ['未连接', 'Not connected', 'Nicht verbunden', 'Sin conexión', 'Non connecté', '未接続', 'Не подключено', '未連線', '연결 안 됨'],
    catalogHint: ['目录仅列出工具定义；实际调用仍由会话权限和执行环境决定。', 'The catalog lists tool definitions, not availability. Session permissions and the execution environment govern each call.', 'Der Katalog listet Werkzeugdefinitionen, nicht deren Verfügbarkeit. Sitzungsrechte und Umgebung bestimmen die Nutzung.', 'El catálogo muestra definiciones, no disponibilidad. Los permisos y el entorno determinan cada uso.', 'Le catalogue liste des définitions, pas leur disponibilité. Les permissions et l’environnement régissent leur utilisation.', 'カタログはツール定義の一覧で、使用可否ではありません。実際の使用は権限と実行環境に従います。', 'Каталог показывает определения, а не доступность. Использование зависит от разрешений и среды.', '目錄僅列出工具定義，不代表實際可用狀態；每次呼叫仍由對話權限與執行環境決定。', '카탈로그에는 사용 가능 여부가 아니라 도구 정의가 표시됩니다. 각 호출은 대화 권한과 실행 환경에 따라 결정됩니다.'],
    manage: ['管理工具', 'Manage tools', 'Werkzeuge verwalten', 'Gestionar herramientas', 'Gérer les outils', 'ツールの管理', 'Управление инструментами', '管理工具', '도구 관리'],
    systemAccess: ['系统访问', 'System access', 'Systemzugriff', 'Acceso al sistema', 'Accès au système', 'システムアクセス', 'Доступ к системе', '系統存取', '시스템 액세스'],
    skillsMcp: ['Skills 与 MCP', 'Skills and MCP', 'Skills und MCP', 'Skills y MCP', 'Skills et MCP', 'Skills と MCP', 'Навыки и MCP', 'Skills 與 MCP', 'Skills 및 MCP'],
};

export const chatToolsMessages: Record<Locale, Record<string, string>> = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatTools.${key}`, values[index]])),
])) as Record<Locale, Record<string, string>>;
