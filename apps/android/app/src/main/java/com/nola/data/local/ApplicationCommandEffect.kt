// SPDX-License-Identifier: Apache-2.0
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
        var path = node.operation() ?: return false
        if (CoreCommandContract.writeGuards[path]?.any { field(command, it) != null } == true) return false
        if (path == "native_expert_host_operation" || path == "host_expert_template_operation") {
            val op = (command["operation"] ?: command["command"]) as? JsonObject ?: return false
            return isExpertObservation(op, path)
        }
        while (path !in CoreCommandContract.observations) {
            node = node["command"] as? JsonObject ?: return false
            val operation = node.operation() ?: return false
            path += ".$operation"
        }
        return true
    }

    fun isExpertObservation(op: JsonObject, kind: String = "native_expert_host_operation"): Boolean {
        val name = ((op["kind"] ?: op["type"] ?: op["operation"]) as? JsonPrimitive)
            ?.takeIf { it.isString && '.' !in it.content }?.content ?: return false
        val path = if (name == "peer_task_action") {
            val action = field(op, "request.payload.input.action") as? JsonPrimitive ?: return false
            "$kind.$name.${action.content}"
        } else "$kind.$name"
        return path in CoreCommandContract.observations
    }

    private fun JsonObject.operation() = (this["type"] as? JsonPrimitive)
        ?.takeIf { it.isString && '.' !in it.content }?.content
}
