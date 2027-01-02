package com.nola.ui.components

import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.runtime.saveable.rememberSaveable

/**
 * A saved value that belongs to [owner]. Use it in rows and pages that Compose reuses for another owner:
 * there, `rememberSaveable(owner)` forgets its value at the second drawing, and everything that
 * already holds the first value goes on with the wrong one.
 */
@Composable
internal fun <T : Any> rememberSaveableFor(owner: Any?, init: () -> T): T =
    key(owner) { rememberSaveable(init = init) }
