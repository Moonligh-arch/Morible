package com.shina.morible

import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.shina.morible.ui.theme.MoribleTheme

private enum class MoribleTab(val label: String, val icon: ImageVector) {
    Home("Home", Icons.Filled.Home),
    Search("Search", Icons.Filled.Search),
    Library("Library", Icons.Filled.Favorite),
    Settings("Settings", Icons.Filled.Settings),
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val initialConfig = (application as? MoribleApp)?.config ?: MoribleConfig()
        setContent {
            MoribleRootShell(initialConfig = initialConfig)
        }
    }
}

@Composable
private fun MoribleRootShell(initialConfig: MoribleConfig) {
    var selectedTab by rememberSaveable { mutableStateOf(MoribleTab.Home) }
    var lowRamMode by rememberSaveable { mutableStateOf(initialConfig.lowRamMode) }
    var pureBlackOled by rememberSaveable { mutableStateOf(true) }

    MoribleTheme(pureBlackOled = pureBlackOled, lowRamMode = lowRamMode) {
        Scaffold(
            containerColor = MaterialTheme.colorScheme.background,
            bottomBar = {
                NavigationBar(containerColor = MaterialTheme.colorScheme.surface) {
                    MoribleTab.entries.forEach { tab ->
                        NavigationBarItem(
                            selected = selectedTab == tab,
                            onClick = { selectedTab = tab },
                            icon = { Icon(tab.icon, contentDescription = tab.label) },
                            label = { Text(tab.label) },
                        )
                    }
                }
            },
        ) { innerPadding ->
            Surface(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
                    .padding(16.dp),
                color = MaterialTheme.colorScheme.background,
            ) {
                when (selectedTab) {
                    MoribleTab.Home -> StatusLandingCard(
                        title = "Morible Audio-Only",
                        subtitle = "Pure Kotlin foundation (${BuildConfig.APPLICATION_ID})",
                        lowRamMode = lowRamMode,
                        pureBlackOled = pureBlackOled,
                    )
                    MoribleTab.Search -> SimpleStagePlaceholder(
                        title = "Search",
                        detail = "Stage 2 will port InnerTube Search, Suggestions & History from Desktop.",
                    )
                    MoribleTab.Library -> SimpleStagePlaceholder(
                        title = "Library & Downloads",
                        detail = "Stage 2–5 will add native SQLite playlists, liked songs, and offline cover cache.",
                    )
                    MoribleTab.Settings -> SettingsShell(
                        lowRamMode = lowRamMode,
                        onLowRamChange = { lowRamMode = it },
                        pureBlackOled = pureBlackOled,
                        onPureBlackChange = { pureBlackOled = it },
                    )
                }
            }
        }
    }
}

@Composable
private fun StatusLandingCard(
    title: String,
    subtitle: String,
    lowRamMode: Boolean,
    pureBlackOled: Boolean,
) {
    Column(
        modifier = Modifier.fillMaxSize(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
            color = MaterialTheme.colorScheme.onBackground,
        )
        Text(
            text = subtitle,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(
                        imageVector = Icons.Filled.PlayArrow,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = if (lowRamMode) {
                            "Audio-Only • Low-RAM Native Active"
                        } else {
                            "Audio-Only • Standard Mode"
                        },
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Text(
                    text = "Version: ${BuildConfig.VERSION_NAME} | Device API ${Build.VERSION.SDK_INT} (minSdk 21)",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "OLED Pure Black: ${if (pureBlackOled) "ON" else "OFF"}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun SimpleStagePlaceholder(title: String, detail: String) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
        )
        Text(
            text = detail,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun SettingsShell(
    lowRamMode: Boolean,
    onLowRamChange: (Boolean) -> Unit,
    pureBlackOled: Boolean,
    onPureBlackChange: (Boolean) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            text = "Settings",
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
        )
        SettingSwitchRow(
            title = "Native Low-RAM Mode",
            subtitle = "Strict image cache & reduced animation for low-RAM devices",
            checked = lowRamMode,
            onCheckedChange = onLowRamChange,
        )
        SettingSwitchRow(
            title = "Pure Black OLED Theme",
            subtitle = "Save battery on AMOLED/OLED screens with true #000000 background",
            checked = pureBlackOled,
            onCheckedChange = onPureBlackChange,
        )
        Spacer(Modifier.height(4.dp))
        Text(
            text = "Build: ${BuildConfig.APPLICATION_ID} v${BuildConfig.VERSION_NAME}",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun SettingSwitchRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Spacer(Modifier.width(12.dp))
            Switch(checked = checked, onCheckedChange = onCheckedChange)
        }
    }
}
