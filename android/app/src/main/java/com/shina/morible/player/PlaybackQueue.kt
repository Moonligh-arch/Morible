package com.shina.morible.player

import com.shina.morible.core.model.TrackItem

enum class RepeatMode {
    OFF,
    ALL,
    ONE,
    ;

    fun next(): RepeatMode = when (this) {
        OFF -> ALL
        ALL -> ONE
        ONE -> OFF
    }
}

enum class ListenOutcome {
    COMPLETED,
    SKIPPED,
    NEUTRAL,
}

fun classifyListenOutcome(listenedSecs: Float, durationSecs: Float): ListenOutcome = when {
    durationSecs >= 60f && listenedSecs >= durationSecs * 0.80f -> ListenOutcome.COMPLETED
    durationSecs >= 60f &&
        listenedSecs >= 1f &&
        listenedSecs < 25f &&
        listenedSecs < durationSecs * 0.20f -> ListenOutcome.SKIPPED
    else -> ListenOutcome.NEUTRAL
}

data class QueueRemovalResult(
    val state: PlaybackQueueState,
    val removedAny: Boolean,
    val removedActive: Boolean,
)

data class PlaybackQueueState(
    val items: List<TrackItem> = emptyList(),
    val currentIndex: Int? = null,
    val sourceLabel: String = "QUEUE",
    val shuffle: Boolean = false,
    val repeatMode: RepeatMode = RepeatMode.OFF,
    val unshuffledOrder: List<String> = emptyList(),
) {
    val currentTrack: TrackItem?
        get() = currentIndex?.let { items.getOrNull(it) }

    fun hasNext(): Boolean {
        val cur = currentIndex ?: return false
        if (items.isEmpty()) return false
        return cur + 1 < items.size || repeatMode == RepeatMode.ALL || repeatMode == RepeatMode.ONE
    }

    fun hasPrevious(): Boolean {
        val cur = currentIndex ?: return false
        if (items.isEmpty()) return false
        return cur > 0 || repeatMode == RepeatMode.ALL
    }

    fun nextIndex(fromTrackEnd: Boolean): Int? {
        val cur = currentIndex ?: return null
        if (items.isEmpty()) return null
        if (fromTrackEnd && repeatMode == RepeatMode.ONE) {
            return cur
        }
        if (cur + 1 < items.size) {
            return cur + 1
        }
        if (repeatMode == RepeatMode.ALL) {
            return 0
        }
        return null
    }

    fun previousIndex(positionMs: Long): Int? {
        val cur = currentIndex ?: return null
        if (items.isEmpty()) return null
        if (positionMs > 4_000L) {
            return cur
        }
        if (cur > 0) {
            return cur - 1
        }
        if (repeatMode == RepeatMode.ALL) {
            return items.lastIndex
        }
        return cur
    }

    fun startFromSource(
        track: TrackItem,
        list: List<TrackItem>?,
        pickedIdx: Int,
        sourceLabel: String?,
        smartQueue: Boolean = true,
        seed: Long = System.currentTimeMillis(),
    ): PlaybackQueueState {
        if (smartQueue && sourceLabel != null && currentIndex != null && sourceLabel == this.sourceLabel) {
            val existingPos = items.indexOfFirst { it.videoId == track.videoId }
            if (existingPos >= 0) {
                return if (existingPos > currentIndex) {
                    val promoted = promoteToAfterCurrent(items, currentIndex, existingPos)
                    copy(items = promoted.first, currentIndex = promoted.second)
                } else {
                    copy(currentIndex = existingPos)
                }
            }
        }

        if (!list.isNullOrEmpty()) {
            val boundedIdx = pickedIdx.coerceIn(0, list.lastIndex)
            val built = mutableListOf<TrackItem>().apply { addAll(list) }
            val startIdx = if (smartQueue && boundedIdx > 0) {
                val chosen = built.removeAt(boundedIdx)
                built.add(0, chosen)
                0
            } else {
                boundedIdx
            }
            val label = sourceLabel ?: "QUEUE"
            return if (shuffle && built.size > 1) {
                val (shuffled, orig, newCur) = shuffleMainQueue(built, startIdx, seed)
                copy(
                    items = shuffled,
                    currentIndex = newCur,
                    sourceLabel = label,
                    unshuffledOrder = orig,
                )
            } else {
                copy(
                    items = built,
                    currentIndex = startIdx,
                    sourceLabel = label,
                    unshuffledOrder = emptyList(),
                )
            }
        }

        val label = sourceLabel ?: "RADIO MIX • ${track.title}"
        return copy(
            items = listOf(track),
            currentIndex = 0,
            sourceLabel = label,
            unshuffledOrder = emptyList(),
        )
    }

    fun selectQueueIndex(pickedIdx: Int): PlaybackQueueState {
        if (pickedIdx !in items.indices) return this
        val cur = currentIndex
        if (cur != null && pickedIdx > cur + 1) {
            val (updated, target) = promoteToAfterCurrent(items, cur, pickedIdx)
            return copy(items = updated, currentIndex = target)
        }
        return copy(currentIndex = pickedIdx)
    }

    fun removeAt(removeIdx: Int): QueueRemovalResult {
        if (removeIdx !in items.indices) {
            return QueueRemovalResult(this, removedAny = false, removedActive = false)
        }
        val mutable = items.toMutableList()
        val removed = mutable.removeAt(removeIdx)
        val newUnshuffled = unshuffledOrder.toMutableList().apply {
            val pos = indexOf(removed.videoId)
            if (pos >= 0) removeAt(pos)
        }
        val cur = currentIndex
        if (cur == null) {
            return QueueRemovalResult(
                state = copy(items = mutable, currentIndex = null, unshuffledOrder = newUnshuffled),
                removedAny = true,
                removedActive = false,
            )
        }
        val (nextCur, activeRemoved) = when {
            removeIdx < cur -> (cur - 1) to false
            removeIdx > cur -> cur to false
            mutable.isEmpty() -> null to true
            else -> cur.coerceAtMost(mutable.lastIndex) to true
        }
        return QueueRemovalResult(
            state = copy(items = mutable, currentIndex = nextCur, unshuffledOrder = newUnshuffled),
            removedAny = true,
            removedActive = activeRemoved,
        )
    }

    fun removeByVideoId(videoId: String): QueueRemovalResult {
        var curState = this
        var any = false
        var active = false
        for (i in items.indices.reversed()) {
            if (curState.items.getOrNull(i)?.videoId == videoId) {
                val res = curState.removeAt(i)
                curState = res.state
                if (res.removedAny) any = true
                if (res.removedActive) active = true
            }
        }
        return QueueRemovalResult(curState, removedAny = any, removedActive = active)
    }

    fun toggleShuffle(seed: Long = System.currentTimeMillis()): PlaybackQueueState {
        val nextShuffle = !shuffle
        if (nextShuffle) {
            if (items.size <= 1) return copy(shuffle = true)
            val (shuffled, orig, newCur) = shuffleMainQueue(items, currentIndex, seed)
            return copy(
                items = shuffled,
                currentIndex = newCur,
                shuffle = true,
                unshuffledOrder = orig,
            )
        }
        if (unshuffledOrder.isEmpty()) {
            return copy(shuffle = false)
        }
        val (restored, newCur) = unshuffleMainQueue(items, currentIndex, unshuffledOrder)
        return copy(
            items = restored,
            currentIndex = newCur,
            shuffle = false,
            unshuffledOrder = emptyList(),
        )
    }

    fun cycleRepeat(): PlaybackQueueState {
        val nextMode = repeatMode.next()
        if (nextMode != RepeatMode.ALL) {
            return copy(repeatMode = nextMode)
        }
        val cur = currentIndex
        val kept = mutableListOf<TrackItem>()
        var newCur: Int? = null
        items.forEachIndexed { idx, item ->
            val isCur = cur == idx
            if (!item.isAutoplay || isCur) {
                if (isCur) newCur = kept.size
                kept.add(item)
            }
        }
        val resolvedCur = newCur ?: if (kept.isEmpty()) null else 0
        return copy(
            items = kept,
            currentIndex = resolvedCur,
            repeatMode = nextMode,
        )
    }

    fun appendAutoplay(tracks: List<TrackItem>, maxQueueSize: Int = 150): PlaybackQueueState {
        if (tracks.isEmpty() || repeatMode == RepeatMode.ALL || items.size >= maxQueueSize) {
            return this
        }
        val existingIds = items.mapTo(HashSet()) { it.videoId }
        val additions = mutableListOf<TrackItem>()
        for (t in tracks) {
            if (items.size + additions.size >= maxQueueSize) break
            if (existingIds.add(t.videoId)) {
                additions.add(t.copy(isAutoplay = true))
            }
        }
        if (additions.isEmpty()) return this
        return copy(items = items + additions)
    }
}

private fun promoteToAfterCurrent(
    list: List<TrackItem>,
    curIdx: Int,
    pickedIdx: Int,
): Pair<List<TrackItem>, Int> {
    val mutable = list.toMutableList()
    val picked = mutable.removeAt(pickedIdx).copy(isAutoplay = false)
    val target = (curIdx + 1).coerceAtMost(mutable.size)
    mutable.add(target, picked)
    return mutable to target
}

private fun shuffleMainQueue(
    queue: List<TrackItem>,
    curIdx: Int?,
    seed: Long,
): Triple<List<TrackItem>, List<String>, Int?> {
    val curVid = curIdx?.let { queue.getOrNull(it)?.videoId }
    val main = queue.filter { !it.isAutoplay }.toMutableList()
    val recs = queue.filter { it.isAutoplay }
    val origOrder = main.map { it.videoId }

    if (main.size > 1) {
        val curInMain = curVid?.let { v -> main.indexOfFirst { it.videoId == v } }?.takeIf { it >= 0 }
        if (curInMain != null) {
            val tmp = main[0]
            main[0] = main[curInMain]
            main[curInMain] = tmp
            if (main.size > 2) {
                val tail = main.subList(1, main.size)
                val before = tail.map { it.videoId }
                fisherYates(tail, seed)
                if (tail.map { it.videoId } == before) {
                    val first = tail.removeAt(0)
                    tail.add(first)
                }
            }
        } else {
            val before = main.map { it.videoId }
            fisherYates(main, seed)
            if (main.map { it.videoId } == before) {
                val first = main.removeAt(0)
                main.add(first)
            }
        }
    }

    val combined = main + recs
    val newCur = curVid?.let { v -> combined.indexOfFirst { it.videoId == v } }?.takeIf { it >= 0 }
        ?: curIdx?.coerceAtMost((combined.size - 1).coerceAtLeast(0))
    return Triple(combined, origOrder, newCur)
}

private fun unshuffleMainQueue(
    queue: List<TrackItem>,
    curIdx: Int?,
    origOrder: List<String>,
): Pair<List<TrackItem>, Int?> {
    val curVid = curIdx?.let { queue.getOrNull(it)?.videoId }
    val main = queue.filter { !it.isAutoplay }.toMutableList()
    val recs = queue.filter { it.isAutoplay }

    val restored = ArrayList<TrackItem>(main.size)
    for (vid in origOrder) {
        val pos = main.indexOfFirst { it.videoId == vid }
        if (pos >= 0) {
            restored.add(main.removeAt(pos))
        }
    }
    restored.addAll(main)
    val combined = restored + recs
    val newCur = curVid?.let { v -> combined.indexOfFirst { it.videoId == v } }?.takeIf { it >= 0 }
        ?: curIdx?.coerceAtMost((combined.size - 1).coerceAtLeast(0))
    return combined to newCur
}

private fun fisherYates(list: MutableList<TrackItem>, seed: Long) {
    var rng = seed or 1L
    for (i in list.lastIndex downTo 1) {
        rng = rng xor (rng shl 13)
        rng = rng xor (rng ushr 7)
        rng = rng xor (rng shl 17)
        val j = ((rng ushr 1) % (i + 1).toLong()).toInt()
        val tmp = list[i]
        list[i] = list[j]
        list[j] = tmp
    }
}
