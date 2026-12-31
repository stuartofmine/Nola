package com.nola.core

import kotlinx.serialization.json.JsonObject

data class AgentModelCompletion(
    val content: String,
    val reasoning: String = "",
    val toolCalls: List<JsonObject> = emptyList(),
    val finishReason: String = "stop",
    val usage: AgentCoreTokenUsage = AgentCoreTokenUsage(),
    val providerContinuation: JsonObject? = null,
)
