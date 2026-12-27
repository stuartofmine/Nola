package com.nola.ui.navigation

import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.hilt.navigation.compose.hiltViewModel
import androidx.navigation.NavHostController
import androidx.navigation.compose.*
import com.nola.R
import com.nola.ui.components.*
import com.nola.ui.screen.activity.*
import com.nola.ui.screen.chat.*
import com.nola.ui.screen.home.*
import com.nola.ui.screen.intelligence.*
import com.nola.ui.screen.models.ModelsScreen
import com.nola.ui.screen.settings.SettingsScreen

enum class NolaTab(val route: String, val labelRes: Int) {
    Chat("chat", R.string.tab_chat),
    Activity("activity", R.string.tab_activity),
    Information("information", R.string.tab_information),
    Intelligence("intelligence", R.string.tab_intelligence),
    Models("models", R.string.tab_models),
    Settings("settings", R.string.tab_settings),
}

private const val SETTINGS_EXPERTS_ROUTE = "settings/experts"
private const val MODELS_HOST_ROUTE = "models/host"
private const val WORKSPACE_ROUTE = "workspace"
private val BOTTOM_TABS = listOf(NolaTab.Chat, NolaTab.Activity, NolaTab.Information, NolaTab.Settings)
private val SIDE_PRIMARY_TABS = listOf(NolaTab.Chat, NolaTab.Activity, NolaTab.Information)

internal enum class NolaNavigationLayout { Bottom, CompactSide, ExpandedSide }

internal fun nolaNavigationLayout(widthDp: Float): NolaNavigationLayout = when {
    widthDp < 680f -> NolaNavigationLayout.Bottom
    widthDp < 1180f -> NolaNavigationLayout.CompactSide
    else -> NolaNavigationLayout.ExpandedSide
}

@Composable
fun NolaScaffold(
    modifier: Modifier = Modifier,
    openModelsAfterWelcome: Boolean = false,
    onWelcomeDestinationOpened: () -> Unit = {},
) {
    val navController = rememberNavController()
    val activityViewModel: ActivityViewModel = hiltViewModel()
    val activityState by activityViewModel.state.collectAsState()
    val pendingActivityCount = remember(activityState.entries) { activityState.entries.count { it.needs_response } }
    LaunchedEffect(Unit) { activityViewModel.resume(source = null, needsResponse = false, search = "") }
    var chatDetailVisible by rememberSaveable { mutableStateOf(false) }
    var settingsDetailVisible by rememberSaveable { mutableStateOf(false) }
    val navBackStackEntry by navController.currentBackStackEntryAsState()
    val currentRoute = navBackStackEntry?.destination?.route
    LaunchedEffect(openModelsAfterWelcome, currentRoute) {
        if (openModelsAfterWelcome && currentRoute != null) {
            navController.navigate(NolaTab.Models.route) { launchSingleTop = true }
            onWelcomeDestinationOpened()
        }
    }
    val modelDestination = currentRoute == NolaTab.Models.route || currentRoute == MODELS_HOST_ROUTE
    val prevRoute = navController.previousBackStackEntry?.destination?.route
    val modelsFromChat = modelDestination && chatDetailVisible && prevRoute == NolaTab.Chat.route
    val selectedTab = when {
        modelsFromChat -> NolaTab.Chat
        modelDestination || currentRoute == NolaTab.Intelligence.route || currentRoute == SETTINGS_EXPERTS_ROUTE -> NolaTab.Settings
        currentRoute == WORKSPACE_ROUTE -> NolaTab.entries.firstOrNull { it.route == prevRoute } ?: NolaTab.Information
        else -> NolaTab.entries.firstOrNull { it.route == currentRoute } ?: NolaTab.Chat
    }

    val navigateToTab: (NolaTab) -> Unit = { tab ->
        val reselected = tab == selectedTab
        navController.navigate(tab.route) {
            popUpTo(navController.graph.startDestinationId) { saveState = true }
            launchSingleTop = true; restoreState = true
        }
        if (reselected) navController.popBackStack(tab.route, inclusive = false)
    }

    BoxWithConstraints(modifier = modifier.fillMaxSize().dismissImeOnBlankTap()) {
        val navigationLayout = nolaNavigationLayout(maxWidth.value)
        val usesSideNavigation = navigationLayout != NolaNavigationLayout.Bottom
        val isRootTabRoute = currentRoute == null || (currentRoute == NolaTab.Chat.route && !chatDetailVisible) ||
            currentRoute == NolaTab.Activity.route || currentRoute == NolaTab.Information.route ||
            (currentRoute == NolaTab.Settings.route && !settingsDetailVisible)
        val showBottomBar = !usesSideNavigation && isRootTabRoute && !modelsFromChat

        Scaffold(
            modifier = Modifier.fillMaxSize(),
            containerColor = MaterialTheme.colorScheme.background,
            bottomBar = { if (showBottomBar) NolaBottomNavigation(selectedTab, navigateToTab, activityPendingCount = pendingActivityCount) },
            contentWindowInsets = if (usesSideNavigation) WindowInsets(0) else ScaffoldDefaults.contentWindowInsets,
        ) { padding ->
            Row(Modifier.fillMaxSize().then(if (usesSideNavigation) Modifier else Modifier.padding(padding).consumeWindowInsets(padding))) {
                if (usesSideNavigation) NolaWideNavigation(selectedTab, navigateToTab, navigationLayout == NolaNavigationLayout.ExpandedSide, pendingActivityCount)
                NolaNavigationHost(
                    navController = navController, activityViewModel = activityViewModel,
                    onChatDetailChanged = { chatDetailVisible = it }, onSettingsDetailChanged = { settingsDetailVisible = it },
                    compact = !usesSideNavigation,
                    modifier = Modifier.weight(1f).then(
                        if (usesSideNavigation) Modifier.statusBarsPadding().navigationBarsPadding().consumeWindowInsets(WindowInsets.navigationBars).displayCutoutPadding()
                        else Modifier.displayCutoutPadding()
                    ),
                )
            }
        }
    }
}

@Composable
internal fun NolaBottomNavigation(selectedTab: NolaTab, onSelect: (NolaTab) -> Unit, activityPendingCount: Int = 0) {
    val haptics = rememberNolaHaptics()
    val largeLabels = LocalDensity.current.fontScale > 1.3f
    Column(Modifier.fillMaxWidth().background(NolaColors.glassBrush).navigationBarsPadding(), horizontalAlignment = Alignment.CenterHorizontally) {
        if (largeLabels) Text(
            stringResource(selectedTab.labelRes), style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp).testTag("navigation.currentDestination").clearAndSetSemantics {},
        )
        Row(
            Modifier.fillMaxWidth().height(58.dp).padding(horizontal = 10.dp, vertical = 5.dp).testTag("navigation.bottom"),
            horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
        ) {
            BOTTOM_TABS.forEach { tab ->
                val tabLabel = stringResource(tab.labelRes)
                val selected = selectedTab == tab
                val tint by animateColorAsState(if (selected) MaterialTheme.colorScheme.onSurface else NolaColors.inkMuted, nolaTween(NolaMotion.fast), label = "bottom-nav-tint")
                val selection by animateColorAsState(NolaColors.sideNavSelectionPill.copy(alpha = if (selected) 0.88f else 0f), nolaTween(NolaMotion.base), label = "bottom-nav-selection")
                val interactionSource = remember { MutableInteractionSource() }
                Column(
                    Modifier.weight(1f).fillMaxHeight().nolaTactilePress(interactionSource, pressedScale = 0.93f)
                        .background(selection, CircleShape)
                        .selectable(selected, interactionSource, indication = null, role = Role.Tab) { if (!selected) haptics.selection(); onSelect(tab) }
                        .semantics { contentDescription = tabLabel }.padding(horizontal = 2.dp, vertical = 2.dp),
                    horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                ) {
                    NolaTabIcon(tab, null, tint, tab == NolaTab.Activity && activityPendingCount > 0, Modifier.size(19.dp))
                    if (!largeLabels) Text(
                        tabLabel, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.labelSmall.copy(fontSize = 10.5.sp, lineHeight = 13.sp),
                        color = tint, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    )
                }
            }
        }
    }
}

@Composable
private fun NolaWideNavigation(selectedTab: NolaTab, onSelect: (NolaTab) -> Unit, expanded: Boolean, activityPendingCount: Int = 0) {
    val haptics = rememberNolaHaptics()
    val navigationWidth by animateDpAsState(if (expanded) 216.dp else 76.dp, tween(NolaMotion.base, easing = NolaMotion.emphasizedEasing), label = "sideNavigationWidth")
    Row(Modifier.fillMaxHeight()) {
        Surface(
            Modifier.fillMaxHeight().width(navigationWidth).testTag(if (expanded) "navigation.side.expanded" else "navigation.side.compact"),
            color = NolaColors.glassStrongFill, tonalElevation = 0.dp,
        ) {
            Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().padding(horizontal = 8.dp, vertical = 14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Row(
                    Modifier.fillMaxWidth().height(48.dp).padding(horizontal = if (expanded) 10.dp else 0.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = if (expanded) Arrangement.Start else Arrangement.Center,
                ) {
                    Box(
                        Modifier.size(34.dp).clip(RoundedCornerShape(11.dp)).background(NolaDialogTokens.primaryCtaContainerColor)
                            .border(0.75.dp, NolaDialogTokens.primaryCtaBorderColor, RoundedCornerShape(11.dp)),
                        contentAlignment = Alignment.Center,
                    ) { Text("n", color = NolaDialogTokens.primaryCtaContentColor, fontWeight = FontWeight.Bold) }
                    AnimatedVisibility(expanded, enter = fadeIn(tween(NolaMotion.base, easing = NolaMotion.emphasizedEasing)), exit = fadeOut(tween(NolaMotion.fast))) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Spacer(Modifier.width(12.dp))
                            Text("Nola", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                        }
                    }
                }
                Spacer(Modifier.height(14.dp))
                SIDE_PRIMARY_TABS.forEach { tab ->
                    NolaSideNavigationItem(tab, selectedTab == tab, expanded, tab == NolaTab.Activity && activityPendingCount > 0) {
                        if (selectedTab != tab) haptics.selection(); onSelect(tab)
                    }
                }
                Spacer(Modifier.weight(1f))
                HorizontalDivider(Modifier.padding(horizontal = 10.dp, vertical = 8.dp), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
                NolaSideNavigationItem(NolaTab.Settings, selectedTab == NolaTab.Settings, expanded) {
                    if (selectedTab != NolaTab.Settings) haptics.selection(); onSelect(NolaTab.Settings)
                }
            }
        }
        VerticalDivider(Modifier.fillMaxHeight(), thickness = 0.5.dp, color = NolaColors.hairlineBorder)
    }
}

@Composable
private fun NolaSideNavigationItem(tab: NolaTab, selected: Boolean, expanded: Boolean, showBadgeDot: Boolean = false, onClick: () -> Unit) {
    val selectionBackground by animateColorAsState(if (selected) NolaColors.sideNavSelectionPill else Color.Transparent, tween(NolaMotion.fast), label = "sideNavigationBackground")
    val contentColor = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant
    val pillShape = RoundedCornerShape(999.dp)
    val interactionSource = remember { MutableInteractionSource() }
    Row(
        Modifier.fillMaxWidth().padding(vertical = 3.dp).nolaTactilePress(interactionSource, pressedScale = 0.93f)
            .clip(pillShape).background(selectionBackground, pillShape)
            .selectable(selected, interactionSource, indication = null, role = Role.Tab, onClick = onClick)
            .heightIn(min = 48.dp).padding(horizontal = if (expanded) 14.dp else 0.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = if (expanded) Arrangement.Start else Arrangement.Center,
    ) {
        NolaTabIcon(tab, if (expanded) null else stringResource(tab.labelRes), contentColor, showBadgeDot)
        AnimatedVisibility(expanded, enter = fadeIn(tween(NolaMotion.base, easing = NolaMotion.emphasizedEasing)), exit = fadeOut(tween(NolaMotion.fast))) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Spacer(Modifier.width(14.dp))
                Text(stringResource(tab.labelRes), color = contentColor, style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun NolaTabIcon(tab: NolaTab, contentDescription: String?, tint: Color? = null, showBadgeDot: Boolean = false, modifier: Modifier = Modifier) {
    val iconRes = when (tab) {
        NolaTab.Chat -> R.drawable.nola_chat
        NolaTab.Activity -> R.drawable.nola_bell
        NolaTab.Information -> R.drawable.nola_folder
        NolaTab.Intelligence -> R.drawable.nola_execution
        NolaTab.Models -> R.drawable.nola_models
        NolaTab.Settings -> R.drawable.nola_settings
    }
    Box(contentAlignment = Alignment.Center) {
        Icon(painterResource(iconRes), contentDescription, tint = tint ?: LocalContentColor.current, modifier = modifier)
        if (showBadgeDot) Box(Modifier.align(Alignment.TopEnd).size(7.dp).clip(CircleShape).background(MaterialTheme.colorScheme.error).testTag("navigation.activity.badge"))
    }
}

@Composable
private fun NolaNavigationHost(
    navController: NavHostController, activityViewModel: ActivityViewModel,
    onChatDetailChanged: (Boolean) -> Unit, onSettingsDetailChanged: (Boolean) -> Unit = {},
    compact: Boolean, modifier: Modifier = Modifier,
) {
    var workspacePage by rememberSaveable { mutableStateOf(0) }
    var requestedConversationId by rememberSaveable { mutableStateOf<String?>(null) }
    var requestedNewConversation by rememberSaveable { mutableStateOf(false) }
    var automationHistoryId by rememberSaveable { mutableStateOf<String?>(null) }
    fun openChat(owner: String? = null, newConversation: Boolean = false) {
        // Both scheduled occurrences and manual Web runs are outside the chat directory.
        if (owner != null && (owner.startsWith("automation:") || owner.startsWith("auto-"))) {
            automationHistoryId = owner
            return
        }
        requestedConversationId = owner; requestedNewConversation = newConversation
        navController.navigate(NolaTab.Chat.route) {
            popUpTo(navController.graph.startDestinationId) { saveState = true }
            launchSingleTop = true; restoreState = true
        }
    }
    fun openSingleTop(route: String) = navController.navigate(route) { launchSingleTop = true }

    automationHistoryId?.let { id ->
        key(id) {
            ReadOnlyConversationHistory(
                owner = id,
                title = null,
                subtitle = stringResource(R.string.activity_run_read_only),
                emptyText = stringResource(R.string.activity_run_empty),
                failureText = stringResource(R.string.activity_run_failed),
                transcriptTag = "activity.run.transcript",
                load = { before -> ReadOnlyHistoryWindow(activityViewModel.readConversationWindow(id, before)) },
                onClose = { automationHistoryId = null },
            )
        }
    }
    NavHost(
        navController = navController, startDestination = NolaTab.Chat.route, modifier = modifier,
        enterTransition = { fadeIn(tween(NolaMotion.controlState)) }, exitTransition = { fadeOut(tween(NolaMotion.fast)) },
        popEnterTransition = { fadeIn(tween(NolaMotion.controlState)) }, popExitTransition = { fadeOut(tween(NolaMotion.fast)) },
    ) {
        composable(NolaTab.Chat.route) {
            ChatScreen(
                requestedConversationId = requestedConversationId, requestedNewConversation = requestedNewConversation,
                onRequestedConversationConsumed = { requestedConversationId = null; requestedNewConversation = false },
                onDetailVisibilityChanged = onChatDetailChanged,
                onOpenPlans = { workspacePage = 2; openSingleTop(WORKSPACE_ROUTE) },
                onOpenHost = { openSingleTop(MODELS_HOST_ROUTE) }, onOpenModels = { openSingleTop(NolaTab.Models.route) },
            )
        }
        composable(NolaTab.Activity.route) {
            ActivityScreen(onOpenPlans = { workspacePage = 2; openSingleTop(WORKSPACE_ROUTE) }, onOpenConversation = { openChat(it) }, viewModel = activityViewModel)
        }
        composable(NolaTab.Information.route) {
            if (compact) InformationOverview(
                onOpen = { workspacePage = it; openSingleTop(WORKSPACE_ROUTE) },
                onOpenHost = { openSingleTop(MODELS_HOST_ROUTE) },
                onOpenConversation = { openChat(it) },
            )
            else DataWorkspaceScreen(initialPage = 4, onCreateInChat = { openChat(newConversation = true) }, onOpenConversation = { openChat(it) }, activityViewModel = activityViewModel)
        }
        composable(WORKSPACE_ROUTE) {
            val returnFromWorkspace: () -> Unit = { if (!navController.popBackStack()) openSingleTop(NolaTab.Information.route) }
            BackHandler(enabled = compact, onBack = returnFromWorkspace)
            DataWorkspaceScreen(
                initialPage = workspacePage, showSwitcher = !compact,
                backToInformation = compact && navController.previousBackStackEntry?.destination?.route == NolaTab.Information.route,
                onBack = returnFromWorkspace, onOpenConversation = { openChat(it) }, onCreateInChat = { openChat(newConversation = true) },
                activityViewModel = activityViewModel,
            )
        }
        composable(NolaTab.Intelligence.route) {
            val fromSettings = navController.previousBackStackEntry?.destination?.route == NolaTab.Settings.route
            IntelligenceScreen(section = IntelligenceSection.EXTENSIONS, onBack = if (fromSettings) ({ navController.popBackStack() }) else null)
        }
        composable(MODELS_HOST_ROUTE) { ModelsScreen(openHost = true, onBack = { navController.popBackStack() }) }
        composable(NolaTab.Models.route) { ModelsScreen(onBack = if (navController.previousBackStackEntry != null) ({ navController.popBackStack() }) else null) }
        composable(SETTINGS_EXPERTS_ROUTE) { entry ->
            val chatEntry = remember(entry) { navController.getBackStackEntry(NolaTab.Chat.route) }
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
                Box(Modifier.widthIn(max = 720.dp).fillMaxWidth()) {
                    ExpertManagementPanel(viewModel = hiltViewModel(chatEntry), localDirectory = true, onBack = { navController.popBackStack() })
                }
            }
        }
        composable(NolaTab.Settings.route) {
            SettingsScreen(
                onDetailChanged = onSettingsDetailChanged, onOpenConversation = { openChat(it) },
                onOpenDataSources = { workspacePage = 0; openSingleTop(WORKSPACE_ROUTE) },
                onOpenModels = { openSingleTop(NolaTab.Models.route) }, onOpenExperts = { openSingleTop(SETTINGS_EXPERTS_ROUTE) },
                onOpenIntelligence = { openSingleTop(NolaTab.Intelligence.route) }, onOpenChat = { openChat(newConversation = true) },
            )
        }
    }
}
