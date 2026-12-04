package com.nola.data.remote.sse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SseClientProtocolParityTest {

    @Test
    fun statusNoticeFrameIsIgnoredCleanlyWithoutError() {
        val payload = """
            {
              "type": "status_notice",
              "session_id": "conv-1",
              "status": 429,
              "delay_ms": 1500,
              "attempt": 1,
              "max_retries": 3,
              "message": "Rate limited, retrying..."
            }
        """.trimIndent()

        val event = decodeSsePayload(payload, mobileCryptoToken = null)
        assertNull("Transient status_notice should be skipped cleanly", event)
    }

    @Test
    fun streamResetFrameDecodesToV2StreamReset() {
        val payload = """{"type":"stream_reset","session_id":"conv-1"}"""
        val event = decodeSsePayload(payload, mobileCryptoToken = null)
        assertEquals(SseEvent.V2StreamReset, event)
    }

    @Test
    fun submissionReceiptFrameDecodesCleanly() {
        val payload = """
            {
              "type": "submission_receipt",
              "receipt": {
                "phase": "admitted",
                "request_digest": "abc123"
              }
            }
        """.trimIndent()
        val event = decodeSsePayload(payload, mobileCryptoToken = null)
        assertTrue(event is SseEvent.SubmissionReceipt)
    }

    @Test
    fun userQuestionFrameDecodesCleanly() {
        val payload = """
            {
              "type": "user_question",
              "request_id": "req-1",
              "question": "Proceed?",
              "options": ["Yes", "No"]
            }
        """.trimIndent()
        val event = decodeSsePayload(payload, mobileCryptoToken = null)
        assertTrue(event is SseEvent.V2UserQuestion)
        val q = event as SseEvent.V2UserQuestion
        assertEquals("req-1", q.requestId)
        assertEquals("Proceed?", q.question)
        assertEquals(listOf("Yes", "No"), q.options)
    }

    @Test
    fun permissionRequestedFrameDecodesCleanly() {
        val payload = """
            {
              "type": "permission_requested",
              "request_id": "perm-1",
              "tool": "shell",
              "reason": "Run command",
              "allow_session_grant": true
            }
        """.trimIndent()
        val event = decodeSsePayload(payload, mobileCryptoToken = null)
        assertTrue(event is SseEvent.V2PermissionRequested)
        val p = event as SseEvent.V2PermissionRequested
        assertEquals("perm-1", p.requestId)
        assertEquals("shell", p.tool)
        assertTrue(p.allowSessionGrant)
    }

    @Test
    fun taskProjectionFrameDecodesCleanly() {
        val payload = """
            {
              "type": "task_projection",
              "conversation_id": "conv-1",
              "cursor": 7,
              "task_projection": null
            }
        """.trimIndent()
        val event = decodeSsePayload(payload, mobileCryptoToken = null)
        assertTrue(event is SseEvent.TaskProjection)
        val tp = event as SseEvent.TaskProjection
        assertEquals("conv-1", tp.conversationId)
        assertEquals(7L, tp.cursor)
        val oldList = """{"type":"task_projection","conversationId":"conv-1","cursor":8,"taskProjection":{"session_id":"conv-1","revision":1,"tasks":[{"id":"w","kind":"subagent","title":"Worker","status":"running"},{"id":"p","kind":"todo","title":"Plan","status":"pending"}]}}"""
        val list = decodeSsePayload(oldList, mobileCryptoToken = null) as SseEvent.TaskProjection
        assertEquals("Plan", list.planRows?.single()?.text)
        assertEquals("Worker", list.projection?.orderedTasks?.single()?.displayTitle)
        val tagged = oldList.replace("\"revision\":1", "\"format\":\"task_list_v1\",\"revision\":1")
        assertEquals(list, decodeSsePayload(tagged, mobileCryptoToken = null))
        val removed = decodeSsePayload("""{"type":"conversation_removed","conversationId":"conv-1","cursor":9}""", null)
        assertEquals(SseEvent.TaskStreamCheckpoint("conv-1", 9, removed = true), removed)
    }
}
