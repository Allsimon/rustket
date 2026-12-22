package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AppCore

/**
 * The window while the terms are pending ([io.github.sokolcloud.rustket.app.Screen.Terms]): the
 * terms alone, clear of the system bars and the cut-out, with the app's messages ([messages]
 * shows them in the snackbar) and nothing of an account.
 */
@Composable
fun TermsWindow(core: AppCore, messages: @Composable (SnackbarHostState) -> Unit) {
    val snackbar = remember { SnackbarHostState() }
    messages(snackbar)
    Scaffold(
        contentWindowInsets = WindowInsets.safeDrawing,
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding -> TermsScreen(core, padding) }
}

/**
 * The terms of use, shown before anything else until they are accepted (mobile/android/README.md,
 * "Terms of use"): the introduction, four points, the full terms and the privacy policy in the
 * browser, and "I agree" at the end of the scrolling column. No "Quit": Back leaves the app.
 */
@Composable
private fun TermsScreen(core: AppCore, padding: PaddingValues) {
    val state by core.terms.collectAsStateWithLifecycle()
    val opener = rememberLinkOpener(core)
    val links = core.legalLinks
    ScreenColumn(padding) {
        Text(
            str(R.string.legal_terms_title),
            style = MaterialTheme.typography.headlineSmall,
            modifier = Modifier.semantics { heading() },
        )
        Text(str(R.string.legal_terms_intro), style = MaterialTheme.typography.bodyLarge)
        Point(AppIcons.Edit, str(R.string.legal_terms_point_content))
        Point(AppIcons.Flag, str(R.string.mobile_terms_point_moderation))
        Point(AppIcons.Hide, str(R.string.mobile_terms_point_tools))
        Point(AppIcons.Locked, str(R.string.mobile_terms_point_privacy))
        // One group: the two links stand directly under each other (each keeps its touch target).
        Column {
            TextButton(onClick = { opener.open(links.terms) }) { Text(str(R.string.legal_terms_full)) }
            TextButton(onClick = { opener.open(links.privacy) }) { Text(str(R.string.legal_privacy)) }
        }
        if (state.failed) ErrorLine(str(R.string.mobile_terms_save_failed))
        Button(
            onClick = core::acceptTerms,
            enabled = !state.saving,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        ) {
            if (state.saving) {
                // Decorative: the button's text says what it does.
                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                Spacer(Modifier.width(12.dp))
            }
            Text(str(R.string.legal_terms_accept))
        }
    }
}

/** One point of the terms: a decorative icon (no description) and its text. */
@Composable
private fun Point(icon: ImageVector, text: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
        Icon(
            icon,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.padding(top = 2.dp).size(20.dp),
        )
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
    }
}
