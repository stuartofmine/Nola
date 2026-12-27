// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.core.AndroidAgentTurnService
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.data.repository.ModelRepository
import dagger.hilt.EntryPoint
import dagger.hilt.InstallIn
import dagger.hilt.components.SingletonComponent

/** Debug-only access to real app singletons for owned-device native integration. */
@EntryPoint @InstallIn(SingletonComponent::class)
interface AndroidExpertNativeTestDependencies {
    fun turnService(): AndroidAgentTurnService
    fun modelService(): com.nola.llm.ModelService
    fun scheduledActionScheduler(): com.nola.work.ScheduledActionScheduler
    fun scheduledActions(): com.nola.data.repository.ScheduledActionRepository
    fun notifications(): com.nola.data.repository.NotificationRepository
    fun preferences(): com.nola.data.local.datastore.PreferenceDataStore
    fun modelRepository(): ModelRepository
    fun runtime(): AndroidApplicationRuntime
    fun webAgentProvider(): com.nola.llm.provider.WebAgentProvider
}
