// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.home

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.local.datastore.PreferenceDataStore
import com.nola.data.local.datastore.SavedWebHostProfile
import com.nola.data.repository.ConversationRepository
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.domain.model.StructuredMemoryRecord
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.concurrent.atomic.AtomicLong
import javax.inject.Inject

internal enum class InformationHighlightKind {
    MEMORY,
    KNOWLEDGE,
    DATA_SOURCE,
}

internal data class InformationHighlightItem(
    val kind: InformationHighlightKind,
    val title: String,
    val timestampMs: Long,
    val targetPage: Int,
    val conversationId: String? = null,
)

internal data class InformationKnowledgeSummary(
    val id: String,
    val title: String,
    val updatedAtMs: Long,
)

internal data class InformationOverviewState(
    val knowledgeCount: Int = 0,
    val memoryCount: Int = 0,
    val dataSourceCount: Int = 0,
    val connectedSourceCount: Int = 0,
    val attentionSourceCount: Int = 0,
    val pairedHost: SavedWebHostProfile? = null,
    val dataSources: List<CustomDataSourceConfig> = emptyList(),
    val memories: List<StructuredMemoryRecord> = emptyList(),
    val knowledgeItems: List<InformationKnowledgeSummary> = emptyList(),
    val recentHighlight: InformationHighlightItem? = null,
    val lastUpdatedAtMs: Long? = null,
    val loaded: Boolean = false,
    val error: String? = null,
) {
    val totalCount: Int get() = knowledgeCount + memoryCount + dataSourceCount
}

@HiltViewModel
internal class InformationOverviewViewModel @Inject constructor(
    private val runtime: AndroidApplicationRuntime,
    private val conversations: ConversationRepository,
    private val preferences: PreferenceDataStore,
) : ViewModel() {
    private val _state = MutableStateFlow(InformationOverviewState())
    val state: StateFlow<InformationOverviewState> = _state.asStateFlow()
    private var refreshJob: Job? = null
    private val refreshGeneration = AtomicLong(0L)

    fun refresh() {
        refreshJob?.cancel()
        val generation = refreshGeneration.incrementAndGet()
        refreshJob = viewModelScope.launch {
            val snapshot = try {
                withContext(Dispatchers.IO) {
                    val knowledgeConvs = conversations.getAllConversations()
                        .filter { it.agentRoomOwner == null && it.hasKnowledgeContent() }
                        .sortedByDescending { it.lastActiveAt }
                    val memories = runtime.listMemories()
                        .sortedByDescending { maxOf(it.updatedAt, it.createdAt) }
                    val sources = runtime.listDataSources()
                        .sortedWith(
                            compareByDescending<CustomDataSourceConfig> { it.enabled }
                                .thenByDescending { !it.lastError.isNullOrBlank() }
                                .thenByDescending { it.lastSuccessfulReadAt ?: it.updatedAt },
                        )
                    val savedHosts = runCatching { preferences.listSavedWebHosts() }.getOrDefault(emptyList())
                    val activeHostId = runCatching { preferences.activeWebHostProfileId() }.getOrNull()
                    val pairedHost = activeHostId?.let { id -> savedHosts.firstOrNull { it.id == id } }
                        ?: savedHosts.firstOrNull()

                    val attentionCount = sources.count {
                        it.enabled && (!it.lastError.isNullOrBlank() || it.lastSuccessfulReadAt == null)
                    }
                    val connectedCount = sources.count {
                        it.enabled && it.lastError.isNullOrBlank() && (it.isUsable || it.lastSuccessfulReadAt != null)
                    }

                    val knowledgeItems = knowledgeConvs.map { conv ->
                        InformationKnowledgeSummary(
                            id = conv.id,
                            title = conv.title?.trim().orEmpty().ifBlank {
                                conv.knowledgePoints.lineSequence().firstOrNull { it.isNotBlank() }?.trim().orEmpty()
                            },
                            updatedAtMs = conv.lastActiveAt,
                        )
                    }

                    val highlightCandidates = buildList {
                        memories.firstOrNull { it.content.isNotBlank() }?.let { mem ->
                            add(
                                InformationHighlightItem(
                                    kind = InformationHighlightKind.MEMORY,
                                    title = mem.content.lineSequence().firstOrNull { it.isNotBlank() }?.trim() ?: mem.content.trim(),
                                    timestampMs = maxOf(mem.updatedAt, mem.createdAt),
                                    targetPage = 1,
                                ),
                            )
                        }
                        knowledgeItems.firstOrNull { it.title.isNotBlank() }?.let { item ->
                            add(
                                InformationHighlightItem(
                                    kind = InformationHighlightKind.KNOWLEDGE,
                                    title = item.title,
                                    timestampMs = item.updatedAtMs,
                                    targetPage = 4,
                                    conversationId = item.id,
                                ),
                            )
                        }
                        sources.firstOrNull { it.lastSuccessfulReadAt != null }?.let { src ->
                            add(
                                InformationHighlightItem(
                                    kind = InformationHighlightKind.DATA_SOURCE,
                                    title = src.name,
                                    timestampMs = src.lastSuccessfulReadAt ?: src.updatedAt,
                                    targetPage = 0,
                                ),
                            )
                        }
                    }

                    val candidates = buildList<Long> {
                        knowledgeConvs.maxOfOrNull { it.lastActiveAt }?.let { add(it) }
                        memories.maxOfOrNull { maxOf(it.updatedAt, it.createdAt) }?.let { add(it) }
                        sources.mapNotNull { it.lastSuccessfulReadAt }.maxOrNull()?.let { add(it) }
                    }

                    InformationOverviewState(
                        knowledgeCount = knowledgeConvs.size,
                        memoryCount = memories.size,
                        dataSourceCount = sources.size,
                        connectedSourceCount = connectedCount,
                        attentionSourceCount = attentionCount,
                        pairedHost = pairedHost,
                        dataSources = sources,
                        memories = memories,
                        knowledgeItems = knowledgeItems,
                        recentHighlight = highlightCandidates.maxByOrNull { it.timestampMs },
                        lastUpdatedAtMs = candidates.maxOrNull(),
                        loaded = true,
                        error = null,
                    )
                }
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                _state.value.copy(
                    loaded = true,
                    error = failure.localizedMessage ?: failure.message ?: failure::class.java.simpleName,
                )
            }
            if (isActive && refreshGeneration.get() == generation) {
                _state.value = snapshot
            }
        }
    }
}
