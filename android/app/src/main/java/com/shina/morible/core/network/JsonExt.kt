package com.shina.morible.core.network

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

val MoribleJson: Json = Json {
    ignoreUnknownKeys = true
    isLenient = true
}

fun JsonElement?.asObjectOrNull(): JsonObject? = this as? JsonObject

fun JsonElement?.asArrayOrNull(): JsonArray? = this as? JsonArray

fun JsonElement?.strOrNull(): String? =
    (this as? JsonPrimitive)?.takeIf { it !is JsonNull && it.isString }?.content

fun JsonElement?.longOrNull(): Long? {
    val p = (this as? JsonPrimitive)?.takeIf { it !is JsonNull } ?: return null
    return p.content.toLongOrNull()
}

/**
 * Resolves an RFC 6901 JSON Pointer (e.g. `/streamingData/adaptiveFormats`).
 */
fun JsonElement?.pointer(path: String): JsonElement? {
    if (this == null || path.isEmpty()) return this
    if (!path.startsWith('/')) return null
    var cur: JsonElement = this
    val segments = path.substring(1).split('/')
    for (rawSeg in segments) {
        val seg = rawSeg.replace("~1", "/").replace("~0", "~")
        cur = when (cur) {
            is JsonObject -> cur[seg] ?: return null
            is JsonArray -> {
                val idx = seg.toIntOrNull() ?: return null
                if (idx !in cur.indices) return null
                cur[idx]
            }
            else -> return null
        }
    }
    return cur
}

fun JsonElement?.runsText(): String {
    val arr = asObjectOrNull()?.get("runs").asArrayOrNull() ?: return ""
    val sb = StringBuilder()
    for (item in arr) {
        val t = item.asObjectOrNull()?.get("text").strOrNull() ?: continue
        sb.append(t)
    }
    return sb.toString()
}

fun JsonElement?.bestThumbnail(): String {
    val arr = asObjectOrNull()?.get("thumbnails").asArrayOrNull() ?: return ""
    val raw = arr.lastOrNull()?.asObjectOrNull()?.get("url").strOrNull() ?: return ""
    return if (raw.startsWith("//")) "https:$raw" else raw
}
