// SPDX-License-Identifier: AGPL-3.0-only
//! The worker emits stable codes. The caller chooses the locale for every turn.
pub(crate) fn message(locale: &str, code: &str) -> &'static str {
    let lang = match locale {
        "zh-Hans" => 1,
        "zh-Hant" => 2,
        "ja" => 3,
        "ko" => 4,
        "de" => 5,
        "es" => 6,
        "fr" => 7,
        "ru" => 8,
        _ => 0,
    };
    let messages:[&str;9]=match code{
        "desktop"=>[
            "On the Windows host, sign in, unlock the desktop and handle any system prompts locally.",
            "请在执行操作的 Windows 主机上登录并解锁桌面，在本机处理系统确认提示。",
            "請在執行操作的 Windows 主機上登入並解鎖桌面，在本機處理系統確認提示。",
            "操作対象の Windows ホストでサインインし、ロックを解除して、システムの確認画面に直接応答してください。",
            "Windows 호스트에 로그인하고 잠금을 해제한 뒤 시스템 확인 요청을 직접 처리하세요.",
            "Melde dich am Windows-Host an, entsperre den Desktop und beantworte Systemabfragen vor Ort.",
            "Inicia sesión en el equipo Windows, desbloquea el escritorio y responde allí a los avisos del sistema.",
            "Ouvrez une session sur l’hôte Windows, déverrouillez le bureau et répondez sur place aux demandes du système.",
            "Войдите в Windows на хосте, разблокируйте рабочий стол и ответьте на системные запросы на самом компьютере."
        ],
        "focus"=>[
            "Bring the target window to the foreground on the Windows host and check that the control is visible.",
            "请在 Windows 主机上将目标窗口切到前台，确认控件未被遮挡。",
            "請在 Windows 主機上將目標視窗切到前景，確認控制項未被遮住。",
            "Windows ホストで対象ウィンドウを手前に表示し、操作対象が見えることを確認してください。",
            "Windows 호스트에서 대상 창을 앞으로 가져오고 컨트롤이 보이는지 확인하세요.",
            "Hole das Zielfenster auf dem Windows-Host nach vorne und prüfe, ob das Steuerelement sichtbar ist.",
            "Pon la ventana de destino en primer plano en Windows y comprueba que se vea el control.",
            "Placez la fenêtre cible au premier plan sur l’hôte Windows et vérifiez que le contrôle est visible.",
            "Выведите нужное окно на передний план в Windows и убедитесь, что элемент виден."
        ],
        "target"=>[
            "No unique, usable target. Refresh the window or control list and choose one match.",
            "无法唯一定位可操作的目标。请刷新窗口或控件列表，指定一个匹配项。",
            "無法唯一定位可操作的目標。請重新整理視窗或控制項列表，指定一個相符項目。",
            "対象を特定できません。ウィンドウまたはコントロールの一覧を更新し、1 件選んでください。",
            "대상을 특정할 수 없습니다. 창 또는 컨트롤 목록을 새로 고치고 하나를 선택하세요.",
            "Kein eindeutiges Ziel. Aktualisiere die Fenster- oder Steuerelementliste und wähle einen Treffer.",
            "No hay un destino único disponible. Actualiza la lista de ventanas o controles y elige una coincidencia.",
            "Cible introuvable ou ambiguë. Actualisez la liste des fenêtres ou des contrôles et choisissez un résultat.",
            "Не удалось выбрать одну цель. Обновите список окон или элементов и выберите одно совпадение."
        ],
        "capture"=>[
            "Windows could not capture the screen. Check the display and capture area.",
            "Windows 无法截图，请检查所选显示器和截图区域。",
            "Windows 無法擷取畫面，請檢查所選顯示器和範圍。",
            "Windows で撮影できません。ディスプレイと範囲を確認してください。",
            "Windows 화면을 캡처하지 못했습니다. 디스플레이와 영역을 확인하세요.",
            "Windows konnte den Bildschirm nicht aufnehmen. Prüfe Anzeige und Bereich.",
            "Windows no pudo capturar la pantalla. Comprueba el monitor y la región.",
            "Capture Windows impossible. Vérifiez l’écran et la zone sélectionnée.",
            "Не удалось сделать снимок Windows. Проверьте монитор и область захвата."
        ],
        "post_capture"=>[
            "Action completed, but capture failed. Check the result before repeating the action.",
            "操作已完成，但后续截图失败。请先检查结果，避免重复操作。",
            "操作已完成，但後續截圖失敗。請先檢查結果，避免重複操作。",
            "操作は完了しましたが撮影できませんでした。繰り返す前に結果を確認してください。",
            "작업은 완료됐지만 캡처에 실패했습니다. 반복하기 전에 결과를 확인하세요.",
            "Aktion ausgeführt, Aufnahme fehlgeschlagen. Prüfe das Ergebnis vor einer Wiederholung.",
            "La acción terminó, pero falló la captura. Comprueba el resultado antes de repetirla.",
            "Action effectuée, capture impossible. Vérifiez le résultat avant de recommencer.",
            "Действие выполнено, но снимок не получен. Проверьте результат перед повтором."
        ],
        "ocr"=>[
            "Check the Windows OCR language pack or try a smaller capture area.",
            "请检查 Windows 的文字识别语言包，或缩小截图区域后重试。",
            "請檢查 Windows 的文字辨識語言套件，或縮小截圖範圍後再試。",
            "Windows の OCR 言語パックを確認するか、撮影範囲を狭めてください。",
            "Windows OCR 언어 팩을 확인하거나 캡처 영역을 줄이세요.",
            "Prüfe das OCR-Sprachpaket von Windows oder verkleinere den Aufnahmebereich.",
            "Comprueba el paquete de idioma OCR de Windows o reduce la zona de captura.",
            "Vérifiez le module linguistique OCR de Windows ou réduisez la zone de capture.",
            "Проверьте языковой пакет OCR в Windows или уменьшите область снимка."
        ],
        "clipboard"=>[
            "Clipboard text unavailable. Close any app holding the clipboard and try again.",
            "剪贴板不可用或没有文本。请检查是否被其他应用占用。",
            "剪貼簿無法使用或沒有文字。請檢查是否被其他 App 占用。",
            "クリップボードにテキストがないか、別のアプリが使用中です。",
            "클립보드에 텍스트가 없거나 다른 앱에서 사용 중입니다.",
            "Kein Text verfügbar oder die Zwischenablage wird von einer anderen App verwendet.",
            "El portapapeles no contiene texto o está ocupado por otra aplicación.",
            "Le presse-papiers ne contient pas de texte ou est occupé par une autre application.",
            "В буфере обмена нет текста или он занят другим приложением."
        ],
        "invalid"=>[
            "Unsupported Windows action or invalid arguments. Check the tool parameters.",
            "Windows 不支持此操作或参数无效，请检查工具参数。",
            "Windows 不支援此操作或參數無效，請檢查工具參數。",
            "Windows で未対応の操作か、引数が無効です。設定を確認してください。",
            "Windows에서 지원하지 않는 작업이거나 인수가 잘못되었습니다. 매개변수를 확인하세요.",
            "Nicht unterstützte Windows-Aktion oder ungültige Parameter. Prüfe die Eingaben.",
            "Acción de Windows no admitida o argumentos no válidos. Revisa los parámetros.",
            "Action Windows non prise en charge ou arguments incorrects. Vérifiez les paramètres.",
            "Действие не поддерживается в Windows или переданы неверные параметры. Проверьте их."
        ],
        _=>[
            "Windows could not complete the action. Check the result. Handle elevated or protected windows locally.",
            "Windows 未能完成操作。请先检查结果，管理员窗口或受保护的界面需在主机上手动处理。",
            "Windows 未能完成操作。請先檢查結果，系統管理員視窗或受保護的畫面需在主機上手動處理。",
            "操作を完了できません。結果を確認し、管理者用または保護された画面は Windows ホストで直接操作してください。",
            "작업을 완료하지 못했습니다. 결과를 확인하고 관리자 창이나 보호된 화면은 Windows 호스트에서 직접 처리하세요.",
            "Aktion unvollständig. Prüfe das Ergebnis und bediene geschützte Fenster oder Adminfenster direkt am Windows-Host.",
            "No se completó la acción. Comprueba el resultado y gestiona las ventanas protegidas o de administrador en el equipo Windows.",
            "Action incomplète. Vérifiez le résultat et traitez les fenêtres protégées ou administrateur sur l’hôte Windows.",
            "Действие не завершено. Проверьте результат. Работайте с защищёнными окнами и окнами администратора на хосте Windows."
        ]
    };
    messages[lang]
}
