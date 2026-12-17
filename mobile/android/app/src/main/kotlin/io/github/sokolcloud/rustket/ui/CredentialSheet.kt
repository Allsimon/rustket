package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.AccountEntry
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.CodeStep
import io.github.sokolcloud.rustket.app.CredentialField
import io.github.sokolcloud.rustket.app.CredentialKind
import io.github.sokolcloud.rustket.app.CredentialModel
import io.github.sokolcloud.rustket.app.CredentialRules
import io.github.sokolcloud.rustket.app.CredentialState
import io.github.sokolcloud.rustket.app.RuleLine
import io.github.sokolcloud.rustket.ffi.CredentialFactor
import io.github.sokolcloud.rustket.ffi.FieldState
import io.github.sokolcloud.rustket.ffi.OwnProfile

/**
 * The sheet that changes the own password or e-mail address ([CredentialModel]), over the profile
 * screen. A password: "New password" and "Confirm new password" (hidden, each with a show
 * toggle), the server's rules under them, each marked met or not by the facade's check (absent
 * while the policy is not known: the server checks then), and the line that other devices are
 * signed out. An address: "New e-mail" with the line that it must be verified. Then the second
 * factor the change needs: the current password, an authenticator code, or an e-mailed code that
 * only the person's tap asks for ("Send code", "Send a new code"). One change per tap.
 *
 * A secure window (no screenshot, no Recents thumbnail), as the invite link's sheet. What is
 * typed is held by the model only (in memory: kept over a rotation, gone after a process death);
 * the fields' own states are remembered, never saved. The password, confirmation, current
 * password and code fields are secure fields, which offer no copy or cut.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun CredentialSheet(core: AppCore, entry: AccountEntry) {
    val model = entry.credentials
    val s by model.state.collectAsStateWithLifecycle()
    // The profile screen's one write slot: a save or an avatar write under way holds the change back.
    val screen by entry.profile.state.collectAsStateWithLifecycle()
    val kind = s.kind ?: return
    ModalBottomSheet(
        onDismissRequest = { core.closeCredentials(entry.serverId) },
        sheetState = rememberSheetState(skipPartiallyExpanded = true),
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                str(if (kind == CredentialKind.PASSWORD) R.string.mobile_profile_change_password else R.string.mobile_profile_change_email),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.semantics { heading() },
            )
            val profile = s.profile
            when {
                profile != null -> SheetBody(model, s, kind, profile, CredentialRules.canSubmit(s, entry.profile.takesATap(screen)))
                s.readFailure != null -> ErrorLine(tr(s.readFailure!!))
                else -> LinearProgressIndicator(Modifier.fillMaxWidth().padding(vertical = 16.dp))
            }
        }
    }
}

@Composable
private fun SheetBody(model: CredentialModel, s: CredentialState, kind: CredentialKind, profile: OwnProfile, canSubmit: Boolean) {
    if (CredentialRules.rights(profile, kind) != FieldState.EDITABLE) {
        Quiet(tr(CredentialRules.lockedText(kind)))
        return
    }
    if (!profile.canSend) Quiet(str(R.string.mobile_invite_not_connected))
    val enabled = !s.sending
    val factor = s.factor
    val submit = { if (canSubmit) model.submit() }
    when (kind) {
        CredentialKind.PASSWORD -> {
            Input(model, s, CredentialField.NEW_PASSWORD, str(R.string.account_new_password), enabled, secret = true, startShown = false, ContentType.NewPassword, KeyboardType.Password, ImeAction.Next, submit)
            Input(model, s, CredentialField.CONFIRM, str(R.string.account_confirm_password), enabled, secret = true, startShown = false, ContentType.NewPassword, KeyboardType.Password, ImeAction.Next, submit)
            Rules(CredentialRules.rules(s.policy, s.check))
        }
        CredentialKind.EMAIL -> {
            Input(model, s, CredentialField.ADDRESS, str(R.string.mobile_profile_new_email), enabled, secret = false, startShown = true, ContentType.EmailAddress, KeyboardType.Email, ImeAction.Next, submit)
            Quiet(str(R.string.account_email_change_hint))
        }
    }
    if (factor != null && factor != CredentialFactor.NONE) {
        CredentialRules.proofHelp(factor, s.code, profile.username)?.let { Quiet(tr(it)) }
        if (CredentialRules.asksForCode(factor)) {
            if (s.code == CodeStep.SENDING) {
                Busy(str(R.string.mobile_profile_code_sending))
            } else {
                OutlinedButton(onClick = model::requestCode, enabled = enabled && !s.loading, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text(tr(CredentialRules.codeButton(s.code)))
                }
            }
            s.codeSaid?.let { ErrorLine(tr(it)) }
        }
        if (CredentialRules.showsProof(factor, s.code)) {
            val password = factor == CredentialFactor.PASSWORD
            Input(
                model,
                s,
                CredentialField.PROOF,
                tr(CredentialRules.proofLabel(factor)),
                enabled,
                secret = true,
                // A code is shown as typed (it can be hidden); the current password is hidden.
                startShown = !password,
                if (password) ContentType.Password else null,
                when (factor) {
                    CredentialFactor.PASSWORD -> KeyboardType.Password
                    CredentialFactor.EMAIL -> KeyboardType.Number
                    else -> KeyboardType.Ascii
                },
                ImeAction.Done,
                submit,
            )
        }
    }
    if (s.again) ErrorLine(str(R.string.mobile_refusal_second_factor_required))
    if (kind == CredentialKind.PASSWORD) Text(str(R.string.mobile_profile_password_signs_out), style = MaterialTheme.typography.bodyMedium)
    s.said?.let { ErrorLine(tr(it)) }
    s.maybe?.let { ErrorLine(tr(it)) }
    if (s.sending) {
        Busy(str(if (kind == CredentialKind.PASSWORD) R.string.mobile_profile_changing_password else R.string.mobile_profile_changing_email))
    }
    Button(onClick = submit, enabled = canSubmit, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
        Text(str(if (kind == CredentialKind.PASSWORD) R.string.mobile_profile_change_password else R.string.mobile_profile_change_email))
    }
}

/**
 * One field of the sheet. Its text state is remembered (never saved) and seeded from the model,
 * which holds the text: the model's value wins (a proof emptied after a wrong code, a keystroke
 * it did not take). [secret]: a secure field (no copy, no cut) with a show toggle.
 */
@Composable
private fun Input(
    model: CredentialModel,
    s: CredentialState,
    field: CredentialField,
    label: String,
    enabled: Boolean,
    secret: Boolean,
    startShown: Boolean,
    autofill: ContentType?,
    keyboard: KeyboardType,
    ime: ImeAction,
    onDone: () -> Unit,
) {
    val value = s.form.of(field)
    val state = remember(field) { TextFieldState(value) }
    var shown by remember(field) { mutableStateOf(startShown) }
    LaunchedEffect(value) { if (state.text.toString() != value) state.setTextAndPlaceCursorAtEnd(value) }
    LaunchedEffect(state) {
        snapshotFlow { state.text.toString() }.collect { t ->
            val held = model.state.value.form.of(field)
            if (t != held && !model.type(field, t)) state.setTextAndPlaceCursorAtEnd(held)
        }
    }
    val error = CredentialRules.error(s, field)?.let { tr(it) }
    val supporting: (@Composable () -> Unit)? = error?.let { { Text(it, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite }) } }
    // The label is the field's own; the error is read with it; the autofill hint where there is one.
    val modifier = Modifier.fillMaxWidth().semantics {
        autofill?.let { contentType = it }
        if (error != null) error(error)
    }
    val options = KeyboardOptions(
        capitalization = KeyboardCapitalization.None,
        autoCorrectEnabled = false,
        keyboardType = keyboard,
        imeAction = ime,
    )
    if (secret) {
        OutlinedSecureTextField(
            state = state,
            modifier = modifier,
            enabled = enabled,
            label = { Text(label) },
            trailingIcon = { ShowToggle(shown) { shown = it } },
            supportingText = supporting,
            isError = error != null,
            textObfuscationMode = if (shown) TextObfuscationMode.Visible else TextObfuscationMode.RevealLastTyped,
            keyboardOptions = options,
            onKeyboardAction = { if (ime == ImeAction.Done) onDone() else it() },
        )
    } else {
        OutlinedTextField(
            state = state,
            modifier = modifier,
            enabled = enabled,
            label = { Text(label) },
            supportingText = supporting,
            isError = error != null,
            lineLimits = TextFieldLineLimits.SingleLine,
            keyboardOptions = options,
            onKeyboardAction = { it() },
        )
    }
}

/** Shows or hides a secret field's text: says what it does, and whether it is on. */
@Composable
private fun ShowToggle(shown: Boolean, onChange: (Boolean) -> Unit) {
    IconToggleButton(checked = shown, onCheckedChange = onChange) {
        Icon(if (shown) AppIcons.Hide else AppIcons.Visibility, contentDescription = str(R.string.mobile_profile_show_password))
    }
}

/** The server's rules, each marked met or not; absent while the policy is not known (the server checks then). */
@Composable
private fun Rules(rules: List<RuleLine>?) {
    if (rules == null) {
        Quiet(str(R.string.mobile_profile_policy_unknown))
        return
    }
    if (rules.isEmpty()) return
    Text(str(R.string.account_pw_policy_title), style = MaterialTheme.typography.bodyMedium)
    val met = str(R.string.mobile_profile_rule_met)
    val notMet = str(R.string.mobile_profile_rule_not_met)
    for (line in rules) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.fillMaxWidth().semantics(mergeDescendants = true) { stateDescription = if (line.met) met else notMet },
        ) {
            Icon(
                if (line.met) AppIcons.Check else AppIcons.Close,
                contentDescription = null,
                tint = if (line.met) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
                modifier = Modifier.size(18.dp),
            )
            Spacer(Modifier.width(8.dp))
            Text(tr(line.text), style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun Quiet(label: String) {
    Text(label, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** The change or the code request under way, announced when it starts. */
@Composable
private fun Busy(label: String) {
    Box(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) { Progress(label) }
}
