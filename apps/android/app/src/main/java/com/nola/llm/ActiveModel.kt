// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.llm

import com.nola.domain.model.ModelInfo
import javax.inject.Inject
import javax.inject.Singleton

/** The model that is used where a chat names none. This is only which one it is: Core knows how to reach it. */
@Singleton
class ActiveModel @Inject constructor() {
    data class Choice(val source: ModelInfo.ModelSource, val id: String, val profileId: String? = null) {
        fun names(model: ModelInfo) = model.source == source && model.id == id && model.profileId == profileId
    }

    @Volatile var choice: Choice? = null

    fun use(model: ModelInfo) { choice = Choice(model.source, model.id, model.profileId) }
    fun forgetHost() { if (choice?.source == ModelInfo.ModelSource.WebHost) choice = null }
}
