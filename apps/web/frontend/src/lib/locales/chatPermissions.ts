import type { Locale } from '../i18n';

const keys = ['waiting', 'submitting', 'deny', 'allowConversation', 'allowOnce', 'allowAlwaysPrefix', 'highRisk', 'inactive'] as const;
const translations: Record<Locale, string[]> = {
    'zh-Hans': ['等待你的确认', '正在提交决定…', '拒绝', '本会话允许', '仅允许本次', '始终允许「{prefix} *」', '高风险', '此请求已不再等待确认。'],
    en: ['Waiting for your approval', 'Submitting decision…', 'Deny', 'Allow for conversation', 'Allow once', 'Always allow "{prefix} *"', 'High Risk', 'This request is no longer awaiting a decision.'],
    de: ['Wartet auf deine Freigabe', 'Entscheidung wird übermittelt…', 'Ablehnen', 'Für dieses Gespräch erlauben', 'Einmal erlauben', '„{prefix} *“ immer erlauben', 'Hohes Risiko', 'Diese Anfrage wartet nicht mehr auf eine Entscheidung.'],
    es: ['Esperando tu aprobación', 'Enviando decisión…', 'Denegar', 'Permitir en esta conversación', 'Permitir una vez', 'Permitir siempre «{prefix} *»', 'Alto riesgo', 'Esta solicitud ya no espera una decisión.'],
    fr: ['En attente de votre accord', 'Envoi de la décision…', 'Refuser', 'Autoriser pour cette conversation', 'Autoriser une fois', 'Toujours autoriser « {prefix} * »', 'Risque élevé', 'Cette demande n’attend plus de décision.'],
    ja: ['承認待ち', '判断を送信中…', '拒否', 'この会話で許可', '今回のみ許可', '「{prefix} *」を常に許可', '高リスク', 'この要求は確認待ちではありません。'],
    ru: ['Ждёт вашего разрешения', 'Отправка решения…', 'Отклонить', 'Разрешить для беседы', 'Разрешить один раз', 'Всегда разрешать «{prefix} *»', 'Высокий риск', 'Этот запрос больше не ожидает решения.'],
    'zh-Hant': ['等待你的確認', '正在送出決定…', '拒絕', '此對話允許', '僅允許本次', '始終允許「{prefix} *」', '高風險', '此請求已不再等待確認。'],
    ko: ['승인 대기 중', '결정 전송 중…', '거부', '이 대화에서 허용', '이번만 허용', '"{prefix} *" 항상 허용', '고위험', '이 요청은 더 이상 결정을 기다리지 않습니다.'],
};
export const chatPermissionMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    Object.entries(translations).map(([language, values]) => {
        if (values.length !== keys.length) throw new Error(`Incomplete permission catalog: ${language}`);
        return [language, Object.fromEntries(keys.map((key, index) => [`chatPermission.${key}`, values[index]]))];
    }),
) as Record<Locale, Record<string, string>>;
