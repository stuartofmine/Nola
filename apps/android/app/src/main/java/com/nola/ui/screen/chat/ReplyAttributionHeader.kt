// SPDX-License-Identifier: AGPL-3.0-only
package com.nola.ui.screen.chat

import com.nola.ui.components.NolaRadius
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.nola.R
import com.nola.domain.model.ExternalAgents
import com.nola.domain.model.ReplyAttribution
import com.nola.ui.theme.NolaIcons

internal object ReplyAttributionColors {
    val indigoLight = Color(0xFF4F46E5)
    val indigoDark = Color(0xFF818CF8)

    fun indigo(isDark: Boolean): Color = if (isDark) indigoDark else indigoLight

    /** The color of the coding agent that wrote the reply, as in the composer. */
    fun agent(attribution: ReplyAttribution, isDark: Boolean): Color {
        val agent = ExternalAgents.find(attribution.backendId) ?: ExternalAgents.find(attribution.backendName) ?: ExternalAgents.all.first()
        return Color(if (isDark) agent.dark else agent.light)
    }
}

/**
 * Tinted Liquid Glass pill with translucent color fill, subtle vertical specular sheen,
 * and a Fresnel top-to-bottom rim border gradient for both Light and Dark themes.
 */
@Composable
internal fun Modifier.nolaTintedGlassPill(
    tint: Color,
    isDark: Boolean = MaterialTheme.colorScheme.background.luminance() < 0.5f,
): Modifier {
    val shape = remember { RoundedCornerShape(NolaRadius.pill) }
    val fill = remember(tint, isDark) {
        tint.copy(alpha = if (isDark) 0.16f else 0.09f)
    }
    val sheenBrush = remember(isDark) {
        Brush.verticalGradient(
            colors = if (isDark) {
                listOf(Color.Transparent, Color.Transparent)
            } else {
                listOf(Color.White.copy(alpha = 0.52f), Color.White.copy(alpha = 0.04f))
            },
        )
    }
    val fresnelRimBrush = remember(tint, isDark) {
        Brush.verticalGradient(
            colors = if (isDark) {
                listOf(
                    tint.copy(alpha = 0.28f),
                    tint.copy(alpha = 0.28f),
                )
            } else {
                listOf(
                    Color.White.copy(alpha = 0.88f),
                    tint.copy(alpha = 0.28f),
                    tint.copy(alpha = 0.14f),
                )
            },
        )
    }
    return this
        .clip(shape)
        .background(fill, shape)
        .background(sheenBrush, shape)
        .border(0.85.dp, fresnelRimBrush, shape)
}

/**
 * Draws a 2.5.dp rounded vertical accent bar on the start edge of an Expert reply body:
 * - `expert`: Indigo
 * - `expert_via_external`: Indigo to the color of the agent
 * - `external_agent`, `nola`, or null: no-op (keeps normal assistant layout with only the header badge above)
 */
@Composable
internal fun Modifier.replyAttributionAccentBar(
    attribution: ReplyAttribution?,
): Modifier {
    val kind = attribution?.normalizedKind
    if (attribution == null || kind == ReplyAttribution.KIND_NOLA || kind == ReplyAttribution.KIND_EXTERNAL_AGENT) {
        return this
    }
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val indigo = ReplyAttributionColors.indigo(isDark)
    val agent = ReplyAttributionColors.agent(attribution, isDark)
    return this
        .drawWithContent {
            val barWidthPx = 2.5.dp.toPx()
            val insetPx = 3.dp.toPx()
            val barHeight = (size.height - insetPx * 2f).coerceAtLeast(barWidthPx)
            val cornerRadius = CornerRadius(barWidthPx / 2f, barWidthPx / 2f)
            val brush: Brush = when (kind) {
                ReplyAttribution.KIND_EXPERT -> SolidColor(indigo)
                ReplyAttribution.KIND_EXTERNAL_AGENT -> SolidColor(agent)
                ReplyAttribution.KIND_EXPERT_VIA_EXTERNAL -> Brush.verticalGradient(
                    colors = listOf(indigo, agent),
                    startY = insetPx,
                    endY = insetPx + barHeight,
                )
                else -> SolidColor(Color.Transparent)
            }
            drawRoundRect(
                brush = brush,
                topLeft = Offset(0f, insetPx),
                size = Size(barWidthPx, barHeight),
                cornerRadius = cornerRadius,
            )
            drawContent()
        }
        .padding(start = 10.dp)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ReplyAttributionHeader(
    attribution: ReplyAttribution?,
    modifier: Modifier = Modifier,
    botName: String? = null,
    botAvatarColor: String? = null,
    botAvatarImage: String? = null,
) {
    if (attribution == null || attribution.isNola) return
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val indigo = ReplyAttributionColors.indigo(isDark)
    val agent = ReplyAttributionColors.agent(attribution, isDark)
    val mutedColor = MaterialTheme.colorScheme.onSurfaceVariant

    FlowRow(
        modifier = modifier.testTag("chat.reply.attribution.${attribution.normalizedKind}"),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        when (attribution.normalizedKind) {
            ReplyAttribution.KIND_EXPERT -> {
                Row(
                    modifier = Modifier
                        .nolaTintedGlassPill(tint = indigo, isDark = isDark)
                        .padding(horizontal = 9.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = NolaIcons.Sparkle,
                        contentDescription = null,
                        tint = indigo,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = attribution.expertName?.takeIf { it.isNotBlank() }
                            ?: stringResource(R.string.reply_attribution_expert),
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = indigo,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    AttributionRoleBadge(
                        label = stringResource(R.string.reply_attribution_expert),
                        tint = indigo,
                        isDark = isDark,
                    )
                }
                attribution.modelId?.takeIf { it.isNotBlank() }?.let { modelId ->
                    Text(
                        text = modelId,
                        modifier = Modifier.align(Alignment.CenterVertically),
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontSize = 11.sp,
                            lineHeight = 15.sp,
                        ),
                        color = mutedColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            ReplyAttribution.KIND_EXTERNAL_AGENT -> {
                val backendLabel = attribution.displayBackendName
                    ?: stringResource(R.string.reply_attribution_external_agent)
                val resolvedBotName = botName?.trim()?.takeIf { it.isNotEmpty() }
                if (resolvedBotName != null) {
                    com.nola.ui.components.NolaBotAvatarBadge(
                        name = resolvedBotName,
                        avatarColor = botAvatarColor,
                        avatarImage = botAvatarImage,
                        size = 20.dp,
                    )
                }
                Text(
                    text = resolvedBotName ?: "Nola",
                    modifier = Modifier.align(Alignment.CenterVertically),
                    style = MaterialTheme.typography.labelMedium.copy(
                        fontSize = 13.sp,
                        lineHeight = 17.sp,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1,
                )
                Row(
                    modifier = Modifier
                        .nolaTintedGlassPill(tint = agent, isDark = isDark)
                        .padding(horizontal = 8.dp, vertical = 3.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "●",
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontSize = 9.sp,
                            lineHeight = 12.sp,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = agent,
                    )
                    Text(
                        text = backendLabel,
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = agent,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                attribution.modelId?.takeIf { it.isNotBlank() }?.let { modelId ->
                    Text(
                        text = modelId,
                        modifier = Modifier.align(Alignment.CenterVertically),
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontSize = 11.sp,
                            lineHeight = 15.sp,
                            fontFamily = FontFamily.Monospace,
                        ),
                        color = mutedColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            ReplyAttribution.KIND_EXPERT_VIA_EXTERNAL -> {
                Row(
                    modifier = Modifier
                        .nolaTintedGlassPill(tint = indigo, isDark = isDark)
                        .padding(horizontal = 9.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = NolaIcons.Sparkle,
                        contentDescription = null,
                        tint = indigo,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = attribution.expertName?.takeIf { it.isNotBlank() }
                            ?: stringResource(R.string.reply_attribution_expert),
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontSize = 12.sp,
                            lineHeight = 16.sp,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = indigo,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    AttributionRoleBadge(
                        label = stringResource(R.string.reply_attribution_expert),
                        tint = indigo,
                        isDark = isDark,
                    )
                }
                attribution.displayBackendName?.let { backendLabel ->
                    Row(
                        modifier = Modifier
                            .nolaTintedGlassPill(tint = agent, isDark = isDark)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Icon(
                            imageVector = NolaIcons.Execution,
                            contentDescription = null,
                            tint = agent,
                            modifier = Modifier.size(12.dp),
                        )
                        Text(
                            text = stringResource(R.string.reply_attribution_via_backend, backendLabel),
                            style = MaterialTheme.typography.labelSmall.copy(
                                fontSize = 11.sp,
                                lineHeight = 15.sp,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            color = agent,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                attribution.modelId?.takeIf { it.isNotBlank() }?.let { modelId ->
                    Text(
                        text = modelId,
                        modifier = Modifier.align(Alignment.CenterVertically),
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontSize = 11.sp,
                            lineHeight = 15.sp,
                            fontFamily = FontFamily.Monospace,
                        ),
                        color = mutedColor,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun AttributionRoleBadge(
    label: String,
    tint: Color,
    isDark: Boolean,
) {
    val badgeShape = remember { RoundedCornerShape(NolaRadius.pill) }
    val badgeFill = remember(tint, isDark) {
        tint.copy(alpha = if (isDark) 0.22f else 0.13f)
    }
    val badgeRim = remember(tint, isDark) {
        Brush.verticalGradient(
            colors = if (isDark) {
                listOf(Color.White.copy(alpha = 0.24f), tint.copy(alpha = 0.22f))
            } else {
                listOf(Color.White.copy(alpha = 0.78f), tint.copy(alpha = 0.18f))
            },
        )
    }
    Text(
        text = label,
        style = MaterialTheme.typography.labelSmall.copy(
            fontSize = 10.sp,
            lineHeight = 13.sp,
            fontWeight = FontWeight.SemiBold,
        ),
        color = tint,
        maxLines = 1,
        softWrap = false,
        modifier = Modifier
            .clip(badgeShape)
            .background(badgeFill, badgeShape)
            .border(0.6.dp, badgeRim, badgeShape)
            .padding(horizontal = 6.dp, vertical = 1.5.dp),
    )
}
