package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.ListRules
import io.github.sokolcloud.rustket.app.SavedText
import io.github.sokolcloud.rustket.app.TimedSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.SyncStatus

/**
 * The strip while the session is not online (or a sync waits to retry): what the account screen
 * says, with the countdown and "Retry now", and whether saved data is on screen (docs/mobile.md,
 * "Offline cache"). [savedRows]: the screen's timeline shows saved rows. [onlySaved]: drawn only
 * while it has a saved line (the room screen, which has no connection strip otherwise).
 */
@Composable
fun ConnectionStrip(core: AppCore, entry: AccountEntry, timed: TimedSnapshot, savedRows: Boolean = false, onlySaved: Boolean = false) {
    val snapshot = timed.snapshot
    val formats = rememberRoomFormats()
    val label = snapshot.savedData?.atMs?.let { SavedText.label(it, formats.today, formats.zone, formats.time, formats.stamp) }
    val saved = SavedText.line(snapshot, savedRows, label)
    val delayMs = ListRules.stripDelayMs(snapshot, saved)
    // Since when the strip has had something to say, without a break.
    val offline = ListRules.strip(snapshot, 0, saved, onlySaved).isNotEmpty()
    val since = remember(offline) { core.clock() }
    val counting = offline && (snapshot.connection is Connection.Reconnecting || snapshot.sync is SyncStatus.Retrying)
    val waiting = offline && delayMs > 0
    val now = rememberNow(core.clock, enabled = counting || waiting, periodMs = if (waiting && !counting) 250 else 1_000)
    val lines = ListRules.strip(snapshot, (now - timed.receivedAtMs).coerceAtLeast(0), saved, onlySaved)
    // The delay is measured on the clock read now: `now` is refreshed only while it ticks, and a
    // state without a delay must not wait for a tick that never comes.
    if (lines.isEmpty() || delayMs > 0 && core.clock() - since < delayMs) return
    Surface(color = MaterialTheme.colorScheme.secondaryContainer, modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
            for (line in lines) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(tr(line.text), style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        line.detail?.let { Text(tr(it), style = MaterialTheme.typography.bodySmall) }
                    }
                    if (line.retry) {
                        TextButton(onClick = { core.reconnect(entry.serverId) }) { Text(str(R.string.connection_retry)) }
                    }
                }
            }
        }
    }
}
