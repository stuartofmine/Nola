package com.nola.agent.context

import com.nola.core.AndroidPreparedContext
import com.nola.data.repository.AndroidDataSourceRepository
import javax.inject.Inject

class ChatDataSourceUsageRecorder @Inject constructor(
    private val dataSourceRepository: AndroidDataSourceRepository,
) {
    /** [model] is the name Core knows it by. */
    fun record(prepared: AndroidPreparedContext, conversationId: String, model: String?) {
        val used = prepared.output.componentMetrics.filter { it.kind == "platform_data" }
            .flatMap { it.usedIds + it.truncatedIds }
            .mapNotNullTo(linkedSetOf()) { id -> id.removePrefix("data_source:").takeIf { it != id && it.isNotBlank() } }
        dataSourceRepository.recordUsage(used, conversationId, model)
    }
}
