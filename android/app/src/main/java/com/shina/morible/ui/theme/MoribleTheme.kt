package com.shina.morible.ui.theme

import android.os.Build
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

private val MoribleDarkScheme: ColorScheme = darkColorScheme(
    primary = Color(0xFFE05A6D),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFF4F222C),
    onPrimaryContainer = Color(0xFFFFD9DE),
    secondary = Color(0xFFD8BFC3),
    background = Color(0xFF0E0D11),
    onBackground = Color(0xFFF3EFF4),
    surface = Color(0xFF151319),
    onSurface = Color(0xFFF3EFF4),
    surfaceVariant = Color(0xFF211E27),
    onSurfaceVariant = Color(0xFFABA3B3),
    outline = Color(0xFF36313E),
)

private val MoriblePureBlackScheme: ColorScheme = MoribleDarkScheme.copy(
    background = Color(0xFF000000),
    surface = Color(0xFF000000),
    surfaceVariant = Color(0xFF111014),
    outline = Color(0xFF232029),
)

@Composable
fun MoribleTheme(
    pureBlackOled: Boolean,
    lowRamMode: Boolean,
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val scheme = when {
        pureBlackOled -> MoriblePureBlackScheme
        !lowRamMode && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            dynamicDarkColorScheme(context)
        }
        else -> MoribleDarkScheme
    }

    MaterialTheme(
        colorScheme = scheme,
        content = content,
    )
}
