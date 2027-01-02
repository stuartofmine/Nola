// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements Localizable logic in the iOS service layer.
// - Interfaces:
//   - L10n
// - APIs:
//   - none
//
//
//  Localizable.swift
//  Nola
//
//  Centralized localization system supporting multiple languages.
//

import Foundation
import SwiftUI

/// Localization manager for the app.
public final class L10n {
    /// Current language (follows system settings by default).
    nonisolated public static var currentLanguage: String {
        Locale.current.language.languageCode?.identifier ?? "en"
    }
    
    /// Localized string lookup.
    nonisolated public static func string(_ key: String, comment: String = "") -> String {
        NSLocalizedString(key, comment: comment)
    }

    /// Localized format string lookup.
    nonisolated public static func format(_ key: String, _ args: CVarArg..., comment: String = "") -> String {
        String(format: NSLocalizedString(key, comment: comment), arguments: args)
    }
}

// MARK: - Localization Keys

extension L10n {
    // MARK: - App Name & Common
    public static let ok = string("common.ok")
    public static let create = string("common.create")
    public static let cancel = string("common.cancel")
    public static let confirm = string("common.confirm")
    public static let done = string("common.done")
    public static let back = string("common.back")
    public static let yes = string("common.yes")
    public static let no = string("common.no")
    public static let skip = string("common.skip")
    public static let next = string("common.next")
    public static let previous = string("common.previous")
    public static let close = string("common.close")
    public static let settings = string("common.settings")
    
    // MARK: - Permissions

    public static let permissionGoToSettings = string("permission.go_to_settings")

    // Permissions setup view
    public static let permissionsGoToSettings = permissionGoToSettings
    
    // MARK: - Home
    public static let chatTitle = string("chat.title")
    public static let chatConversationDefaultTitle = string("chat.conversation.default_title")
    public static let chatErrorNoModelSelected = string("chat.error.no_model_selected")
    public static let chatErrorUnknown = string("chat.error.unknown")

    public static let homeDataSourceLocalStorageLabel = string("home.data_source.local_storage")
    public static let homeDataSourcePrivacyDescription = string("home.data_source.privacy_description")

    // MARK: - Settings

    public static let settingsDataSourceContacts = string("settings.data_source.contacts")
    public static let settingsDataSourceCalendars = string("settings.data_source.calendars")
    public static let settingsDataSourceReminders = string("settings.data_source.reminders")
    public static let dataSourceContactsSubtitle = string("datasource.contacts.subtitle")
    public static let dataSourceCalendarsSubtitle = string("datasource.calendars.subtitle")
    public static let dataSourceRemindersSubtitle = string("datasource.reminders.subtitle")

    // MARK: - Data Source Detail
    public static let dataSourceDetailOpenSystemSettings = string("data_source_detail.open_system_settings")
    public static let dataSourceDetailRefreshing = string("data_source_detail.refreshing")
    public static let dataSourceDetailRefreshNow = string("data_source_detail.refresh_now")
    public static let dataSourceDetailSectionHealthOverview = string("data_source_detail.section.health_overview")
    public static let dataSourceDetailInfoEventCount = string("data_source_detail.info.event_count")
    public static let dataSourceDetailSectionError = string("data_source_detail.section.error")
    public static let dataSourceDetailPermissionAlertTitle = string("data_source_detail.permission_alert.title")
    public static let dataSourceDetailErrorAlertTitle = string("data_source_detail.error_alert.title")
    public static let dataSourceDetailStatPermissionStatus = string("data_source_detail.stat.permission_status")

    public static let settingsSectionDataManagement = string("settings.section.data_management")
    public static let settingsExportData = string("settings.export_data")
    public static let settingsClearAllData = string("settings.clear_all_data")

    public static let settingsLogsTitle = string("settings.logs.title")
    public static let settingsLogsReload = string("settings.logs.reload")
    public static let settingsLogsEmptyTitle = string("settings.logs.empty.title")
    public static let settingsLogsEmptyDescription = string("settings.logs.empty.description")

    // MARK: - Model Management
    public static let modelManagementTitle = string("model.management.title")

    // Local section
    public static let modelManagementLocalTitle = string("model.management.local.title")
    public static let modelManagementLocalOfflineNote = string("model.management.local.offline_note")

    // Model Parameters (for ModelParametersView)
    public static let modelParametersSave = string("model.parameters.save")
    public static let modelParametersResetDefaults = string("model.parameters.reset_defaults")

    // MARK: - Settings extra keys
    public static let settingsClearAllDataWarning = string("settings.clear_all_data.warning")

    public static let settingsLocalDataSize = string("settings.local_data_size")

    // MARK: - Model Test / Inference

    // Model download view specific
    public static let modelDownloadSectionAvailable = string("model.download.section.available")
    public static let modelActionUse = string("model.action.use")
    public static let modelActionDownload = string("model.action.download")
    public static let modelDiskSpaceTitle = string("model.disk_space.title")
    public static let modelDiskDownloadedSize = string("model.disk.downloaded_size")
    public static let modelDeleteAllModels = string("model.delete_all.title")
    public static let modelNotesTitle = string("model.notes.title")
    public static let modelNotesDownloadWifi = string("model.notes.download_wifi")
    public static let modelNotesSaved = string("model.notes.saved")
    public static let modelNotesDeleteSpace = string("model.notes.delete_space")
    public static let modelNotesSourceSuggestion = string("model.notes.source_suggestion")

    // Model status strings
    public static let modelStatusNotDownloaded = string("model.status.not_downloaded")
    public static let modelStatusDownloadFailed = string("model.status.failed")
    public static let modelStatusPaused = string("model.status.paused")
    // Added: human-friendly statuses
    public static let modelDownloadedCount = string("model.downloaded.count")

    // MARK: - Small helpers and new keys
    public static let commonBack = string("common.back")

    // Model delete confirmations
    public static let modelDeleteConfirmSingle = string("model.delete.confirm_single")
    public static let modelDeleteConfirmAll = string("model.delete.confirm_all")

    // Model download progress / size / speed formats
    public static let modelDownloadProgressFormat = string("model.download.progress_format")
    public static let modelDownloadByteProgressFormat = string("model.download.byte_progress_format")
    public static let modelDownloadSpeedFormat = string("model.download.speed_format")
    public static let modelDownloadSizeFormat = string("model.download.size_format")
    
    // Model delete alert buttons/titles
    public static let modelDeleteTitle = string("model.delete.title")
    public static let modelDeleteCancel = string("model.delete.cancel")
    public static let modelDeleteConfirm = string("model.delete.confirm")

    // Model download availability messages
    public static let modelDownloadAvailableOffline = string("model.download.available_offline")
    public static let modelDownloadIncomplete = string("model.download.incomplete")

    // Main tab / Home view strings
    public static let dataSourcesTitle = string("data_sources.title")
    public static let homeRefresh = string("home.refresh")
    public static let homeDashboardPartialSourcesFailedTitle = string("home.dashboard.partial_sources_failed.title")
    public static let homeFeatureHealthTitle = string("home.feature.health.title")
    public static let homeFeatureHealthSubtitle = string("home.feature.health.subtitle")

    // Model status helper
    public static let modelStatusDownloading = string("model.status.downloading")

    public static let chatThinkingActive = string("chat.thinking.active")
    public static let chatThinkingProcess = string("chat.thinking.process")
    public static let chatEmptySubtitle = string("chat.empty.subtitle")
    public static let chatInputPlaceholder = string("chat.input.placeholder")
    public static let chatSend = string("chat.send")
    // Alerts / buttons
    public static let modelNoAvailableTitle = string("model.no_available.title")
    
    // Common copy/delete/save
    public static let commonDelete = string("common.delete")
    public static let commonSave = string("common.save")
    public static let commonName = string("common.name")
    public static let preview = string("common.preview")
    public static let edit = string("common.edit")

    // MARK: - URL Data Sources
    public static let urlSourcesDeleteTitle = string("urlsources.delete.title")
    public static let urlSourcesDeleteCancel = string("urlsources.delete.cancel")
    public static let urlSourcesDeleteConfirm = string("urlsources.delete.confirm")

    public static let urlSourcesDetectedFormat = string("urlsources.detected_format")
    public static let urlSourcesFormatAutoDetect = string("urlsources.format.auto_detect")
    public static let urlSourcesFormatHTML = string("urlsources.format.html")
    public static let urlSourcesFormatRSS = string("urlsources.format.rss")
    public static let urlSourcesFormatJSON = string("urlsources.format.json")
    public static let urlSourcesFormatiCalendar = string("urlsources.format.icalendar")
    public static let urlSourcesDataTypeTitle = string("urlsources.data_type.title")
    public static let urlSourcesURLField = string("urlsources.url_field")
    public static let urlSourcesValidating = string("urlsources.validating")
    public static let urlSourcesValidateSuccess = string("urlsources.validate.success")
    public static let urlSourcesMaxLimitReached = string("urlsources.max_limit_reached")

    public static let urlSourcesSaveLabel = string("urlsources.action.save")
    public static let urlSourcesAddLabel = string("urlsources.action.add")

    // Models view
    public static let modelsTitle = string("models.title")

    // Relative times
    public static let relativeJustNow = string("relative.just_now")
}

// MARK: - String Extension for Easy Localization

extension String {
    /// Localized version of the string.
    var localized: String {
        NSLocalizedString(self, comment: "")
    }
    
    /// Localized with arguments.
    func localized(_ args: CVarArg...) -> String {
        String(format: NSLocalizedString(self, comment: ""), arguments: args)
    }
}
