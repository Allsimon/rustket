package io.github.sokolcloud.rustket.ui

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.Modifier
import androidx.compose.ui.node.ModifierNodeElement
import androidx.compose.ui.node.ObserverModifierNode
import androidx.compose.ui.node.SemanticsModifierNode
import androidx.compose.ui.node.invalidateSemantics
import androidx.compose.ui.node.observeReads
import androidx.compose.ui.platform.InspectorInfo
import androidx.compose.ui.semantics.SemanticsPropertyReceiver
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.text.AnnotatedString
import io.github.sokolcloud.rustket.app.SecretRules

/**
 * What accessibility reads of a secret field ([state], drawn by an `OutlinedSecureTextField`):
 * while [hidden], as many bullets as it has characters, as a platform password `EditText` gives;
 * shown (its toggle), the text.
 *
 * Compose 1.13 gives an accessibility node the field's `EditableText` (else its `Text`), and a
 * secure field puts its whole value there: its dots are drawn by a codepoint transformation,
 * which that property does not go through. Autofill reads other properties of the same node
 * (the value from `FillableData`, its changes from `InputText`), which this leaves alone, so what
 * a password manager offers to save or fills is unchanged; so are the keyboard, the cursor and
 * the copy and cut rules. Passed in the field's `modifier`, ahead of the field's own semantics,
 * so that its `EditableText` is the one the node keeps.
 */
fun Modifier.secretText(state: TextFieldState, hidden: Boolean): Modifier = this then SecretTextElement(state, hidden)

private data class SecretTextElement(val state: TextFieldState, val hidden: Boolean) : ModifierNodeElement<SecretTextNode>() {
    override fun create(): SecretTextNode = SecretTextNode(state, hidden)

    override fun update(node: SecretTextNode) {
        node.state = state
        node.hidden = hidden
        node.invalidateSemantics()
    }

    override fun InspectorInfo.inspectableProperties() {
        name = "secretText"
        properties["hidden"] = hidden
    }
}

private class SecretTextNode(var state: TextFieldState, var hidden: Boolean) :
    Modifier.Node(),
    SemanticsModifierNode,
    ObserverModifierNode {
    override fun SemanticsPropertyReceiver.applySemantics() {
        if (!hidden) return
        // Read observed: a keystroke makes the node's text again.
        var length = 0
        observeReads { length = state.text.length }
        editableText = AnnotatedString(SecretRules.masked(length))
    }

    override fun onObservedReadsChanged() = invalidateSemantics()
}
