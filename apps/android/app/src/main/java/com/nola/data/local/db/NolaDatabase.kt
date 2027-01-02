package com.nola.data.local.db

import androidx.room.Database
import androidx.room.RoomDatabase
import androidx.room.migration.Migration
import androidx.sqlite.db.SupportSQLiteDatabase
import com.nola.data.local.db.dao.AgentTraceDao
import com.nola.data.local.db.entity.AgentTraceEventEntity

@Database(entities = [AgentTraceEventEntity::class], version = 4, exportSchema = false)
abstract class NolaDatabase : RoomDatabase() {
    abstract fun agentTraceDao(): AgentTraceDao

    companion object {
        // Core keeps the notices, the scheduled tasks and their results. These tables were copies.
        val MIGRATIONS = (1..3).map { from ->
            object : Migration(from, 4) {
                override fun migrate(db: SupportSQLiteDatabase) =
                    listOf("notifications", "scheduled_actions", "execution_results").forEach { db.execSQL("DROP TABLE IF EXISTS $it") }
            }
        }.toTypedArray()
    }
}
