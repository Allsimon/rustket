package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.SignedOutReason
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

/** The terms screen's place in [ScreenRules.decide]: after the start's screens, before everything else. */
class TermsNavTest {
    private val started = StartState.Started
    private val two = listOf("a", "b")
    private val room = OpenRoom("a", "R1")

    private fun pending(phase: AccountPhase?, nav: NavState = NavState(selected = "a"), accounts: List<String> = two, debug: Boolean = false) =
        ScreenRules.decide(started, nav, accounts, phase, debug, terms = true)

    @Test
    fun pendingWithNoAccountShowsTheTermsNotAddServer() {
        assertEquals(Screen.Terms, pending(null, NavState(), emptyList()))
        // A link's address waiting to be added does not get past them either.
        val request = AddServerRequest(7, "https://chat.example.com", fromLink = true)
        assertEquals(Screen.Terms, pending(null, NavState(addServer = request), emptyList()))
    }

    @Test
    fun pendingWithASignedOutAccountShowsTheTermsNotTheLogin() {
        assertEquals(Screen.Terms, pending(AccountPhase.SignedOut(null)))
        assertEquals(Screen.Terms, pending(AccountPhase.SignedOut(SignedOutReason.SESSION_EXPIRED)))
        assertEquals(Screen.Terms, pending(AccountPhase.Restoring))
        assertEquals(Screen.Terms, pending(AccountPhase.WaitingForSecrets))
        assertEquals(Screen.Terms, pending(AccountPhase.Failed(ErrorInfo(ErrorKind.Internal, "x"))))
    }

    @Test
    fun pendingWithASignedInAccountShowsTheTermsNotTheList() {
        assertEquals(Screen.Terms, pending(AccountPhase.SignedIn))
        assertEquals(Screen.Terms, pending(AccountPhase.Suspended))
        assertEquals(Screen.Terms, pending(AccountPhase.SignedIn, NavState(selected = "a", accountScreen = "a", appSettings = "a")))
    }

    @Test
    fun pendingWithARoomInTheNavigationShowsTheTerms() {
        val nav = NavState(selected = "a", room = room, thread = OpenThread("a", "R1", "T1"))
        assertEquals(Screen.Terms, pending(AccountPhase.SignedIn, nav))
        assertEquals(Screen.Terms, pending(AccountPhase.SignedIn, NavState(selected = "a", searchAll = "a", directory = "a")))
        // The debug build's diagnostics wait too.
        assertEquals(Screen.Terms, pending(AccountPhase.SignedIn, NavState(selected = "a", diagnostics = true), debug = true))
    }

    @Test
    fun theStartsScreensComeFirst() {
        val nav = NavState(selected = "a", room = room)
        assertEquals(Screen.Starting, ScreenRules.decide(StartState.Starting, nav, two, AccountPhase.SignedIn, false, terms = true))
        val failed = StartState.Failed(text("app.error"))
        assertEquals(Screen.StartFailed(failed.error), ScreenRules.decide(failed, nav, two, AccountPhase.SignedIn, false, terms = true))
    }

    @Test
    fun acceptedTheScreensAreAsBefore() {
        val nav = NavState(selected = "a", room = room)
        assertEquals(Screen.Room("a", "R1"), ScreenRules.decide(started, nav, two, AccountPhase.SignedIn, false, terms = false))
        assertEquals(Screen.Room("a", "R1"), ScreenRules.decide(started, nav, two, AccountPhase.SignedIn, false))
        assertEquals(Screen.AddServer(ScreenRules.FIRST_SERVER, cancellable = false), ScreenRules.decide(started, NavState(), emptyList(), null, false, terms = false))
    }

    @Test
    fun backFromTheTermsLeavesTheApp() {
        assertNull(ScreenRules.back(NavState(selected = "a", room = room), Screen.Terms))
        // A screen of the whole window: never beside the room list.
        assertFalse(LayoutRules.besideList(Screen.Terms))
        assertFalse(LayoutRules.listVisible(Screen.Terms, twoPanes = true))
        assertFalse(LayoutRules.twoPanes(1280, 800, Screen.Terms))
    }
}
