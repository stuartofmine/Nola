package com.nola.data.remote.api

import com.nola.data.remote.dto.ModelsListResponse
import com.nola.data.remote.dto.NotificationsListResponse

interface BackendApiService {
    suspend fun listModels(): ModelsListResponse
    suspend fun getNotifications(limit: Int = 50, unreadOnly: Boolean = false): NotificationsListResponse
    suspend fun markNotificationRead(id: String)
    suspend fun markAllNotificationsRead()
}
