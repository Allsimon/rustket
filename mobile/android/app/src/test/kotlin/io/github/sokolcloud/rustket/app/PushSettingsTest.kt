package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.PushState
import io.github.sokolcloud.rustket.ffi.PushStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The settings' "Notifications" lines for each state, when the permission is asked, and which notifications go. */
class PushSettingsTest {
    private fun account(status: PushStatus, gateway: Boolean? = null) = PushAccount("acc", "Work chat", PushState(status, gateway))

    @Test
    fun eachStateHasItsWords() {
        val expected = mapOf(
            PushStatus.REGISTERED to "mobile.push.state_registered",
            PushStatus.WAITING to "mobile.push.state_waiting",
            PushStatus.FAILED to "mobile.push.state_failed",
            PushStatus.SERVER_OFF to "mobile.push.state_server_off",
            PushStatus.OFFICIAL_GATEWAY to "mobile.push.official_gateway",
            PushStatus.NO_TOKEN to "mobile.push.state_no_token",
        )
        for (status in PushStatus.entries) {
            val line = PushSettingsRules.section(true, true, true, listOf(account(status))).accounts.single()
            assertEquals(expected[status], line.state.key)
            assertEquals("Work chat", line.name)
            assertNull(line.gatewayNote)
        }
    }

    @Test
    fun theOfficialGatewayIsSaid() {
        assertEquals("mobile.push.official_gateway", PushSettingsRules.section(true, true, true, listOf(account(PushStatus.REGISTERED, true))).accounts.single().gatewayNote?.key)
        assertNull(PushSettingsRules.section(true, true, true, listOf(account(PushStatus.REGISTERED, false))).accounts.single().gatewayNote)
        // Once: the state's own line says it (the facade always gives both).
        val line = PushSettingsRules.section(true, true, true, listOf(account(PushStatus.OFFICIAL_GATEWAY, true))).accounts.single()
        assertEquals("mobile.push.official_gateway", line.state.key)
        assertNull(line.gatewayNote)
    }

    @Test
    fun aBuildWithoutAProjectSaysSoAndOffersNoSwitch() {
        val s = PushSettingsRules.section(false, true, false, listOf(account(PushStatus.NO_TOKEN)))
        assertFalse(s.switchEnabled)
        assertEquals("mobile.push.not_in_build", s.notInBuild?.key)
        assertNull(s.blocked)
        assertTrue(s.accounts.isEmpty())
    }

    @Test
    fun blockedNotificationsAreSaidOnlyWhileTheSwitchIsOn() {
        val on = PushSettingsRules.section(true, true, false, emptyList())
        assertTrue(on.switchEnabled)
        assertTrue(on.on)
        assertNull(on.notInBuild)
        assertEquals("mobile.push.blocked", on.blocked?.key)
        assertNull(PushSettingsRules.section(true, false, false, emptyList()).blocked)
        assertNull(PushSettingsRules.section(true, true, true, emptyList()).blocked)
    }

    @Test
    fun thePermissionIsAskedOnTheSwitchAndOnceAfterASignIn() {
        assertTrue(PermissionRules.askOnSwitchOn(on = true, mayAsk = true))
        assertFalse(PermissionRules.askOnSwitchOn(on = false, mayAsk = true))
        assertFalse(PermissionRules.askOnSwitchOn(on = true, mayAsk = false))
        assertTrue(PermissionRules.askAfterSignIn(on = true, mayAsk = true, asked = false))
        assertFalse(PermissionRules.askAfterSignIn(on = true, mayAsk = true, asked = true))
        assertFalse(PermissionRules.askAfterSignIn(on = false, mayAsk = true, asked = false))
        assertFalse(PermissionRules.askAfterSignIn(on = true, mayAsk = false, asked = false))
    }

    @Test
    fun cancelsTakeTheRoomTheAccountOrAll() {
        val shelf = FakeShelf()
        shelf.tags += listOf("a|r1", "a|r2", "a|", "ab|r1", "plain")
        val c = PushCancels(shelf)
        c.room("a", "r1")
        assertEquals(listOf("a|r1"), shelf.cancelled.toList())
        c.account("a")
        assertEquals(setOf("ab|r1", "plain"), shelf.tags.toSet())
        c.all()
        assertTrue(shelf.tags.isEmpty())
    }

    @Test
    fun noLineSaysItsAccountsName() {
        val line = PushSettingsRules.section(true, true, true, listOf(account(PushStatus.REGISTERED, true))).accounts.single()
        assertFalse(line.toString().contains("Work chat"))
    }
}
