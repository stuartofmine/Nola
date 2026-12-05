package com.nola.ui.screen.chat

import com.nola.domain.model.Conversation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ConversationListAndCommandTest {

    @Test
    fun composerCommandParsesGoalWithAndWithoutArgument() {
        assertEquals(Pair(ComposerCommand.goal, ""), ComposerCommand.parse("/goal"))
        assertEquals(
            Pair(ComposerCommand.goal, "Prepare quarterly summary"),
            ComposerCommand.parse("/goal Prepare quarterly summary"),
        )
        assertEquals("goal", ComposerCommand.query("/goal"))
    }

    @Test
    fun composerCommandParsesCompactWithoutArgumentsOnly() {
        assertEquals(Pair(ComposerCommand.compact, ""), ComposerCommand.parse("/compact"))
        assertEquals(Pair(null, "now"), ComposerCommand.parse("/compact now"))
        assertEquals("com", ComposerCommand.query("/com"))
        assertNull(ComposerCommand.parse("compact"))
    }

    @Test
    fun partitionConversationsSeparatesPinnedActiveAndArchived() {
        val conversations = listOf(
            Conversation(id = "c1", title = "Pinned One"),
            Conversation(id = "c2", title = "Active One"),
            Conversation(id = "c3", title = "Archived One"),
            Conversation(id = "c4", title = "Pinned And Archived"),
            Conversation(id = "c5", title = "Active Two"),
        )

        val partitioned = partitionConversations(
            conversations = conversations,
            pinnedIds = setOf("c1", "c4"),
            archivedIds = setOf("c3", "c4"),
        )

        assertEquals(listOf("c1"), partitioned.pinned.map { it.id })
        assertEquals(listOf("c2", "c5"), partitioned.active.map { it.id })
        assertEquals(listOf("c3", "c4"), partitioned.archived.map { it.id })
    }

    @Test
    fun failedPermissionSaveRetainsAttemptedModeForOneTapRetry() {
        val failed = ChatUiState(
            conversationId = "conv-perm-retry",
            permissionMode = com.nola.core.AndroidAgentPermissionMode.AllowAll,
            permissionSaving = false,
            permissionSaveFailed = true,
        )
        assertEquals("failed", failed.permissionApplicationStatus)
        assertEquals(com.nola.core.AndroidAgentPermissionMode.AllowAll, failed.permissionMode)
    }
}
