package com.nola.data.remote.api

import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.remote.dto.ModelsListResponse
import com.nola.data.remote.dto.NotificationsListResponse
import io.ktor.client.HttpClient
import io.ktor.client.call.body
import io.ktor.client.request.get
import io.ktor.client.request.header
import io.ktor.client.request.post
import kotlinx.coroutines.flow.first
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
class BackendApiServiceImpl @Inject constructor(
    private val client: HttpClient,
    private val prefs: PreferenceDataStore
) : BackendApiService {

    private suspend fun baseUrl(): String = prefs.backendBaseUrl.first().ifEmpty {
        "https://api.nola.ai"
    }

    private suspend fun token(): String = prefs.backendAccessToken.first()
    private suspend fun clientUuid(): String = prefs.getOrCreateClientUuid()
    private suspend fun authHeader(): String = "Bearer ${token()}"

    private suspend fun requireToken() {
        if (token().isEmpty()) throw IllegalStateException("Not authenticated")
    }

    override suspend fun listModels(): ModelsListResponse {
        return client.get("${baseUrl()}/v1/models") {
            header("X-Client-UUID", clientUuid())
            if (token().isNotEmpty()) {
                header("Authorization", authHeader())
            }
        }.body()
    }

    override suspend fun getNotifications(limit: Int, unreadOnly: Boolean): NotificationsListResponse {
        requireToken()
        val params = buildList {
            add("limit=$limit")
            if (unreadOnly) add("unread_only=true")
        }
        return client.get("${baseUrl()}/v1/notifications?${params.joinToString("&")}") {
            header("Authorization", authHeader())
        }.body()
    }

    override suspend fun markNotificationRead(id: String) {
        requireToken()
        client.post("${baseUrl()}/v1/notifications/$id/read") {
            header("Authorization", authHeader())
        }
    }

    override suspend fun markAllNotificationsRead() {
        requireToken()
        client.post("${baseUrl()}/v1/notifications/read_all") {
            header("Authorization", authHeader())
        }
    }
}
