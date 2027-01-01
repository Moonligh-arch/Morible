package com.shina.morible.player

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.annotation.OptIn
import androidx.core.content.ContextCompat
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import com.shina.morible.MoribleApp
import com.shina.morible.core.model.StoredTrack
import com.shina.morible.core.model.TrackItem
import com.shina.morible.core.network.codecTagFromMime
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

data class PlaybackUiState(
    val currentTrack: TrackItem? = null,
    val queue: List<TrackItem> = emptyList(),
    val currentIndex: Int? = null,
    val sourceLabel: String = "QUEUE",
    val isPlaying: Boolean = false,
    val isLoading: Boolean = false,
    val positionMs: Long = 0L,
    val durationMs: Long = 0L,
    val repeatMode: RepeatMode = RepeatMode.OFF,
    val shuffle: Boolean = false,
    val streamFormat: String = "Idle",
    val eqGainsDb: List<Float> = List(EQ_FREQS_HZ.size) { 0f },
    val error: String? = null,
    val isServiceAttached: Boolean = false,
)

@OptIn(UnstableApi::class)
class MoriblePlaybackController(private val app: MoribleApp) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private var queueState = PlaybackQueueState()
    private var service: MoriblePlaybackService? = null
    private var player: ExoPlayer? = null
    private var equalizer: MoribleEqualizer? = null

    private var resolveJob: Job? = null
    private var autoplayJob: Job? = null
    private var tickerJob: Job? = null
    private var playSeq: Long = 0L
    private var retriedCurrentSeq: Boolean = false
    private var pendingPlayWhenAttached: Boolean = false

    private var activeListenTrack: TrackItem? = null
    private var activeListenRecorded: Boolean = false
    private var eqGainsDb: List<Float> = parseEqGains(
        runCatching { app.db.getSetting("eq_gains") }.getOrNull(),
    )

    private val _uiState = MutableStateFlow(
        PlaybackUiState(eqGainsDb = eqGainsDb),
    )
    val uiState: StateFlow<PlaybackUiState> = _uiState.asStateFlow()

    private val playerListener = object : Player.Listener {
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            updatePositionTicker(isPlaying)
            pushUiState(isPlaying = isPlaying)
        }

        override fun onPlaybackStateChanged(playbackState: Int) {
            when (playbackState) {
                Player.STATE_READY -> {
                    val p = player
                    val dur = p?.duration?.takeIf { it > 0L } ?: 0L
                    pushUiState(isLoading = false, durationMs = dur, error = null)
                    checkMidSongCompletion()
                }
                Player.STATE_BUFFERING -> {
                    pushUiState(isLoading = true)
                }
                Player.STATE_ENDED -> {
                    flushListenOutcome(trackEnded = true)
                    playNext(fromTrackEnd = true)
                }
                Player.STATE_IDLE -> Unit
            }
        }

        override fun onAudioSessionIdChanged(audioSessionId: Int) {
            equalizer?.attach(audioSessionId, eqGainsDb)
        }

        override fun onPlayerError(error: PlaybackException) {
            val cur = queueState.currentTrack
            if (cur != null && !retriedCurrentSeq) {
                retriedCurrentSeq = true
                val posMs = player?.currentPosition?.coerceAtLeast(0L) ?: 0L
                app.streamResolver.invalidate(cur.videoId)
                prepareAndPlayCurrent(resumePosMs = posMs)
                return
            }
            pushUiState(
                isLoading = false,
                isPlaying = false,
                error = error.message ?: "Playback failed",
            )
        }
    }

    fun attachService(
        svc: MoriblePlaybackService,
        exo: ExoPlayer,
        eq: MoribleEqualizer,
    ) {
        service = svc
        player = exo
        equalizer = eq
        exo.addListener(playerListener)
        val sessionId = exo.audioSessionId
        if (sessionId != 0) {
            eq.attach(sessionId, eqGainsDb)
        }
        pushUiState(isServiceAttached = true)
        if (pendingPlayWhenAttached && queueState.currentTrack != null) {
            pendingPlayWhenAttached = false
            prepareAndPlayCurrent()
        }
    }

    fun detachService(svc: MoriblePlaybackService) {
        if (service !== svc) return
        tickerJob?.cancel()
        tickerJob = null
        player?.removeListener(playerListener)
        service = null
        player = null
        equalizer = null
        pushUiState(isServiceAttached = false, isPlaying = false)
    }

    fun hasNext(): Boolean = queueState.hasNext()

    fun hasPrevious(): Boolean = queueState.hasPrevious()

    fun playTrack(
        track: TrackItem,
        list: List<TrackItem>? = null,
        index: Int = 0,
        sourceLabel: String? = null,
    ) {
        val smartQueue = runCatching { app.db.getSetting("playlist_click_order") != "standard" }
            .getOrDefault(true)
        queueState = queueState.startFromSource(
            track = track,
            list = list,
            pickedIdx = index,
            sourceLabel = sourceLabel,
            smartQueue = smartQueue,
        )
        pushUiState()
        startCurrentTrack()
    }

    fun selectQueueIndex(idx: Int) {
        queueState = queueState.selectQueueIndex(idx)
        pushUiState()
        startCurrentTrack()
    }

    fun removeQueueIndex(idx: Int) {
        val res = queueState.removeAt(idx)
        if (!res.removedAny) return
        queueState = res.state
        if (res.removedActive) {
            activeListenRecorded = true
            if (queueState.currentTrack != null) {
                startCurrentTrack()
            } else {
                stop()
            }
        } else {
            pushUiState()
        }
    }

    fun removeByVideoId(videoId: String) {
        val res = queueState.removeByVideoId(videoId)
        if (!res.removedAny) return
        queueState = res.state
        if (res.removedActive) {
            activeListenRecorded = true
            if (queueState.currentTrack != null) {
                startCurrentTrack()
            } else {
                stop()
            }
        } else {
            pushUiState()
        }
    }

    fun togglePlayPause() {
        val p = player
        if (p == null) {
            if (queueState.currentTrack != null) {
                startCurrentTrack()
            }
            return
        }
        if (p.isPlaying) {
            p.pause()
        } else {
            if (p.playbackState == Player.STATE_IDLE && queueState.currentTrack != null) {
                prepareAndPlayCurrent()
            } else {
                p.play()
            }
        }
    }

    fun playNext(fromTrackEnd: Boolean = false) {
        if (!fromTrackEnd) {
            flushListenOutcome(trackEnded = false)
        }
        val nextIdx = queueState.nextIndex(fromTrackEnd) ?: return
        if (fromTrackEnd && queueState.repeatMode == RepeatMode.ONE && queueState.currentIndex == nextIdx) {
            player?.let { p ->
                p.seekTo(0L)
                p.play()
                activeListenRecorded = false
                pushUiState(positionMs = 0L, isPlaying = true)
                return
            }
        }
        queueState = queueState.copy(currentIndex = nextIdx)
        pushUiState()
        startCurrentTrack()
    }

    fun playPrevious() {
        val pos = player?.currentPosition ?: 0L
        if (pos > 4_000L) {
            seekTo(0L)
            return
        }
        val prevIdx = queueState.previousIndex(pos) ?: return
        flushListenOutcome(trackEnded = false)
        queueState = queueState.copy(currentIndex = prevIdx)
        pushUiState()
        startCurrentTrack()
    }

    fun seekTo(posMs: Long) {
        val clamped = posMs.coerceAtLeast(0L)
        player?.seekTo(clamped)
        pushUiState(positionMs = clamped)
    }

    fun toggleShuffle() {
        queueState = queueState.toggleShuffle()
        pushUiState()
    }

    fun cycleRepeat() {
        queueState = queueState.cycleRepeat()
        pushUiState()
        maybeFetchAutoplay()
    }

    fun setEqGains(gainsDb: List<Float>) {
        val clamped = clampEqGains(gainsDb)
        eqGainsDb = clamped
        equalizer?.applyGains(clamped)
        pushUiState(eqGainsDb = clamped)
        scope.launch(Dispatchers.IO) {
            runCatching { app.db.setSetting("eq_gains", serializeEqGains(clamped)) }
        }
    }

    fun stop() {
        flushListenOutcome(trackEnded = false)
        resolveJob?.cancel()
        resolveJob = null
        tickerJob?.cancel()
        tickerJob = null
        pendingPlayWhenAttached = false
        activeListenTrack = null
        player?.stop()
        player?.clearMediaItems()
        pushUiState(
            isPlaying = false,
            isLoading = false,
            positionMs = 0L,
            durationMs = 0L,
            streamFormat = "Idle",
        )
    }

    private fun startCurrentTrack() {
        val track = queueState.currentTrack ?: return
        flushListenOutcome(trackEnded = false)
        activeListenTrack = track
        activeListenRecorded = false
        retriedCurrentSeq = false

        ensureServiceStarted()

        scope.launch(Dispatchers.IO) {
            runCatching { app.db.recordHistory(track.toStored()) }
        }

        if (player == null) {
            pendingPlayWhenAttached = true
            pushUiState(isLoading = true, positionMs = 0L, error = null)
        } else {
            prepareAndPlayCurrent()
        }
        maybeFetchAutoplay()
    }

    private fun prepareAndPlayCurrent(resumePosMs: Long = 0L) {
        val track = queueState.currentTrack ?: return
        val exo = player ?: return
        val seq = ++playSeq
        resolveJob?.cancel()
        pushUiState(isLoading = true, error = null, positionMs = resumePosMs)

        resolveJob = scope.launch {
            val metadata = MediaMetadata.Builder()
                .setTitle(track.title)
                .setArtist(track.artist)
                .setAlbumTitle(track.album.takeIf { it.isNotBlank() })
                .apply {
                    if (track.thumbnail.isNotBlank()) {
                        setArtworkUri(Uri.parse(track.thumbnail))
                    }
                }
                .build()

            val localDownload = withContext(Dispatchers.IO) {
                runCatching { app.db.getDownload(track.videoId) }.getOrNull()
                    ?.takeIf { File(it.filePath).let { f -> f.isFile && f.length() > 0L } }
            }
            if (seq != playSeq) return@launch

            if (localDownload != null) {
                val uri = Uri.fromFile(File(localDownload.filePath))
                val item = MediaItem.Builder()
                    .setMediaId(track.videoId)
                    .setUri(uri)
                    .setMediaMetadata(metadata)
                    .build()
                val source = ProgressiveMediaSource.Factory(DefaultDataSource.Factory(app))
                    .createMediaSource(item)
                exo.setMediaSource(source)
                if (resumePosMs > 200L) exo.seekTo(resumePosMs)
                exo.prepare()
                exo.playWhenReady = true
                pushUiState(streamFormat = "Offline (${codecTagFromMime(localDownload.mimeType, 0L)})")
                return@launch
            }

            val quality = withContext(Dispatchers.IO) {
                runCatching { app.db.getSetting("audio_quality") }.getOrNull() ?: "high"
            }
            val resolvedRes = app.streamResolver.resolveWithFallback(
                yt = app.innerTube,
                videoId = track.videoId,
                title = track.title,
                artist = track.artist,
                quality = quality,
            )
            if (seq != playSeq) return@launch

            val resolved = resolvedRes.getOrElse { err ->
                pushUiState(
                    isLoading = false,
                    isPlaying = false,
                    error = err.message ?: "Failed to resolve audio stream",
                )
                return@launch
            }

            val httpFactory = DefaultHttpDataSource.Factory()
                .setUserAgent(resolved.userAgent)
                .setAllowCrossProtocolRedirects(true)
                .setConnectTimeoutMs(12_000)
                .setReadTimeoutMs(15_000)
            val item = MediaItem.Builder()
                .setMediaId(track.videoId)
                .setUri(resolved.url)
                .setMediaMetadata(metadata)
                .build()
            val mediaSource = ProgressiveMediaSource.Factory(httpFactory).createMediaSource(item)

            exo.setMediaSource(mediaSource)
            if (resumePosMs > 200L) exo.seekTo(resumePosMs)
            exo.prepare()
            exo.playWhenReady = true
            val tag = codecTagFromMime(resolved.mimeType, resolved.itag)
            pushUiState(streamFormat = resolved.formatSummary(tag))
        }
    }

    private fun maybeFetchAutoplay() {
        val enabled = runCatching { app.db.getSetting("autoplay_enabled") != "false" }.getOrDefault(true)
        if (!enabled || queueState.repeatMode == RepeatMode.ALL) return
        val cur = queueState.currentIndex ?: return
        if (cur + 5 < queueState.items.size || queueState.items.size >= 150) return
        val seedTrack = queueState.items.lastOrNull() ?: queueState.currentTrack ?: return
        if (autoplayJob?.isActive == true) return

        autoplayJob = scope.launch {
            val (exclude, cooldown, taste) = withContext(Dispatchers.IO) {
                val ex = queueState.items.mapTo(HashSet()) { it.videoId }
                ex.addAll(app.db.listDislikedIds())
                val cd = app.db.listRecentPlayedIds(3L * 3600L)
                val tp = app.db.getTasteProfile()
                Triple(ex, cd, tp)
            }
            val tracks = app.innerTube.getAutoplayTracks(
                seedVideoId = seedTrack.videoId,
                excludeIds = exclude,
                cooldownIds = cooldown,
                taste = taste,
            ).getOrNull().orEmpty()
            if (tracks.isNotEmpty()) {
                queueState = queueState.appendAutoplay(tracks)
                pushUiState()
            }
        }
    }

    private fun checkMidSongCompletion() {
        if (activeListenRecorded) return
        val track = activeListenTrack ?: return
        val p = player ?: return
        val posSecs = (p.currentPosition.coerceAtLeast(0L) / 1000f)
        val durSecs = (p.duration.takeIf { it > 0L }?.div(1000f)) ?: track.durationSecs.toFloat()
        if (classifyListenOutcome(posSecs, durSecs) == ListenOutcome.COMPLETED) {
            flushListenOutcome(trackEnded = false)
        }
    }

    private fun flushListenOutcome(trackEnded: Boolean) {
        if (activeListenRecorded) return
        val track = activeListenTrack ?: return
        val p = player
        val listenedSecs = (p?.currentPosition?.coerceAtLeast(0L) ?: 0L) / 1000f
        val durSecs = (p?.duration?.takeIf { it > 0L }?.div(1000f)) ?: track.durationSecs.toFloat()

        val outcome = if (trackEnded && durSecs >= 60f) {
            ListenOutcome.COMPLETED
        } else {
            classifyListenOutcome(listenedSecs, durSecs)
        }

        when (outcome) {
            ListenOutcome.COMPLETED -> {
                activeListenRecorded = true
                scope.launch(Dispatchers.IO) {
                    runCatching { app.db.recordTrackCompletion(track.toStored()) }
                }
            }
            ListenOutcome.SKIPPED -> if (!trackEnded) {
                activeListenRecorded = true
                scope.launch(Dispatchers.IO) {
                    runCatching { app.db.recordTrackSkip(track.toStored()) }
                }
            }
            ListenOutcome.NEUTRAL -> Unit
        }
    }

    private fun updatePositionTicker(isPlaying: Boolean) {
        tickerJob?.cancel()
        if (!isPlaying) return
        tickerJob = scope.launch {
            while (isActive) {
                val p = player
                if (p != null) {
                    val pos = p.currentPosition.coerceAtLeast(0L)
                    val dur = p.duration.takeIf { it > 0L } ?: 0L
                    pushUiState(positionMs = pos, durationMs = dur)
                    checkMidSongCompletion()
                }
                delay(500L)
            }
        }
    }

    private fun ensureServiceStarted() {
        val intent = Intent(app as Context, MoriblePlaybackService::class.java)
        try {
            app.startService(intent)
        } catch (_: IllegalStateException) {
            runCatching { ContextCompat.startForegroundService(app, intent) }
        }
    }

    private fun pushUiState(
        isPlaying: Boolean? = null,
        isLoading: Boolean? = null,
        positionMs: Long? = null,
        durationMs: Long? = null,
        streamFormat: String? = null,
        eqGainsDb: List<Float>? = null,
        error: String? = _uiState.value.error,
        isServiceAttached: Boolean? = null,
    ) {
        _uiState.update { prev ->
            prev.copy(
                currentTrack = queueState.currentTrack,
                queue = queueState.items,
                currentIndex = queueState.currentIndex,
                sourceLabel = queueState.sourceLabel,
                isPlaying = isPlaying ?: prev.isPlaying,
                isLoading = isLoading ?: prev.isLoading,
                positionMs = positionMs ?: prev.positionMs,
                durationMs = durationMs ?: prev.durationMs,
                repeatMode = queueState.repeatMode,
                shuffle = queueState.shuffle,
                streamFormat = streamFormat ?: prev.streamFormat,
                eqGainsDb = eqGainsDb ?: prev.eqGainsDb,
                error = error,
                isServiceAttached = isServiceAttached ?: prev.isServiceAttached,
            )
        }
    }
}

private fun TrackItem.toStored(): StoredTrack = StoredTrack(
    videoId = videoId,
    title = title,
    artist = artist,
    album = album,
    thumbnail = thumbnail,
    durationSecs = durationSecs,
)
