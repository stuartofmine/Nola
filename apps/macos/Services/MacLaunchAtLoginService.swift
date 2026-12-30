// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Connects the General setting to the native macOS login-item service.

import Foundation
import ServiceManagement

enum MacLaunchAtLoginError: LocalizedError, Equatable {
    case requiresInstalledApplication

    var errorDescription: String? {
        switch self {
        case .requiresInstalledApplication:
            let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
            if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") {
                return "開機啟動需要將 Nola 安裝至「應用程式」資料夾後再開啟。"
            } else if lang.hasPrefix("zh") {
                return "开机启动需要将 Nola 安装到“应用程序”文件夹后再开启。"
            } else if lang.hasPrefix("ja") {
                return "ログイン時に開く機能を使用するには、Nola を「アプリケーション」フォルダにインストールしてください。"
            } else if lang.hasPrefix("ko") {
                return "로그인 시 실행하려면 Nola를 ‘응용 프로그램’ 폴더에 설치한 후 켜 주세요."
            } else if lang.hasPrefix("de") {
                return "Für den Start bei der Anmeldung muss Nola im Ordner „Programme“ installiert sein."
            } else if lang.hasPrefix("es") {
                return "Para abrir Nola al iniciar sesión, instala primero Nola en la carpeta Aplicaciones."
            } else if lang.hasPrefix("fr") {
                return "Pour lancer Nola à l’ouverture de session, installez d’abord Nola dans le dossier Applications."
            } else if lang.hasPrefix("ru") {
                return "Для запуска при входе в систему сначала установите Nola в папку «Программы»."
            } else if lang.hasPrefix("pt") {
                return "Para iniciar no login, instale o Nola na pasta Aplicativos primeiro."
            } else if lang.hasPrefix("ar") {
                return "يتطلب التشغيل عند تسجيل الدخول تثبيت نسخة من Nola في مجلد التطبيقات."
            } else if lang.hasPrefix("it") {
                return "Per avviare Nola al login, installalo prima nella cartella Applicazioni."
            } else if lang.hasPrefix("hi") {
                return "लॉगिन पर शुरू करने के लिए Nola को Applications फ़ोल्डर में इंस्टॉल होना आवश्यक है।"
            } else if lang.hasPrefix("id") || lang.hasPrefix("in") {
                return "Peluncuran saat masuk memerlukan Nola yang terpasang di folder Aplikasi."
            } else {
                return "Launch at login requires an installed copy of Nola in Applications."
            }
        }
    }
}

enum MacLaunchAtLoginService {
    /// Never query `SMAppService.mainApp.status` from XCTest or ephemeral DerivedData/Build
    /// bundles: querying `SMAppService` registers a BackgroundTaskManagement app record
    /// pointing at the temporary build product.
    static var isEnabled: Bool {
        guard MacProcessRuntimePolicy.allowsPersistentLoginItemRegistration else {
            return false
        }
        return SMAppService.mainApp.status == .enabled
    }

    static func setEnabled(_ enabled: Bool) throws {
        if enabled {
            guard MacProcessRuntimePolicy.allowsPersistentLoginItemRegistration else {
                throw MacLaunchAtLoginError.requiresInstalledApplication
            }
            let status = SMAppService.mainApp.status
            if status != .enabled {
                try SMAppService.mainApp.register()
            }
        } else {
            guard MacProcessRuntimePolicy.allowsPersistentLoginItemRegistration else {
                return
            }
            let status = SMAppService.mainApp.status
            if status == .enabled || status == .requiresApproval {
                try SMAppService.mainApp.unregister()
            }
        }
    }

    /// Cleans up an accidental `SMAppService.mainApp` registration if an ephemeral
    /// test-host bundle is ever relaunched standalone outside XCTest.
    static func unregisterOrphanedTestHostIfNeeded() {
        guard MacProcessRuntimePolicy.isTestHostBundle(Bundle.main.bundleIdentifier) else { return }
        let status = SMAppService.mainApp.status
        if status == .enabled || status == .requiresApproval {
            try? SMAppService.mainApp.unregister()
        }
    }
}
