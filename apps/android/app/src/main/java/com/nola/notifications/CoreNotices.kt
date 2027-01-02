package com.nola.notifications

import android.Manifest
import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import com.nola.MainActivity
import com.nola.R
import com.nola.core.str
import com.nola.data.local.AndroidApplicationRuntime
import com.nola.ui.components.NoticeStrings
import com.nola.util.DiagnosticLog
import dagger.hilt.EntryPoint
import dagger.hilt.InstallIn
import dagger.hilt.android.EntryPointAccessors
import dagger.hilt.android.qualifiers.ApplicationContext
import dagger.hilt.components.SingletonComponent
import java.util.Locale
import javax.inject.Inject
import javax.inject.Singleton
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.add
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import kotlinx.serialization.json.putJsonArray

@EntryPoint
@InstallIn(SingletonComponent::class)
internal interface CoreNoticesEntryPoint { fun notices(): CoreNotices }

@Composable
fun coreNotices(): CoreNotices {
    val context = LocalContext.current.applicationContext
    return remember(context) { EntryPointAccessors.fromApplication(context, CoreNoticesEntryPoint::class.java).notices() }
}

/** Shows what Core wants the person to hear, and takes it back when it is settled. Core decides both. */
@Singleton
class CoreNotices @Inject constructor(@ApplicationContext private val context: Context, private val runtime: AndroidApplicationRuntime) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val manager = NotificationManagerCompat.from(context)
    private val memory = context.getSharedPreferences("notices", Context.MODE_PRIVATE)
    private val app get() = ProcessLifecycleOwner.get().lifecycle
    private val replies = MutableStateFlow(0)
    private val taking = Mutex()
    @Volatile private var shownChat: String? = null
    private val mutableUnread = MutableStateFlow(0)
    val unread = mutableUnread.asStateFlow()
    private val mutableBadge = MutableStateFlow(0)
    /** The number on the way to the Activity page: unread, and of a kind the person wants to hear. */
    val badge = mutableBadge.asStateFlow()

    init {
        scope.launch {
            // Without a page or a reply of this app, nothing new can come.
            combine(app.currentStateFlow, replies) { state, running -> state.isAtLeast(Lifecycle.State.STARTED) || running > 0 }
                .distinctUntilChanged().collectLatest { follow -> if (follow) runtime.changes.of("notifications").collect { take() } }
        }
    }

    /** The chat in front of the person needs no notice, and has answered the ones it had. */
    fun show(chat: String?) {
        if (shownChat == chat) return
        shownChat = chat
        if (chat != null) scope.launch { take() }
    }

    /** A reply goes on while the person uses another app. */
    suspend fun <T> during(reply: suspend () -> T): T {
        replies.update { it + 1 }
        try { return reply() } finally { replies.update { it - 1 }; scope.launch { take() } }
    }

    fun opened(notice: String) {
        scope.launch { ask("opened") { runtime.execute(runtime.cmd("notifications_mark_read") { put("id", notice) }) } }
    }

    fun readAll() {
        scope.launch { ask("read") { runtime.execute(runtime.cmd("notifications_mark_read") { put("all", true) }) } }
    }

    suspend fun take() = taking.withLock {
        ask("taken") {
            val showing = manager.activeNotifications.filter { it.id == NOTICE }.mapNotNull { it.tag }
            val news = runtime.execute(runtime.cmd("notifications_take") {
                memory.getLong("until_ms", 0L).takeIf { it > 0 }?.let { put("since_ms", it) }
                if (app.currentState.isAtLeast(Lifecycle.State.STARTED)) shownChat?.let { put("shown_conversation_id", it) }
                putJsonArray("showing") { showing.forEach { add(it) } }
                put("locale", Locale.getDefault().toLanguageTag())
            }).jsonObject
            news.getValue("withdrawn").jsonArray.forEach { manager.cancel(it.jsonPrimitive.content, NOTICE) }
            news.getValue("alerts").jsonArray.forEach { show(it.jsonObject) }
            mutableUnread.value = news.getValue("unread_count").jsonPrimitive.int
            mutableBadge.value = news.getValue("badge").jsonPrimitive.int
            memory.edit { putLong("until_ms", news.getValue("until_ms").jsonPrimitive.long) }
        }
    }

    private suspend fun ask(what: String, block: suspend () -> Unit) = try { block() } catch (cancelled: CancellationException) { throw cancelled } catch (error: Exception) {
        DiagnosticLog.w("CoreNotices", "Notices could not be $what", error)
    }

    @SuppressLint("MissingPermission")
    private fun show(notice: JsonObject) {
        if (!allowed(context)) return
        val id = notice.getValue("id").jsonPrimitive.content
        val body = notice.str("body").orEmpty()
        val open = Intent(context, MainActivity::class.java).setAction(OPEN).putExtra(EXTRA_NOTICE, id)
            .putExtra(EXTRA_CHAT, notice.str("conversation_id")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        manager.notify(id, NOTICE, NotificationCompat.Builder(context, channel(notice.str("tier")))
            .setSmallIcon(R.drawable.ic_notice)
            .setContentTitle(notice.str("title")).setContentText(body).setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(PendingIntent.getActivity(context, id.hashCode(), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
            .setSilent(notice["sound"] != JsonPrimitive(true)).setAutoCancel(true)
            .build())
    }

    /** One channel for each switch in the settings of Nola, under the same name. */
    private fun channel(tier: String?): String {
        val (key, importance) = when (tier) {
            "critical" -> "needs" to NotificationManagerCompat.IMPORTANCE_HIGH
            "actionable" -> "results" to NotificationManagerCompat.IMPORTANCE_DEFAULT
            else -> "finished" to NotificationManagerCompat.IMPORTANCE_LOW
        }
        val words = NoticeStrings(context)
        listOf("scheduled_actions", "scheduled_actions_urgent").forEach(manager::deleteNotificationChannel)
        manager.createNotificationChannel(NotificationChannelCompat.Builder(key, importance).setName(words(key)).setDescription(words("${key}Hint")).build())
        return key
    }

    companion object {
        const val EXTRA_NOTICE = "nola.notice"
        const val EXTRA_CHAT = "nola.chat"
        private const val OPEN = "com.nola.OPEN_NOTICE"
        private const val NOTICE = 1

        fun allowed(context: Context): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled() &&
            (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED)
    }
}
