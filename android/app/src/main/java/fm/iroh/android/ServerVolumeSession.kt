package fm.iroh.android

import android.content.Context
import android.media.AudioManager
import android.media.VolumeProvider
import android.media.session.MediaSession
import android.media.session.PlaybackState
import kotlin.math.roundToInt

/** A volume route for the server speakers, independent of the phone's music stream. */
internal class ServerVolumeSession(
    context: Context,
    val handle: Long,
    val route: Long,
    level: Double,
    onLevel: (Double) -> Unit,
) {
    private val provider = object : VolumeProvider(
        VolumeProvider.VOLUME_CONTROL_ABSOLUTE, STEPS, step(level),
    ) {
        override fun onAdjustVolume(direction: Int) {
            when (direction) {
                AudioManager.ADJUST_RAISE -> onSetVolumeTo(currentVolume + 1)
                AudioManager.ADJUST_LOWER -> onSetVolumeTo(currentVolume - 1)
            }
        }

        override fun onSetVolumeTo(volume: Int) {
            val next = volume.coerceIn(0, STEPS)
            setCurrentVolume(next)
            onLevel(next.toDouble() / STEPS)
        }
    }

    private val session = MediaSession(context, "iroh.fm.server").apply {
        setCallback(object : MediaSession.Callback() {})
        setPlaybackToRemote(provider)
        // The bridge only creates this route while the server is actually playing.
        setPlaybackState(
            PlaybackState.Builder()
                .setState(PlaybackState.STATE_PLAYING, PlaybackState.PLAYBACK_POSITION_UNKNOWN, 1f)
                .build(),
        )
    }

    fun setVisible(visible: Boolean) {
        session.isActive = visible
    }

    fun update(level: Double) {
        val next = step(level)
        if (next != provider.currentVolume) provider.setCurrentVolume(next)
    }

    fun release() = session.release()

    private companion object {
        const val STEPS = 20
        fun step(level: Double) = (level.coerceIn(0.0, 1.0) * STEPS).roundToInt()
    }
}
