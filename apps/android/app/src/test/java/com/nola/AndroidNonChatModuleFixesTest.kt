// SPDX-License-Identifier: Apache-2.0
package com.nola

import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import com.nola.data.repository.ScheduledActionRepository
import com.nola.domain.model.CustomDataSourceConfig
import com.nola.llm.local.LocalModelDownloadSource
import com.nola.ui.screen.chat.ANDROID_EXPERT_STANDARD_TOOLS
import com.nola.ui.screen.home.DataSourcesUiOperations
import com.nola.ui.screen.home.DataSourcesUiState
import com.nola.ui.screen.home.DataSourcesViewModel
import com.nola.ui.screen.models.RemoteRepoFile
import com.nola.ui.screen.models.parseHuggingFaceGgufSearchResponse
import com.nola.ui.screen.models.parseModelScopeGgufSearchResponse
import com.nola.ui.screen.models.parseModelScopeRepoFilesResponse
import com.nola.ui.screen.scheduled.ScheduledActionsViewModel
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AndroidNonChatModuleFixesTest {

    private val testDispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(testDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun modelScopeAndHuggingFaceParsersSelectPreferredGgufAndBuildSourceUrls() {
        val msFilesBody = """
            {
              "Code": 200,
              "Data": {
                "Files": [
                  {"Name": "README.md", "Path": "README.md", "Size": 1024},
                  {"Name": "qwen2.5-7b-q8_0.gguf", "Path": "qwen2.5-7b-q8_0.gguf", "Size": 8000000000},
                  {"Name": "qwen2.5-7b-Q4_K_M.gguf", "Path": "qwen2.5-7b-Q4_K_M.gguf", "Size": 4500000000}
                ]
              }
            }
        """.trimIndent()
        val parsedFiles = parseModelScopeRepoFilesResponse(msFilesBody)
        assertEquals(3, parsedFiles.size)

        val msSearchBody = """
            {
              "Code": 200,
              "Data": {
                "Model": {
                  "Models": [
                    {"Path": "Qwen", "Name": "Qwen2.5-7B-Instruct-GGUF"}
                  ]
                }
              }
            }
        """.trimIndent()
        val msEntries = parseModelScopeGgufSearchResponse(msSearchBody) { repoId ->
            assertEquals("Qwen/Qwen2.5-7B-Instruct-GGUF", repoId)
            parsedFiles
        }
        assertEquals(1, msEntries.size)
        val msEntry = msEntries.single()
        assertEquals("ms-qwen-qwen2.5-7b-instruct-gguf", msEntry.id)
        assertEquals("Qwen", msEntry.publisher)
        assertEquals("Qwen2.5-7B-Instruct-GGUF", msEntry.displayName)
        assertEquals(4500000000L, msEntry.byteSize)
        assertEquals(
            "https://modelscope.cn/models/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/master/qwen2.5-7b-Q4_K_M.gguf",
            msEntry.downloadUrl(LocalModelDownloadSource.ModelScope)
        )

        val hfSearchBody = """
            [
              {
                "id": "bartowski/Llama-3.2-3B-Instruct-GGUF",
                "siblings": [
                  {"rfilename": "Llama-3.2-3B-Instruct-Q4_K_M.gguf"}
                ]
              }
            ]
        """.trimIndent()
        val hfEntries = parseHuggingFaceGgufSearchResponse(hfSearchBody)
        assertEquals(1, hfEntries.size)
        assertEquals(
            "https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF/resolve/main/Llama-3.2-3B-Instruct-Q4_K_M.gguf",
            hfEntries.single().downloadUrl(LocalModelDownloadSource.HuggingFace)
        )
    }

    @Test
    fun dataSourcesViewModelPreservesNewerMutationErrorAndUsesLocalizedFallback() = runTest(testDispatcher) {
        val refreshGate = CompletableDeferred<Unit>()
        var loadCalls = 0
        val vm = DataSourcesViewModel(
            operations = DataSourcesUiOperations(
                load = { refreshSources, previous ->
                    loadCalls += 1
                    if (refreshSources && loadCalls == 1) {
                        refreshGate.await()
                    }
                    previous.copy(isRefreshing = false, operationError = null)
                },
                save = { throw IllegalStateException() }, // null message -> localized fallback
                delete = {},
                setEnabled = { _, _ -> }
            ),
            ioDispatcher = testDispatcher,
            fallbackErrorMessage = { "Localized fallback error" }
        )

        // Start initial refresh (refreshSources = true) and pause it at refreshGate.
        testDispatcher.scheduler.runCurrent()
        assertTrue(vm.uiState.value.isRefreshing)

        // Trigger validateAndSave while refresh is in flight; it fails with a null-message exception.
        val source = CustomDataSourceConfig(
            id = "src-1",
            name = "News",
            location = "https://example.com/feed.xml"
        )
        var savedSuccess: Boolean? = null
        vm.validateAndSave(source) { savedSuccess = it }
        testDispatcher.scheduler.runCurrent()

        assertEquals(false, savedSuccess)
        assertEquals("Localized fallback error", vm.uiState.value.operationError)

        // Now complete the older in-flight refresh; it MUST NOT wipe the newer operationError.
        refreshGate.complete(Unit)
        advanceUntilIdle()
        assertEquals("Localized fallback error", vm.uiState.value.operationError)
    }

    @Test
    fun scheduledActionsViewModelRollsBackAtomicallyOnSaveToggleAndDeleteFailures() = runTest(testDispatcher) {
        val repo = InMemoryScheduledActionRepository()
        var failSchedule = false
        var failCancel = false
        val scheduledIds = mutableListOf<String>()
        val cancelledIds = mutableListOf<String>()

        val vm = ScheduledActionsViewModel(
            repo = repo,
            schedule = { action ->
                if (failSchedule) throw IllegalStateException("schedule boom")
                scheduledIds += action.id
            },
            cancel = { id ->
                if (failCancel) throw IllegalStateException("cancel boom")
                cancelledIds += id
            }
        )
        advanceUntilIdle()

        // 1. save() rolls back newly inserted action if schedule() throws.
        val newAction = sampleAction(id = "act-new", enabled = true)
        failSchedule = true
        vm.save(newAction)
        advanceUntilIdle()
        assertNull("New action must be rolled back from DB", repo.getById("act-new"))
        assertFalse(vm.uiState.value.savePersistedBeforeFailure)
        assertEquals("schedule boom", vm.uiState.value.saveErrorMessage)

        // 2. save() succeeds when schedule() works.
        failSchedule = false
        vm.save(newAction)
        advanceUntilIdle()
        assertNotNull(repo.getById("act-new"))

        // 3. toggle(enabled = false) rolls back DB enabled=true if cancel() throws.
        failCancel = true
        vm.toggle("act-new", enabled = false)
        advanceUntilIdle()
        assertEquals(true, repo.getById("act-new")?.enabled)
        assertEquals("cancel boom", vm.uiState.value.errorMessage)

        // 4. delete() deletes from DB first and restores if cancel() throws.
        vm.delete("act-new")
        advanceUntilIdle()
        assertNotNull("Deleted action must be restored if cancel() throws", repo.getById("act-new"))

        // 5. delete() does NOT call cancel() if DB delete itself throws.
        failCancel = false
        repo.failDelete = true
        cancelledIds.clear()
        vm.delete("act-new")
        advanceUntilIdle()
        assertTrue("cancel() must not run when DB delete fails", cancelledIds.isEmpty())
        assertNotNull(repo.getById("act-new"))

        // 6. delete() succeeds cleanly when both DB delete and cancel() succeed.
        repo.failDelete = false
        vm.delete("act-new")
        advanceUntilIdle()
        assertNull(repo.getById("act-new"))
        assertEquals(listOf("act-new"), cancelledIds)
    }

    @Test
    fun expertEditorStandardToolsUseCanonicalRustCoreNames() {
        assertTrue("bash" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertTrue("git" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertTrue("skill_load" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertFalse("run_shell" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertFalse("git_diff" in ANDROID_EXPERT_STANDARD_TOOLS)
        assertFalse("skill_invoke" in ANDROID_EXPERT_STANDARD_TOOLS)
    }

    private fun sampleAction(id: String, enabled: Boolean) = ScheduledActionEntity(
        id = id,
        localUserId = "local",
        name = "Daily Digest",
        url = "https://example.com/rss",
        format = "rss",
        userPrompt = "Summarize",
        scheduleFrequency = "daily",
        enabled = enabled,
    )

    private class InMemoryScheduledActionRepository : ScheduledActionRepository {
        private val actions = MutableStateFlow<Map<String, ScheduledActionEntity>>(emptyMap())
        var failDelete: Boolean = false

        override fun observeAll(): Flow<List<ScheduledActionEntity>> = actions.map { it.values.toList() }
        override fun observeLatestPerAction(): Flow<List<ExecutionResultEntity>> = MutableStateFlow(emptyList())
        override suspend fun getAll(): List<ScheduledActionEntity> = actions.value.values.toList()
        override suspend fun getById(id: String): ScheduledActionEntity? = actions.value[id]
        override suspend fun create(action: ScheduledActionEntity) {
            actions.value = actions.value + (action.id to action)
        }
        override suspend fun delete(id: String) {
            if (failDelete) throw IllegalStateException("db delete boom")
            actions.value = actions.value - id
        }
        override suspend fun setEnabled(id: String, enabled: Boolean) {
            val current = actions.value[id] ?: error("missing")
            actions.value = actions.value + (id to current.copy(enabled = enabled))
        }
        override suspend fun getResult(id: String): ExecutionResultEntity? = null
        override suspend fun disableCompletedOccurrence(action: ScheduledActionEntity, definitionRevision: Long) = Unit
        override suspend fun getResults(actionId: String): List<ExecutionResultEntity> = emptyList()
        override suspend fun getRecentResults(limit: Int): List<ExecutionResultEntity> = emptyList()
        override fun observeRecentResults(limit: Int): Flow<List<ExecutionResultEntity>> = MutableStateFlow(emptyList())
        override suspend fun recordResult(result: ExecutionResultEntity) = Unit
    }
}
