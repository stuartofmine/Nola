package com.nola.agent.context

import android.content.Context
import com.nola.R
import com.nola.core.AgentCoreContextComponent
import com.nola.core.AgentCoreContextComponentSource
import com.nola.core.AgentCoreContextPrepareBudget
import com.nola.core.AndroidContextRequest
import com.nola.core.AndroidContextRoute
import com.nola.core.AndroidPreparedContext
import com.nola.core.PersonalIntelligenceCore
import com.nola.core.toContextUsage
import com.nola.data.repository.ContextRepository
import com.nola.data.repository.contextComponent
import com.nola.data.repository.skillContextComponent
import com.nola.domain.model.ContextUsage
import com.nola.domain.model.Conversation
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.ModelParameters
import com.nola.domain.model.UploadedContent
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import javax.inject.Inject

private val ATTACHMENT_BLOCK = Regex(
    pattern = """<attachment\b([^>]*)>(.*?)</attachment>""",
    options = setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
)
private val ATTACHMENT_NAME = Regex("""name=["']([^"']+)["']""", RegexOption.IGNORE_CASE)

internal data class ChatContextPreparationRequest(
    val conversation: Conversation,
    val messages: List<ConversationMessage>,
    val currentUserText: String,
    val route: AndroidContextRoute,
    val tools: List<JsonElement> = emptyList(),
    val mode: String = "normal",
    val responseStyle: String,
    val parameters: ModelParameters,
    val uploadedSkills: List<UploadedContent>,
    val uploadedDocuments: List<UploadedContent>,
    val access: com.nola.data.local.AndroidConversationAccess = com.nola.data.local.AndroidConversationAccess(),
)

internal data class ChatContextPreparationResult(
    val prepared: AndroidPreparedContext,
    val usage: ContextUsage,
)

class ChatContextPreparer @Inject constructor(
    @ApplicationContext private val context: Context,
    private val intelligence: PersonalIntelligenceCore,
    private val contextRepository: ContextRepository,
    private val archiveWriter: ConversationArchiveWriter,
    private val usageRecorder: ChatDataSourceUsageRecorder,
) {

    private fun budget(parameters: ModelParameters) = AgentCoreContextPrepareBudget(
        contextWindowTokens = parameters.maxContextTokens,
        reservedOutputTokens = parameters.maxCompletionTokens,
    )

    internal fun terminalSource(conversationId: String, parameters: ModelParameters) =
        archiveWriter.source(conversationId, budget(parameters))

    internal suspend fun terminalSnapshot(conversationId: String, source: JsonObject) =
        archiveWriter.readSnapshot(conversationId, source)

    internal suspend fun prepare(
        request: ChatContextPreparationRequest,
        terminal: ConversationArchiveWriter.CanonicalSnapshot? = null,
        usageOnly: Boolean = false,
    ): ChatContextPreparationResult {
        val conversation = request.conversation
        require(terminal == null || (conversation === terminal.conversation && request.messages === terminal.messages))
        val builtContext = contextRepository.buildContext(
            sessionMemory = conversation.sessionMemory,
            compactedEntries = conversation.compactedMemoryEntries,
            access = request.access,
            readOnly = usageOnly,
        )
        val personalContext = if ("personal_intelligence" in request.access.blockedContextKinds) null else intelligence.recallContext(request.currentUserText)
        val payload = extractConversationPayload(request.messages)
        val systemPrompt = if (shouldIncludeSystemPrompt(request.route)) {
            com.nola.core.CoreAgentPromptComposer.compose(
                com.nola.core.AndroidSystemPrompt.agentFragments(
                    context = context,
                    responseStyle = request.responseStyle,
                    customSystemPrompt = request.parameters.customSystemPrompt,
                )
            ).rendered
        } else {
            null
        }
        val components = assembleChatContextComponents(
            systemPrompt = systemPrompt,
            builtComponents = builtContext,
            conversation = conversation,
            knowledgeTitle = context.getString(R.string.chat_conversation_knowledge),
            wikiTitle = context.getString(R.string.chat_conversation_wiki),
            personalContext = personalContext,
            uploadedSkills = request.uploadedSkills,
            uploadedDocuments = if ("document" in request.access.blockedContextKinds) emptyList() else request.uploadedDocuments,
            attachments = payload.attachments,
        ).filterNot { it.kind in request.access.blockedContextKinds }
        val prepared = archiveWriter.prepare(
            conversationId = conversation.id, terminal = terminal, usageOnly = usageOnly,
            projectMessages = { extractConversationPayload(it).messages }, request = AndroidContextRequest(
                route = request.route,
                messages = payload.messages,
                components = components,
                tools = request.tools,
                budget = budget(request.parameters),
                mode = request.mode,
                existingSummary = conversation.sessionMemory.takeIf(String::isNotBlank),
                userPrefs = mapOf(
                    "enable_thinking" to request.parameters.enableThinking.toString(),
                ),
            ),
        )
        return ChatContextPreparationResult(
            prepared = prepared,
            usage = prepared.output.toContextUsage(),
        )
    }

    internal fun recordDataSourceUsage(prepared: AndroidPreparedContext, conversationId: String, model: String?) =
        usageRecorder.record(prepared, conversationId, model)
}

internal data class ConversationPayload(
    val messages: List<JsonObject>,
    val attachments: List<AgentCoreContextComponent>,
)

internal fun extractConversationPayload(messages: List<ConversationMessage>): ConversationPayload {
    val attachments = mutableListOf<AgentCoreContextComponent>()
    val canonicalMessages = messages.map { message ->
        var content = message.text
        ATTACHMENT_BLOCK.findAll(message.text).forEachIndexed { index, match ->
            val body = match.groupValues[2].trim()
            if (body.isNotBlank()) {
                val title = ATTACHMENT_NAME.find(match.groupValues[1])?.groupValues?.get(1)
                attachments += contextComponent(
                    kind = "attachment",
                    id = "${message.id}-$index",
                    content = body,
                    source = AgentCoreContextComponentSource(
                        platform = "android",
                        title = title,
                    ),
                )
            }
            content = content.replace(match.value, "")
        }
        buildJsonObject {
            put("id", message.id)
            put("role", message.role.name)
            put("content", content.trim())
        }
    }
    return ConversationPayload(canonicalMessages, attachments)
}

internal fun assembleChatContextComponents(
    systemPrompt: String?,
    builtComponents: List<AgentCoreContextComponent>,
    conversation: Conversation,
    knowledgeTitle: String,
    wikiTitle: String,
    personalContext: String?,
    uploadedSkills: List<UploadedContent>,
    uploadedDocuments: List<UploadedContent>,
    attachments: List<AgentCoreContextComponent>,
): List<AgentCoreContextComponent> = buildList {
    systemPrompt?.takeIf(String::isNotBlank)?.let { prompt ->
        add(contextComponent("system", "android-chat-system", prompt))
    }
    addAll(builtComponents)
    conversation.knowledgePoints.takeIf(String::isNotBlank)?.let { knowledge ->
        add(
            contextComponent(
                "document",
                "conversation-knowledge-${conversation.id}",
                knowledge,
                AgentCoreContextComponentSource(
                    platform = "android",
                    title = knowledgeTitle,
                ),
            )
        )
    }
    conversation.wiki.takeIf(String::isNotBlank)?.let { wiki ->
        add(
            contextComponent(
                "document",
                "conversation-wiki-${conversation.id}",
                wiki,
                AgentCoreContextComponentSource(
                    platform = "android",
                    title = wikiTitle,
                ),
            )
        )
    }
    personalContext?.takeIf(String::isNotBlank)?.let { memory ->
        add(contextComponent("personal_intelligence", "personal-recall", memory))
    }
    val existingSkillComponentIds = builtComponents
        .filter { it.kind == "skill" }
        .mapTo(mutableSetOf()) { it.id }
    val existingSkillTitles = builtComponents
        .filter { it.kind == "skill" }
        .mapNotNullTo(mutableSetOf()) { it.source?.title }
    val existingDocumentTitles = builtComponents
        .filter { it.kind == "document" }
        .mapNotNullTo(mutableSetOf()) { it.source?.title }
    uploadedSkills.forEach { skill ->
        if (!skill.enabled || skill.name.isBlank()) return@forEach
        val skillId = skill.resourceId?.trim()?.takeIf(String::isNotEmpty) ?: skill.name
        if (existingSkillComponentIds.add("skill:$skillId") && existingSkillTitles.add(skill.name)) {
            add(skillContextComponent(skill, skillId))
        }
    }
    uploadedDocuments
        .filter { it.enabled && it.content.isNotBlank() }
        .filter { document -> existingDocumentTitles.add(document.name) }
        .forEachIndexed { index, document ->
            add(
                contextComponent(
                    "document",
                    "host-document-$index-${document.name}",
                    document.content,
                    AgentCoreContextComponentSource(platform = "host", title = document.name),
                )
            )
        }
    addAll(attachments)
}

internal fun nonSystemTurnContextComponents(
    components: List<AgentCoreContextComponent>,
): List<AgentCoreContextComponent> = components.filter { it.kind != "system" }

internal fun shouldIncludeSystemPrompt(route: AndroidContextRoute): Boolean =
    route != AndroidContextRoute.Local
