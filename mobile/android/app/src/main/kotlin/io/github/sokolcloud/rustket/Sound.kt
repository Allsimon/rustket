package io.github.sokolcloud.rustket

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import io.github.sokolcloud.rustket.app.AudioFocus
import io.github.sokolcloud.rustket.app.SoundEngine
import io.github.sokolcloud.rustket.app.SoundListener
import java.io.IOException

/** A [SoundEngine] on the platform's [MediaPlayer], reading a local file. */
class PlatformSound : SoundEngine {
    private val player = MediaPlayer()
    @Volatile private var released = false

    override fun prepare(path: String, listener: SoundListener) {
        player.setAudioAttributes(ATTRIBUTES)
        player.setOnPreparedListener { mp -> if (!released) listener.prepared(mp.duration.toLong().takeIf { it > 0 }) }
        player.setOnCompletionListener { if (!released) listener.completed() }
        player.setOnErrorListener { _, _, _ ->
            if (!released) listener.failed()
            true
        }
        try {
            player.setDataSource(path)
            player.prepareAsync()
        } catch (_: IOException) {
            listener.failed()
        } catch (_: IllegalStateException) {
            listener.failed()
        } catch (_: IllegalArgumentException) {
            listener.failed()
        } catch (_: SecurityException) {
            listener.failed()
        }
    }

    override fun start() = guarded { player.start() }

    override fun pause() = guarded { player.pause() }

    override fun seekTo(ms: Long) = guarded { player.seekTo(ms, MediaPlayer.SEEK_PREVIOUS_SYNC) }

    override fun position(): Long = if (released) 0 else try {
        player.currentPosition.toLong()
    } catch (_: IllegalStateException) {
        0
    }

    override fun release() {
        released = true
        player.release()
    }

    /** A call the player's state does not allow (it is still preparing, or ended) does nothing. */
    private fun guarded(block: () -> Unit) {
        if (released) return
        try {
            block()
        } catch (_: IllegalStateException) {
        }
    }

    companion object {
        val ATTRIBUTES: AudioAttributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build()
    }
}

/** The app's audio focus, asked for while a sound plays (API 26+ requests); one request at a time. */
class PlatformAudioFocus(context: Context) : AudioFocus {
    private val manager = context.getSystemService(AudioManager::class.java)
    private var request: AudioFocusRequest? = null

    override fun request(onLoss: () -> Unit): Boolean {
        val manager = manager ?: return true
        // A request not given back would take the focus again later, and lose it to this one.
        abandon()
        val r = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(PlatformSound.ATTRIBUTES)
            .setOnAudioFocusChangeListener { change ->
                if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) onLoss()
            }
            .build()
        request = r
        return manager.requestAudioFocus(r) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
    }

    override fun abandon() {
        val r = request ?: return
        request = null
        manager?.abandonAudioFocusRequest(r)
    }
}
