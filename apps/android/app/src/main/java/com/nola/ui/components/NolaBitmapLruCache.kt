package com.nola.ui.components

import android.graphics.Bitmap
import android.util.LruCache

/**
 * Shared memory-bounded LRU cache for decoded UI bitmaps (artifact images,
 * host tool screenshots, and inline markdown images) sized to 1/8th of max heap.
 */
internal object NolaBitmapLruCache {
    private val maxCacheKb: Int =
        (Runtime.getRuntime().maxMemory() / 1024L / 8L).toInt().coerceAtLeast(4 * 1024)

    private val cache = object : LruCache<String, Bitmap>(maxCacheKb) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.allocationByteCount / 1024).coerceAtLeast(1)
    }

    fun get(key: String): Bitmap? {
        val bitmap = cache.get(key) ?: return null
        if (bitmap.isRecycled) {
            cache.remove(key)
            return null
        }
        return bitmap
    }

    fun put(key: String, bitmap: Bitmap) {
        if (!bitmap.isRecycled) {
            cache.put(key, bitmap)
        }
    }

    fun clear() {
        cache.evictAll()
    }
}
