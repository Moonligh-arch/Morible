package com.shina.morible.core.network

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.Request
import java.security.MessageDigest

data class YouTubeClientProfile(
    val key: String,
    val clientName: String,
    val clientVersion: String,
    val clientId: String,
    val userAgent: String,
    val osName: String? = null,
    val osVersion: String? = null,
    val deviceMake: String? = null,
    val deviceModel: String? = null,
    val androidSdkVersion: String? = null,
    val origin: String,
    val referer: String,
    val supportsCookie: Boolean,
) {
    fun apiUrl(endpoint: String): String = "$origin/youtubei/v1/$endpoint"

    fun buildContext(visitorData: String?, gl: String, hl: String): JsonObject {
        val clientObj = buildJsonObject {
            put("clientName", clientName)
            put("clientVersion", clientVersion)
            put("gl", gl)
            put("hl", hl)
            if (!osName.isNullOrEmpty()) put("osName", osName)
            if (!osVersion.isNullOrEmpty()) put("osVersion", osVersion)
            if (!deviceMake.isNullOrEmpty()) put("deviceMake", deviceMake)
            if (!deviceModel.isNullOrEmpty()) put("deviceModel", deviceModel)
            if (!androidSdkVersion.isNullOrEmpty()) put("androidSdkVersion", androidSdkVersion)
            val vd = visitorData?.trim().orEmpty()
            if (vd.isNotEmpty()) put("visitorData", vd)
        }
        return buildJsonObject {
            put("client", clientObj)
            put(
                "request",
                buildJsonObject {
                    put("internalExperimentFlags", JsonArray(emptyList()))
                    put("useSsl", JsonPrimitive(true))
                },
            )
            put(
                "user",
                buildJsonObject {
                    put("lockedSafetyMode", JsonPrimitive(false))
                },
            )
        }
    }

    fun applyHeaders(
        builder: Request.Builder,
        cookie: String?,
        visitorData: String?,
        nowSeconds: Long = System.currentTimeMillis() / 1000L,
    ): Request.Builder {
        var b = builder
            .header("Content-Type", "application/json")
            .header("User-Agent", userAgent)
            .header("X-Goog-Api-Format-Version", "1")
            .header("X-YouTube-Client-Name", clientId)
            .header("X-YouTube-Client-Version", clientVersion)
            .header("X-Origin", origin)
            .header("Origin", origin)
            .header("Referer", referer)

        val vd = visitorData?.trim().orEmpty()
        if (vd.isNotEmpty()) {
            b = b.header("X-Goog-Visitor-Id", vd)
        }

        if (supportsCookie) {
            val rawCookie = cookie?.trim().orEmpty()
            if (rawCookie.isNotEmpty()) {
                b = b.header("Cookie", rawCookie)
                val sapisid = extractSapisid(rawCookie)
                if (sapisid != null) {
                    val auth = buildSapisidHash(nowSeconds, sapisid, origin)
                    b = b
                        .header("Authorization", "SAPISIDHASH $auth")
                        .header("X-Goog-AuthUser", "0")
                }
            }
        }
        return b
    }
}

object YouTubeClients {
    val WEB_REMIX = YouTubeClientProfile(
        key = "WEB_REMIX",
        clientName = "WEB_REMIX",
        clientVersion = "1.20260707.12.00",
        clientId = "67",
        userAgent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0",
        origin = "https://music.youtube.com",
        referer = "https://music.youtube.com/",
        supportsCookie = true,
    )

    val ANDROID_VR_1_65_10 = YouTubeClientProfile(
        key = "ANDROID_VR_1_65_10",
        clientName = "ANDROID_VR",
        clientVersion = "1.65.10",
        clientId = "28",
        userAgent = "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
        osName = "Android",
        osVersion = "12L",
        deviceMake = "Oculus",
        deviceModel = "Quest 3",
        androidSdkVersion = "32",
        origin = "https://www.youtube.com",
        referer = "https://www.youtube.com/",
        supportsCookie = false,
    )

    val VISIONOS = YouTubeClientProfile(
        key = "VISIONOS",
        clientName = "VISIONOS",
        clientVersion = "0.1",
        clientId = "101",
        userAgent = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15",
        osName = "visionOS",
        osVersion = "1.3.21O771",
        deviceMake = "Apple",
        deviceModel = "RealityDevice14,1",
        origin = "https://www.youtube.com",
        referer = "https://www.youtube.com/",
        supportsCookie = false,
    )

    val PLAYBACK_FALLBACK_CLIENTS: List<YouTubeClientProfile> = listOf(
        ANDROID_VR_1_65_10,
        VISIONOS,
    )
}

fun extractSapisid(cookie: String): String? {
    var fallback: String? = null
    for (part in cookie.split(';')) {
        val idx = part.indexOf('=')
        if (idx <= 0) continue
        val key = part.substring(0, idx).trim()
        val valPart = part.substring(idx + 1).trim()
        if (valPart.isEmpty()) continue
        if (key == "SAPISID") return valPart
        if (key == "__Secure-3PAPISID") fallback = valPart
    }
    return fallback
}

fun buildSapisidHash(timestampSecs: Long, sapisid: String, origin: String): String {
    val digest = MessageDigest.getInstance("SHA-1")
    val bytes = digest.digest("$timestampSecs $sapisid $origin".toByteArray(Charsets.UTF_8))
    val hex = buildString(bytes.size * 2) {
        for (b in bytes) {
            append(((b.toInt() ushr 4) and 0xF).toString(16))
            append((b.toInt() and 0xF).toString(16))
        }
    }
    return "${timestampSecs}_$hex"
}
