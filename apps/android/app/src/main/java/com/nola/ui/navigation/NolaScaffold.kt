package com.nola.ui.navigation

import com.nola.ui.adaptive.LocalFoldableWindowState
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
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import androidx.navigation.NavHostController
import androidx.navigation.compose.*
import com.nola.R
import com.nola.data.local.OnCoreChange
import com.nola.notifications.CoreNotices
import com.nola.ui.components.*
import com.nola.ui.screen.scheduled.AutomationFollowViewModel
import com.nola.ui.screen.activity.*
import com.nola.ui.screen.chat.*
import com.nola.ui.screen.home.*
import com.nola.ui.screen.intelligence.*
import com.nola.ui.screen.models.ConnectionSection
import com.nola.ui.screen.models.ModelsScreen
import com.nola.ui.screen.settings.SettingsScreen
import com.nola.ui.theme.NolaConcepts

enum class NolaTab(val route: String, val labelRes: Int) {
    Chat("chat", R.string.tab_chat),
    Connections("connections", R.string.tab_connections),
    // Retain both published routes so each segment restores its own scroll,
    // filters and saved state when returning from a detail screen.
    Workbench("activity", R.string.tab_workbench),
    Information("information", R.string.tab_information),
    Intelligence("intelligence", R.string.tab_intelligence),
    Models("models", R.string.tab_models),
    Settings("settings", R.string.tab_settings),
}

private const val SETTINGS_EXPERTS_ROUTE = "settings/experts"
private const val MODELS_HOST_ROUTE = "models/host"
private val setupRoutes = mapOf(
    ConnectionSection.Computer to MODELS_HOST_ROUTE,
    ConnectionSection.Providers to NolaTab.Models.route,
    ConnectionSection.Local to "models/local",
)
private const val WORKSPACE_ROUTE = "workspace"
private val SIDE_PRIMARY_TABS = listOf(NolaTab.Chat, NolaTab.Connections, NolaTab.Workbench)
private val BOTTOM_TABS = SIDE_PRIMARY_TABS + NolaTab.Settings

internal enum class NolaNavigationLayout { Bottom, CompactSide, ExpandedSide }

internal fun nolaNavigationLayout(widthDp: Float): NolaNavigationLayout = when {
    widthDp < 600f -> NolaNavigationLayout.Bottom
    widthDp < 1180f -> NolaNavigationLayout.CompactSide
    else -> NolaNavigationLayout.ExpandedSide
}

@Composable
fun NolaScaffold(
    modifier: Modifier = Modifier,
    welcomeSection: ConnectionSection? = null,
    tappedNotice: android.content.Intent? = null, onNoticeOpened: () -> Unit = {},
    onFinishWelcomeSetup: () -> Unit = {},
) {
    val navController = rememberNavController()
    val dismissInput = rememberDismissNavigationInput()
    val activityViewModel: ActivityViewModel = hiltViewModel()
    val activityState by activityViewModel.state.collectAsState()
    val pendingActivityCount = activityState.pendingCount
    LaunchedEffect(activityViewModel, welcomeSection) {
        if (welcomeSection == null) activityViewModel.resumeCurrent()
    }
    if (welcomeSection == null) {
        val automations: AutomationFollowViewModel = hiltViewModel()
        OnCoreChange("activity", "notifications") { activityViewModel.follow() }
        OnCoreChange("automations") { automations.follow() }
    }
    var chatDetailVisible by rememberSaveable { mutableStateOf(false) }
    var settingsDetailVisible by rememberSaveable { mutableStateOf(false) }
    val navBackStackEntry by navController.currentBackStackEntryAsState()
    // Start directly in setup. Pushing it from a side effect briefly mounts the
    // empty chat and its tab bar, and starts chat loading behind the user's form.
    val welcomeRoute = welcomeSection?.let(setupRoutes::getValue)
    val currentRoute = welcomeRoute ?: navBackStackEntry?.destination?.route
    var librarySelected by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(currentRoute) {
        if (currentRoute == NolaTab.Information.route || currentRoute == NolaTab.Workbench.route) {
            librarySelected = currentRoute == NolaTab.Information.route
        }
    }
    val modelDestination = currentRoute in setupRoutes.values
    val prevRoute = navController.previousBackStackEntry?.destination?.route
    val modelsFromChat = modelDestination && chatDetailVisible && prevRoute == NolaTab.Chat.route
    val selectedTab = when {
        modelsFromChat -> NolaTab.Chat
        modelDestination -> NolaTab.Connections
        currentRoute == NolaTab.Intelligence.route || currentRoute == SETTINGS_EXPERTS_ROUTE -> NolaTab.Settings
        currentRoute == WORKSPACE_ROUTE && prevRoute == NolaTab.Settings.route -> NolaTab.Settings
        currentRoute == WORKSPACE_ROUTE || currentRoute == NolaTab.Information.route -> NolaTab.Workbench
        else -> NolaTab.entries.firstOrNull { it.route == currentRoute } ?: NolaTab.Chat
    }

    fun showRoot(tab: NolaTab) {
        if (currentRoute == tab.route) return
        dismissInput()
        navController.navigate(tab.route) {
            popUpTo(navController.graph.startDestinationId) { saveState = true }
            launchSingleTop = true; restoreState = true
        }
        if (tab == selectedTab) navController.popBackStack(tab.route, inclusive = false)
    }
    val navigateToTab: (NolaTab) -> Unit = { tab ->
        showRoot(if (tab == NolaTab.Workbench && librarySelected) NolaTab.Information else tab)
    }

    Box(modifier.fillMaxSize().dismissImeOnBlankTap()) {
        val navigationLayout = nolaNavigationLayout(LocalFoldableWindowState.current.widthDp.value)
        val usesSideNavigation = welcomeRoute == null && navigationLayout != NolaNavigationLayout.Bottom
        val isRootTabRoute = currentRoute == null || (currentRoute == NolaTab.Chat.route && !chatDetailVisible) ||
            currentRoute == NolaTab.Connections.route || currentRoute == NolaTab.Workbench.route || currentRoute == NolaTab.Information.route ||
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
                    onShowActivity = { showRoot(NolaTab.Workbench) }, onShowLibrary = { showRoot(NolaTab.Information) },
                    pendingActivityCount = pendingActivityCount, tappedNotice = tappedNotice, onNoticeOpened = onNoticeOpened,
                    onChatDetailChanged = { chatDetailVisible = it }, onSettingsDetailChanged = { settingsDetailVisible = it },
                    welcomeRoute = welcomeRoute, onFinishWelcomeSetup = onFinishWelcomeSetup,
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
            Modifier.fillMaxWidth().heightIn(min = 58.dp).height(IntrinsicSize.Min)
                .padding(horizontal = 10.dp, vertical = 5.dp).testTag("navigation.bottom"),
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
                    NolaTabIcon(tab, null, tint, tab == NolaTab.Workbench && activityPendingCount > 0, Modifier.size(19.dp))
                    if (!largeLabels) Text(
                        tabLabel, maxLines = 2, textAlign = TextAlign.Center, overflow = TextOverflow.Ellipsis,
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
                        Modifier.size(34.dp).clip(RoundedCornerShape(NolaRadius.md)).background(NolaDialogTokens.primaryCtaContainerColor)
                            .border(0.75.dp, NolaDialogTokens.primaryCtaBorderColor, RoundedCornerShape(NolaRadius.md)),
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
                    NolaSideNavigationItem(tab, selectedTab == tab, expanded, tab == NolaTab.Workbench && activityPendingCount > 0) {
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
    val pillShape = RoundedCornerShape(NolaRadius.pill)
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
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun NolaTabIcon(tab: NolaTab, contentDescription: String?, tint: Color? = null, showBadgeDot: Boolean = false, modifier: Modifier = Modifier) {
    val icon = when (tab) {
        NolaTab.Chat -> NolaConcepts.Chats
        NolaTab.Workbench -> NolaConcepts.Workspace
        NolaTab.Information -> NolaConcepts.Sources
        NolaTab.Intelligence -> NolaConcepts.Capabilities
        NolaTab.Connections -> NolaConcepts.Connections
        NolaTab.Models -> NolaConcepts.Models
        NolaTab.Settings -> NolaConcepts.Settings
    }
    Box(contentAlignment = Alignment.Center) {
        Icon(icon, contentDescription, tint = tint ?: LocalContentColor.current, modifier = modifier)
        if (showBadgeDot) Box(Modifier.align(Alignment.TopEnd).size(7.dp).clip(CircleShape).background(MaterialTheme.colorScheme.error).testTag("navigation.activity.badge"))
    }
}

// Release the outgoing field before navigation starts. A fading search
// screen can still own the IME and consume Back on the incoming screen.
@Composable
private fun rememberDismissNavigationInput(): () -> Unit {
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    return remember(focus, keyboard) {
        { focus.clearFocus(); keyboard?.hide(); Unit }
    }
}

@Composable
private fun NolaNavigationHost(
    navController: NavHostController, activityViewModel: ActivityViewModel,
    onShowActivity: () -> Unit, onShowLibrary: () -> Unit, pendingActivityCount: Int,
    tappedNotice: android.content.Intent?, onNoticeOpened: () -> Unit,
    onChatDetailChanged: (Boolean) -> Unit, onSettingsDetailChanged: (Boolean) -> Unit = {},
    welcomeRoute: String?, onFinishWelcomeSetup: () -> Unit,
    compact: Boolean, modifier: Modifier = Modifier,
) {
    val dismissInput = rememberDismissNavigationInput()
    var workspacePage by rememberSaveable { mutableStateOf(0) }
    var requestedConversationId by rememberSaveable { mutableStateOf<String?>(null) }
    var requestedNewConversation by rememberSaveable { mutableStateOf(false) }
    var automationHistoryId by rememberSaveable { mutableStateOf<String?>(null) }
    fun openChat(owner: String? = null, newConversation: Boolean = false) {
        dismissInput()
        // Both scheduled occurrences and manual Web runs are outside the chat directory.
        if (owner != null && (owner.startsWith("automation:") || owner.startsWith("auto-") || owner.startsWith("auto_"))) {
            automationHistoryId = owner
            return
        }
        requestedConversationId = owner; requestedNewConversation = newConversation
        if (welcomeRoute != null) {
            onFinishWelcomeSetup()
            return
        }
        navController.navigate(NolaTab.Chat.route) {
            popUpTo(navController.graph.startDestinationId) { saveState = true }
            launchSingleTop = true; restoreState = true
        }
    }
    fun openSingleTop(route: String) {
        dismissInput()
        navController.navigate(route) { launchSingleTop = true }
    }

    val notices = com.nola.notifications.coreNotices()
    LaunchedEffect(tappedNotice) {
        val intent = tappedNotice ?: return@LaunchedEffect
        intent.getStringExtra(CoreNotices.EXTRA_NOTICE)?.let(notices::opened)
        intent.getStringExtra(CoreNotices.EXTRA_CHAT)?.let { openChat(it) }
        onNoticeOpened()
    }

    automationHistoryId?.let { id ->
        key(id) {
            ReadOnlyConversationHistory(
                owner = id,
                title = null,
                subtitle = stringResource(R.string.activity_run_read_only),
                emptyText = stringResource(R.string.activity_run_empty),
                failureText = stringResource(R.string.activity_run_failed),
                transcriptTag = "activity.run.transcript",
                load = { before -> activityViewModel.readConversationWindow(id, before) },
                onClose = { automationHistoryId = null },
                onStop = { run -> activityViewModel.stopRun(id, run) },
            )
        }
    }
    // Keep the picker above its originating page. Only a confirmed handoff
    // changes tabs. Setup can be the start destination before a chat entry
    // even exists, so all three entry points use the same host-scoped owner.
    val chatOwner = checkNotNull(LocalViewModelStoreOwner.current)
    val computerChats: @Composable (() -> Unit, () -> Unit) -> Unit = { dismiss, connect ->
        val chat: ChatViewModel = hiltViewModel(chatOwner)
        ComputerConversationPicker(
            chat = chat, dismiss = dismiss, connect = connect, manage = dismiss,
        ) { selected ->
            dismiss()
            openChat(selected)
        }
    }
    NavHost(
        navController = navController, startDestination = welcomeRoute ?: NolaTab.Chat.route, modifier = modifier,
        enterTransition = { fadeIn(tween(NolaMotion.controlState)) }, exitTransition = { fadeOut(tween(NolaMotion.fast)) },
        popEnterTransition = { fadeIn(tween(NolaMotion.controlState)) }, popExitTransition = { fadeOut(tween(NolaMotion.fast)) },
    ) {
        // The initial setup has its own start destination. Defer building the
        // rest of the graph until the user leaves it and the start route changes.
        setupRoutes.forEach { (section, route) ->
            if (welcomeRoute != null && route != welcomeRoute) return@forEach
            composable(route) {
                BackHandler(enabled = welcomeRoute != null, onBack = onFinishWelcomeSetup)
                ModelsScreen(
                    initialSection = section,
                    onBack = when {
                        welcomeRoute != null -> onFinishWelcomeSetup
                        navController.previousBackStackEntry != null -> ({ navController.popBackStack(); Unit })
                        else -> null
                    },
                    computerChats = computerChats,
                )
            }
        }
        if (welcomeRoute != null) return@NavHost
        composable(NolaTab.Chat.route) {
            ChatScreen(
                viewModel = hiltViewModel(chatOwner),
                requestedConversationId = requestedConversationId, requestedNewConversation = requestedNewConversation,
                onRequestedConversationConsumed = {
                    requestedConversationId = null; requestedNewConversation = false
                },
                onDetailVisibilityChanged = onChatDetailChanged,
                onOpenPlans = { workspacePage = 2; openSingleTop(WORKSPACE_ROUTE) },
                onOpenHost = { openSingleTop(MODELS_HOST_ROUTE) }, onOpenModels = { openSingleTop(NolaTab.Models.route) },
            )
        }
        composable(NolaTab.Connections.route) {
            ModelsScreen(initialSection = ConnectionSection.Computer, computerChats = computerChats)
        }
        composable(NolaTab.Workbench.route) {
            ActivityScreen(onOpenPlans = { workspacePage = 2; openSingleTop(WORKSPACE_ROUTE) },
                onOpenConversation = { openChat(it) }, viewModel = activityViewModel, onShowLibrary = onShowLibrary)
        }
        composable(NolaTab.Information.route) {
            InformationOverview(
                onOpen = { workspacePage = it; openSingleTop(WORKSPACE_ROUTE) },
                onOpenHost = { openSingleTop(MODELS_HOST_ROUTE) },
                onOpenConversation = { openChat(it) },
                onShowActivity = onShowActivity, pendingActivityCount = pendingActivityCount,
            )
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
        composable(SETTINGS_EXPERTS_ROUTE) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.TopCenter) {
                Box(Modifier.widthIn(max = 720.dp).fillMaxWidth()) {
                    ExpertManagementPanel(viewModel = hiltViewModel(chatOwner), localDirectory = true, onBack = { navController.popBackStack() })
                }
            }
        }
        composable(NolaTab.Settings.route) {
            SettingsScreen(
                onDetailChanged = onSettingsDetailChanged, onOpenConversation = { openChat(it) },
                onOpenDataSources = { workspacePage = 0; openSingleTop(WORKSPACE_ROUTE) },
                onOpenExperts = { openSingleTop(SETTINGS_EXPERTS_ROUTE) },
                onOpenIntelligence = { openSingleTop(NolaTab.Intelligence.route) }, onOpenChat = { openChat(newConversation = true) },
            )
        }
    }
}
