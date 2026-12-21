package io.github.sokolcloud.rustket.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.app.RowRules
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.Me
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.StatusRules
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.RoomPhase
import io.github.sokolcloud.rustket.app.DirectoryRules
import io.github.sokolcloud.rustket.app.NewRules
import io.github.sokolcloud.rustket.app.NewScreen
import io.github.sokolcloud.rustket.app.RoomScreenRules
import io.github.sokolcloud.rustket.app.RoomScreenState
import io.github.sokolcloud.rustket.app.SearchState
import io.github.sokolcloud.rustket.app.Screen
import io.github.sokolcloud.rustket.app.ScreenRules
import io.github.sokolcloud.rustket.app.StartState
import io.github.sokolcloud.rustket.app.TimedSnapshot

/**
 * The app's frame: decides the screen from the core's state ([ScreenRules]), the top bar with
 * the workspace menu, the messages, and the dialogs that can show over any screen.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppShell(core: AppCore, diagnostics: @Composable () -> Unit) {
    ProvideTexts { FileActionsHost(core) { Shell(core, diagnostics) } }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Shell(core: AppCore, diagnostics: @Composable () -> Unit) {
    run {
        val start by core.lifecycle.state.collectAsStateWithLifecycle()
        val nav by core.nav.collectAsStateWithLifecycle()
        val accounts by core.accounts.collectAsStateWithLifecycle()
        val ids = accounts.map { it.serverId }
        val entry = ScreenRules.selectedEntry(nav, accounts) { it.serverId }
        val timed: TimedSnapshot? = entry?.let { e -> key(e) { e.timed.collectAsStateWithLifecycle().value } }
        val screen = ScreenRules.decide(start, nav, ids, timed?.snapshot?.phase, core.debug)
        BackHandler(enabled = ScreenRules.back(nav, screen) != null) { core.backFrom(screen) }
        // The account screen keeps its place while the notices or the diagnostics are in front
        // (and across rotation); opened again, it starts at the top.
        val accountScroll = rememberSaveable(nav.accountScreen, saver = ScrollState.Saver) { ScrollState(0) }
        // The same of the app's settings (the notices and the diagnostics go over them; a new language remakes the activity).
        val settingsScroll = rememberSaveable(nav.appSettings, saver = ScrollState.Saver) { ScrollState(0) }

        if (screen == Screen.Diagnostics) {
            diagnostics()
            return@run
        }

        var prefsOpen by rememberSaveable { mutableStateOf(false) }
        // The sheet belongs to the list: leaving it (a link opening a room) closes it.
        // The "new" sheet too.
        var newOpen by rememberSaveable { mutableStateOf(false) }
        LaunchedEffect(screen is Screen.Home) {
            if (screen !is Screen.Home) {
                prefsOpen = false
                newOpen = false
            }
        }
        val snackbar = remember { SnackbarHostState() }
        Messages(core, snackbar)
        val search = entry?.let { e -> key(e) { e.search.collectAsStateWithLifecycle().value } }
        val roomState = when {
            entry == null -> null
            screen is Screen.Room -> roomState(core, entry, screen.rid)
            screen is Screen.Thread -> roomState(core, entry, screen.rid)
            screen is Screen.ThreadList -> roomState(core, entry, screen.rid)
            // The search's bar names its room.
            screen is Screen.Search -> roomState(core, entry, screen.rid)
            screen is Screen.Panel -> roomState(core, entry, screen.rid)
            else -> null
        }

        Scaffold(
            topBar = {
                val switcher: @Composable () -> Unit = {
                    val title = when (screen) {
                        is Screen.AddServer -> str(R.string.add_server_title)
                        else -> entry?.let(core::label) ?: str(R.string.app_name)
                    }
                    // The title is the workspace switcher.
                    if (start == StartState.Started && (accounts.isNotEmpty() || core.debug)) {
                        // Removing applies to the account on screen, not one hidden behind
                        // "add server" or a room.
                        val removable = entry?.takeIf {
                            screen !is Screen.AddServer && screen !is Screen.Room && screen !is Screen.Thread &&
                                screen !is Screen.Opening && screen !is Screen.Directory && screen !is Screen.New &&
                                screen !is Screen.ThreadList && screen !is Screen.Viewer && screen !is Screen.Video &&
                                screen !is Screen.Search && screen !is Screen.Panel && screen !is Screen.SearchAll
                        }
                        WorkspaceMenu(core, title, accounts, entry, removable, onRemove = { core.askRemove(it.serverId) })
                    } else {
                        Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                when {
                    // The viewer and the player draw their own bar over the picture.
                    screen is Screen.Viewer || screen is Screen.Video -> Unit
                    screen is Screen.Home && entry != null && search != null -> SearchBar(core, entry, search)
                    screen is Screen.Home && entry != null -> TopAppBar(
                        title = switcher,
                        actions = {
                            IconAction(AppIcons.Search, str(R.string.sidebar_search)) { core.openSearch(entry.serverId) }
                            IconAction(AppIcons.Tune, str(R.string.mobile_rooms_view_title)) { prefsOpen = true }
                            AccountAction(core, entry, timed?.snapshot?.me)
                        },
                    )
                    screen is Screen.Room && roomState != null -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = { RoomTitle(core, screen.serverId, screen.rid, roomState) },
                        actions = {
                            SearchMessagesAction(core, screen)
                            ThreadsAction(core, screen)
                        },
                    )
                    screen is Screen.Thread && roomState != null -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = { ThreadTitle(core, screen) },
                        actions = { ThreadBellAction(core, screen) },
                    )
                    screen is Screen.ThreadList && roomState != null -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = { ThreadListTitle(roomState) },
                    )
                    screen is Screen.Search -> MessageSearchBar(core, screen, roomState)
                    screen is Screen.SearchAll -> SearchAllBar(core, screen)
                    screen is Screen.Panel -> PanelBar(core, screen)
                    screen is Screen.Opening -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = { Text(screen.opening.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    )
                    screen is Screen.Directory -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = {
                            Text(
                                str(R.string.directory_title),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.semantics { heading() },
                            )
                        },
                    )
                    screen is Screen.New -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = {
                            Text(
                                tr(NewRules.title(screen.kind)),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.semantics { heading() },
                            )
                        },
                    )
                    screen is Screen.Account -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = switcher,
                    )
                    screen is Screen.AppSettings -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = {
                            Text(
                                str(R.string.settings_title),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.semantics { heading() },
                            )
                        },
                    )
                    // The arrow goes through backFrom: with unsaved edits it asks first.
                    screen is Screen.Profile -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.backFrom(screen) } },
                        title = {
                            Text(
                                str(R.string.account_profile),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.semantics { heading() },
                            )
                        },
                    )
                    screen is Screen.Notices -> TopAppBar(
                        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back)) { core.back(screen) } },
                        title = {
                            Text(
                                str(R.string.legal_third_party),
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.semantics { heading() },
                            )
                        },
                    )
                    else -> TopAppBar(title = switcher)
                }
            },
            // The "new" button: on the list (not its search) while the abilities allow an entry.
            floatingActionButton = {
                if (screen is Screen.Home && entry != null && search == null && timed != null &&
                    NewRules.offered(timed.snapshot.abilities)
                ) {
                    NewButton { newOpen = true }
                }
            },
            // Above the keyboard, where a sentence can be read.
            snackbarHost = { SnackbarHost(snackbar, modifier = Modifier.imePadding()) },
        ) { padding ->
            // The room is covered by a dialog of the app (it is not visible then).
            val warningShown = core.warning.collectAsStateWithLifecycle().value != null
            val leaving = core.leave.collectAsStateWithLifecycle().value != null
            val covered = timed?.snapshot?.login?.confirmation != null || warningShown || leaving || encryptionCovers(entry)
            Body(core, screen, entry, timed, roomState, covered, accountScroll, settingsScroll, padding, onRemove = core::askRemove)
        }
        val prefs by core.prefs.collectAsStateWithLifecycle()
        val shownPrefs = prefs
        // The room list's sheet of a room's actions; it closes when the list leaves the screen.
        if (screen is Screen.Home) RoomSheetHost(core)
        LaunchedEffect(screen is Screen.Home) { if (screen !is Screen.Home) core.closeRoomSheet() }
        // The own status's sheet, over its account screen (leaving that screen closes it).
        if (screen is Screen.Account && entry != null && entry.serverId == screen.serverId) {
            key(entry) { StatusSheetHost(core, entry, timed?.snapshot?.me) }
        }
        // A user's card, over the screen it was opened from (a change of the navigation closes it).
        UserCardHost(core)
        // The report sheet of the account on screen, over the screen it was opened from (a change of the navigation closes it).
        if (entry != null) key(entry) { ReportSheetHost(entry) }
        // The invite link over a room's members (a change of the navigation closes it, the link with it).
        InviteLinkHost(core)
        if (prefsOpen && shownPrefs != null && screen is Screen.Home) {
            PrefsSheet(shownPrefs, onChange = core::setPrefs, onDismiss = { prefsOpen = false })
        }
        val newEntries = timed?.snapshot?.abilities?.let(NewRules::entries).orEmpty()
        if (newOpen && screen is Screen.Home && entry != null && newEntries.isNotEmpty()) {
            NewSheet(
                newEntries,
                onPick = { kind ->
                    newOpen = false
                    core.openNew(entry.serverId, kind)
                },
                onDismiss = { newOpen = false },
            )
        }

        // A confirmation shows over the account's screens, from its state (never from a notice
        // alone), keyed by its id so that a new one starts the accept delay again.
        val confirmation = timed?.snapshot?.login?.confirmation
        if (entry != null && confirmation != null && screen !is Screen.AddServer) {
            key(confirmation.id) { ConfirmDialog(core, entry, confirmation) }
        }
        val warning by core.warning.collectAsStateWithLifecycle()
        warning?.let { WarningDialog(it, onDismiss = core::dismissWarning) }
        // The ask, the warning and the confirmation before a sign-out or a removal.
        LeaveDialogs(core)
        // The passphrase sheet and the save screen of the account on screen.
        if (entry != null && screen !is Screen.AddServer) key(entry) { EncryptionHost(core, entry, timed) }
    }
}

/** The room screen's room, from the account's list or the row that was tapped. */
@Composable
private fun roomState(core: AppCore, entry: AccountEntry, rid: String): RoomScreenState = key(entry) {
    val view by entry.view.collectAsStateWithLifecycle()
    val openRow by entry.openRow.collectAsStateWithLifecycle()
    val session by core.session.collectAsStateWithLifecycle()
    val s = session?.takeIf { it.key == OpenRoom(entry.serverId, rid) }
    val phase = s?.phase?.collectAsStateWithLifecycle()?.value
    // A room opened from a target shows without a row of the list (a preview) until the facade closes it.
    val fromTarget = s?.fromTarget == true && phase !is RoomPhase.Closed
    RoomScreenRules.state(rid, view, openRow, held = phase == RoomPhase.Open, fromTarget = fromTarget)
}

/**
 * The room list's way to the account screen: the own avatar with its presence dot, said as the
 * account and the presence; the generic icon while the state has no own user.
 */
@Composable
private fun AccountAction(core: AppCore, entry: AccountEntry, me: Me?) {
    val serverId = entry.serverId
    val chosen = chosenPresence(entry)
    if (me == null) {
        IconAction(AppIcons.Account, str(R.string.account_title)) { core.openAccountScreen(serverId) }
        return
    }
    val label = tr(text("mobile.account.open", "status" to StatusRules.ownPresenceText(me.status, chosen)))
    IconButton(
        onClick = { core.openAccountScreen(serverId) },
        modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = label },
    ) {
        OwnAvatar(serverId, me, 32.dp, core.clock)
    }
}

@Composable
private fun IconAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    IconButton(onClick = onClick) { Icon(icon, contentDescription = label) }
}

/** The search field in place of the top bar; back and the arrow close the search. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SearchBar(core: AppCore, entry: AccountEntry, search: SearchState) {
    val close = { core.closeSearch(entry.serverId) }
    BackHandler(onBack = close)
    // The field's own state, so that typing never waits for a flow; the core gets each change.
    var value by remember(entry) { mutableStateOf(TextFieldValue(search.query, TextRange(search.query.length))) }
    val focus = remember { FocusRequester() }
    // The keyboard comes up when the search opens, not again after a rotation or a room visit.
    LaunchedEffect(entry) {
        if (core.takeSearchFocus(entry.serverId)) focus.requestFocus()
    }
    TopAppBar(
        navigationIcon = { IconAction(AppIcons.Back, str(R.string.login_back), close) },
        title = {
            TextField(
                value = value,
                onValueChange = {
                    value = it
                    core.typeSearch(entry.serverId, it.text)
                },
                placeholder = { Text(str(R.string.sidebar_search)) },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = Color.Transparent,
                    unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                ),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        },
        actions = {
            if (value.text.isNotEmpty()) {
                IconAction(AppIcons.Close, str(R.string.search_clear)) {
                    value = TextFieldValue("")
                    core.typeSearch(entry.serverId, "")
                    // Typing goes on in the field (also when it did not have the focus).
                    focus.requestFocus()
                }
            }
        },
    )
}

@Composable
private fun Body(
    core: AppCore,
    screen: Screen,
    entry: AccountEntry?,
    timed: TimedSnapshot?,
    roomState: RoomScreenState?,
    covered: Boolean,
    accountScroll: ScrollState,
    settingsScroll: ScrollState,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    // Each account's screens are their own composition: nothing typed for one workspace (a
    // password, a code) may stay in a field when another workspace is shown.
    val account = when (screen) {
        is Screen.Restoring -> screen.serverId
        is Screen.WaitingForSecrets -> screen.serverId
        is Screen.Login -> screen.serverId
        is Screen.Home -> screen.serverId
        is Screen.Room -> screen.serverId
        is Screen.Opening -> screen.serverId
        is Screen.Directory -> screen.serverId
        is Screen.SearchAll -> screen.serverId
        is Screen.New -> screen.serverId
        is Screen.Thread -> screen.serverId
        is Screen.ThreadList -> screen.serverId
        is Screen.Search -> screen.serverId
        is Screen.Panel -> screen.serverId
        is Screen.Account -> screen.serverId
        is Screen.AppSettings -> screen.serverId
        is Screen.Profile -> screen.serverId
        is Screen.Notices -> screen.serverId
        is Screen.Viewer -> screen.media.serverId
        is Screen.Video -> screen.media.serverId
        is Screen.Failed -> screen.serverId
        Screen.Starting, is Screen.StartFailed, is Screen.AddServer, Screen.Diagnostics -> null
    }
    key(account) { Screens(core, screen, entry, timed, roomState, covered, accountScroll, settingsScroll, padding, onRemove) }
}

@Composable
private fun Screens(
    core: AppCore,
    screen: Screen,
    entry: AccountEntry?,
    timed: TimedSnapshot?,
    roomState: RoomScreenState?,
    covered: Boolean,
    accountScroll: ScrollState,
    settingsScroll: ScrollState,
    padding: PaddingValues,
    onRemove: (String) -> Unit,
) {
    // Held above the screens of this account: the list keeps its place while a room or the
    // account screen is in front, across rotation and a process restart; a new user signed in
    // here starts at the top.
    val user = entry?.let { e -> key(e) { e.infoFlow.collectAsStateWithLifecycle().value.username } }
    val listState = rememberSaveable(user, saver = LazyListState.Saver) { LazyListState() }
    when (screen) {
        Screen.Starting -> ScreenColumn(padding) { Progress(str(R.string.mobile_app_starting)) }
        is Screen.StartFailed -> ScreenColumn(padding) {
            ErrorLine(tr(screen.error))
            Button(onClick = core.lifecycle::retryStart) { Text(str(R.string.login_retry)) }
        }
        is Screen.AddServer -> AddServerScreen(
            core,
            screen.request,
            screen.cancellable,
            onCancel = core::closeAddServer,
            padding = padding,
        )
        is Screen.Restoring -> RestoringScreen(core, screen.serverId, padding)
        is Screen.WaitingForSecrets -> WaitingForSecretsScreen(core, screen.serverId, padding)
        is Screen.Failed -> FailedScreen(core, screen.serverId, screen.error, padding)
        is Screen.Login -> if (entry != null && timed != null) LoginScreen(core, entry, timed.snapshot, padding)
        is Screen.Home -> if (entry != null && timed != null) RoomListScreen(core, entry, timed, listState, padding)
        is Screen.Room -> if (roomState != null && entry != null) RoomScreen(core, entry, screen, roomState, covered, padding)
        // Keyed: another open is a screen of its own.
        is Screen.Opening -> key(screen.opening.id) { OpeningScreen(core, screen, padding) }
        is Screen.Directory -> if (entry != null) DirectoryScreen(core, entry, padding)
        is Screen.SearchAll -> if (entry != null) SearchAllScreen(core, entry, screen, padding)
        is Screen.New -> NewScreenBody(core, screen, padding)
        // Keyed: another thread is a screen of its own.
        is Screen.Thread -> if (roomState != null && entry != null) {
            key(screen.key) { ThreadScreen(core, entry, screen, roomState, covered, padding) }
        }
        is Screen.ThreadList -> if (roomState != null && entry != null) ThreadListScreen(core, entry, screen, roomState, padding)
        is Screen.Search -> if (entry != null) MessageSearchScreen(core, entry, screen, padding)
        is Screen.Panel -> if (entry != null) PanelScreen(core, entry, screen, padding)
        is Screen.Account -> if (entry != null && timed != null) {
            AccountScreen(core, entry, timed, onRemove = { onRemove(entry.serverId) }, scroll = accountScroll, padding = padding)
        }
        is Screen.AppSettings -> AppSettingsScreen(core, screen.serverId, settingsScroll, padding)
        is Screen.Profile -> if (entry != null) ProfileScreen(core, entry, timed?.snapshot?.me, padding)
        is Screen.Notices -> NoticesScreen(padding)
        is Screen.Viewer -> key(screen.media) { ViewerScreen(core, screen, padding) }
        is Screen.Video -> key(screen.media) { VideoScreen(core, screen, padding) }
        Screen.Diagnostics -> Unit
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WorkspaceMenu(
    core: AppCore,
    title: String,
    accounts: List<AccountEntry>,
    selected: AccountEntry?,
    removable: AccountEntry?,
    onRemove: (AccountEntry) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    val menuLabel = str(R.string.mobile_menu_workspaces)
    Box {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.clickable(onClickLabel = menuLabel, role = Role.Button) { open = true },
        ) {
            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            ExposedDropdownMenuDefaults.TrailingIcon(expanded = open)
        }
        WorkspaceItems(core, open, onClose = { open = false }, accounts, selected, removable, onRemove)
    }
}

@Composable
private fun WorkspaceItems(
    core: AppCore,
    open: Boolean,
    onClose: () -> Unit,
    accounts: List<AccountEntry>,
    selected: AccountEntry?,
    removable: AccountEntry?,
    onRemove: (AccountEntry) -> Unit,
) {
    DropdownMenu(expanded = open, onDismissRequest = onClose) {
        for (account in accounts) {
            DropdownMenuItem(
                modifier = Modifier.semantics { this.selected = account === selected },
                text = {
                    Column {
                        Text(account.label, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            account.info.url,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                leadingIcon = { RadioButton(selected = account === selected, onClick = null) },
                onClick = {
                    onClose()
                    core.select(account.serverId)
                },
            )
        }
        if (accounts.isNotEmpty()) HorizontalDivider()
        // The directory, where the user's roles allow a part of it (the facade's abilities).
        val abilities = selected?.let { e -> key(e) { e.timed.collectAsStateWithLifecycle().value.snapshot.abilities } }
        if (selected != null && abilities != null && DirectoryRules.offered(abilities)) {
            DropdownMenuItem(
                text = { Text(str(R.string.directory_title)) },
                onClick = {
                    onClose()
                    core.openDirectory(selected.serverId)
                },
            )
        }
        DropdownMenuItem(
            text = { Text(str(R.string.rail_add_server)) },
            onClick = {
                onClose()
                core.openAddServer()
            },
        )
        if (removable != null) {
            DropdownMenuItem(
                text = { Text(str(R.string.status_menu_remove_server)) },
                onClick = {
                    onClose()
                    onRemove(removable)
                },
            )
        }
        if (core.debug) {
            DropdownMenuItem(
                text = { Text(str(R.string.diag_title)) },
                onClick = {
                    onClose()
                    core.showDiagnostics(true)
                },
            )
        }
    }
}

/** Shows the core's messages one at a time; each is removed once it has been shown. */
@Composable
private fun Messages(core: AppCore, snackbar: SnackbarHostState) {
    val messages by core.messages.collectAsStateWithLifecycle()
    val first = messages.firstOrNull()
    val resolver = LocalTexts.current
    LaunchedEffect(first?.id) {
        if (first == null) return@LaunchedEffect
        val action = first.action
        val result = snackbar.showSnackbar(
            resolver.resolve(first.text),
            actionLabel = if (action != null) first.label?.let { resolver.resolve(it) } else null,
            withDismissAction = true,
            duration = SnackbarDuration.Long,
        )
        core.consumeMessage(first.id)
        if (result == SnackbarResult.ActionPerformed && action != null) core.act(action)
    }
}

/** The new direct message's screen or the new room's form, once its model is there. */
@Composable
private fun NewScreenBody(core: AppCore, screen: Screen.New, padding: PaddingValues) {
    val model by core.newScreen.collectAsStateWithLifecycle()
    when (val m = model?.takeIf { it.key.serverId == screen.serverId && it.key.kind == screen.kind }) {
        is NewScreen.Direct -> NewDirectScreen(core, screen.serverId, m, padding)
        is NewScreen.Room -> NewRoomScreen(core, screen.serverId, m, padding)
        null -> Unit
    }
}
