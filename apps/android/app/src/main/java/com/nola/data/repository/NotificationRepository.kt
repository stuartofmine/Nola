package com.nola.data.repository

import com.nola.data.local.db.dao.NotificationDao
import com.nola.data.local.db.entity.NotificationEntity
import javax.inject.Inject
import javax.inject.Singleton

interface NotificationRepository {
    suspend fun getNotifications(limit: Int = 100): List<NotificationEntity>
    suspend fun getUnread(): List<NotificationEntity>
    suspend fun unreadCount(): Int
    suspend fun add(notification: NotificationEntity)
    suspend fun markRead(id: String)
    suspend fun markAllRead()
}

@Singleton
class NotificationRepositoryImpl @Inject constructor(
    private val notificationDao: NotificationDao,
) : NotificationRepository {

    override suspend fun getNotifications(limit: Int): List<NotificationEntity> =
        notificationDao.getRecent(limit)

    override suspend fun getUnread(): List<NotificationEntity> =
        notificationDao.getUnread()

    override suspend fun unreadCount(): Int =
        notificationDao.unreadCount()

    override suspend fun add(notification: NotificationEntity) {
        notificationDao.upsert(notification)
    }

    override suspend fun markRead(id: String) {
        notificationDao.markRead(id)
    }

    override suspend fun markAllRead() {
        notificationDao.markAllRead()
    }
}
