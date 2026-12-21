package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.ReportModel
import io.github.sokolcloud.rustket.app.ReportRules
import io.github.sokolcloud.rustket.app.ReportSaid
import io.github.sokolcloud.rustket.app.ReportState
import io.github.sokolcloud.rustket.app.text

/**
 * The report sheet of [entry] ([ReportModel]), over the screen it was opened from: the desktop's
 * title and explanation, the description's field (limited to the facade's bound, with the
 * characters left when few are), "Report" and Cancel. While its report is being sent it says so,
 * takes no tap and does not close (a change of the navigation still closes it; the report goes
 * on). How a send ended is said in the sheet and announced. The text lives in the model only: no
 * saved state.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReportSheetHost(entry: AccountEntry) {
    val model = entry.report
    val state by model.state.collectAsStateWithLifecycle()
    val target = state.target ?: return
    // A report being sent keeps the sheet: a drag or Back does not close it.
    val sheet = rememberSheetState(skipPartiallyExpanded = true, confirmValueChange = { it != SheetValue.Hidden || !model.state.value.busy })
    ModalBottomSheet(onDismissRequest = model::dismiss, sheetState = sheet) {
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(tr(ReportRules.title(target)), style = MaterialTheme.typography.titleMedium, modifier = Modifier.semantics { heading() })
            Text(tr(ReportRules.body(target)), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            // Keyed by the sheet's opening: another report starts with an empty field.
            androidx.compose.runtime.key(state.seq) { ReportField(model, state) }
            if (state.busy) {
                Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(tr(text("mobile.report.sending"))) }
            }
            state.said?.let { ReportSaidLine(it) }
            Row(horizontalArrangement = Arrangement.End, modifier = Modifier.fillMaxWidth()) {
                TextButton(onClick = model::dismiss, enabled = !state.busy, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text(str(R.string.room_timeline_cancel))
                }
                Spacer(Modifier.width(8.dp))
                Button(onClick = model::send, enabled = model.canSend(state), modifier = Modifier.heightIn(min = 48.dp)) {
                    Text(str(R.string.room_timeline_report_send))
                }
            }
        }
    }
}

/** The description: several lines, never more than the facade's bound; what is left said when little is. */
@Composable
private fun ReportField(model: ReportModel, state: ReportState) {
    val max = model.maxChars()
    // The field's own value (its cursor), seeded from the model, which keeps the text across a rotation.
    var field by remember { mutableStateOf(TextFieldValue(state.text, TextRange(state.text.length))) }
    // The model's own changes: the field takes the model's text as it is now.
    LaunchedEffect(state.text) {
        val now = model.state.value.text
        if (field.text != now) field = TextFieldValue(now, TextRange(now.length))
    }
    val left = ReportRules.left(field.text, max)
    val label = str(R.string.room_timeline_report_placeholder)
    OutlinedTextField(
        value = field,
        onValueChange = {
            val (fitted, cursor) = ReportRules.fitted(field.text, it.text, max)
            // A cut paste leaves the cursor after what was kept of it, not at the end of the text.
            field = if (cursor == null) it else TextFieldValue(fitted, TextRange(cursor))
            // A keystroke the model refused (the report is being sent) does not stay on screen.
            if (!model.type(fitted)) {
                val now = model.state.value.text
                field = TextFieldValue(now, TextRange(now.length))
            }
        },
        enabled = !state.busy,
        label = { Text(label) },
        minLines = 4,
        maxLines = 8,
        supportingText = left?.let { n -> { Text(tr(text("mobile.report.left", "n" to n))) } },
        // The typing place stays above the keyboard.
        modifier = Modifier.fillMaxWidth().cursorInView(field),
    )
}

/** How the last send ended: in the error colour, its words saying it; announced when it appears. */
@Composable
private fun ReportSaidLine(said: ReportSaid) {
    // The said line can sit below the keyboard (the field above it is up to eight lines).
    val requester = remember { BringIntoViewRequester() }
    LaunchedEffect(said) { requester.bringIntoView() }
    Text(
        tr(said.text),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.error,
        modifier = Modifier.bringIntoViewRequester(requester).semantics { liveRegion = LiveRegionMode.Polite },
    )
}
