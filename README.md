<div align="center">

  <img src="desktop/assets/icon.png" width="144" height="144" alt="Morible Logo" style="border-radius: 22%" />

  <h1>Morible</h1>

  <p align="center">
    <strong>Lightweight native YouTube Music player monorepo — 100% Pure-Rust Desktop (Windows) &amp; Kotlin Android.</strong>
    <br />
    <em>Built to stay fast, lean, and full-featured on older hardware — privacy-focused, ad-free, and offline-ready.</em>
  </p>

  <p align="center">
    <a href="#-vision--philosophy"><b>Vision</b></a> •
    <a href="#-project-progress"><b>Progress</b></a> •
    <a href="#-features"><b>Features</b></a> •
    <a href="#-download"><b>Download</b></a> •
    <a href="#-build-from-source"><b>Build</b></a> •
    <a href="#-reporting-bugs"><b>Bugs</b></a> •
    <a href="#-credits-disclaimer--license"><b>License</b></a>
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
> **Geographic Availability:** If YouTube Music is unavailable in your region, configure a supported **Music Region** in Desktop **Settings** or use a VPN/proxy for initial catalog fetching.

---

## 🎯 Vision & Philosophy

Most modern desktop music apps rely on Chromium/Electron wrappers that consume hundreds of megabytes of RAM just to play audio. **Morible** takes the opposite approach:

- **As Light as Possible, Without Cutting Features:** Built with 100% native UI and decoding (`eframe`/`egui` + `symphonia` + Windows Media Foundation — zero WebView2, zero Electron) so older and modest machines can run smoothly alongside other work. No arbitrary hardware benchmarks — let the software prove itself on your machine.
- **Low-RAM First, Customization When You Want It *(coming in v1.4)*:** Heavy visual embellishments stay completely off and unallocated by default for minimal memory/CPU footprint, while users on capable setups can unlock full visual customization on demand.
- **Offline-First Playback:** Local downloaded audio and video always take priority before touching the network.

---

## 📊 Project Progress

| Milestone | Status | Scope |
|---|---|---|
| **Desktop v1.0 – v1.3** | ✅ **Shipped** | Pure-Rust audio + anti-403 clients, fMP4 defragmenter & hardware-accelerated MP4 video (`Auto` / `144p`–`720p`), offline-first downloads & verification, 5-band EQ, synced lyrics, sidebar playlists, search history, clickable artist pages, 3-mode repeat (`Off` / `All` / `1 Song`), visual reversible shuffle, smart queue promote, playlist vs autoplay separation + Radio Mix, adaptive taste & region selector, in-app updater, and GitHub bug reporter. |
| **Desktop v1.4** | 🚧 **Planned** | Native **Low-RAM default** engine (background memory/texture trim on minimize, static eco progress bar), **Customization Studio** (system/custom `.ttf` fonts, custom wallpaper + dimming, manual accents, customizable progress track & thumb styles), borderless Desktop UI/UX redesign (playlist/artist hero headers), and artist metadata cleanup (`-` fallback). |
| **Android Low-RAM Focus** | 🔜 **Planned** | Memory tuning and slim foreground background playback service for entry-level Android devices. |

---

## ✨ Features

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>🖥️ Morible Desktop (<code>desktop/</code>)</h3>
      <ul>
        <li><strong>100% Pure Rust:</strong> Native Windows UI with <code>eframe</code>/<code>egui</code> (zero WebView2 or Electron overhead)</li>
        <li><strong>Audio &amp; Native MP4 Video Engine:</strong> <code>symphonia</code> audio decoding + custom Pure-Rust fMP4 defragmenter with Windows Media Foundation hardware decode, quality selector (<code>Auto</code>, <code>144p</code>, <code>360p</code>, <code>480p</code>, <code>720p</code>), live mini-player preview, and hot-swap audio output detection</li>
        <li><strong>Smart Queue &amp; Playback Controls:</strong> 3-mode Repeat (<code>Off</code> / <code>All</code> / <code>1 Song</code>), reversible visual Shuffle, Smart Queue promote, Playlist vs Autoplay Radio Mix separation, and infinite lazy-load recommendations</li>
        <li><strong>Discovery &amp; Local Taste Engine:</strong> Recency-weighted taste profile, Music Region selector (<code>Global</code>, <code>Indonesia</code>, <code>US</code>, <code>Japan</code>, <code>Korea</code>, <code>UK</code>), clickable artist profiles, and SQLite search history with scrollable keyboard navigation</li>
        <li><strong>Material You &amp; 5-Band EQ:</strong> Dynamic color extraction from album art, Pure Black surface, presets (Flat, Bass Boost, Vocal, Electronic, Acoustic), and per-band sliders</li>
        <li><strong>Offline-First Downloads:</strong> Download audio (<code>.m4a</code>) or video (<code>.mp4</code>) with sidecar audio and integrity verification</li>
        <li><strong>Lyrics, Updater &amp; Bug Reporter:</strong> LrcLib synced lyrics, GitHub Releases in-app updater, and one-click <em>Report Bug on GitHub</em> / <em>Copy Diagnostics</em> (without personal data or cookies)</li>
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

## ⌨️ Keyboard Shortcuts (Desktop)

| Shortcut | Action |
|---|---|
| `Space` | Play / Pause |
| `←` / `→` | Previous / Next Track |
| `L` | Like / Unlike current track |
| `Q` | Toggle Now Playing &amp; Up Next Queue |
| `Ctrl+K` | Focus Search Bar |
| `↑` / `↓` / `PgUp` / `PgDn` + `Enter` | Navigate &amp; run search suggestions / history |
| `Esc` | Close active modal, fullscreen video, or Now Playing |

---

## 📁 Repository Structure

```text
Morible/
├── android/               # Android app (Kotlin, Jetpack Compose, Gradle + submodules)
├── desktop/               # Windows Desktop app (100% Pure Rust, egui, rodio/symphonia, SQLite)
├── .github/
│   ├── ISSUE_TEMPLATE/    # Bug report template for GitHub Issues
│   └── workflows/         # Separate CI/CD release workflows for Android APKs & Desktop EXE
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

## 🐛 Reporting Bugs

Found a crash, playback error, or UI glitch on **Morible Desktop**?

1. Open **Settings → Updates & About** (or click **Report Bug** directly on a playback error banner).
2. Click **Report Bug on GitHub** to open a pre-filled issue with app version, OS, active audio/video settings, and last error — **zero cookies, account data, or local file paths are ever included**.
3. Or click **Copy Diagnostics** to copy the diagnostic summary manually.

---

## 📜 Credits, Disclaimer & License

**Morible** is an independent personal project and fork, **not affiliated with, endorsed by, or maintained by Rukamori / ArchiveTune**.

- **Upstream Android Base & UI Inspiration:** [ArchiveTune](https://github.com/rukamori/ArchiveTune) by **Rukamori** ([github.com/rukamori](https://github.com/rukamori)), licensed under **GNU GPL-3.0**.
- **Desktop Rewrite:** Written from scratch in Rust inside [`desktop/`](desktop/) with UI/UX inspiration from ArchiveTune (see [`desktop/NOTICE.md`](desktop/NOTICE.md)).
- **License:** Distributed under the **GNU General Public License v3.0 (GPL-3.0)** — see [`LICENSE`](LICENSE) for full terms.
