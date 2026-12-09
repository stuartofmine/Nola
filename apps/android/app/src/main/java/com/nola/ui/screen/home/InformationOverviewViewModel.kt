// SPDX-License-Identifier: Apache-2.0
package com.nola.ui.screen.home

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.repository.ConversationRepository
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

internal data class InformationOverviewState(
    val knowledgeCount: Int = 0,
    val memoryCount: Int = 0,
    val dataSourceCount: Int = 0,
    val attentionSourceCount: Int = 0,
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
                    val memories = runtime.listMemories(limit = 1000)
                    val sources = runtime.listDataSources()
                    val attentionCount = sources.count {
                        !it.lastError.isNullOrBlank() || (it.enabled && it.lastSuccessfulReadAt == null)
                    }

                    val candidates = buildList<Long> {
                        knowledgeConvs.maxOfOrNull { it.lastActiveAt }?.let { add(it) }
                        memories.maxOfOrNull { it.createdAt }?.let { add(it) }
                        sources.mapNotNull { it.lastSuccessfulReadAt }.maxOrNull()?.let { add(it) }
                    }
                    InformationOverviewState(
                        knowledgeCount = knowledgeConvs.size,
                        memoryCount = memories.size,
                        dataSourceCount = sources.size,
                        attentionSourceCount = attentionCount,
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
