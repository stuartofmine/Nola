// SPDX-License-Identifier: AGPL-3.0-only
//! Localize the worker's typed permission results at the tool boundary.
use serde_json::Value;

pub(super) struct Guide {
    pub unsupported: &'static str,
    accessibility: &'static str,
    screen: &'static str,
    automation: &'static str,
    observed: &'static str,
    settings: &'static str,
    reconnect: &'static str,
}

impl Guide {
    pub fn for_locale(locale: &str) -> Self {
        match locale {
            "zh-Hans" => Self {
                unsupported: "请连接到运行 Nola 的 Windows 或 macOS 主机来操作桌面。",
                accessibility: "点击和键盘输入需要「辅助功能」。",
                screen: "截图需要「屏幕与系统音频录制」权限。",
                automation: "请在「自动化」中允许启动程序控制「系统事件」。",
                observed: "操作已完成，未能获取后续截图。请先检查结果，避免重复操作。",
                settings: "在执行操作的 Mac 上，打开「系统设置 → 隐私与安全性」，为实际启动 Nola 的应用（如终端）授权。",
                reconnect: "若已开启仍无效，用 − 移除旧条目，再用 + 添加当前应用。完全退出并重开该应用，再启动 Nola。",
            },
            "zh-Hant" => Self {
                unsupported: "請連線至執行 Nola 的 Windows 或 macOS 主機來操作桌面。",
                accessibility: "點按和鍵盤輸入需要「輔助使用」。",
                screen: "截圖需要「螢幕與系統音訊錄製」權限。",
                automation: "請在「自動化」中允許啟動程式控制「系統事件」。",
                observed: "操作已完成，無法取得後續截圖。請先檢查結果，避免重複操作。",
                settings: "在執行操作的 Mac 上，打開「系統設定 → 隱私權與安全性」，授權給實際啟動 Nola 的 App（如終端機）。",
                reconnect: "若已開啟仍無效，請用 − 移除舊項目，再用 + 加入目前的 App。完全結束並重開該 App，再啟動 Nola。",
            },
            "ja" => Self {
                unsupported: "デスクトップ操作には Nola が動作する Windows または macOS ホストに接続してください。",
                accessibility: "クリックやキー入力には「アクセシビリティ」が必要です。",
                screen: "撮影には「画面収録とシステムオーディオ録音」が必要です。",
                automation: "「オートメーション」で起動元のアプリに System Events の制御を許可してください。",
                observed: "操作は完了しましたが、画面を撮影できませんでした。繰り返す前に結果を確認してください。",
                settings: "操作対象の Mac の「システム設定 → プライバシーとセキュリティ」で Nola を起動したアプリ（ターミナルなど）に許可してください。",
                reconnect: "許可済みでも動かない場合は − で古い項目を削除し、+ で現在のアプリを追加します。アプリを終了して開き直し、Nola を起動してください。",
            },
            "ko" => Self {
                unsupported: "데스크톱을 제어하려면 Nola를 실행하는 Windows 또는 macOS 호스트에 연결하세요.",
                accessibility: "클릭과 키 입력에는 손쉬운 사용 권한이 필요합니다.",
                screen: "캡처에는 화면 및 시스템 오디오 녹음 권한이 필요합니다.",
                automation: "자동화에서 실행 앱이 시스템 이벤트를 제어하도록 허용하세요.",
                observed: "작업은 완료됐지만 화면 캡처에 실패했습니다. 반복하기 전에 결과를 확인하세요.",
                settings: "작업을 실행하는 Mac의 시스템 설정 → 개인정보 보호 및 보안에서 Nola를 시작한 앱(예: 터미널)에 권한을 부여하세요.",
                reconnect: "이미 허용했다면 −로 이전 항목을 제거하고 +로 현재 앱을 추가하세요. 앱을 완전히 종료한 후 다시 열고 Nola를 시작하세요.",
            },
            "de" => Self {
                unsupported: "Verbinde dich zur Desktopsteuerung mit einem Windows- oder macOS-Host mit Nola.",
                accessibility: "Klicks und Tastatureingaben erfordern „Bedienungshilfen“.",
                screen: "Für Screenshots ist „Aufnahme von Bildschirm & Systemaudio“ erforderlich.",
                automation: "Erlaube der startenden App unter „Automation“ die Steuerung von „System Events“.",
                observed: "Aktion ausgeführt, aber der Screenshot fehlt. Prüfe das Ergebnis vor einer Wiederholung.",
                settings: "Gib auf dem ausführenden Mac unter „Systemeinstellungen → Datenschutz & Sicherheit“ die App frei, die Nola gestartet hat (z. B. Terminal).",
                reconnect: "Schon erlaubt? Entferne den alten Eintrag mit − und füge die aktuelle App mit + hinzu. Beende die App vollständig, öffne sie erneut und starte Nola.",
            },
            "es" => Self {
                unsupported: "Para controlar el escritorio, conéctate a un equipo Windows o macOS con Nola.",
                accessibility: "Los clics y el teclado requieren Accesibilidad.",
                screen: "Las capturas requieren Grabación de pantalla y audio del sistema.",
                automation: "En Automatización, permite que la app de inicio controle Eventos del Sistema.",
                observed: "La acción terminó, pero falló la captura posterior. Comprueba el resultado antes de repetirla.",
                settings: "En el Mac que ejecuta la acción, ve a Ajustes del Sistema → Privacidad y seguridad y autoriza la app que inició Nola (p. ej., Terminal).",
                reconnect: "Si ya tiene permiso, elimina la entrada anterior con − y añade la app actual con +. Cierra la app por completo, vuelve a abrirla e inicia Nola.",
            },
            "fr" => Self {
                unsupported: "Pour contrôler le bureau, connectez-vous à un hôte Windows ou macOS exécutant Nola.",
                accessibility: "Les clics et la saisie nécessitent l’autorisation Accessibilité.",
                screen: "Les captures nécessitent l’autorisation Enregistrement de l’écran et de l’audio du système.",
                automation: "Dans Automatisation, autorisez l’app de lancement à contrôler System Events.",
                observed: "Action effectuée, mais la capture a échoué. Vérifiez le résultat avant de recommencer.",
                settings: "Sur le Mac qui exécute l’action, ouvrez Réglages Système → Confidentialité et sécurité et autorisez l’app qui a lancé Nola (par exemple Terminal).",
                reconnect: "Déjà autorisée ? Retirez l’ancienne entrée avec − et ajoutez l’app actuelle avec +. Quittez complètement l’app, rouvrez-la et lancez Nola.",
            },
            "ru" => Self {
                unsupported: "Для управления рабочим столом подключитесь к хосту Windows или macOS с Nola.",
                accessibility: "Для щелчков и ввода с клавиатуры нужен «Универсальный доступ».",
                screen: "Для снимков экрана нужна «Запись экрана и системного звука».",
                automation: "В разделе «Автоматизация» разрешите приложению управлять System Events.",
                observed: "Действие выполнено, но снимок экрана не получен. Проверьте результат перед повтором.",
                settings: "На Mac, выполняющем действие, откройте «Системные настройки → Конфиденциальность и безопасность» и дайте доступ приложению, из которого запущена Nola (например, Терминалу).",
                reconnect: "Если доступ уже дан, удалите старую запись кнопкой − и добавьте текущее приложение кнопкой +. Полностью закройте приложение, откройте его и запустите Nola.",
            },
            "pt-BR" => Self {
                unsupported: "Conecte-se a um host Windows ou macOS executando o Nola para controlar a área de trabalho.",
                accessibility: "Cliques e entrada de teclado exigem permissão de Acessibilidade.",
                screen: "Capturas de tela exigem permissão de Gravação de Tela e Áudio do Sistema.",
                automation: "Em Automação, permita que o app inicializador controle System Events.",
                observed: "A ação foi concluída, mas a captura seguinte falhou. Verifique o resultado antes de repetir.",
                settings: "No Mac que executa a ação, abra Ajustes do Sistema → Privacidade e Segurança e autorize o app que iniciou o Nola (como o Terminal).",
                reconnect: "Já ativado? Remova a entrada antiga com − e adicione o app atual com +. Encerre o app completamente, abra-o de novo e inicie o Nola.",
            },
            "ar" => Self {
                unsupported: "اتصل بمضيف Windows أو macOS يشغّل Nola للتحكم في سطح المكتب.",
                accessibility: "تتطلب النقرات وإدخال لوحة المفاتيح إذن تسهيلات الاستخدام.",
                screen: "تتطلب لقطات الشاشة إذن تسجيل الشاشة وصوت النظام.",
                automation: "في قسم الأتمتة، اسمح للتطبيق المُشغِّل بالتحكم في System Events.",
                observed: "اكتمل الإجراء، لكن فشل التقاط الشاشة اللاحق. تحقّق من النتيجة قبل التكرار.",
                settings: "على جهاز Mac المُنفِّذ، افتح إعدادات النظام ← الخصوصية والأمان واسمح للتطبيق الذي شغّل Nola (مثل Terminal).",
                reconnect: "مُفعّل بالفعل؟ احذف الإدخال القديم بزر − وأضف التطبيق الحالي بزر +. أغلق التطبيق تمامًا ثم أعد فتحه وشغّل Nola.",
            },
            "it" => Self {
                unsupported: "Connettiti a un host Windows o macOS con Nola per controllare il desktop.",
                accessibility: "Clic e tastiera richiedono l'autorizzazione Accessibilità.",
                screen: "Gli screenshot richiedono l'autorizzazione Registrazione schermo e audio di sistema.",
                automation: "In Automazione, consenti all'app di avvio di controllare System Events.",
                observed: "Azione completata, ma lo screenshot successivo non è riuscito. Controlla il risultato prima di ripetere.",
                settings: "Sul Mac che esegue l'azione, apri Impostazioni di Sistema → Privacy e sicurezza e autorizza l'app che ha avviato Nola (ad esempio Terminale).",
                reconnect: "Già abilitato? Rimuovi la vecchia voce con − e aggiungi l'app corrente con +. Chiudi del tutto l'app, riaprila e riavvia Nola.",
            },
            "hi" => Self {
                unsupported: "डेस्कटॉप नियंत्रित करने के लिए Nola चलाने वाले Windows या macOS होस्ट से कनेक्ट करें।",
                accessibility: "क्लिक और कीबोर्ड इनपुट के लिए एक्सेसिबिलिटी अनुमति आवश्यक है।",
                screen: "स्क्रीनशॉट के लिए स्क्रीन और सिस्टम ऑडियो रिकॉर्डिंग अनुमति आवश्यक है।",
                automation: "ऑटोमेशन में, लॉन्च करने वाले ऐप को System Events नियंत्रित करने की अनुमति दें।",
                observed: "क्रिया पूरी हुई, लेकिन अगला स्क्रीनशॉट विफल रहा। दोहराने से पहले परिणाम जांचें।",
                settings: "क्रिया करने वाले Mac पर, सिस्टम सेटिंग्स → गोपनीयता और सुरक्षा खोलें और Nola लॉन्च करने वाले ऐप (जैसे Terminal) को अनुमति दें।",
                reconnect: "पहले से सक्षम है? − से पुरानी प्रविष्टि हटाएं और + से वर्तमान ऐप जोड़ें। ऐप को पूरी तरह बंद कर फिर खोलें और Nola चलाएं।",
            },
            "id" => Self {
                unsupported: "Hubungkan ke host Windows atau macOS yang menjalankan Nola untuk mengontrol desktop.",
                accessibility: "Klik dan input keyboard memerlukan izin Aksesibilitas.",
                screen: "Tangkapan layar memerlukan izin Perekaman Layar dan Audio Sistem.",
                automation: "Di Otomatisasi, izinkan aplikasi peluncur mengontrol System Events.",
                observed: "Tindakan selesai, tetapi tangkapan layar berikutnya gagal. Periksa hasilnya sebelum mengulangi.",
                settings: "Di Mac yang menjalankan tindakan, buka Pengaturan Sistem → Privasi & Keamanan lalu izinkan aplikasi yang menjalankan Nola (seperti Terminal).",
                reconnect: "Sudah diaktifkan? Hapus entri lama dengan − dan tambahkan aplikasi saat ini dengan +. Tutup penuh aplikasi, buka kembali, lalu jalankan Nola.",
            },
            _ => Self {
                unsupported: "Connect to a Windows or macOS host running Nola to control the desktop.",
                accessibility: "Clicks and keyboard input require Accessibility permission.",
                screen: "Screenshots require Screen Recording permission (Screen & System Audio Recording).",
                automation: "Under Automation, allow the launching app to control System Events.",
                observed: "The action completed, but the follow-up screenshot failed. Check the result before repeating it.",
                settings: "On the Mac performing the action, open System Settings → Privacy & Security and allow the app that launched Nola (such as Terminal).",
                reconnect: "Already enabled? Remove the old entry with − and add the current app with +. Quit that app completely, reopen it and start Nola again.",
            },
        }
    }

    pub fn apply(&self, result: &mut Value, status: bool) -> Option<String> {
        let message = match result.get("permission_required").and_then(Value::as_str) {
            Some("accessibility") => format!(
                "{} {} {}",
                self.accessibility, self.settings, self.reconnect
            ),
            Some("screen_recording") => format!("{} {}", self.screen, self.settings),
            Some("automation") => format!("{} {}", self.automation, self.settings),
            _ if result["observation_permission"] == "screen_recording" => {
                let warning = format!("{} {} {}", self.observed, self.screen, self.settings);
                result["screenshot_warning"] = Value::String(warning.clone());
                return Some(warning);
            }
            _ if status || result["observation_permissions"].is_array() => {
                let missing = |kind: &str| {
                    result["observation_permissions"]
                        .as_array()
                        .is_some_and(|list| list.iter().any(|item| item == kind))
                };
                let mut hints = Vec::new();
                if missing("accessibility")
                    || (status
                        && result["details"]["accessibility_permission"] == false
                        && result["details"]["accessibility_detail"] == "")
                {
                    hints.push(self.accessibility);
                }
                if missing("screen_recording")
                    || (status
                        && result["details"]["screen_recording_permission"] == false
                        && result["details"]["screen_recording_detail"] == "")
                {
                    hints.push(self.screen);
                }
                if missing("automation") {
                    hints.push(self.automation);
                }
                if hints.is_empty() {
                    return None;
                }
                hints.push(self.settings);
                if missing("accessibility") && result["ok"] == false {
                    hints.push(self.reconnect);
                }
                let hint = hints.join(" ");
                result["permission_guidance"] = Value::String(hint.clone());
                return Some(hint);
            }
            _ => return None,
        };
        result["text"] = Value::String(message.clone());
        result["display"] = Value::String(message.clone());
        Some(message)
    }
}
