package com.nola.di

import android.content.Context
import androidx.room.Room
import com.nola.data.local.db.NolaDatabase
import com.nola.data.local.db.dao.AgentTraceDao
import dagger.Module
import dagger.Provides
import dagger.hilt.InstallIn
import dagger.hilt.android.qualifiers.ApplicationContext
import dagger.hilt.components.SingletonComponent
import javax.inject.Singleton

@Module
@InstallIn(SingletonComponent::class)
object DatabaseModule {
    @Provides
    @Singleton
    fun provideDatabase(@ApplicationContext ctx: Context): NolaDatabase =
        Room.databaseBuilder(ctx, NolaDatabase::class.java, "nola.db")
            .addMigrations(*NolaDatabase.MIGRATIONS)
            .build()

    @Provides fun provideAgentTraceDao(db: NolaDatabase): AgentTraceDao = db.agentTraceDao()
}
