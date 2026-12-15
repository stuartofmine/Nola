// SPDX-License-Identifier: Apache-2.0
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
    public static let appName = string("app.name", comment: "Application name")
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
    
    // MARK: - Onboarding
    
    
    
    // MARK: - Permissions
    
    
    
    
    public static let permissionDenied = string("permission.denied")
    public static let permissionGoToSettings = string("permission.go_to_settings")

    // Additional permission-related strings

    // Health specific
    
    // MARK: - Data Source Placeholders

    // MARK: - URL Fetcher Descriptions

    // Insufficient permission messages

    // Permissions setup view
    public static let permissionsGoToSettings = permissionGoToSettings
    
    // MARK: - Home
    public static let chatTitle = string("chat.title")
    public static let chatConversationDefaultTitle = string("chat.conversation.default_title")
    public static let chatConversationRecoveredTitle = string("chat.conversation.recovered_title")
    public static let chatErrorNoModelSelected = string("chat.error.no_model_selected")
    public static let chatErrorUnknown = string("chat.error.unknown")
    // Greeting strings

    // Home additional (MainTabView)

    public static let homeDataSourceLocalStorageLabel = string("home.data_source.local_storage")
    public static let homeDataSourcePrivacyDescription = string("home.data_source.privacy_description")




    public static let homePriorityHigh = string("home.priority.high")
    public static let homePriorityMedium = string("home.priority.medium")
    public static let homePriorityLow = string("home.priority.low")

    
    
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
    public static let dataSourceDetailStatusDisabled = string("data_source_detail.status.disabled")
    public static let dataSourceDetailStatusOK = string("data_source_detail.status.ok")
    public static let dataSourceDetailStatusInsufficient = string("data_source_detail.status.insufficient")
    public static let dataSourceDetailStatusDenied = string("data_source_detail.status.denied")
    public static let dataSourceDetailStatusNeedsAuth = string("data_source_detail.status.needs_auth")
    public static let dataSourceDetailStatPermissionStatus = string("data_source_detail.stat.permission_status")
    public static let dataSourceDetailStatSource = string("data_source_detail.stat.source")
    public static let dataSourceDetailStatEnabledValue = string("data_source_detail.stat.enabled")
    public static let dataSourceDetailStatDisabledValue = string("data_source_detail.stat.disabled")
    public static let dataSourceDetailStatEventCount = string("data_source_detail.stat.event_count")
    public static let dataSourceDetailPermissionAccessTitle = string("data_source_detail.permission.access_title")
    public static let dataSourceDetailPermissionRequestButton = string("data_source_detail.permission.request_button")
    
    
    public static let settingsSectionDataManagement = string("settings.section.data_management")
    public static let settingsExportData = string("settings.export_data")
    public static let settingsClearAllData = string("settings.clear_all_data")

    public static let settingsLogsTitle = string("settings.logs.title")
    public static let settingsLogsReload = string("settings.logs.reload")
    public static let settingsLogsEmptyTitle = string("settings.logs.empty.title")
    public static let settingsLogsEmptyDescription = string("settings.logs.empty.description")

    

    // Connection test status

    // MARK: - Model Management
    public static let modelManagementTitle = string("model.management.title")


    // Local section
    public static let modelManagementLocalTitle = string("model.management.local.title")
    public static let modelManagementLocalOfflineNote = string("model.management.local.offline_note")

    // Cloud section

    // Card / actions





    
    // Model Parameters (for ModelParametersView)
    public static let modelParametersSampling = string("model.parameters.sampling")
    public static let modelParametersMaxLength = string("model.parameters.max_length")
    public static let modelParametersTopK = string("model.parameters.top_k")
    public static let modelParametersTopP = string("model.parameters.top_p")
    public static let modelParametersTemperature = string("model.parameters.temperature")
    public static let modelParametersSave = string("model.parameters.save")
    public static let modelParametersShowThinking = string("model.parameters.show_thinking")
    public static let modelParametersStreamOutput = string("model.parameters.stream_output")
    public static let modelParametersResetDefaults = string("model.parameters.reset_defaults")

    // Form / placeholders

    // Cloud model setup

    // Cloud model setup hints

    // MARK: - Settings extra keys
    public static let settingsClearAllDataWarning = string("settings.clear_all_data.warning")
    

    public static let settingsLocalDataSize = string("settings.local_data_size")
    public static let settingsNotificationDaily = string("settings.notification.daily")
    public static let settingsNotificationWeekly = string("settings.notification.weekly")
    public static let settingsNotificationImmediate = string("settings.notification.immediate")

    public static let settingsEnableNotifications = string("settings.enable_notifications")
    public static let settingsEnableStepReminders = string("settings.enable_step_reminders")
    public static let settingsCalendarAggregateNotificationsTitle = string("settings.calendar_notifications.aggregate.title")
    
    // MARK: - Errors
    public static let errorNetworkUnauthorized = string("error.network.unauthorized")
    
    
    public static let errorNoData = string("error.no_data")

    // Local storage / conversations

    // Model download


    // Unified storage

    // Health

    // Notifications
    
    // MARK: - Alerts
    public static let alertTitle = string("alert.title")

    // MARK: - Notifications
    public static let notificationsTitle = string("notifications.title")
    public static let notificationsFilterTitle = string("notifications.filter.title")
    public static let notificationsFilterAll = string("notifications.filter.all")
    public static let notificationsFilterUnread = string("notifications.filter.unread")
    public static let notificationsSearchPlaceholder = string("notifications.search.placeholder")
    public static let notificationsMarkAllRead = string("notifications.mark_all_read")
    public static let notificationsLoadMore = string("notifications.load_more")
    public static let notificationsMarkRead = string("notifications.mark_read")
    public static let notificationsRead = string("notifications.read")

    // MARK: - Medication

    // MARK: - Tasks / Parsing
    
    // Task placeholders / labels

    // Task inline confirmation

    // MARK: - Model Test / Inference
    // Model test / UI
    public static let modelTestTitle = string("model.test.title")
    public static let modelTestMaxTokens = string("model.test.max_tokens")
    public static let modelTestResultTitle = string("model.test.result_title")


    // Model test detail view
    // MLX / Local inference specific strings
    public static let modelDownloadedStatus = string("model.downloaded.status")
    public static let modelNotDownloaded = string("model.not_downloaded")
    public static let modelTestSampleInstruction = string("model.test.sample_instruction")
    public static let mlxTestParamsTitle = string("mlx.test.params_title")
    public static let mlxTestLogsTitle = string("mlx.test.logs_title")
    public static let modelRunLocal = string("model.run.local")
    public static let modelTestGeneratedItems = string("model.test.generated_items")
    public static let modelPriorityFormat = string("model.priority.format")
    public static let modelInferenceTime = string("model.inference.time")
    // Model download view specific
    public static let modelDownloadSectionAvailable = string("model.download.section.available")
    public static let modelActionUse = string("model.action.use")
    public static let modelActionDownload = string("model.action.download")
    public static let modelLocalTestTitle = string("model.local_test.title")
    public static let modelLocalTestDesc = string("model.local_test.description")
    public static let modelAdvancedTestTitle = string("model.advanced_test.title")
    public static let modelAdvancedTestDesc = string("model.advanced_test.description")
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

    // Model source origin format

    // MARK: - Small helpers and new keys
    public static let commonBack = string("common.back")

    // URL sources usage format
    public static let urlSourcesUsageFormat = string("urlsources.usage_format")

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
    public static let scheduledActionsTitle = string("scheduled_actions.title")
    public static let scheduledActionsLatestRunSuccess = string("scheduled_actions.latest_run.success")
    public static let scheduledActionsLatestRunPartial = string("scheduled_actions.latest_run.partial")
    public static let scheduledActionsLatestRunSkipped = string("scheduled_actions.latest_run.skipped")
    public static let scheduledActionsLatestRunFailed = string("scheduled_actions.latest_run.failed")
    public static let scheduledActionsOverviewLastRun = string("scheduled_actions.overview.last_run")
    public static let scheduledActionsOverviewStatusOk = string("scheduled_actions.overview.status.ok")
    public static let scheduledActionsOverviewStatusPartial = string("scheduled_actions.overview.status.partial")
    public static let scheduledActionsOverviewStatusSkipped = string("scheduled_actions.overview.status.skipped")
    public static let scheduledActionsOverviewStatusFailed = string("scheduled_actions.overview.status.failed")
    public static let scheduledActionsRunNow = string("scheduled_actions.run_now")
    public static let scheduledActionsRunning = string("scheduled_actions.running")
    public static let scheduledActionsRunNowNoActions = string("scheduled_actions.run_now.no_actions")
    public static let scheduledActionsRunNowCompletedMessage = string("scheduled_actions.run_now.completed.message")
    public static let scheduledActionsRunNowResultFailedMessage = string("scheduled_actions.run_now.result.failed.message")
    public static let scheduledActionsRunNowResultPartialMessage = string("scheduled_actions.run_now.result.partial.message")
    public static let scheduledActionsRunNowResultSkippedMessage = string("scheduled_actions.run_now.result.skipped.message")
    public static let scheduledActionRunsTitle = string("scheduled_actions.runs.title")
    public static let scheduledActionRunsEmpty = string("scheduled_actions.runs.empty")

    // Scheduled actions - simplified UI
    public static let scheduledActionsScheduleNotSet = string("scheduled_actions.schedule.not_set")

    // Scheduled actions - run detail
    public static let scheduledActionRunDetailTitle = string("scheduled_actions.run_detail.title")
    public static let scheduledActionRunDetailSectionStatus = string("scheduled_actions.run_detail.section.status")
    public static let scheduledActionRunDetailSectionTime = string("scheduled_actions.run_detail.section.time")
    public static let scheduledActionRunDetailSectionResult = string("scheduled_actions.run_detail.section.result")
    public static let scheduledActionRunDetailSectionRetry = string("scheduled_actions.run_detail.section.retry")
    public static let scheduledActionRunDetailSectionNotifications = string("scheduled_actions.run_detail.section.notifications")

    public static let scheduledActionRunDetailLabelResult = string("scheduled_actions.run_detail.label.result")
    public static let scheduledActionRunDetailLabelStart = string("scheduled_actions.run_detail.label.start")
    public static let scheduledActionRunDetailLabelEnd = string("scheduled_actions.run_detail.label.end")
    public static let scheduledActionRunDetailLabelDuration = string("scheduled_actions.run_detail.label.duration")
    public static let scheduledActionRunDetailLabelNextEligible = string("scheduled_actions.run_detail.label.next_eligible")
    public static let scheduledActionRunDetailLabelEventsCount = string("scheduled_actions.run_detail.label.events_count")
    public static let scheduledActionRunDetailViewAnalysis = string("scheduled_actions.run_detail.view_analysis")
    public static let scheduledActionRunDetailLabelRetryAllowed = string("scheduled_actions.run_detail.label.retry_allowed")
    public static let scheduledActionRunDetailLabelRetryCount = string("scheduled_actions.run_detail.label.retry_count")
    public static let scheduledActionRunDetailLabelNotificationSent = string("scheduled_actions.run_detail.label.notification_sent")
    public static let scheduledActionRunDetailLabelEventID = string("scheduled_actions.run_detail.label.event_id")
    public static let scheduledActionRunDetailLabelModel = string("scheduled_actions.run_detail.label.model")

    // Scheduled actions - run reasons
    public static let scheduledActionRunReasonQuietHours = string("scheduled_actions.run_reason.quiet_hours")
    public static let scheduledActionRunReasonNoEvents = string("scheduled_actions.run_reason.no_events")
    public static let scheduledActionRunReasonDeduped = string("scheduled_actions.run_reason.deduped")
    public static let scheduledActionRunReasonFetchFailed = string("scheduled_actions.run_reason.fetch_failed")
    public static let scheduledActionRunReasonFetchTooLarge = string("scheduled_actions.run_reason.fetch_too_large")
    public static let scheduledActionRunReasonFetchBlocked = string("scheduled_actions.run_reason.fetch_blocked")
    public static let scheduledActionRunReasonExecutionFailed = string("scheduled_actions.run_reason.execution_failed")

    // Scheduled actions - journal sheet
    // Model status helper
    public static let modelStatusDownloading = string("model.status.downloading")
    // Generic connection failure
    // Chat / Conversation strings
    public static let chatAIThinking = string("chat.ai_thinking")
    public static let chatRetrievalInProgress = string("chat.retrieval_in_progress")

    public static let chatThinkingActive = string("chat.thinking.active")
    public static let chatThinkingProcess = string("chat.thinking.process")
    public static let chatEmptySubtitle = string("chat.empty.subtitle")
    public static let chatInputPlaceholder = string("chat.input.placeholder")
    public static let chatSend = string("chat.send")
    public static let chatClearAction = string("chat.clear.action")
    // Chat state descriptions
    public static let chatStateIdle = string("chat.state.idle")
    public static let chatStateLoadingLocal = string("chat.state.loading_local")
    public static let chatStateProcessingLocal = string("chat.state.processing_local")
    public static let chatStateProcessingCloud = string("chat.state.processing_cloud")
    public static let chatStateStreamingFormat = string("chat.state.streaming_format")
    public static let chatStateErrorFormat = string("chat.state.error_format")
    public static let chatStateCompleted = string("chat.state.completed")
    // Alerts / buttons
    public static let modelNoAvailableTitle = string("model.no_available.title")
    
    // Notification detail view
    public static let notificationLoading = string("notification.loading")
    public static let notificationDetailTitle = string("notification.detail.title")
    public static let notificationPendingTitle = string("notification.pending.title")
    public static let notificationCompleteItem = string("notification.complete_item")
    public static let notificationScheduledNotice = string("notification.scheduled.notice")
    public static let notificationMarkHandled = string("notification.mark.handled")
    public static let notificationOpenRaw = string("notification.open.raw")
    public static let notificationViewInBrowser = string("notification.view_in_browser")
    public static let notificationDetails = string("notification.details")
    public static let notificationContentUnavailable = string("notification.content.unavailable")
    public static let notificationContentRemoved = string("notification.content.removed")
    public static let notificationMarkedHandled = string("notification.marked.handled")
    public static let notificationCancelled = string("notification.cancelled")
    public static let notificationUndo = string("notification.undo")
    public static let notificationPriority = string("notification.priority")
    public static let notificationAISummaryTitle = string("notification.ai_summary.title")
    public static let notificationAISummaryDesc = string("notification.ai_summary.desc")
    public static let notificationSuggestedActions = string("notification.suggested_actions")
    public static let notificationTapSummaryAction = string("notification.tap_summary_action")
    public static let notificationAboutSummaryTitle = string("notification.about_summary.title")
    public static let notificationAboutSummaryDesc = string("notification.about_summary.desc")
    public static let notificationAIExplainTitle = string("notification.ai_explain.title")
    public static let notificationRelatedEvent = string("notification.related_event")
    public static let notificationViewDetail = string("notification.view_detail")
    public static let notificationSummaryDetailTitle = string("notification.summary_detail.title")
    // Timeline / misc
    public static let timelineAddedTime = string("timeline.added_time")
    public static let timelineScheduledNotification = string("timeline.scheduled_notification")
    public static let notificationNotesTitle = string("notification.notes.title")
    // Prompt templates
    public static let promptTemplatesCurrent = string("prompt.current")
    public static let promptTemplatesBuiltIn = string("prompt.builtin")
    public static let promptTemplatesVariables = string("prompt.variables")
    public static let promptTemplatesView = string("prompt.view")
    public static let promptTemplatesSaveAs = string("prompt.save_as_template")
    public static let promptTemplatesEstimateTokens = string("prompt.estimate.tokens")
    public static let promptTemplatesContentTitle = string("prompt.content.title")
    public static let promptTemplatesNewTitle = string("prompt.template.new_title")
    public static let promptTemplatesEditTitle = string("prompt.template.edit_title")
    public static let promptTemplatesWarning = string("prompt.warning")

    // Common copy/delete/save
    public static let commonCopy = string("common.copy")
    public static let commonDelete = string("common.delete")
    public static let commonSave = string("common.save")
    public static let commonName = string("common.name")
    public static let commonDescription = string("common.description")
    public static let promptTemplatesBasicInfo = string("prompt.basic.info")
    public static let promptTemplatesTitle = string("prompt.title")
    public static let preview = string("common.preview")
    public static let edit = string("common.edit")
    



    // MARK: - URL Data Sources
    public static let urlSourcesDeleteTitle = string("urlsources.delete.title")
    public static let urlSourcesDeleteCancel = string("urlsources.delete.cancel")
    public static let urlSourcesDeleteConfirm = string("urlsources.delete.confirm")
    public static let urlSourcesDeleteMessage = string("urlsources.delete.message")

    public static let urlSourcesDetectedFormat = string("urlsources.detected_format")
    public static let urlSourcesFormatAutoDetect = string("urlsources.format.auto_detect")
    public static let urlSourcesFormatHTML = string("urlsources.format.html")
    public static let urlSourcesFormatRSS = string("urlsources.format.rss")
    public static let urlSourcesFormatJSON = string("urlsources.format.json")
    public static let urlSourcesFormatiCalendar = string("urlsources.format.icalendar")
    public static let urlSourcesDataTypeTitle = string("urlsources.data_type.title")
    public static let urlSourcesDataTypeWillDetect = string("urlsources.data_type.will_detect")
    public static let urlSourcesURLField = string("urlsources.url_field")
    public static let urlSourcesValidationSectionTitle = string("urlsources.section.validation")
    public static let urlSourcesValidationReadyNote = string("urlsources.validation.ready_note")
    public static let urlSourcesValidationFailureNote = string("urlsources.validation.failure_note")
    public static let urlSourcesValidating = string("urlsources.validating")
    public static let urlSourcesValidateSuccess = string("urlsources.validate.success")
    public static let urlSourcesMaxLimitReached = string("urlsources.max_limit_reached")

    public static let urlSourcesSaveLabel = string("urlsources.action.save")
    public static let urlSourcesAddLabel = string("urlsources.action.add")

    // URL source history (MainTabView)

    // MARK: - Background Refresh
    public static let backgroundRefreshSectionTitle = string("background_refresh.section.title")
    public static let backgroundRefreshDisabledMessage = string("background_refresh.disabled.message")
    public static let backgroundRefreshOpenSystemSettings = string("background_refresh.open_settings")
    public static let backgroundRefreshHint = string("background_refresh.hint")
    public static let backgroundRefreshLowPowerModeNote = string("background_refresh.low_power_mode_note")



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
