package com.nola.core

/** Canonical product modes shared with the CLI permission panel. */
enum class AndroidAgentPermissionMode(val wireValue: String) {
    WorkspaceAuto("workspace_auto"),
    Cautious("cautious"),
    AllowAll("allow_all");

    companion object {
        fun fromWireValue(value: String?): AndroidAgentPermissionMode = when (value) {
            null, WorkspaceAuto.wireValue -> WorkspaceAuto
            Cautious.wireValue -> Cautious
            AllowAll.wireValue -> AllowAll
            else -> throw IllegalArgumentException("Permission profile must be workspace_auto, cautious, or allow_all")
        }
    }
}
