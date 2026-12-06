import type { Locale } from '../i18n';

const languages: readonly Locale[] = ['zh-Hans', 'en', 'de', 'es', 'fr', 'ja', 'ru', 'zh-Hant', 'ko'];
type Translations = readonly [string, string, string, string, string, string, string, string, string];
const entries: Record<string, Translations> = {
    'modelTest.title': ['测试模型', 'Test Model', 'Modell testen', 'Probar modelo', 'Tester le modèle', 'モデルをテスト', 'Проверить модель', '測試模型', '모델 테스트'],
    'modelTest.subtitle': ['使用已保存的模型配置运行测试，并查看输出和耗时。', 'Run a test with the saved model configuration and inspect its output and timing.', 'Mit der gespeicherten Modellkonfiguration testen und Ausgabe sowie Zeiten prüfen.', 'Ejecuta una prueba con la configuración guardada y revisa la salida y los tiempos.', 'Exécutez un test avec la configuration enregistrée et consultez la sortie et les durées.', '保存済みのモデル設定でテストし、出力と所要時間を確認します。', 'Проверьте модель с сохранённой конфигурацией и оцените ответ и время работы.', '使用已儲存的模型設定執行測試，並檢視輸出與耗時。', '저장된 모델 설정으로 테스트를 실행하고 출력과 소요 시간을 확인합니다.'],
    'modelTest.back': ['返回模型', 'Back to Models', 'Zurück zu Modellen', 'Volver a modelos', 'Retour aux modèles', 'モデルに戻る', 'К моделям', '返回模型', '모델로 돌아가기'],
    'modelTest.parameters': ['参数…', 'Parameters…', 'Parameter…', 'Parámetros…', 'Paramètres…', 'パラメータ…', 'Параметры…', '參數…', '매개변수…'],
    'modelTest.pane': ['模型测试区域', 'Model test section', 'Modelltestbereich', 'Sección de prueba del modelo', 'Section de test du modèle', 'モデルテストのセクション', 'Раздел проверки модели', '模型測試區域', '모델 테스트 영역'],
    'modelTest.setup': ['设置', 'Setup', 'Einrichtung', 'Configuración', 'Configuration', '設定', 'Настройка', '設定', '설정'],
    'modelTest.output': ['输出', 'Output', 'Ausgabe', 'Salida', 'Sortie', '出力', 'Ответ', '輸出', '출력'],
    'modelTest.defaultPrompt': ['请用三个简洁的要点说明 Nola 可以做什么。', 'Explain what Nola can do in three concise bullet points.', 'Erkläre in drei knappen Stichpunkten, was Nola kann.', 'Explica en tres puntos breves qué puede hacer Nola.', 'Explique en trois points concis ce que Nola peut faire.', 'Nola でできることを簡潔な箇条書き三つで説明してください。', 'Кратко объясни в трёх пунктах, что умеет Nola.', '請用三個簡潔的要點說明 Nola 可以做什麼。', 'Nola가 할 수 있는 일을 세 가지 핵심 항목으로 간결하게 설명해 주세요.'],
    'modelTest.prompt': ['测试提示词', 'Test prompt', 'Test-Prompt', 'Instrucción de prueba', 'Instruction de test', 'テスト用プロンプト', 'Тестовый запрос', '測試提示詞', '테스트 프롬프트'],
    'modelTest.notConfigured': ['尚未配置可用模型', 'No model configured', 'Kein Modell konfiguriert', 'No hay un modelo configurado', 'Aucun modèle configuré', '利用可能なモデルがありません', 'Модель не настроена', '尚未設定可用模型', '설정된 모델 없음'],
    'modelTest.safeHint': ['测试使用安全权限，不会保留测试对话；中断时可到对话页恢复。', 'Tests use safe permissions. Completed test conversations are removed; interrupted runs can be recovered in Chat.', 'Tests verwenden sichere Berechtigungen. Abgeschlossene Testdialoge werden entfernt; unterbrochene Läufe können im Chat fortgesetzt werden.', 'Las pruebas usan permisos seguros. Se eliminan las conversaciones completadas; las interrumpidas pueden recuperarse en Chat.', 'Les tests utilisent des permissions sûres. Les conversations terminées sont supprimées ; les exécutions interrompues peuvent être reprises dans Chat.', 'テストは安全な権限で実行されます。完了したテスト会話は削除され、中断した実行はチャットで再開できます。', 'Тесты используют безопасные разрешения. Завершённые тестовые диалоги удаляются; прерванные можно восстановить в чате.', '測試使用安全權限，完成後不會保留測試對話；中斷時可至對話頁恢復。', '테스트는 안전한 권한으로 실행됩니다. 완료된 테스트 대화는 삭제되며, 중단된 실행은 채팅에서 복구할 수 있습니다.'],
    'modelTest.metrics': ['指标', 'Metrics', 'Messwerte', 'Métricas', 'Mesures', '指標', 'Показатели', '指標', '지표'],
    'modelTest.firstToken': ['首字延迟', 'First token', 'Erstes Token', 'Primer token', 'Premier jeton', '最初のトークン', 'Первый токен', '首字延遲', '첫 토큰'],
    'modelTest.totalTime': ['总耗时', 'Total time', 'Gesamtdauer', 'Tiempo total', 'Durée totale', '合計時間', 'Общее время', '總耗時', '총 소요 시간'],
    'modelTest.characters': ['字符数', 'Characters', 'Zeichen', 'Caracteres', 'Caractères', '文字数', 'Символы', '字元數', '글자 수'],
    'modelTest.run': ['运行', 'Run', 'Starten', 'Ejecutar', 'Exécuter', '実行', 'Запустить', '執行', '실행'],
    'modelTest.stop': ['停止', 'Stop', 'Stoppen', 'Detener', 'Arrêter', '停止', 'Остановить', '停止', '중지'],
    'modelTest.resume': ['恢复', 'Resume', 'Fortsetzen', 'Reanudar', 'Reprendre', '再開', 'Продолжить', '繼續', '재개'],
    'modelTest.clear': ['清空', 'Clear', 'Leeren', 'Borrar', 'Effacer', 'クリア', 'Очистить', '清除', '지우기'],
    'modelTest.running': ['正在运行测试…', 'Running test…', 'Test läuft…', 'Ejecutando prueba…', 'Test en cours…', 'テストを実行中…', 'Идёт проверка…', '正在執行測試…', '테스트 실행 중…'],
    'modelTest.empty': ['运行模型测试后，输出将在这里显示。', 'Run a model test to inspect its response here.', 'Starten Sie einen Modelltest, um die Antwort hier zu sehen.', 'Ejecuta una prueba para ver aquí la respuesta.', 'Lancez un test pour voir la réponse ici.', 'モデルテストを実行すると、ここに応答が表示されます。', 'Запустите проверку модели, чтобы увидеть ответ здесь.', '執行模型測試後，輸出會顯示在這裡。', '모델 테스트를 실행하면 여기에 응답이 표시됩니다.'],
    'modelTest.failed': ['模型测试失败。', 'Model test failed.', 'Modelltest fehlgeschlagen.', 'La prueba del modelo falló.', 'Échec du test du modèle.', 'モデルテストに失敗しました。', 'Проверка модели завершилась ошибкой.', '模型測試失敗。', '모델 테스트에 실패했습니다.'],
    'modelTest.interrupted': ['连接中断；先恢复本次运行，不要重复提交。', 'Connection interrupted. Resume this run before starting another.', 'Verbindung unterbrochen. Setzen Sie diesen Lauf fort, bevor Sie einen neuen starten.', 'Conexión interrumpida. Reanuda esta ejecución antes de iniciar otra.', 'Connexion interrompue. Reprenez cette exécution avant d’en lancer une autre.', '接続が中断しました。新しいテストを始める前にこの実行を再開してください。', 'Соединение прервано. Продолжите этот запуск, прежде чем начинать новый.', '連線中斷；請先繼續本次執行，切勿重複提交。', '연결이 중단되었습니다. 새 테스트를 시작하기 전에 이 실행을 재개하세요.'],
    'modelTest.cleanupFailed': ['测试已结束，但未能删除临时会话。可在对话页查看并手动处理。', 'The test finished, but its temporary conversation could not be removed. Review it in Chat.', 'Der Test ist beendet, aber die temporäre Unterhaltung konnte nicht entfernt werden. Prüfen Sie sie im Chat.', 'La prueba terminó, pero no se pudo eliminar la conversación temporal. Revísala en Chat.', 'Le test est terminé, mais la conversation temporaire n’a pas pu être supprimée. Consultez-la dans Chat.', 'テストは完了しましたが、一時会話を削除できませんでした。チャットで確認してください。', 'Тест завершён, но временный диалог не удалось удалить. Проверьте его в чате.', '測試已結束，但無法刪除暫時對話。可至對話頁檢視並手動處理。', '테스트가 완료되었지만 임시 대화를 삭제하지 못했습니다. 채팅에서 확인하세요.'],
    'modelTest.openConversation': ['打开会话', 'Open conversation', 'Unterhaltung öffnen', 'Abrir conversación', 'Ouvrir la conversation', '会話を開く', 'Открыть диалог', '開啟對話', '대화 열기'],
    'modelTest.shortcutRunHint': ['Cmd/Ctrl+Enter 运行测试', 'Cmd/Ctrl+Enter to run', 'Cmd/Strg+Enter zum Ausführen', 'Cmd/Ctrl+Enter para ejecutar', 'Cmd/Ctrl+Entrée pour exécuter', 'Cmd/Ctrl+Enter で実行', 'Cmd/Ctrl+Enter — запустить', 'Cmd/Ctrl+Enter 執行測試', 'Cmd/Ctrl+Enter로 실행'],
    'modelTest.copyOutput': ['复制输出', 'Copy output', 'Ausgabe kopieren', 'Copiar salida', 'Copier la sortie', '出力をコピー', 'Копировать вывод', '複製輸出', '출력 복사'],
    'modelTest.copied': ['已复制', 'Copied', 'Kopiert', 'Copiado', 'Copié', 'コピー済み', 'Скопировано', '已複製', '복사됨'],
};

export const modelTestMessages = Object.fromEntries(languages.map((language, index) => [language,
    Object.fromEntries(Object.entries(entries).map(([key, values]) => [key, values[index]])),
])) as Record<Locale, Record<string, string>>;
