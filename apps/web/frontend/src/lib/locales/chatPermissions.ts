import type { Locale } from '../i18n';

const keys = ['title', 'noDetails', 'scope', 'inactive', 'ready', 'submitting', 'accepted', 'unknown', 'rejected', 'expired', 'invalid', 'deny', 'return', 'allowConversation', 'allowOnce', 'allowAlways', 'allowAlwaysPrefix', 'guidance', 'guidanceHint', 'saveGuidance', 'instructionLimit', 'retrySame', 'refresh', 'cautiousRequiresApproval', 'overwriteRequiresApproval'] as const;
const translations: Record<Locale, string[]> = {
    'zh-Hans': [
        '工具权限确认', '缺少可安全显示的调用详情，暂不能批准。', '决定仅针对当前工具请求。最终权限和执行结果由 Core 确认。',
        '此请求已不再等待确认。', '工具已暂停，等待你的决定。', '正在提交决定…', 'Host 已接收决定；等待执行状态更新，并不代表操作已完成。',
        '提交结果未知。请刷新状态，或仅重试完全相同的决定。', 'Host 未接受决定，请刷新请求状态。', '确认已过期，请刷新请求。', '权限请求无效或协议不受支持，不能批准。',
        '拒绝', '返回输入框', '本会话允许', '仅允许本次', '始终允许', '始终允许「{prefix} *」', '补充说明', '说明不会修改原工具参数，也不代表批准；提交后等待新的确认。', '提交说明',
        '说明不能为空，每条最多 4 KiB；累计最多 16 条、16 KiB。', '重试相同决定', '刷新请求状态',
        '谨慎模式需要你确认后才可执行 {tool}',
        '允许 {tool} 覆盖已有文件？',
    ],
    en: [
        'Tool permission', 'Safe call details are unavailable. Approval is disabled.', 'This decision applies to this tool request. Core confirms final authorization and execution.',
        'This request is no longer awaiting a decision.', 'The tool is paused for your decision.', 'Submitting decision…', 'Host received the decision. Awaiting execution updates; this does not mean the operation completed.',
        'Submission outcome is unknown. Refresh status or retry only the exact same decision.', 'Host did not accept the decision. Refresh request status.', 'This challenge expired. Refresh the request.', 'Invalid or unsupported permission request. Approval is disabled.',
        'Deny', 'Return to composer', 'Allow for conversation', 'Allow once', 'Always allow', 'Always allow "{prefix} *"', 'Guidance', 'Guidance does not change the original arguments or grant approval. Await a new challenge after submitting.', 'Submit guidance',
        'Guidance must be nonempty: up to 4 KiB each, 16 entries and 16 KiB total.', 'Retry same decision', 'Refresh request status',
        'Cautious mode requires approval before running {tool}',
        'Allow {tool} to overwrite an existing file?',
    ],
    de: [
        'Werkzeugberechtigung', 'Sicher anzeigbare Aufrufdetails fehlen. Genehmigung deaktiviert.', 'Die Entscheidung gilt für diese Werkzeuganfrage. Core bestätigt Berechtigung und Ausführung.',
        'Diese Anfrage wartet nicht mehr auf eine Entscheidung.', 'Das Werkzeug wartet auf Ihre Entscheidung.', 'Entscheidung wird übermittelt…', 'Host hat die Entscheidung erhalten. Ausführungsstatus steht aus; der Vorgang ist damit nicht abgeschlossen.',
        'Übermittlungsergebnis unbekannt. Status aktualisieren oder exakt dieselbe Entscheidung erneut senden.', 'Host hat die Entscheidung nicht angenommen. Anfragestatus aktualisieren.', 'Die Anfrage ist abgelaufen. Bitte aktualisieren.', 'Ungültige oder nicht unterstützte Berechtigungsanfrage. Genehmigung deaktiviert.',
        'Ablehnen', 'Zurück zur Eingabe', 'Für dieses Gespräch erlauben', 'Einmal erlauben', 'Immer erlauben', '„{prefix} *“ immer erlauben', 'Hinweis', 'Hinweise ändern weder die ursprünglichen Argumente noch erteilen sie eine Genehmigung. Danach auf eine neue Anfrage warten.', 'Hinweis senden',
        'Hinweis darf nicht leer sein: höchstens 4 KiB je Eintrag, 16 Einträge und insgesamt 16 KiB.', 'Dieselbe Entscheidung erneut senden', 'Anfragestatus aktualisieren',
        'Der vorsichtige Modus erfordert Ihre Freigabe für {tool}',
        'Darf {tool} eine vorhandene Datei überschreiben?',
    ],
    es: [
        'Permiso de herramienta', 'No hay detalles seguros de la llamada. Aprobación desactivada.', 'La decisión corresponde a esta solicitud. Core confirma la autorización y ejecución finales.',
        'Esta solicitud ya no espera una decisión.', 'La herramienta está en pausa esperando tu decisión.', 'Enviando decisión…', 'El Host recibió la decisión. Esperando el estado de ejecución; no significa que la operación haya terminado.',
        'Resultado del envío desconocido. Actualiza el estado o reintenta exactamente la misma decisión.', 'El Host no aceptó la decisión. Actualiza el estado.', 'La solicitud caducó. Actualízala.', 'Solicitud de permiso inválida o no compatible. Aprobación desactivada.',
        'Denegar', 'Volver al editor', 'Permitir en esta conversación', 'Permitir una vez', 'Permitir siempre', 'Permitir siempre «{prefix} *»', 'Indicaciones', 'Las indicaciones no cambian los argumentos originales ni autorizan la operación. Tras enviarlas, espera una nueva solicitud.', 'Enviar indicaciones',
        'Las indicaciones no pueden estar vacías: máximo 4 KiB por entrada, 16 entradas y 16 KiB en total.', 'Reintentar la misma decisión', 'Actualizar estado',
        'El modo cauteloso requiere tu aprobación para ejecutar {tool}',
        '¿Permitir que {tool} sobrescriba un archivo existente?',
    ],
    fr: [
        'Autorisation de l’outil', 'Les détails sûrs de l’appel sont indisponibles. Approbation désactivée.', 'Cette décision concerne cette demande. Core confirme l’autorisation et l’exécution finales.',
        'Cette demande n’attend plus de décision.', 'L’outil est en pause en attendant votre décision.', 'Envoi de la décision…', 'L’hôte a reçu la décision. En attente du statut d’exécution ; cela ne signifie pas que l’opération est terminée.',
        'Résultat de l’envoi inconnu. Actualisez le statut ou renvoyez exactement la même décision.', 'L’hôte n’a pas accepté la décision. Actualisez le statut.', 'La demande a expiré. Actualisez-la.', 'Demande d’autorisation invalide ou non prise en charge. Approbation désactivée.',
        'Refuser', 'Retour à la saisie', 'Autoriser pour cette conversation', 'Autoriser une fois', 'Toujours autoriser', 'Toujours autoriser « {prefix} * »', 'Instructions', 'Les instructions ne modifient pas les arguments d’origine et ne donnent pas d’autorisation. Attendez ensuite une nouvelle demande.', 'Envoyer les instructions',
        'Les instructions ne doivent pas être vides : 4 Kio par entrée, 16 entrées et 16 Kio au total au maximum.', 'Renvoyer la même décision', 'Actualiser le statut',
        'Le mode prudent nécessite votre approbation avant d’exécuter {tool}',
        'Autoriser {tool} à écraser un fichier existant ?',
    ],
    ja: [
        'ツールの権限確認', '安全に表示できる呼び出し詳細がありません。承認できません。', 'この判断は現在のツール要求に適用されます。最終的な権限と実行結果は Core が確認します。',
        'この要求は確認待ちではありません。', 'ツールは判断を待って停止しています。', '判断を送信中…', 'Host が判断を受信しました。実行状態の更新を待っています。操作の完了を意味しません。',
        '送信結果が不明です。状態を更新するか、まったく同じ判断のみ再送してください。', 'Host は判断を受け付けませんでした。状態を更新してください。', '確認期限が切れました。要求を更新してください。', '権限要求が無効、または未対応です。承認できません。',
        '拒否', '入力欄に戻る', 'この会話で許可', '今回のみ許可', '常に許可', '「{prefix} *」を常に許可', '補足指示', '指示は元の引数を変更せず、承認にもなりません。送信後は新しい確認を待ってください。', '指示を送信',
        '空の指示は送信できません。各 4 KiB、合計 16 件・16 KiB までです。', '同じ判断を再送', '要求の状態を更新',
        '慎重モードでは {tool} の実行前に承認が必要です',
        '{tool} に既存ファイルの上書きを許可しますか？',
    ],
    ru: [
        'Разрешение инструмента', 'Безопасные сведения о вызове недоступны. Одобрение отключено.', 'Решение относится к этому запросу. Core подтверждает итоговое разрешение и выполнение.',
        'Этот запрос больше не ожидает решения.', 'Инструмент приостановлен и ожидает вашего решения.', 'Отправка решения…', 'Host получил решение. Ожидается статус выполнения; это не означает завершения операции.',
        'Результат отправки неизвестен. Обновите статус или повторите строго то же решение.', 'Host не принял решение. Обновите статус запроса.', 'Срок запроса истёк. Обновите запрос.', 'Недопустимый или неподдерживаемый запрос разрешения. Одобрение отключено.',
        'Отклонить', 'Вернуться к вводу', 'Разрешить для беседы', 'Разрешить один раз', 'Разрешать всегда', 'Всегда разрешать «{prefix} *»', 'Указания', 'Указания не меняют исходные аргументы и не дают разрешения. После отправки ожидайте нового запроса.', 'Отправить указания',
        'Указания не могут быть пустыми: до 4 КиБ на запись, 16 записей и 16 КиБ суммарно.', 'Повторить то же решение', 'Обновить статус запроса',
        'Осторожный режим требует подтверждения перед запуском {tool}',
        'Разрешить {tool} перезаписать существующий файл?',
    ],
    'zh-Hant': [
        '工具權限確認', '缺少可安全顯示的呼叫詳情，目前無法核准。', '此決定僅適用於目前的工具請求。最終授權與執行結果由 Core 確認。',
        '此請求已不再等待確認。', '工具已暫停，等待你的決定。', '正在送出決定…', 'Host 已收到決定，正在等待執行狀態更新；這並不代表操作已完成。',
        '送出結果不明。請重新整理狀態，或僅重試完全相同的決定。', 'Host 未接受決定，請重新整理請求狀態。', '此確認請求已過期，請重新整理請求。', '權限請求無效或協定不受支援，無法核准。',
        '拒絕', '返回輸入框', '此對話允許', '僅允許本次', '始終允許', '始終允許「{prefix} *」', '補充說明', '補充說明不會修改原始工具參數，也不代表核准；送出後請等待新的確認請求。', '送出說明',
        '說明不可為空，每則最多 4 KiB；累計最多 16 則、16 KiB。', '重試相同決定', '重新整理請求狀態',
        '謹慎模式需要你核准後才能執行 {tool}',
        '允許 {tool} 覆寫現有檔案？',
    ],
    ko: [
        '도구 권한', '안전하게 표시할 수 있는 호출 세부 정보가 없어 승인할 수 없습니다.', '이 결정은 현재 도구 요청에 적용됩니다. 최종 권한 승인 및 실행은 Core가 확인합니다.',
        '이 요청은 더 이상 결정을 기다리지 않습니다.', '결정을 기다리며 도구가 일시 중지되었습니다.', '결정 전송 중…', 'Host가 결정을 수신했습니다. 실행 상태 업데이트를 기다리는 중이며, 작업이 완료되었음을 의미하지 않습니다.',
        '전송 결과를 알 수 없습니다. 상태를 새로고침하거나 완전히 동일한 결정만 다시 시도하세요.', 'Host가 결정을 수락하지 않았습니다. 요청 상태를 새로고침하세요.', '확인 요청이 만료되었습니다. 요청을 새로고침하세요.', '잘못되었거나 지원되지 않는 권한 요청입니다. 승인할 수 없습니다.',
        '거부', '입력창으로 돌아가기', '이 대화에서 허용', '이번만 허용', '항상 허용', '"{prefix} *" 항상 허용', '추가 안내', '안내를 보내도 원래 인수가 변경되거나 승인되지 않습니다. 전송 후 새 확인 요청을 기다려 주세요.', '안내 보내기',
        '안내는 비워 둘 수 없으며 항목당 최대 4 KiB, 총 16개 및 16 KiB까지 입력할 수 있습니다.', '같은 결정 다시 시도', '요청 상태 새로고침',
        '신중 모드에서는 {tool} 실행 전에 승인이 필요합니다',
        '{tool} 도구가 기존 파일을 덮어쓰도록 허용할까요?',
    ],
};
export const chatPermissionMessages: Record<Locale, Record<string, string>> = Object.fromEntries(
    Object.entries(translations).map(([language, values]) => {
        if (values.length !== keys.length) throw new Error(`Incomplete permission catalog: ${language}`);
        return [language, Object.fromEntries(keys.map((key, index) => [`chatPermission.${key}`, values[index]]))];
    }),
) as Record<Locale, Record<string, string>>;
