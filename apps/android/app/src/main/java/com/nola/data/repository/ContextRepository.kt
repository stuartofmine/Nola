package com.nola.data.repository

import com.nola.core.AgentCoreContextComponent
import com.nola.core.AgentCoreContextComponentSource
import com.nola.core.AgentCoreMemoryRecallMode
import com.nola.core.AgentCoreMemorySelection
import com.nola.core.AndroidManagedResourceAccess
import com.nola.data.local.datastore.MemoryProfileDataStore
import com.nola.domain.model.CompactedMemoryEntry
import com.nola.domain.model.ConversationMessage
import com.nola.domain.model.MemorySearchHit
import com.nola.domain.model.UploadedContent
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import javax.inject.Inject
import javax.inject.Singleton

interface ContextRepository {
    suspend fun buildContext(
        sessionMemory: String,
        compactedEntries: List<CompactedMemoryEntry>,
        access: com.nola.data.local.AndroidConversationAccess = com.nola.data.local.AndroidConversationAccess(),
        readOnly: Boolean = false,
    ): List<AgentCoreContextComponent>

    suspend fun searchMemory(
        query: String,
        sessionMemory: String,
        compactedEntries: List<CompactedMemoryEntry>,
        archivedMessages: List<ConversationMessage>,
        limit: Int = 5,
    ): List<MemorySearchHit>
}

@Singleton
class ContextRepositoryImpl @Inject constructor(
    private val memoryProfileDataStore: MemoryProfileDataStore,
) : ContextRepository {
    override suspend fun buildContext(
        sessionMemory: String,
        compactedEntries: List<CompactedMemoryEntry>,
        access: com.nola.data.local.AndroidConversationAccess,
        readOnly: Boolean,
    ): List<AgentCoreContextComponent> {
        val profile = memoryProfileDataStore.contextProfile(access.blockedContextKinds)
        val resourcePrincipalId = if (readOnly) requireNotNull(memoryProfileDataStore.resourcePrincipalId())
            else memoryProfileDataStore.getOrCreateResourcePrincipalId()
        val enabledSkills = profile.uploadedSkills.filter {
            it.enabled && it.content.isNotBlank() &&
                AndroidManagedResourceAccess.canReadContent(it, resourcePrincipalId)
        }
        val documents = if ("document" in access.blockedContextKinds) emptyList() else profile.uploadedDocuments.filter { it.enabled && it.content.isNotBlank() }
        return buildList {
            if ("user_preference" !in access.blockedContextKinds) profile.userPreferences.forEachIndexed { index, preference ->
                add(contextComponent("user_preference", "preference-$index", preference))
            }
            val coreMemoryRecords = if ("personal_intelligence" in access.blockedContextKinds) emptyList() else profile.memoryRecords.filter { memory ->
                memory.scope == "global" && memory.owner == kotlinx.serialization.json.buildJsonObject {
                    put("kind", JsonPrimitive("profile")); put("profile_id", JsonPrimitive("local"))
                }
            }
            val selectedLongTermMemory = AgentCoreMemorySelection.selectProfile(
                memories = coreMemoryRecords,
                mode = AgentCoreMemoryRecallMode.RESIDENT_PROFILE,
                limit = 20,
            )?.selected.orEmpty()
            selectedLongTermMemory.forEach { selected ->
                val verificationNotice = if (selected.requiresCurrentStateVerification) {
                    "\n\n[Verify mutable current state before relying on this memory.]"
                } else {
                    ""
                }
                add(
                    contextComponent(
                        "personal_intelligence",
                        "long-term-${selected.record.id}",
                        selected.record.content + verificationNotice,
                    ),
                )
            }
            if (sessionMemory.isBlank()) {
                compactedEntries.forEach { entry ->
                    add(contextComponent("session_memory", "compacted-${entry.id}", entry.summary))
                }
            }
            enabledSkills.forEach { skill ->
                val skillId = skill.resourceId?.trim()?.takeIf(String::isNotEmpty) ?: skill.name
                add(skillContextComponent(skill, skillId))
            }
            documents.forEachIndexed { index, document ->
                add(
                    contextComponent(
                        kind = "document",
                        id = "document-$index-${document.name}",
                        content = document.content,
                        source = AgentCoreContextComponentSource(
                            platform = "android",
                            title = document.name,
                        ),
                    )
                )
            }
        }
    }

    override suspend fun searchMemory(
        query: String,
        sessionMemory: String,
        compactedEntries: List<CompactedMemoryEntry>,
        archivedMessages: List<ConversationMessage>,
        limit: Int,
    ): List<MemorySearchHit> {
        val keywords = query.trim().lowercase().split(Regex("\\s+")).filter { it.length > 1 }
        if (keywords.isEmpty()) return emptyList()
        fun score(text: String): Float {
            val lower = text.lowercase()
            return keywords.count(lower::contains).toFloat() / keywords.size
        }
        return buildList {
            if (sessionMemory.isNotEmpty()) {
                score(sessionMemory).takeIf { it > 0.1f }?.let { relevance ->
                    add(MemorySearchHit("session_memory", sessionMemory.take(300), relevance))
                }
            }
            compactedEntries.forEach { entry ->
                score(entry.summary + entry.rawExcerpt).takeIf { it > 0.1f }?.let { relevance ->
                    add(
                        MemorySearchHit(
                            source = "compacted/${entry.id}",
                            preview = entry.summary.take(200),
                            score = relevance,
                            timestamp = entry.createdAt,
                        )
                    )
                }
            }
            archivedMessages.forEach { message ->
                score(message.text).takeIf { it > 0.1f }?.let { relevance ->
                    add(
                        MemorySearchHit(
                            source = "archived/${message.id}",
                            preview = message.text.take(200),
                            score = relevance,
                            timestamp = message.createdAt,
                        )
                    )
                }
            }
        }.sortedByDescending { it.score }.take(limit)
    }
}

internal fun contextComponent(
    kind: String,
    id: String,
    content: String,
    source: AgentCoreContextComponentSource? = null,
) = AgentCoreContextComponent(kind, id, JsonPrimitive(content), source)

internal fun skillContextComponent(skill: UploadedContent, skillId: String): AgentCoreContextComponent {
    val summary = skill.description.trim()
        .ifEmpty {
            skill.content.lineSequence()
                .map(String::trim)
                .firstOrNull { it.isNotEmpty() && !it.startsWith("#") }
                ?.take(240)
                .orEmpty()
        }
        .ifEmpty { skill.name }
    val metadata = buildJsonObject {
        put("schema_version", 1)
        put("type", "available_skill")
        put("id", skillId)
        put("name", skill.name)
        put("summary", summary)
        put("usage_contract", "Metadata summary only; call skill_invoke before claiming Skill instructions.")
        put(
            "invocation",
            buildJsonObject {
                put("tool", "skill_invoke")
                put("arguments", buildJsonObject { put("skill", skill.name) })
            },
        )
    }.toString()
    return contextComponent(
        kind = "skill",
        id = "skill:$skillId",
        content = metadata,
        source = AgentCoreContextComponentSource(platform = "android", title = skill.name),
    )
}
