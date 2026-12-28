import type { Locale } from '../i18n';

const keys = ['title', 'scope', 'model', 'autoModel', 'unavailableModel', 'modelScope', 'permission', 'inherit', 'workspaceAuto', 'cautious', 'allowAll', 'permissionHint', 'reasoning', 'automatic', 'concise', 'balanced', 'detailed', 'none', 'minimal', 'low', 'medium', 'high', 'xhigh', 'ultra', 'max', 'temperature', 'topP', 'maxOutputTokens', 'maxContextLength', 'seed', 'inheritedValue', 'save', 'saving', 'saved', 'reload', 'reloadTitle', 'reloadBody', 'reloadConfirm', 'conflict', 'loadFailed', 'saveFailed', 'selectFailed', 'invalidResponse', 'invalidPermission', 'invalidReasoning', 'invalidNumber', 'invalidModel', 'busy'] as const;
const translations: Record<Locale, string[]> = {
    'zh-Hans': ['会话设置', '仅影响当前会话。模型参数继承模型默认值；记忆与检索继承宿主默认值。', '模型', '自动选择默认模型', '当前模型不可用；模型参数编辑已停用。', '模型选择只影响此会话。', '权限模式', '继承默认', '工作区自主', '谨慎', '全部允许', '权限仍由 Core 对具体工具与资源做最终判断。', '思考强度', '提供商默认', '简洁', '均衡', '详细', '无', '极低', '低', '中', '高', '极高', '超高', '最高', '温度', 'Top P', '最大输出 token', '上下文 token', '随机种子', '模型默认：{value}', '保存会话设置', '正在保存…', '会话设置已保存。', '刷新', '放弃草稿并刷新？', '刷新将放弃当前未保存的更改。', '放弃并刷新', '会话配置已被其他操作修改。草稿已保留，请确认后刷新。', '无法加载会话设置。', '保存结果未确认；草稿已保留，请刷新核对。', '模型选择未确认，请刷新会话。', '会话配置响应无效。', '权限模式无效。', '思考强度不受模型支持。', '数值超出范围或格式错误。', '请选择可用的聊天模型。', '当前会话正在运行，暂不能修改配置。'],
    en: ['Session settings', 'Only this conversation changes. Model parameters inherit model defaults; memory and retrieval inherit host defaults.', 'Model', 'Automatically use default model', 'The current model is unavailable; model parameter editing is disabled.', 'Model selection affects only this conversation.', 'Permission mode', 'Inherit default', 'Workspace Auto', 'Cautious', 'Allow all', 'Core still decides authorization for each concrete tool and resource.', 'Thinking effort', 'Provider default', 'Concise', 'Balanced', 'Detailed', 'None', 'Minimal', 'Low', 'Medium', 'High', 'Extra high', 'Ultra', 'Maximum', 'Temperature', 'Top P', 'Max output tokens', 'Context tokens', 'Seed', 'Model default: {value}', 'Save session settings', 'Saving…', 'Session settings saved.', 'Refresh', 'Discard draft and refresh?', 'Refreshing will discard your unsaved changes.', 'Discard and refresh', 'The session configuration changed elsewhere. Your draft is preserved; review before refreshing.', 'Could not load session settings.', 'Save was not confirmed. Your draft is preserved; refresh to verify.', 'Model selection was not confirmed. Refresh the conversation.', 'Invalid session configuration response.', 'Invalid permission mode.', 'Thinking effort is not supported by this model.', 'A numeric value is invalid or out of range.', 'Choose an available chat model.', 'This conversation is running; settings cannot be changed.'],
    de: ['Sitzungseinstellungen', 'Gilt nur für dieses Gespräch. Modellparameter übernehmen Modellvorgaben; Gedächtnis und Abruf übernehmen Host-Vorgaben.', 'Modell', 'Standardmodell automatisch verwenden', 'Aktuelles Modell nicht verfügbar; Parameterbearbeitung deaktiviert.', 'Die Modellauswahl gilt nur für dieses Gespräch.', 'Berechtigungsmodus', 'Vorgabe übernehmen', 'Arbeitsbereich-Auto', 'Vorsichtig', 'Alles erlauben', 'Core entscheidet weiterhin über jedes konkrete Werkzeug und jede Ressource.', 'Denkaufwand', 'Anbietervorgabe', 'Knapp', 'Ausgewogen', 'Ausführlich', 'Kein', 'Minimal', 'Niedrig', 'Mittel', 'Hoch', 'Sehr hoch', 'Ultra', 'Maximum', 'Temperatur', 'Top P', 'Maximale Ausgabe-Token', 'Kontext-Token', 'Seed', 'Modellvorgabe: {value}', 'Sitzungseinstellungen speichern', 'Wird gespeichert…', 'Sitzungseinstellungen gespeichert.', 'Aktualisieren', 'Entwurf verwerfen und aktualisieren?', 'Beim Aktualisieren gehen ungespeicherte Änderungen verloren.', 'Verwerfen und aktualisieren', 'Die Sitzungskonfiguration wurde anderswo geändert. Der Entwurf bleibt erhalten; vor dem Aktualisieren prüfen.', 'Sitzungseinstellungen konnten nicht geladen werden.', 'Speichern nicht bestätigt. Der Entwurf bleibt erhalten; bitte aktualisieren.', 'Modellauswahl nicht bestätigt. Gespräch aktualisieren.', 'Ungültige Sitzungskonfiguration.', 'Ungültiger Berechtigungsmodus.', 'Denkaufwand wird von diesem Modell nicht unterstützt.', 'Zahlenwert ungültig oder außerhalb des Bereichs.', 'Verfügbares Chatmodell wählen.', 'Das Gespräch läuft; Einstellungen können nicht geändert werden.'],
    es: ['Configuración de la sesión', 'Solo cambia esta conversación. Los parámetros heredan valores del modelo; memoria y consulta heredan valores del host.', 'Modelo', 'Usar automáticamente el modelo predeterminado', 'El modelo actual no está disponible; se desactivó la edición de parámetros.', 'La selección del modelo solo afecta a esta conversación.', 'Modo de permisos', 'Heredar valor predeterminado', 'Auto en espacio de trabajo', 'Prudente', 'Permitir todo', 'Core decide la autorización de cada herramienta y recurso concreto.', 'Esfuerzo de razonamiento', 'Valor del proveedor', 'Conciso', 'Equilibrado', 'Detallado', 'Ninguno', 'Mínimo', 'Bajo', 'Medio', 'Alto', 'Muy alto', 'Ultra', 'Máximo', 'Temperatura', 'Top P', 'Tokens máximos de salida', 'Tokens de contexto', 'Semilla', 'Valor del modelo: {value}', 'Guardar configuración', 'Guardando…', 'Configuración de sesión guardada.', 'Actualizar', '¿Descartar borrador y actualizar?', 'La actualización descartará los cambios sin guardar.', 'Descartar y actualizar', 'La configuración cambió en otro lugar. El borrador se conserva; revísalo antes de actualizar.', 'No se pudo cargar la configuración de la sesión.', 'No se confirmó el guardado. El borrador se conserva; actualiza para verificar.', 'No se confirmó la selección del modelo. Actualiza la conversación.', 'Respuesta de configuración inválida.', 'Modo de permisos inválido.', 'Este modelo no admite ese esfuerzo de razonamiento.', 'Valor numérico inválido o fuera de rango.', 'Elige un modelo de chat disponible.', 'La conversación está en curso; no se puede cambiar la configuración.'],
    fr: ['Paramètres de la session', 'Modifie uniquement cette conversation. Les paramètres héritent du modèle ; mémoire et récupération héritent des réglages de cet hôte.', 'Modèle', 'Utiliser automatiquement le modèle par défaut', 'Le modèle actuel est indisponible ; les paramètres ne peuvent pas être modifiés.', 'Le choix du modèle ne concerne que cette conversation.', 'Mode d’autorisation', 'Hériter de la valeur par défaut', 'Auto dans l’espace de travail', 'Prudent', 'Tout autoriser', 'Core décide toujours pour chaque outil et ressource concrets.', 'Effort de raisonnement', 'Valeur du fournisseur', 'Concis', 'Équilibré', 'Détaillé', 'Aucun', 'Minimal', 'Faible', 'Moyen', 'Élevé', 'Très élevé', 'Ultra', 'Maximum', 'Température', 'Top P', 'Tokens de sortie max.', 'Tokens de contexte', 'Graine', 'Valeur du modèle : {value}', 'Enregistrer les paramètres', 'Enregistrement…', 'Paramètres de session enregistrés.', 'Actualiser', 'Abandonner le brouillon et actualiser ?', 'L’actualisation effacera les modifications non enregistrées.', 'Abandonner et actualiser', 'La configuration a changé ailleurs. Le brouillon est conservé ; vérifiez avant d’actualiser.', 'Impossible de charger les paramètres de session.', 'Enregistrement non confirmé. Brouillon conservé ; actualisez pour vérifier.', 'Sélection du modèle non confirmée. Actualisez la conversation.', 'Réponse de configuration invalide.', 'Mode d’autorisation invalide.', 'Ce modèle ne prend pas en charge cet effort.', 'Valeur numérique invalide ou hors plage.', 'Choisissez un modèle de discussion disponible.', 'La conversation est en cours ; impossible de modifier les paramètres.'],
    ja: ['会話の設定', 'この会話にのみ適用します。モデルパラメータはモデルの既定値、メモリと取得はホストの既定値を継承します。', 'モデル', '既定モデルを自動使用', '現在のモデルは利用できません。パラメータ編集は無効です。', 'モデル選択はこの会話にのみ適用されます。', '権限モード', '既定値を継承', 'ワークスペース自動', '慎重', 'すべて許可', '個々のツールとリソースの最終的な許可は Core が判断します。', '思考の強さ', 'プロバイダーの既定値', '簡潔', '均衡', '詳細', 'なし', '最小', '低', '中', '高', '非常に高い', 'ウルトラ', '最大', '温度', 'Top P', '最大出力トークン', 'コンテキストトークン', 'シード', 'モデルの既定値: {value}', '会話設定を保存', '保存中…', '会話設定を保存しました。', '更新', '下書きを破棄して更新しますか？', '更新すると未保存の変更は失われます。', '破棄して更新', '設定が別の場所で変更されました。下書きは保持されています。更新前に確認してください。', '会話設定を読み込めませんでした。', '保存を確認できませんでした。下書きは保持されています。更新して確認してください。', 'モデル選択を確認できませんでした。会話を更新してください。', '会話設定の応答が無効です。', '権限モードが無効です。', 'このモデルは選択した思考の強さに対応していません。', '数値が無効か範囲外です。', '利用可能なチャットモデルを選択してください。', '会話の実行中は設定を変更できません。'],
    ru: ['Настройки беседы', 'Меняется только эта беседа. Параметры наследуются от модели, память и получение источников — от хоста.', 'Модель', 'Автоматически использовать модель по умолчанию', 'Текущая модель недоступна; редактирование параметров отключено.', 'Выбор модели действует только в этой беседе.', 'Режим разрешений', 'Наследовать настройку', 'Авто в рабочей области', 'Осторожный', 'Разрешить всё', 'Core по-прежнему решает вопрос доступа к каждому конкретному инструменту и ресурсу.', 'Усилие рассуждения', 'Настройка провайдера', 'Кратко', 'Сбалансированно', 'Подробно', 'Нет', 'Минимум', 'Низкое', 'Среднее', 'Высокое', 'Очень высокое', 'Ультра', 'Максимум', 'Температура', 'Top P', 'Макс. токенов ответа', 'Токены контекста', 'Зерно', 'Значение модели: {value}', 'Сохранить настройки беседы', 'Сохранение…', 'Настройки беседы сохранены.', 'Обновить', 'Отменить черновик и обновить?', 'Обновление удалит несохранённые изменения.', 'Отменить и обновить', 'Настройки беседы изменились в другом месте. Черновик сохранён; проверьте перед обновлением.', 'Не удалось загрузить настройки беседы.', 'Сохранение не подтверждено. Черновик сохранён; обновите для проверки.', 'Выбор модели не подтверждён. Обновите беседу.', 'Недопустимый ответ настроек беседы.', 'Недопустимый режим разрешений.', 'Эта модель не поддерживает выбранное усилие рассуждения.', 'Некорректное число или значение вне диапазона.', 'Выберите доступную модель чата.', 'Беседа выполняется; настройки менять нельзя.'],
    'zh-Hant': ['對話設定', '僅影響目前對話。模型參數繼承模型預設值；記憶與檢索繼承主機預設值。', '模型', '自動使用預設模型', '目前模型無法使用；模型參數編輯已停用。', '模型選擇僅影響此對話。', '權限模式', '繼承預設', '工作區自主', '謹慎', '全部允許', '各具體工具與資源的最終授權仍由 Core 決定。', '思考強度', '提供者預設', '簡潔', '均衡', '詳細', '無', '極低', '低', '中', '高', '極高', '超高', '最高', '溫度', 'Top P', '最大輸出 token', '上下文 token', '隨機種子', '模型預設：{value}', '儲存對話設定', '正在儲存…', '對話設定已儲存。', '重新整理', '捨棄草稿並重新整理？', '重新整理將捨棄目前尚未儲存的變更。', '捨棄並重新整理', '對話設定已被其他操作修改。草稿已保留，請確認後再重新整理。', '無法載入對話設定。', '儲存結果未確認；草稿已保留，請重新整理核對。', '模型選擇未確認，請重新整理對話。', '對話設定回應無效。', '權限模式無效。', '此模型不支援所選的思考強度。', '數值超出範圍或格式錯誤。', '請選擇可用的聊天模型。', '目前對話正在執行，暫時無法修改設定。'],
    ko: ['대화 설정', '이 대화에만 적용됩니다. 모델 매개변수는 모델 기본값을, 메모리와 검색은 호스트 기본값을 상속합니다.', '모델', '기본 모델 자동 사용', '현재 모델을 사용할 수 없어 모델 매개변수 편집이 비활성화되었습니다.', '모델 선택은 이 대화에만 적용됩니다.', '권한 모드', '기본값 상속', '작업 공간 자동', '신중', '모두 허용', '각 도구와 리소스에 대한 최종 권한은 Core에서 결정합니다.', '사고 강도', '제공자 기본값', '간결함', '균형', '상세함', '없음', '최소', '낮음', '보통', '높음', '매우 높음', '울트라', '최대', '온도', 'Top P', '최대 출력 토큰', '컨텍스트 토큰', '시드', '모델 기본값: {value}', '대화 설정 저장', '저장 중…', '대화 설정이 저장되었습니다.', '새로고침', '초안을 버리고 새로고침할까요?', '새로고침하면 저장하지 않은 변경 사항이 사라집니다.', '버리고 새로고침', '대화 설정이 다른 곳에서 변경되었습니다. 초안은 유지되므로 확인한 후 새로고침하세요.', '대화 설정을 불러올 수 없습니다.', '저장이 확인되지 않았습니다. 초안은 유지되므로 새로고침하여 확인하세요.', '모델 선택이 확인되지 않았습니다. 대화를 새로고침하세요.', '잘못된 대화 설정 응답입니다.', '잘못된 권한 모드입니다.', '이 모델에서는 선택한 사고 강도를 지원하지 않습니다.', '숫자 값이 잘못되었거나 범위를 벗어났습니다.', '사용 가능한 채팅 모델을 선택하세요.', '이 대화가 실행 중이므로 설정을 변경할 수 없습니다.'],
};
const seedMessages: Record<Locale, [string, string, string]> = {
    'zh-Hans': ['清除（不发送）', '指定种子', '请输入规范的有符号 64 位整数，不含空白、前导零或指数。'],
    en: ['Clear (do not send)', 'Specify seed', 'Enter a canonical signed 64-bit integer without whitespace, leading zeros, or exponents.'],
    de: ['Löschen (nicht senden)', 'Seed festlegen', 'Eine vorzeichenbehaftete 64-Bit-Ganzzahl ohne Leerzeichen, führende Nullen oder Exponenten eingeben.'],
    es: ['Borrar (no enviar)', 'Especificar semilla', 'Introduce un entero de 64 bits con signo, sin espacios, ceros iniciales ni exponentes.'],
    fr: ['Effacer (ne pas envoyer)', 'Définir la graine', 'Saisissez un entier signé sur 64 bits, sans espaces, zéros initiaux ni exposants.'],
    ja: ['クリア（送信しない）', 'シードを指定', '空白、先頭のゼロ、指数表記を含まない符号付き64ビット整数を入力してください。'],
    ru: ['Очистить (не отправлять)', 'Задать зерно', 'Введите знаковое 64-битное целое число без пробелов, ведущих нулей и экспоненты.'],
    'zh-Hant': ['清除（不傳送）', '指定種子', '請輸入標準的有號 64 位元整數，不含空白、前導零或指數。'],
    ko: ['지우기(전송 안 함)', '시드 지정', '공백, 선행 0 또는 지수 없이 표준 부호 있는 64비트 정수를 입력하세요.'],
};
const memoryMessages: Record<Locale, string[]> = {
    'zh-Hans': ['长期记忆', '开启', '关闭', '仅影响此会话后续轮次。继承宿主默认值；开启仍受宿主权限限制。'],
    en: ['Long-term memory', 'On', 'Off', 'Applies to future turns in this conversation. Inherits the host default; enabling remains subject to host permissions.'],
    de: ['Langzeitgedächtnis', 'Ein', 'Aus', 'Gilt für folgende Runden dieser Unterhaltung. Übernimmt die Host-Vorgabe; Aktivierung bleibt von Host-Berechtigungen abhängig.'],
    es: ['Memoria a largo plazo', 'Activada', 'Desactivada', 'Se aplica a los próximos turnos de esta conversación. Hereda el valor del host; la activación requiere sus permisos.'],
    fr: ['Mémoire à long terme', 'Activée', 'Désactivée', 'S’applique aux prochains tours de cette conversation. Hérite du réglage de l’hôte ; l’activation reste soumise à ses autorisations.'],
    ja: ['長期メモリ', 'オン', 'オフ', 'この会話の次回以降のターンに適用します。ホストの既定値を継承し、有効化にはホストの権限が必要です。'],
    ru: ['Долговременная память', 'Вкл.', 'Выкл.', 'Применяется к следующим ходам этой беседы. Наследует настройку хоста; включение ограничено его разрешениями.'],
    'zh-Hant': ['長期記憶', '開啟', '關閉', '僅影響此對話的後續輪次。繼承主機預設值；開啟仍受主機權限限制。'],
    ko: ['장기 메모리', '켜기', '끄기', '이 대화의 이후 턴에 적용됩니다. 호스트 기본값을 상속하며 활성화에는 호스트 권한이 필요합니다.'],
};
const retrievalMessages: Record<Locale, string[]> = {
    'zh-Hans': ['网页来源检索', '控制后续轮次自动带入的网页来源上下文。关闭后不读取 HTTP 数据源；不影响附件、本地文档、平台数据或浏览工具权限。'],
    en: ['Web-source retrieval', 'Controls automatic web-source context in future turns. Off skips HTTP data sources, without changing attachments, local documents, platform data or browser tool permissions.'],
    de: ['Abruf von Webquellen', 'Steuert automatischen Webquellen-Kontext in folgenden Runden. Aus überspringt HTTP-Datenquellen; Anhänge, lokale Dokumente, Plattformdaten und Browserberechtigungen bleiben unverändert.'],
    es: ['Consulta de fuentes web', 'Controla el contexto web automático en próximos turnos. Desactivada omite fuentes HTTP, sin cambiar adjuntos, documentos locales, datos de plataforma ni permisos del navegador.'],
    fr: ['Récupération des sources Web', 'Contrôle le contexte Web automatique des prochains tours. Désactivée, ignore les sources HTTP sans modifier pièces jointes, documents locaux, données de plateforme ou autorisations du navigateur.'],
    ja: ['Web ソースの取得', '次回以降に自動で追加する Web ソースのコンテキストを制御します。オフでは HTTP データソースを読みません。添付、ローカル文書、プラットフォームデータ、ブラウザーツール権限は変更しません。'],
    ru: ['Получение веб-источников', 'Управляет автоматическим веб-контекстом следующих ходов. Выключение пропускает HTTP-источники, не меняя вложения, локальные документы, данные платформы или разрешения браузера.'],
    'zh-Hant': ['網頁來源檢索', '控制後續輪次自動帶入的網頁來源上下文。關閉後不讀取 HTTP 資料來源；不影響附件、本機文件、平台資料或瀏覽器工具權限。'],
    ko: ['웹 소스 검색', '이후 턴에 자동으로 포함되는 웹 소스 컨텍스트를 제어합니다. 끄면 HTTP 데이터 소스를 건너뛰며 첨부 파일, 로컬 문서, 플랫폼 데이터 및 브라우저 도구 권한에는 영향을 주지 않습니다.'],
};
const catalogFailures: Record<Locale, string> = {
    'zh-Hans': '模型目录暂不可用；会话权限仍可设置。请刷新重试。', en: 'Model catalog unavailable; session permissions remain available. Refresh to retry.',
    de: 'Modellkatalog nicht verfügbar. Sitzungsrechte bleiben verfügbar. Erneut laden.', es: 'Catálogo no disponible; los permisos siguen disponibles. Vuelve a cargar.',
    fr: 'Catalogue indisponible ; les autorisations restent disponibles. Actualisez.', ja: 'モデル一覧を読み込めません。会話の権限は設定できます。再読み込みしてください。', ru: 'Каталог недоступен; права диалога доступны. Обновите страницу.',
    'zh-Hant': '模型目錄暫時無法使用；對話權限仍可設定。請重新整理重試。', ko: '모델 카탈로그를 사용할 수 없지만 대화 권한은 설정할 수 있습니다. 새로고침하여 다시 시도하세요.',
};
const noModel: Record<Locale, string> = {
    'zh-Hans': '未配置模型', 'zh-Hant': '尚未設定模型', en: 'No model', ja: 'モデル未設定',
    ko: '모델 미설정', de: 'Kein Modell', es: 'Sin modelo', fr: 'Aucun modèle', ru: 'Нет модели',
};
const configureModel: Record<Locale, string> = {
    'zh-Hans': '添加聊天模型', en: 'Add a chat model', de: 'Chatmodell hinzufügen',
    es: 'Añadir un modelo de chat', fr: 'Ajouter un modèle de chat',
    ja: 'チャットモデルを追加', ru: 'Добавить модель для чата',
    'zh-Hant': '新增聊天模型', ko: '채팅 모델 추가',
};
const setupChoices: Record<Locale, string> = {
    'zh-Hans': '在这里添加模型，或从这台设备操作另一台电脑上的 Nola。草稿会保留在这里。',
    'zh-Hant': '在這裡新增模型，或從這台裝置操作另一台電腦上的 Nola。草稿會保留在這裡。',
    en: 'Add a model here or use this device to control Nola on another computer. Your draft stays here.',
    de: 'Füge hier ein Modell hinzu oder steuere Nola auf einem anderen Computer von hier aus. Dein Entwurf bleibt hier.',
    es: 'Añade un modelo aquí o controla Nola en otro equipo desde este dispositivo. El borrador se queda aquí.',
    fr: 'Ajoutez un modèle ici ou pilotez Nola sur un autre ordinateur depuis cet appareil. Votre brouillon reste ici.',
    ja: 'ここでモデルを追加するか、この端末から別のパソコンの Nola を操作できます。下書きはここに残ります。',
    ko: '여기에서 모델을 추가하거나 이 기기로 다른 컴퓨터의 Nola를 제어하세요. 초안은 여기에 남습니다.',
    ru: 'Добавьте модель здесь или управляйте Nola на другом компьютере с этого устройства. Черновик останется здесь.',
};
const setupMessages: Record<Locale, [string, string]> = {
    'zh-Hans': ['选择模型，开始对话', '可以先写下问题。添加模型后，再回到这里发送。'],
    'zh-Hant': ['選擇模型，開始對話', '可以先寫下問題。新增模型後，再回到這裡傳送。'],
    en: ['Choose a model to start chatting', 'You can draft your message now. Add a model, then come back here to send it.'],
    ja: ['モデルを選んでチャットを開始', '先にメッセージを書いておけます。モデルを追加したら、ここに戻って送信してください。'],
    ko: ['모델을 선택해 대화를 시작하세요', '먼저 메시지를 작성해도 됩니다. 모델을 추가한 뒤 여기로 돌아와 보내세요.'],
    de: ['Wähle ein Modell für den Chat', 'Du kannst deine Nachricht schon schreiben. Füge ein Modell hinzu und kehre zum Senden hierher zurück.'],
    es: ['Elige un modelo para empezar', 'Ya puedes escribir tu mensaje. Añade un modelo y vuelve aquí para enviarlo.'],
    fr: ['Choisissez un modèle pour discuter', 'Vous pouvez déjà rédiger votre message. Ajoutez un modèle, puis revenez ici pour l’envoyer.'],
    ru: ['Выберите модель для чата', 'Можете написать сообщение сейчас. Добавьте модель и вернитесь сюда, чтобы отправить его.'],
};
export const chatSessionMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    Object.entries(translations).map(([language, values]): [string, Record<string, string>] => {
        if (values.length !== keys.length) throw new Error(`Incomplete chat session catalog: ${language}`);
        return [language, {
            'chatSession.setupTitle': setupMessages[language as Locale][0],
            'chatSession.setupHint': setupMessages[language as Locale][1],
            'chatSession.setupChoices': setupChoices[language as Locale],
            'chatSession.noModel': noModel[language as Locale],
            'chatSession.configureModel': configureModel[language as Locale], 'chatSession.catalogFailed': catalogFailures[language as Locale], ...Object.fromEntries(keys.map((key, index) => [`chatSession.${key}`, values[index]])),
            ...Object.fromEntries(['retrieval', 'retrievalScope'].map((key, index) => [`chatSession.${key}`, retrievalMessages[language as Locale][index]])),
            ...Object.fromEntries(['memory', 'memoryOn', 'memoryOff', 'memoryScope'].map((key, index) => [`chatSession.${key}`, memoryMessages[language as Locale][index]])),
            ...Object.fromEntries(['seedClear', 'seedValue', 'invalidSeed'].map((key, index) => [`chatSession.${key}`, seedMessages[language as Locale][index]])) }];
    }),
) as Record<Locale, Record<string, string>>;
