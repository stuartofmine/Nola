package com.nola.agent.context

import com.nola.core.*
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.repository.ConversationRepository
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.ModelInput
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.serialization.json.*
import javax.inject.Inject

/** Executes Application's maintenance transaction; never independently patches
 * session memory and lineage. Source changes reject the entire commit. */
class ConversationArchiveWriter @Inject constructor(
    private val conversationRepository: ConversationRepository,
    private val application: AndroidApplicationRuntime,
    private val summaryService: ChatContextSummaryService,
) {
    internal class CanonicalSnapshot(
        val source: JsonObject, val conversation: Conversation, val messages: List<ConversationMessage>,
    )

    internal fun source(conversationId: String, budget: AgentCoreContextPrepareBudget): JsonObject =
        application.prepareContextCompaction(conversationId, budget.keepRecentMessages)

    internal suspend fun readSnapshot(
        conversationId: String, source: JsonObject = application.prepareContextCompaction(conversationId),
    ): CanonicalSnapshot? {
        require(source["conversation_id"] == JsonPrimitive(conversationId))
        val conversation = conversationRepository.getConversation(conversationId) ?: return null
        return CanonicalSnapshot(source, conversation, conversationRepository.getActiveMessages(conversationId))
    }

    internal suspend fun prepare(
        conversationId: String, request: AndroidContextRequest, terminal: CanonicalSnapshot?, usageOnly: Boolean,
        projectMessages: (List<ConversationMessage>) -> List<JsonObject>,
    ): AndroidPreparedContext {
        if (usageOnly) require(terminal != null && request.mode == "normal" &&
            terminal.source["has_archive_candidates"] == JsonPrimitive(false))
        val snapshot = terminal ?: requireNotNull(readSnapshot(conversationId))
        require(snapshot.conversation.id == conversationId)
        val source = snapshot.source
        val conversation = snapshot.conversation
        // Only the terminal request was built from this exact canonical read.
        // At submission the request can also carry a not-yet-admitted user message.
        val canonical = if (terminal == null) projectMessages(snapshot.messages) else request.messages
        val pending = if (terminal != null) emptyList() else {
            val canonicalIDs = canonical.mapNotNull { it["id"]?.jsonPrimitive?.content }.toSet()
            request.messages.filter { it["id"]?.jsonPrimitive?.content !in canonicalIDs }.map {
                JsonObject(it + ("ephemeral" to JsonPrimitive(true)))
            }
        }
        val original = AgentCoreContextPrepareInput(mode = request.mode, components = request.components,
            messages = if (pending.isEmpty()) canonical else canonical + pending,
            tools = request.tools, budget = request.budget, existingSummary = conversation.sessionMemory)
        currentCoroutineContext().ensureActive()
        val plan = application.executeQuery(buildJsonObject {
            put("type", "context"); put("command", buildJsonObject {
                put("type", "prepare_maintenance"); put("source", source)
                put("input", Json.encodeToJsonElement(original))
            })
        }).jsonObject
        var output = AgentCoreContextPreparation.decodeOutput(plan.getValue("output"))
        // A deferred usage estimate must never invoke a model or commit a summary,
        // even if the source changed between reading the version and the messages.
        if (!usageOnly && output.action == "summary_required") {
            val archive = requireNotNull(output.archiveRequest)
            val instructions = plan.getValue("instructions").jsonPrimitive.content
            val summary = summaryService.summarize(conversationId, archive, instructions,
                requireNotNull(request.budget.contextWindowTokens) { "Compaction context window is missing" },
                request.budget.reservedOutputTokens)
            currentCoroutineContext().ensureActive()
            // The summary can take time. Re-read both the version and the
            // canonical history before asking Core to commit it.
            val validated = requireNotNull(readSnapshot(conversationId))
            val current = original.copy(existingSummary = validated.conversation.sessionMemory,
                messages = projectMessages(validated.messages) + pending)
            output = AgentCoreContextPreparation.decodeOutput(application.execute(buildJsonObject {
                put("type", "context"); put("command", buildJsonObject {
                    put("type", "commit_maintenance"); put("input", buildJsonObject {
                        put("source", plan.getValue("source")); put("validated_source", validated.source)
                        put("original_input", plan.getValue("input")); put("current_input", Json.encodeToJsonElement(current))
                        put("summary", summary); put("committed_at_ms", System.currentTimeMillis())
                    })
                })
            }))
        }
        check(output.action == "ready") { "Application did not prepare a ready context" }
        return AndroidPreparedContext(request.route, ModelInput(userPrefs = request.userPrefs,
            canonicalMessages = output.messages, tools = output.tools, contextPayloadDigest = output.payloadDigest), output,
            turnContextComponents = nonSystemTurnContextComponents(request.components))
    }
}
