package com.nola.ui.screen.notifications

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.hilt.navigation.compose.hiltViewModel
import com.nola.R
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NotificationCenterScreen(
    onBack: () -> Unit = {},
    viewModel: NotificationCenterViewModel = hiltViewModel(),
) {
    BackHandler(onBack = onBack)
    val uiState by viewModel.uiState.collectAsState()
    val prefs = uiState.prefs
    val loc = rememberNotifLocaleStrings()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.notifications_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = null)
                    }
                },
            )
        },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (uiState.isLoading) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(24.dp),
                    horizontalArrangement = Arrangement.Center,
                ) { CircularProgressIndicator() }
            }

            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.primary.copy(alpha = 0.08f),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(loc.policyTitle, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.primary)
                    Text(loc.policyHint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }

            Surface(
                shape = RoundedCornerShape(14.dp),
                tonalElevation = 1.dp,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                    PolicySwitchRow(
                        title = loc.criticalTitle,
                        subtitle = loc.criticalSub,
                        checked = prefs.tiers.critical,
                        enabled = !uiState.isSaving,
                        onCheckedChange = { checked ->
                            viewModel.patchPreferences(buildJsonObject {
                                put("tiers", buildJsonObject { put("critical", checked) })
                            })
                        },
                    )
                    HorizontalDivider()
                    PolicySwitchRow(
                        title = loc.actionableTitle,
                        subtitle = loc.actionableSub,
                        checked = prefs.tiers.actionable,
                        enabled = !uiState.isSaving,
                        onCheckedChange = { checked ->
                            viewModel.patchPreferences(buildJsonObject {
                                put("tiers", buildJsonObject { put("actionable", checked) })
                            })
                        },
                    )
                    HorizontalDivider()
                    PolicySwitchRow(
                        title = loc.digestTitle,
                        subtitle = loc.digestSub,
                        checked = prefs.tiers.digest,
                        enabled = !uiState.isSaving,
                        onCheckedChange = { checked ->
                            viewModel.patchPreferences(buildJsonObject {
                                put("tiers", buildJsonObject { put("digest", checked) })
                            })
                        },
                    )
                }
            }

            Surface(
                shape = RoundedCornerShape(14.dp),
                tonalElevation = 1.dp,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                    PolicySwitchRow(
                        title = loc.quietHoursTitle,
                        subtitle = "${"%02d".format(prefs.quiet_hours.start_hour)}:00 – ${"%02d".format(prefs.quiet_hours.end_hour)}:00 · ${loc.quietHoursSub}",
                        checked = prefs.quiet_hours.enabled,
                        enabled = !uiState.isSaving,
                        onCheckedChange = { checked ->
                            viewModel.patchPreferences(buildJsonObject {
                                put("quiet_hours", buildJsonObject { put("enabled", checked) })
                            })
                        },
                    )
                    HorizontalDivider()
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(loc.cooldownLabel, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(stringResource(R.string.notifications_cooldown_seconds, prefs.cooldown_secs), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(loc.rateLimitLabel, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Text(stringResource(R.string.notifications_rate_limit_per_minute, prefs.max_alerts_per_minute), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                    }
                }
            }

            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun PolicySwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        com.nola.ui.components.NolaSwitch(checked = checked, enabled = enabled, onCheckedChange = onCheckedChange)
    }
}

private data class NotifPolicyStrings(
    val policyTitle: String,
    val policyHint: String,
    val criticalTitle: String,
    val criticalSub: String,
    val actionableTitle: String,
    val actionableSub: String,
    val digestTitle: String,
    val digestSub: String,
    val quietHoursTitle: String,
    val quietHoursSub: String,
    val cooldownLabel: String,
    val rateLimitLabel: String,
)

@Composable
private fun rememberNotifLocaleStrings(): NotifPolicyStrings {
    val activeLocale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0] ?: java.util.Locale.getDefault()
    val tag = activeLocale.toLanguageTag().lowercase()
    val idx = when {
        tag.startsWith("zh-hant") || tag.startsWith("zh-tw") || tag.startsWith("zh-hk") || tag.startsWith("zh-mo") -> 1
        tag.startsWith("zh") -> 0
        tag.startsWith("ja") -> 3
        tag.startsWith("ko") -> 4
        tag.startsWith("de") -> 5
        tag.startsWith("es") -> 6
        tag.startsWith("fr") -> 7
        tag.startsWith("ru") -> 8
        else -> 2
    }
    fun pick(vararg vals: String) = vals[idx]
    return NotifPolicyStrings(
        policyTitle = pick("严格白名单（Core 统一控频）", "嚴格白名單（Core 統一控頻）", "Strict allowlist (Core anti-spam)", "厳格な許可リスト（Core 制御）", "엄격한 허용 목록(Core 제어)", "Strikte Zulassungsliste (Core)", "Lista estricta (Core)", "Liste stricte (Core)", "Строгий белый список (Core)"),
        policyHint = pick(
            "仅针对代理审批、分支合并、任务失败与显式自动化生效；健康统计、步数、节日与系统日历永不推送。",
            "僅針對代理核准、分支合併、任務失敗與明確自動化生效；健康統計、步數、節日與系統行事曆永不推送。",
            "Applies only to approvals, merge-ready branches, failures, and explicit automations; health stats and holiday calendars are never pushed.",
            "承認待ち・マージ可能ブランチ・失敗・明示的オートメーションのみ対象。健康データや祝日は通知しません。",
            "승인, 병합 대기 브랜치, 실패 및 명시적 자동화에만 적용되며 건강 통계와 공휴일은 알림을 보내지 않습니다.",
            "Gilt nur für Freigaben, fertige Branches, Fehler und Automationen; Gesundheitsdaten und Feiertage werden nie gesendet.",
            "Solo aplica a aprobaciones, ramas listas, errores y automatizaciones; salud y festivos nunca se notifican.",
            "Uniquement pour approbations, branches prêtes, échecs et automatisations ; santé et jours fériés ne sont jamais poussés.",
            "Только для подтверждений, готовых веток, сбоев и автоматизаций; здоровье и праздники никогда не отправляются."
        ),
        criticalTitle = pick("紧急（审批、提问、阻塞）", "緊急（核准、提問、阻塞）", "Critical (approvals, questions, blocked)", "緊急（承認・質問・ブロック）", "긴급(승인, 질문, 차단)", "Dringend (Freigaben, Fragen)", "Crítico (aprobaciones, preguntas)", "Critique (approbations, questions)", "Критические (подтверждения, вопросы)"),
        criticalSub = pick("非当前聚焦会话时弹窗并响铃", "非目前聚焦對話時彈窗並響鈴", "Alerts with sound when away from conversation", "非表示の会話では音付きで通知", "다른 화면일 때 소리와 함께 알림", "Ton-Hinweis bei inaktivem Gespräch", "Aviso con sonido fuera del chat", "Alerte sonore hors conversation", "Звуковое уведомление вне диалога"),
        actionableTitle = pick("可操作（分支待合并、失败）", "可操作（分支待合併、失敗）", "Actionable (merge-ready branches, failures)", "要確認（マージ待ち・失敗）", "작업 가능(병합 대기, 실패)", "Handlung (Branches bereit, Fehler)", "Accionable (ramas listas, fallos)", "Actionnable (branches prêtes, échecs)", "Требуют действий (ветки, сбои)"),
        actionableSub = pick("静音横幅，按任务原地覆盖合并", "靜音橫幅，按任務原地覆蓋合併", "Silent banner collapsed per task", "サイレント通知・タスク単位で統合", "무음 배너·작업별 병합", "Stiller Hinweis, pro Aufgabe gebündelt", "Banner silencioso agrupado", "Bannière silencieuse regroupée", "Беззвучный баннер с группировкой"),
        digestTitle = pick("常规摘要（长任务 / 自动化）", "一般摘要（長任務／自動化）", "Digest (long tasks & automations)", "要約（長時間タスク・自動化）", "요약(장시간 작업·자동화)", "Zusammenfassung (lange Aufgaben)", "Resumen (tareas largas)", "Résumé (tâches longues)", "Сводка (долгие задачи)"),
        digestSub = pick("默认仅写入活动结果视图，不弹窗", "預設僅寫入活動結果視圖，不彈窗", "Activity feed only by default, no alert", "既定はアクティビティ表示のみ", "기본값은 활동 피드 전용", "Standardmäßig nur im Aktivitätsfeed", "Solo en actividad por defecto", "Flux d’activité uniquement par défaut", "По умолчанию только в ленте активности"),
        quietHoursTitle = pick("静默时段", "靜默時段", "Quiet hours", "おやすみ時間", "방해 금지 시간", "Ruhezeiten", "Horas de silencio", "Heures calmes", "Тихие часы"),
        quietHoursSub = pick("仅保留紧急静音横幅", "僅保留緊急靜音橫幅", "Silent critical banners only", "緊急のみサイレント表示", "긴급 알림만 무음 배너", "Nur stille dringende Hinweise", "Solo avisos críticos silenciosos", "Bannières critiques silencieuses uniquement", "Только беззвучные критические"),
        cooldownLabel = pick("同会话冷却", "同對話冷卻", "Per-conversation cooldown", "会話ごとのクールダウン", "대화별 쿨다운", "Abklingzeit pro Gespräch", "Enfriamiento por conversación", "Délai par conversation", "Пауза на диалог"),
        rateLimitLabel = pick("全局速率上限", "全域速率上限", "Global rate limit", "全体の上限", "전역 속도 제한", "Globales Limit", "Límite global", "Limite globale", "Общий лимит"),
    )
}
