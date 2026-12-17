package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Card
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.BuildLine
import io.github.sokolcloud.rustket.app.ClockRules
import io.github.sokolcloud.rustket.app.LanguageRules
import io.github.sokolcloud.rustket.app.ThemeRules
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.ClockMode
import io.github.sokolcloud.rustket.ffi.ThemeMode

/** The rows' side padding inside a group's card. */
private val INSET = 16.dp

/**
 * The app's settings (shared by every account and kept in the core's config), over the account
 * screen of [serverId]: Appearance (mode, language, time format), the room list's choices (the
 * view sheet's), the rule for marking rooms read, and About (the privacy policy, the third-party
 * notices, the diagnostics in debug builds, the build line). Each change applies at once; a
 * language makes the activity again in it.
 */
@Composable
fun AppSettingsScreen(core: AppCore, serverId: String, scroll: ScrollState, padding: PaddingValues) {
    val settings by core.appSettings.collectAsStateWithLifecycle()
    val prefs by core.prefs.collectAsStateWithLifecycle()
    val readRule by core.markReadOnOpen.collectAsStateWithLifecycle()
    ScreenColumn(padding, scroll) {
        Group(str(R.string.settings_appearance)) {
            ChoiceHeading(str(R.string.settings_mode), INSET)
            Column(Modifier.selectableGroup()) {
                for (mode in ThemeMode.entries) {
                    RadioLine(tr(ThemeRules.modeText(mode)), settings.theme == mode, INSET) { core.setThemeMode(mode) }
                }
            }
            HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
            ChoiceHeading(str(R.string.settings_language), INSET)
            Column(Modifier.selectableGroup()) {
                for (language in AppLanguage.entries) {
                    RadioLine(tr(LanguageRules.nameText(language)), settings.language == language, INSET) { core.setLanguage(language) }
                }
            }
            HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
            ChoiceHeading(str(R.string.account_pref_clock), INSET)
            Column(Modifier.selectableGroup()) {
                for (mode in ClockMode.entries) {
                    RadioLine(tr(ClockRules.modeText(mode)), settings.clock == mode, INSET) { core.setClock(mode) }
                }
            }
        }
        // The room list's and the read rule's values come from the core once it has started.
        prefs?.let { p ->
            Group(str(R.string.mobile_app_settings_room_list)) { RoomListChoices(p, core::setPrefs, INSET) }
        }
        readRule?.let { onOpen ->
            Group(str(R.string.mobile_app_settings_reading)) { ReadRule(onOpen, core::setMarkReadOnOpen) }
        }
        Group(str(R.string.settings_about)) {
            PrivacyPolicy(core)
            TextButton(onClick = { core.openNotices(serverId) }, modifier = Modifier.padding(horizontal = 4.dp)) {
                Text(str(R.string.legal_third_party))
            }
            if (core.debug) {
                TextButton(onClick = { core.showDiagnostics(true) }, modifier = Modifier.padding(horizontal = 4.dp)) {
                    Text(str(R.string.diag_title))
                }
            }
            // Which build this is, for a tester to copy into a report.
            SelectionContainer {
                Text(
                    BuildLine.text(core.versionName, core.revision),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = INSET, vertical = 8.dp),
                )
            }
        }
    }
}

/** A group of the screen: its name (a heading) over a card. */
@Composable
private fun Group(title: String, content: @Composable ColumnScope.() -> Unit) {
    Text(
        title,
        style = MaterialTheme.typography.titleMedium,
        modifier = Modifier.padding(top = 8.dp).semantics { heading() },
    )
    Card(modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(vertical = 8.dp), content = content)
    }
}

/** The app's privacy policy (Google Play asks for it inside the app), opened as the room's links are. */
@Composable
private fun PrivacyPolicy(core: AppCore) {
    val opener = rememberLinkOpener(core)
    TextButton(onClick = { opener.open(PRIVACY_POLICY_URL) }, modifier = Modifier.padding(horizontal = 4.dp)) {
        Text(str(R.string.legal_privacy))
    }
}

/** Where the app's privacy policy is published. */
const val PRIVACY_POLICY_URL = "https://sokolcloud.github.io/rustket/privacy/"

/**
 * The rule for marking rooms read (`mark_read_on_open`, shared with every account and the
 * desktop, which the caption says): when a room is on screen ([onOpen] true), or once its
 * first unread message was.
 */
@Composable
private fun ReadRule(onOpen: Boolean, onChange: (Boolean) -> Unit) {
    ChoiceHeading(str(R.string.mobile_settings_read_rule), INSET)
    Text(
        str(R.string.mobile_settings_read_rule_scope),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = INSET, end = INSET, bottom = 8.dp),
    )
    Column(Modifier.selectableGroup()) {
        RadioLine(str(R.string.mobile_settings_read_rule_on_seen), !onOpen, INSET) { onChange(false) }
        RadioLine(str(R.string.mobile_settings_read_rule_on_open), onOpen, INSET) { onChange(true) }
    }
}
