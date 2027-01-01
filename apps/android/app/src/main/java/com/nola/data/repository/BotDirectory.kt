package com.nola.data.repository

import android.content.Context
import com.nola.R
import com.nola.core.NolaJson
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.ModelParametersStore
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.remote.api.WebHostApiService
import com.nola.data.remote.dto.BotConversationReceipt
import com.nola.data.remote.dto.BotSummaryDto
import com.nola.data.remote.dto.HOST_PERMISSION_PROTOCOL_VERSION
import com.nola.domain.model.ExecutionHostBinding
import com.nola.ui.components.BotEditorStrings
import dagger.hilt.android.qualifiers.ApplicationContext
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.put

data class MobileBotRecord(val bot: BotSummaryDto, val hostId: String? = null) {
    val key: String get() = if (hostId == null) "device:" + bot.id else "host:$hostId:" + bot.id
}

/** The Bots of this phone and of the paired computer, and how a conversation with one starts. */
@Singleton
class BotDirectory @Inject constructor(
    @ApplicationContext private val context: Context,
    private val prefs: PreferenceDataStore,
    private val runtime: AndroidApplicationRuntime,
    private val webHostApi: WebHostApiService,
    private val conversations: ConversationRepository,
    private val modelParameters: ModelParametersStore,
) {
    // Conversations that the computer made and this phone has not saved yet.
    private val unsaved = mutableMapOf<String, BotConversationReceipt>()

    private class HostChanged(val messageId: Int) : IllegalStateException()

    private fun decode(payload: JsonObject, hostId: String? = null): List<MobileBotRecord> =
        NolaJson.Default.decodeFromJsonElement<List<BotSummaryDto>>(payload.getValue("bots")).map { MobileBotRecord(it, hostId) }

    /** [inComposer] leaves out those that a person does not want to pick beside the message field. */
    suspend fun device(inComposer: Boolean = false): List<MobileBotRecord> = withContext(Dispatchers.IO) {
        decode(runtime.executeQuery(buildJsonObject { put("type", "bots_list"); put("in_composer", inComposer) }).jsonObject)
    }

    /** Empty while the computer cannot be reached; the Bots of this phone stay usable. */
    suspend fun paired(inComposer: Boolean = false): List<MobileBotRecord> = withContext(Dispatchers.IO) {
        try {
            val host = prefs.pairedWebHost() ?: return@withContext emptyList()
            val found = decode(webHostApi.v2ListBots(host.address, host.token, host.pin, inComposer), host.identity)
            if (prefs.pairedWebHost()?.identity == host.identity) found else emptyList()
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { emptyList() }
    }

    /** A new conversation with this Bot. */
    suspend fun start(record: MobileBotRecord): String = if (record.hostId != null) startOnHost(record) else withContext(Dispatchers.IO) {
        conversationId(runtime.execute(buildJsonObject { put("type", "bot_conversation_create"); put("bot_id", record.bot.id) }))
    }

    /** Picked beside the message field; null leaves the Bot. Core changes a conversation without
     * messages and answers with another one otherwise. A Bot of the computer always gets its own. */
    suspend fun choose(record: MobileBotRecord?, conversation: String?): String = if (record?.hostId != null) startOnHost(record) else withContext(Dispatchers.IO) {
        conversationId(runtime.execute(buildJsonObject {
            put("type", "conversation_choose_bot")
            conversation?.let { put("conversation_id", it) }
            if (record == null) put("bot_id", JsonNull) else put("bot_id", record.bot.id)
        }))
    }

    private fun conversationId(answer: kotlinx.serialization.json.JsonElement): String =
        checkNotNull(answer.jsonObject.str("conversation_id")?.takeIf(String::isNotBlank))

    fun explain(failure: Exception, record: MobileBotRecord?): String = when {
        failure is HostChanged -> context.getString(failure.messageId)
        record != null && record.key in unsaved -> BotEditorStrings(context)("attachFailed")
        record?.hostId != null && failure is java.io.IOException -> context.getString(R.string.models_error_host_unreachable)
        failure is AndroidApplicationRuntime.RejectedMutation && failure.code == "bot_paused" -> BotEditorStrings(context)("paused")
        else -> BotEditorStrings(context)("createFailed")
    }

    private suspend fun startOnHost(record: MobileBotRecord): String {
        val host = prefs.pairedWebHost()?.takeIf { it.identity == record.hostId }
            ?: throw HostChanged(R.string.chat_error_host_identity_changed)
        val identity = webHostApi.getAgentSettings(host.address, host.token, host.pin, modelsOnly = true).hostIdentity
        if (identity?.id != host.identity) throw HostChanged(R.string.chat_error_host_identity_changed)
        if (identity.permissionProtocolVersion != HOST_PERMISSION_PROTOCOL_VERSION) {
            throw HostChanged(R.string.chat_error_host_permission_protocol)
        }
        suspend fun checkPairing() {
            val current = prefs.pairedWebHost()
            if (current?.identity != host.identity || current.address != host.address || current.pin != host.pin) {
                throw HostChanged(R.string.chat_error_host_identity_changed)
            }
        }
        checkPairing()
        val receipt = unsaved[record.key]
            ?: webHostApi.v2CreateBotConversation(host.address, host.token, record.bot.id, host.pin).also { unsaved[record.key] = it }
        checkPairing()
        val binding = ExecutionHostBinding(host.address, host.pin.takeIf(String::isNotBlank))
        val conversation = conversations.attachHostBot(host.identity, binding, receipt, modelParameters.loadParameters("web-host"))
        checkPairing()
        unsaved.remove(record.key)
        return conversation.id
    }
}
