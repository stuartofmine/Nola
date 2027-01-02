package com.nola.data.local.db

import androidx.room.Database
import androidx.room.RoomDatabase
import androidx.room.migration.Migration
import androidx.sqlite.db.SupportSQLiteDatabase
import com.nola.data.local.db.dao.ExecutionResultDao
import com.nola.data.local.db.dao.ScheduledActionDao
import com.nola.data.local.db.dao.AgentTraceDao
import com.nola.data.local.db.entity.ExecutionResultEntity
import com.nola.data.local.db.entity.ScheduledActionEntity
import com.nola.data.local.db.entity.AgentTraceEventEntity

@Database(
    entities = [
        ScheduledActionEntity::class,
        ExecutionResultEntity::class,
        AgentTraceEventEntity::class
    ],
    version = 3,
    exportSchema = false
)
abstract class NolaDatabase : RoomDatabase() {
    abstract fun scheduledActionDao(): ScheduledActionDao
    abstract fun executionResultDao(): ExecutionResultDao
    abstract fun agentTraceDao(): AgentTraceDao

    companion object {
        val MIGRATION_1_2 = object : Migration(1, 2) {
            override fun migrate(db: SupportSQLiteDatabase) {
                db.execSQL("ALTER TABLE scheduled_actions ADD COLUMN cron TEXT DEFAULT NULL")
                db.execSQL("ALTER TABLE scheduled_actions ADD COLUMN notifyChannelId TEXT DEFAULT NULL")
            }
        }
        // Core keeps the notices of every client. No page ever showed this table.
        val MIGRATION_2_3 = object : Migration(2, 3) {
            override fun migrate(db: SupportSQLiteDatabase) = db.execSQL("DROP TABLE IF EXISTS notifications")
        }
    }
}
