// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.data.local

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Canonical envelope adapter. Command names and owner paths belong to Core. */
internal object ApplicationCommandEffect {
    fun field(command: JsonObject, path: String): JsonElement? {
        var node: JsonElement = command
        for (part in path.split('.')) node = (node as? JsonObject)?.get(part) ?: return null
        return node
    }

    fun isObservation(command: JsonObject): Boolean {
        var node = command
        var path = node.strField("type") ?: return false
        if (CoreCommandContract.writeGuards[path]?.any { field(command, it) != null } == true) return false
        if (path == "native_expert_host_operation" || path == "host_expert_template_operation") {
            val op = (command["operation"] ?: command["command"]) as? JsonObject ?: return false
            return isExpertObservation(op, path)
        }
        while (path !in CoreCommandContract.observations) {
            val sub = node["command"] ?: node["operation"]
            if (sub != null) {
                val operation = sub.subCommandName() ?: return false
                path += ".$operation"
                if (sub is JsonObject) {
                    node = sub
                    continue
                }
                return path in CoreCommandContract.observations
            }
            val action = node.strField("action") ?: return false
            path += ".$action"
            return path in CoreCommandContract.observations
        }
        return true
    }

    fun isExpertObservation(op: JsonObject, kind: String = "native_expert_host_operation"): Boolean {
        val name = op.subCommandName() ?: return false
        val path = if (name == "peer_task_action") {
            val action = field(op, "request.payload.input.action") as? JsonPrimitive ?: return false
            "$kind.$name.${action.content}"
        } else "$kind.$name"
        return path in CoreCommandContract.observations
    }

    private fun JsonElement.subCommandName(): String? = when (this) {
        is JsonObject -> strField("type")
            ?: strField("kind")
            ?: strField("action")
            ?: strField("operation")
        is JsonPrimitive -> takeIf { it.isString && it.content.isNotEmpty() && '.' !in it.content }?.content
        else -> null
    }

    private fun JsonObject.strField(key: String): String? =
        (this[key] as? JsonPrimitive)
            ?.takeIf { it.isString && it.content.isNotEmpty() && '.' !in it.content }
            ?.content
}
