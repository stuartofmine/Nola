import type { Locale } from '../i18n';

const languages: readonly Locale[] = ["zh-Hans","en","de","es","fr","ja","ru","zh-Hant","ko","pt-BR","ar","it","hi","id"];
type Translations = readonly [string, string, string, string, string, string, string, string, string, string, string, string, string, string];
const entries: Record<string, Translations> = {
    "chatPermission.waiting": ["等待你的确认","Waiting for your approval","Wartet auf deine Freigabe","Esperando tu aprobación","En attente de votre accord","承認待ち","Ждёт вашего разрешения","等待你的確認","승인 대기 중","Aguardando sua aprovação","في انتظار موافقتك","In attesa della tua approvazione","आपके अनुमोदन की प्रतीक्षा है","Menunggu persetujuan Anda"],
    "chatPermission.submitting": ["正在提交决定…","Submitting decision…","Entscheidung wird übermittelt…","Enviando decisión…","Envoi de la décision…","判断を送信中…","Отправка решения…","正在送出決定…","결정 전송 중…","Enviando decisão…","جارٍ إرسال القرار…","Invio della decisione…","निर्णय सबमिट किया जा रहा है…","Mengirim keputusan…"],
    "chatPermission.deny": ["拒绝","Deny","Ablehnen","Denegar","Refuser","拒否","Отклонить","拒絕","거부","Negar","رفض","Nega","अस्वीकार करें","Tolak"],
    "chatPermission.allowConversation": ["本会话允许","Allow for conversation","Für dieses Gespräch erlauben","Permitir en esta conversación","Autoriser pour cette conversation","この会話で許可","Разрешить для беседы","此對話允許","이 대화에서 허용","Permitir para a conversa","السماح لهذه المحادثة","Consenti per la conversazione","बातचीत के लिए अनुमति दें","Izinkan untuk percakapan"],
    "chatPermission.allowOnce": ["仅允许本次","Allow once","Einmal erlauben","Permitir una vez","Autoriser une fois","今回のみ許可","Разрешить один раз","僅允許本次","이번만 허용","Permitir uma vez","السماح مرة واحدة","Consenti una volta","एक बार अनुमति दें","Izinkan sekali"],
    "chatPermission.allowAlwaysPrefix": ["始终允许「{prefix} *」","Always allow \"{prefix} *\"","„{prefix} *“ immer erlauben","Permitir siempre «{prefix} *»","Toujours autoriser « {prefix} * »","「{prefix} *」を常に許可","Всегда разрешать «{prefix} *»","始終允許「{prefix} *」","\"{prefix} *\" 항상 허용","Sempre permitir \"{prefix} *\"","السماح دائمًا لـ \"{prefix} *\"","Consenti sempre \"{prefix} *\"","\"{prefix} *\" को हमेशा अनुमति दें","Selalu izinkan \"{prefix} *\""],
    "chatPermission.highRisk": ["高风险","High Risk","Hohes Risiko","Alto riesgo","Risque élevé","高リスク","Высокий риск","高風險","고위험","Risco alto","خطورة عالية","Rischio elevato","उच्च जोखिम","Risiko Tinggi"],
    "chatPermission.inactive": ["此请求已不再等待确认。","This request is no longer awaiting a decision.","Diese Anfrage wartet nicht mehr auf eine Entscheidung.","Esta solicitud ya no espera una decisión.","Cette demande n’attend plus de décision.","この要求は確認待ちではありません。","Этот запрос больше не ожидает решения.","此請求已不再等待確認。","이 요청은 더 이상 결정을 기다리지 않습니다.","Esta solicitação não está mais aguardando uma decisão.","لم يعد هذا الطلب بانتظار قرار.","Questa richiesta non è più in attesa di una decisione.","यह अनुरोध अब किसी निर्णय की प्रतीक्षा में नहीं है।","Permintaan ini tidak lagi menunggu keputusan."],
};

export const chatPermissionMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    languages.map((language, index) => [language, Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]]))]),
) as Record<Locale, Record<string, string>>;
