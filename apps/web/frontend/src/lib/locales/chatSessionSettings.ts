import type { Locale } from '../i18n';

const languages: Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
const entries: Record<string, readonly [string, string, string, string, string, string, string, string, string]> = {
    setupTitle: ['选择模型，开始对话', 'Choose a model to start chatting', 'Wähle ein Modell für den Chat', 'Elige un modelo para empezar', 'Choisissez un modèle pour discuter', 'モデルを選んでチャットを開始', 'Выберите модель для чата', '選擇模型，開始對話', '모델을 선택해 대화를 시작하세요'],
    setupHint: ['可以先写下问题。添加模型后，再回到这里发送。', 'You can draft your message now. Add a model, then come back here to send it.', 'Du kannst deine Nachricht schon schreiben. Füge ein Modell hinzu und kehre zum Senden hierher zurück.', 'Ya puedes escribir tu mensaje. Añade un modelo y vuelve aquí para enviarlo.', 'Vous pouvez déjà rédiger votre message. Ajoutez un modèle, puis revenez ici pour l’envoyer.', '先にメッセージを書いておけます。モデルを追加したら、ここに戻って送信してください。', 'Можете написать сообщение сейчас. Добавьте модель и вернитесь сюда, чтобы отправить его.', '可以先寫下問題。新增模型後，再回到這裡傳送。', '먼저 메시지를 작성해도 됩니다. 모델을 추가한 뒤 여기로 돌아와 보내세요.'],
    setupChoices: ['在这里添加模型，或从这台设备操作另一台电脑上的 Nola。草稿会保留在这里。', 'Add a model here or use this device to control Nola on another computer. Your draft stays here.', 'Füge hier ein Modell hinzu oder steuere Nola auf einem anderen Computer von hier aus. Dein Entwurf bleibt hier.', 'Añade un modelo aquí o controla Nola en otro equipo desde este dispositivo. El borrador se queda aquí.', 'Ajoutez un modèle ici ou pilotez Nola sur un autre ordinateur depuis cet appareil. Votre brouillon reste ici.', 'ここでモデルを追加するか、この端末から別のパソコンの Nola を操作できます。下書きはここに残ります。', 'Добавьте модель здесь или управляйте Nola на другом компьютере с этого устройства. Черновик останется здесь.', '在這裡新增模型，或從這台裝置操作另一台電腦上的 Nola。草稿會保留在這裡。', '여기에서 모델을 추가하거나 이 기기로 다른 컴퓨터의 Nola를 제어하세요. 초안은 여기에 남습니다.'],
    model: ['模型', 'Model', 'Modell', 'Modelo', 'Modèle', 'モデル', 'Модель', '模型', '모델'],
    noModel: ['未配置模型', 'No model', 'Kein Modell', 'Sin modelo', 'Aucun modèle', 'モデル未設定', 'Нет модели', '尚未設定模型', '모델 미설정'],
    autoModel: ['自动选择默认模型', 'Automatically use default model', 'Standardmodell automatisch verwenden', 'Usar automáticamente el modelo predeterminado', 'Utiliser automatiquement le modèle par défaut', '既定モデルを自動使用', 'Автоматически использовать модель по умолчанию', '自動使用預設模型', '기본 모델 자동 사용'],
    configureModel: ['添加聊天模型', 'Add a chat model', 'Chatmodell hinzufügen', 'Añadir un modelo de chat', 'Ajouter un modèle de chat', 'チャットモデルを追加', 'Добавить модель для чата', '新增聊天模型', '채팅 모델 추가'],
    inherit: ['继承默认', 'Inherit default', 'Vorgabe übernehmen', 'Heredar valor predeterminado', 'Hériter de la valeur par défaut', '既定値を継承', 'Наследовать настройку', '繼承預設', '기본값 상속'],
    reasoning: ['思考强度', 'Thinking effort', 'Denkaufwand', 'Esfuerzo de razonamiento', 'Effort de raisonnement', '思考の強さ', 'Усилие рассуждения', '思考強度', '사고 강도'],
    automatic: ['提供商默认', 'Provider default', 'Anbietervorgabe', 'Valor del proveedor', 'Valeur du fournisseur', 'プロバイダーの既定値', 'Настройка провайдера', '提供者預設', '제공자 기본값'],
    concise: ['简洁', 'Concise', 'Knapp', 'Conciso', 'Concis', '簡潔', 'Кратко', '簡潔', '간결함'],
    balanced: ['均衡', 'Balanced', 'Ausgewogen', 'Equilibrado', 'Équilibré', '均衡', 'Сбалансированно', '均衡', '균형'],
    detailed: ['详细', 'Detailed', 'Ausführlich', 'Detallado', 'Détaillé', '詳細', 'Подробно', '詳細', '상세함'],
    none: ['无', 'None', 'Kein', 'Ninguno', 'Aucun', 'なし', 'Нет', '無', '없음'],
    minimal: ['极低', 'Minimal', 'Minimal', 'Mínimo', 'Minimal', '最小', 'Минимум', '極低', '최소'],
    low: ['低', 'Low', 'Niedrig', 'Bajo', 'Faible', '低', 'Низкое', '低', '낮음'],
    medium: ['中', 'Medium', 'Mittel', 'Medio', 'Moyen', '中', 'Среднее', '中', '보통'],
    high: ['高', 'High', 'Hoch', 'Alto', 'Élevé', '高', 'Высокое', '高', '높음'],
    xhigh: ['极高', 'Extra high', 'Sehr hoch', 'Muy alto', 'Très élevé', '非常に高い', 'Очень высокое', '極高', '매우 높음'],
    ultra: ['超高', 'Ultra', 'Ultra', 'Ultra', 'Ultra', 'ウルトラ', 'Ультра', '超高', '울트라'],
    max: ['最高', 'Maximum', 'Maximum', 'Máximo', 'Maximum', '最大', 'Максимум', '最高', '최대'],
};
export const chatSessionMessages = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [`chatSession.${key}`, values[index]])),
]));
