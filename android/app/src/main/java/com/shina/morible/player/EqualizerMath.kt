package com.shina.morible.player

import kotlin.math.abs
import kotlin.math.roundToInt

val EQ_FREQS_HZ: List<Int> = listOf(60, 230, 910, 3600, 14000)
val EQ_LABELS: List<String> = listOf("60Hz", "230Hz", "910Hz", "3.6kHz", "14kHz")

fun isEqFlat(gainsDb: List<Float>): Boolean =
    gainsDb.all { abs(it) < 0.05f }

fun clampEqGains(gainsDb: List<Float>): List<Float> =
    List(EQ_FREQS_HZ.size) { idx ->
        gainsDb.getOrElse(idx) { 0f }.coerceIn(-12f, 12f)
    }

fun dbToMilliBel(db: Float, minMb: Short, maxMb: Short): Short =
    (db * 100f)
        .roundToInt()
        .coerceIn(minMb.toInt(), maxMb.toInt())
        .toShort()

fun serializeEqGains(gainsDb: List<Float>): String =
    clampEqGains(gainsDb).joinToString(prefix = "[", postfix = "]", separator = ",") {
        if (abs(it - it.roundToInt()) < 0.05f) {
            it.roundToInt().toString()
        } else {
            ((it * 10f).roundToInt() / 10f).toString()
        }
    }

fun parseEqGains(raw: String?): List<Float> {
    if (raw.isNullOrBlank()) return List(EQ_FREQS_HZ.size) { 0f }
    val inner = raw.trim().removePrefix("[").removeSuffix("]")
    if (inner.isBlank()) return List(EQ_FREQS_HZ.size) { 0f }
    val parsed = inner.split(',').map { it.trim().toFloatOrNull() ?: 0f }
    return clampEqGains(parsed)
}
