<div align="center">

  <img src="desktop/assets/icon.png" width="144" height="144" alt="Morible Logo" style="border-radius: 22%" />

  <h1>Morible</h1>

  <p align="center">
    <strong>Cross-platform YouTube Music player monorepo — Native Android (Kotlin) &amp; Ultra-lightweight Pure-Rust Desktop (Windows).</strong>
    <br />
    <em>Privacy-focused, ad-free playback, offline downloads, and expressive Material You design.</em>
  </p>

  <p align="center">
    <a href="#features"><b>Features</b></a> •
    <a href="#repository-structure"><b>Structure</b></a> •
    <a href="#download"><b>Download</b></a> •
    <a href="#build-from-source"><b>Build</b></a> •
    <a href="#credits--license"><b>Credits &amp; License</b></a>
  </p>

  <p align="center">
    <img src="https://img.shields.io/github/v/release/Moonligh-arch/Morible?style=for-the-badge&color=ed5564&labelColor=1e1e2e&logo=github" alt="Latest Release" />
    <img src="https://img.shields.io/github/license/Moonligh-arch/Morible?style=for-the-badge&color=ed5564&labelColor=1e1e2e" alt="GPL-3.0 License" />
    <img src="https://img.shields.io/badge/Desktop-100%25%20Pure%20Rust-ed5564?style=for-the-badge&logo=rust&logoColor=white&labelColor=1e1e2e" alt="Pure Rust Desktop" />
    <img src="https://img.shields.io/badge/Android-Kotlin%20%2B%20Compose-6366f1?style=for-the-badge&logo=kotlin&logoColor=white&labelColor=1e1e2e" alt="Android Kotlin" />
  </p>

</div>

---

> [!IMPORTANT]
> **Geographic Availability:** If YouTube Music is not supported in your region, a VPN or proxy set to a supported region may be required for initial catalog fetching.

---

## ✨ Features

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🖥️ Morible Desktop (<code>desktop/</code>)</h3>
      <ul>
        <li><strong>100% Pure Rust:</strong> Native Windows UI with <code>eframe</code>/<code>egui</code> (zero WebView2 or Electron overhead)</li>
        <li><strong>Resilient Playback Engine:</strong> Custom <code>symphonia</code> decoding + Windows Media Foundation MP4 video playback with anti-403 client fallback</li>
        <li><strong>Material You &amp; Dynamic Color:</strong> Adaptive color extraction from album art, Pure Black AMOLED surface, and wavy expressive progress slider</li>
        <li><strong>5-Band Real-Time Equalizer:</strong> Presets (Flat, Bass Boost, Vocal, Electronic, Acoustic) and per-band sliders</li>
        <li><strong>Taste-Aware Autoplay:</strong> Personalized Quick Picks, Up Next queue, liked songs, playlists, and dislike filtering</li>
        <li><strong>Offline Downloads &amp; Verification:</strong> Download audio or MP4 video with sidecar audio, integrity verification, and sorting</li>
        <li><strong>Synced Lyrics &amp; In-App Updater:</strong> LrcLib synced lyrics and automatic update checks from GitHub Releases</li>
      </ul>
    </td>
    <td width="50%" valign="top">
      <h3>📱 Morible Android (<code>android/</code>)</h3>
      <ul>
        <li><strong>Built with Kotlin &amp; Jetpack Compose:</strong> Material 3 Expressive design with dynamic album-art theming</li>
        <li><strong>Background &amp; Ad-Free Playback:</strong> SponsorBlock, Android Auto support, crossfade, tempo/pitch controls</li>
        <li><strong>Hi-Res Audio Controls:</strong> EBU R128 loudness normalization, bit-perfect / DAC output, and equalizer integration</li>
        <li><strong>Live Synced Lyrics:</strong> Lyrics translation, romanization, and full-screen player styles</li>
        <li><strong>Account &amp; Scrobbling:</strong> YouTube Music sign-in, Spotify playlist import, Last.fm / Libre.fm / ListenBrainz, Discord Rich Presence</li>
        <li><strong>Modular Architecture:</strong> Personal playback patches and <code>.arch</code> provider module support</li>
      </ul>
    </td>
  </tr>
</table>

---

## 📁 Repository Structure

```text
Morible/
├── android/               # Android app (Kotlin, Jetpack Compose, Gradle + submodules)
├── desktop/               # Windows Desktop app (100% Pure Rust, egui, rodio/symphonia, SQLite)
├── .github/workflows/     # Separate CI/CD release workflows for Android APKs & Desktop EXE
├── LICENSE                # GNU General Public License v3.0
└── README.md
```

---

## 📥 Download

Get both **Morible Desktop (Windows x64 `.exe` / `.zip`)** and **Morible Android (`.apk`)** from the [GitHub Releases](https://github.com/Moonligh-arch/Morible/releases) page.

- **Desktop updates:** Morible Desktop checks for new `desktop-v*` releases automatically inside **Settings → Updates & About**.

---

## 🛠️ Build from Source

### Desktop (Windows, Rust)

```powershell
cd desktop
cargo test -- --skip live_
cargo run
# Release build:
cargo build --release
```

### Android (Gradle + Submodules)

```bash
git submodule update --init --recursive
cd android
./gradlew assembleGmsMobileUniversalRelease
```

---

## 📜 Credits, Disclaimer & License

**Morible** is an independent personal project and fork, **not affiliated with, endorsed by, or maintained by Rukamori / ArchiveTune**.

- **Upstream Android Base & UI Inspiration:** [ArchiveTune](https://github.com/rukamori/ArchiveTune) by **Rukamori** ([github.com/rukamori](https://github.com/rukamori)), licensed under **GNU GPL-3.0**.
- **Desktop Rewrite:** Written from scratch in Rust inside [`desktop/`](desktop/) with UI/UX inspiration from ArchiveTune (see [`desktop/NOTICE.md`](desktop/NOTICE.md)).
- **License:** Distributed under the **GNU General Public License v3.0 (GPL-3.0)** — see [`LICENSE`](LICENSE) for full terms.
