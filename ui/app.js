import { applyDynamicPalette, resetDefaultThemeColor } from "./palette.js";

const { invoke } = window.__TAURI__.core;

const EQ_FREQS = [60, 230, 910, 3600, 14000];
const EQ_LABELS = ["60Hz", "230Hz", "910Hz", "3.6kHz", "14kHz"];

const state = {
  proxyPort: 0,
  view: "home",
  libraryTab: "liked",
  homeSections: null,
  homeLoading: false,
  homeError: null,
  searchQuery: "",
  searchFilter: "all",
  searchResults: null,
  searchLoading: false,
  collection: null,
  collectionLoading: false,
  queue: [],
  queueIndex: -1,
  shuffle: false,
  repeat: "off", // off | all | one
  likedIds: new Set(),
  lyrics: null,
  lyricsLoading: false,
  activeLyricIndex: -1,
  npOpen: false,
  npTab: "queue",
  settings: {
    theme_mode: "dark",
    dynamic_color: "true",
    audio_quality: "high",
    eq_gains: "[0,0,0,0,0]",
    yt_cookie: "",
  },
  sleepTimerEnd: null,
  wavePhase: 0,
  modalTrack: null,
};

const audio = document.getElementById("audioEl");
let audioCtx = null;
let eqFilters = [];
let eqGains = [0, 0, 0, 0, 0];

const mainEl = document.getElementById("mainContent");
const toastEl = document.getElementById("toast");

function escapeHtml(str) {
  return String(str ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function fmtTime(secs) {
  const s = Math.max(0, Math.floor(Number(secs) || 0));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${m}:${String(rem).padStart(2, "0")}`;
}

let toastTimer = null;
function showToast(msg) {
  toastEl.textContent = msg;
  toastEl.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toastEl.classList.add("hidden"), 2600);
}

function toStoredTrack(t) {
  return {
    video_id: t.video_id,
    title: t.title || "Unknown Title",
    artist: t.artist || "Unknown Artist",
    album: t.album || "",
    thumbnail: t.thumbnail || "",
    duration_secs: Number(t.duration_secs) || 0,
    timestamp: Number(t.timestamp) || 0,
  };
}

function ensureEqualizer() {
  if (audioCtx) {
    if (audioCtx.state === "suspended") {
      audioCtx.resume().catch(() => {});
    }
    return;
  }
  try {
    const AudioContextCtor = window.AudioContext || window.webkitAudioContext;
    audioCtx = new AudioContextCtor();
    const source = audioCtx.createMediaElementSource(audio);
    eqFilters = EQ_FREQS.map((freq, idx) => {
      const filter = audioCtx.createBiquadFilter();
      filter.type = idx === 0 ? "lowshelf" : idx === EQ_FREQS.length - 1 ? "highshelf" : "peaking";
      filter.frequency.value = freq;
      filter.Q.value = 1.0;
      filter.gain.value = eqGains[idx] || 0;
      return filter;
    });
    let node = source;
    for (const f of eqFilters) {
      node.connect(f);
      node = f;
    }
    node.connect(audioCtx.destination);
  } catch {
    // Fallback to direct HTMLAudio output if Web Audio is unavailable
  }
}

function applyEqGains(gains) {
  eqGains = gains.slice(0, 5);
  eqFilters.forEach((f, idx) => {
    f.gain.value = Number(eqGains[idx]) || 0;
  });
}

function currentTrack() {
  if (state.queueIndex < 0 || state.queueIndex >= state.queue.length) return null;
  return state.queue[state.queueIndex];
}

function updateMediaSession(track) {
  if (!("mediaSession" in navigator) || !track) return;
  navigator.mediaSession.metadata = new MediaMetadata({
    title: track.title,
    artist: track.artist,
    album: track.album || "ArchiveTune",
    artwork: track.thumbnail ? [{ src: track.thumbnail, sizes: "512x512" }] : [],
  });
  navigator.mediaSession.setActionHandler("play", () => audio.play());
  navigator.mediaSession.setActionHandler("pause", () => audio.pause());
  navigator.mediaSession.setActionHandler("previoustrack", () => playPrev());
  navigator.mediaSession.setActionHandler("nexttrack", () => playNext());
  navigator.mediaSession.setActionHandler("seekto", (d) => {
    if (typeof d.seekTime === "number" && isFinite(audio.duration)) {
      audio.currentTime = d.seekTime;
    }
  });
}

async function playTrack(track, queueList = null, startIndex = 0) {
  const clean = toStoredTrack(track);
  if (Array.isArray(queueList) && queueList.length > 0) {
    state.queue = queueList.map(toStoredTrack);
    state.queueIndex = Math.max(0, Math.min(startIndex, state.queue.length - 1));
  } else {
    const existingIdx = state.queue.findIndex((t) => t.video_id === clean.video_id);
    if (existingIdx >= 0) {
      state.queueIndex = existingIdx;
    } else {
      state.queue = [clean];
      state.queueIndex = 0;
    }
  }

  await startCurrentQueueTrack(true);
}

async function startCurrentQueueTrack(fetchRadio = false) {
  const track = currentTrack();
  if (!track || !state.proxyPort) return;

  ensureEqualizer();
  const quality = state.settings.audio_quality || "high";
  const src = `http://127.0.0.1:${state.proxyPort}/stream/${encodeURIComponent(track.video_id)}?quality=${encodeURIComponent(quality)}`;
  audio.src = src;
  updatePlayerChrome();

  try {
    await audio.play();
  } catch (err) {
    showToast(`Playback notice: ${err?.message || "unable to start stream"}`);
  }

  updateMediaSession(track);
  invoke("record_history", { track }).catch(() => {});
  applyDynamicPalette(track.thumbnail, state.proxyPort, state.settings.dynamic_color === "true");
  loadLyricsForTrack(track);

  if (fetchRadio && state.queue.length <= 2) {
    invoke("get_up_next", { videoId: track.video_id, playlistId: null })
      .then((nextItems) => {
        if (!Array.isArray(nextItems) || nextItems.length === 0) return;
        const seen = new Set(state.queue.map((t) => t.video_id));
        const extra = nextItems.map(toStoredTrack).filter((t) => !seen.has(t.video_id));
        if (extra.length > 0) {
          state.queue.push(...extra);
          if (state.npOpen && state.npTab === "queue") renderNpQueue();
        }
      })
      .catch(() => {});
  }

  if (state.npOpen) {
    renderNpQueue();
  }
  highlightPlayingRows();
}

async function loadLyricsForTrack(track) {
  state.lyrics = null;
  state.activeLyricIndex = -1;
  state.lyricsLoading = true;
  if (state.npOpen && state.npTab === "lyrics") renderNpLyrics();

  try {
    const res = await invoke("get_lyrics", {
      title: track.title,
      artist: track.artist,
      album: track.album || null,
      durationSecs: track.duration_secs > 0 ? track.duration_secs : null,
    });
    if (currentTrack()?.video_id === track.video_id) {
      state.lyrics = res;
    }
  } catch {
    if (currentTrack()?.video_id === track.video_id) {
      state.lyrics = { synced: false, lines: [], plain: null, source: "LrcLib" };
    }
  } finally {
    state.lyricsLoading = false;
    if (state.npOpen && state.npTab === "lyrics") renderNpLyrics();
  }
}

function togglePlayPause() {
  if (!currentTrack()) return;
  if (audio.paused) {
    ensureEqualizer();
    audio.play().catch(() => {});
  } else {
    audio.pause();
  }
}

function playNext() {
  if (state.queue.length === 0) return;
  if (state.repeat === "one") {
    audio.currentTime = 0;
    audio.play().catch(() => {});
    return;
  }
  if (state.shuffle && state.queue.length > 1) {
    let next = Math.floor(Math.random() * state.queue.length);
    if (next === state.queueIndex) next = (next + 1) % state.queue.length;
    state.queueIndex = next;
    startCurrentQueueTrack(false);
    return;
  }
  if (state.queueIndex + 1 < state.queue.length) {
    state.queueIndex += 1;
    startCurrentQueueTrack(false);
  } else if (state.repeat === "all") {
    state.queueIndex = 0;
    startCurrentQueueTrack(false);
  }
}

function playPrev() {
  if (state.queue.length === 0) return;
  if (audio.currentTime > 4) {
    audio.currentTime = 0;
    return;
  }
  if (state.queueIndex > 0) {
    state.queueIndex -= 1;
    startCurrentQueueTrack(false);
  } else if (state.repeat === "all") {
    state.queueIndex = state.queue.length - 1;
    startCurrentQueueTrack(false);
  }
}

async function toggleLikeTrack(track) {
  const clean = toStoredTrack(track);
  try {
    const liked = await invoke("toggle_like", { track: clean });
    if (liked) {
      state.likedIds.add(clean.video_id);
      showToast(`Liked "${clean.title}"`);
    } else {
      state.likedIds.delete(clean.video_id);
      showToast(`Removed like for "${clean.title}"`);
    }
    updatePlayerChrome();
    if (state.view === "library" && state.libraryTab === "liked") {
      renderCurrentView();
    } else {
      document.querySelectorAll(`[data-like-id="${CSS.escape(clean.video_id)}"]`).forEach((btn) => {
        btn.classList.toggle("is-active", liked);
      });
    }
  } catch (err) {
    showToast(`Failed to toggle like: ${err}`);
  }
}

async function downloadTrackItem(track) {
  const clean = toStoredTrack(track);
  showToast(`Downloading "${clean.title}"...`);
  try {
    await invoke("download_track", { track: clean });
    showToast(`Saved "${clean.title}" for offline playback`);
    if (state.view === "downloads" || (state.view === "library" && state.libraryTab === "downloads")) {
      renderCurrentView();
    }
  } catch (err) {
    showToast(`Download failed: ${err}`);
  }
}

/* Wavy Slider Renderer (matches ArchiveTune WavySliderExpressive) */
function drawWavyPath(pathEl, thumbEl, ratio, midY, amp, playing, phase) {
  const width = 400;
  const clamped = Math.max(0, Math.min(1, ratio));
  const fillX = clamped * width;
  thumbEl.style.insetInlineStart = `${(clamped * 100).toFixed(2)}%`;

  if (fillX <= 1) {
    pathEl.setAttribute("d", `M 0 ${midY} L 0 ${midY}`);
    return;
  }

  if (!playing) {
    pathEl.setAttribute("d", `M 0 ${midY} L ${fillX.toFixed(1)} ${midY}`);
    return;
  }

  const step = 4;
  const freq = 0.21;
  let d = `M 0 ${(midY + Math.sin(phase) * amp).toFixed(2)}`;
  for (let x = step; x <= fillX; x += step) {
    const y = midY + Math.sin(x * freq + phase) * amp;
    d += ` L ${x.toFixed(1)} ${y.toFixed(2)}`;
  }
  const endY = midY + Math.sin(fillX * freq + phase) * amp;
  d += ` L ${fillX.toFixed(1)} ${endY.toFixed(2)}`;
  pathEl.setAttribute("d", d);
}

const miniWavyPath = document.getElementById("miniWavyPath");
const miniWavyThumb = document.getElementById("miniWavyThumb");
const npWavyPath = document.getElementById("npWavyPath");
const npWavyThumb = document.getElementById("npWavyThumb");

function animLoop() {
  const playing = !audio.paused && !audio.ended && Boolean(currentTrack());
  if (playing) {
    state.wavePhase -= 0.14;
  }
  const dur = isFinite(audio.duration) && audio.duration > 0 ? audio.duration : (currentTrack()?.duration_secs || 0);
  const ratio = dur > 0 ? audio.currentTime / dur : 0;

  drawWavyPath(miniWavyPath, miniWavyThumb, ratio, 9, 3.1, playing, state.wavePhase);
  if (state.npOpen) {
    drawWavyPath(npWavyPath, npWavyThumb, ratio, 11, 3.8, playing, state.wavePhase);
  }
  requestAnimationFrame(animLoop);
}

function wireWavySeek(sliderEl) {
  let dragging = false;
  const seekAt = (clientX) => {
    const rect = sliderEl.getBoundingClientRect();
    const ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
    if (isFinite(audio.duration) && audio.duration > 0) {
      audio.currentTime = ratio * audio.duration;
    }
  };
  sliderEl.addEventListener("pointerdown", (e) => {
    dragging = true;
    sliderEl.setPointerCapture(e.pointerId);
    seekAt(e.clientX);
  });
  sliderEl.addEventListener("pointermove", (e) => {
    if (dragging) seekAt(e.clientX);
  });
  sliderEl.addEventListener("pointerup", () => {
    dragging = false;
  });
}

wireWavySeek(document.getElementById("miniWavyTrack"));
wireWavySeek(document.getElementById("npWavyTrack"));

function updatePlayerChrome() {
  const track = currentTrack();
  const mini = document.getElementById("miniPlayer");
  mini.classList.toggle("is-empty", !track);

  const playSvg = audio.paused
    ? '<path d="M8 5v14l11-7z"/>'
    : '<path d="M6 19h4V5H6v14zm8-14v14h4V5h-4z"/>';
  document.getElementById("miniPlayIcon").innerHTML = playSvg;
  document.getElementById("npPlayIcon").innerHTML = playSvg;

  if (!track) return;
  document.getElementById("miniThumb").src = track.thumbnail || "";
  document.getElementById("miniTitle").textContent = track.title;
  document.getElementById("miniArtist").textContent = track.artist;

  document.getElementById("npArt").src = track.thumbnail || "";
  document.getElementById("npTitle").textContent = track.title;
  document.getElementById("npArtist").textContent = track.artist;

  const isLiked = state.likedIds.has(track.video_id);
  document.getElementById("miniLikeBtn").classList.toggle("is-active", isLiked);
  document.getElementById("npLikeBtn").classList.toggle("is-active", isLiked);
  document.getElementById("npShuffleBtn").classList.toggle("is-active", state.shuffle);
  document.getElementById("npRepeatBtn").classList.toggle("is-active", state.repeat !== "off");
}

function highlightPlayingRows() {
  const activeId = currentTrack()?.video_id;
  document.querySelectorAll(".track-row").forEach((row) => {
    row.classList.toggle("is-playing", Boolean(activeId && row.dataset.videoId === activeId));
  });
}

audio.addEventListener("play", updatePlayerChrome);
audio.addEventListener("pause", updatePlayerChrome);
audio.addEventListener("ended", playNext);
audio.addEventListener("error", () => {
  if (currentTrack()) showToast("Stream failed on current track; check network or try Next");
});

audio.addEventListener("timeupdate", () => {
  const cur = audio.currentTime || 0;
  const dur = isFinite(audio.duration) && audio.duration > 0 ? audio.duration : (currentTrack()?.duration_secs || 0);
  document.getElementById("miniElapsed").textContent = fmtTime(cur);
  document.getElementById("miniDuration").textContent = fmtTime(dur);
  document.getElementById("npElapsed").textContent = fmtTime(cur);
  document.getElementById("npDuration").textContent = fmtTime(dur);

  if (state.lyrics?.synced && state.lyrics.lines?.length > 0) {
    const ms = cur * 1000;
    let idx = -1;
    for (let i = 0; i < state.lyrics.lines.length; i++) {
      if (state.lyrics.lines[i].time_ms <= ms + 120) idx = i;
      else break;
    }
    if (idx !== state.activeLyricIndex) {
      state.activeLyricIndex = idx;
      if (state.npOpen && state.npTab === "lyrics") {
        const panel = document.getElementById("npLyricsPanel");
        panel.querySelectorAll(".lyric-line").forEach((btn, i) => {
          const active = i === idx;
          btn.classList.toggle("is-active", active);
          if (active) btn.scrollIntoView({ behavior: "smooth", block: "center" });
        });
      }
    }
  }
});

/* Rendering Helpers */
function renderTrackList(tracks, contextQueue = tracks, options = {}) {
  if (!tracks || tracks.length === 0) {
    return `<div class="state-box">No tracks here yet.</div>`;
  }
  const activeId = currentTrack()?.video_id;
  return `
    <div class="track-list">
      ${tracks
        .map((t, idx) => {
          const liked = state.likedIds.has(t.video_id);
          const isPlaying = activeId && t.video_id === activeId;
          const durStr = t.duration_text || (t.duration_secs > 0 ? fmtTime(t.duration_secs) : "");
          return `
            <div class="track-row ${isPlaying ? "is-playing" : ""}" data-video-id="${escapeHtml(t.video_id)}">
              <button type="button" class="track-play-btn" data-play-index="${idx}">
                <img class="track-thumb" src="${escapeHtml(t.thumbnail)}" alt="" loading="lazy" />
                <span class="track-info">
                  <span class="track-title">${escapeHtml(t.title)}</span>
                  <span class="track-sub">${escapeHtml(t.artist)}${t.album ? " • " + escapeHtml(t.album) : ""}</span>
                </span>
              </button>
              <div class="track-actions">
                ${durStr ? `<span class="track-dur">${escapeHtml(durStr)}</span>` : ""}
                <button type="button" class="icon-btn ${liked ? "is-active" : ""}" data-like-id="${escapeHtml(t.video_id)}" data-track-idx="${idx}" title="Like">♥</button>
                <button type="button" class="icon-btn" data-queue-idx="${idx}" title="Add to queue">+</button>
                <button type="button" class="icon-btn" data-pl-idx="${idx}" title="Add to playlist">≣</button>
                ${options.allowDeleteDownload ? `<button type="button" class="icon-btn" data-del-dl="${escapeHtml(t.video_id)}" title="Delete offline file">✕</button>` : `<button type="button" class="icon-btn" data-dl-idx="${idx}" title="Download offline">↓</button>`}
                ${options.playlistId ? `<button type="button" class="icon-btn" data-rm-pl="${escapeHtml(t.video_id)}" title="Remove from playlist">✕</button>` : ""}
              </div>
            </div>
          `;
        })
        .join("")}
    </div>
  `;
}

function bindTrackListActions(container, tracks, options = {}) {
  container.querySelectorAll("[data-play-index]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.playIndex);
      playTrack(tracks[idx], tracks, idx);
    });
  });
  container.querySelectorAll("[data-track-idx]").forEach((btn) => {
    btn.addEventListener("click", () => toggleLikeTrack(tracks[Number(btn.dataset.trackIdx)]));
  });
  container.querySelectorAll("[data-queue-idx]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const t = toStoredTrack(tracks[Number(btn.dataset.queueIdx)]);
      state.queue.push(t);
      showToast(`Added "${t.title}" to Up Next`);
      if (state.npOpen && state.npTab === "queue") renderNpQueue();
    });
  });
  container.querySelectorAll("[data-pl-idx]").forEach((btn) => {
    btn.addEventListener("click", () => openPlaylistModal(tracks[Number(btn.dataset.plIdx)]));
  });
  container.querySelectorAll("[data-dl-idx]").forEach((btn) => {
    btn.addEventListener("click", () => downloadTrackItem(tracks[Number(btn.dataset.dlIdx)]));
  });
  container.querySelectorAll("[data-del-dl]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      await invoke("delete_download", { videoId: btn.dataset.delDl });
      showToast("Offline file removed");
      renderCurrentView();
    });
  });
  if (options.playlistId) {
    container.querySelectorAll("[data-rm-pl]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        await invoke("remove_from_playlist", {
          playlistId: options.playlistId,
          videoId: btn.dataset.rmPl,
        });
        renderCurrentView();
      });
    });
  }
}

/* Views */
async function renderHome() {
  if (!state.homeSections && !state.homeLoading) {
    state.homeLoading = true;
    state.homeError = null;
    renderHomeMarkup();
    try {
      state.homeSections = await invoke("get_home");
    } catch (err) {
      state.homeError = String(err);
    } finally {
      state.homeLoading = false;
      if (state.view === "home") renderHomeMarkup();
    }
    return;
  }
  renderHomeMarkup();
}

async function renderHomeMarkup() {
  const history = await invoke("list_history", { limit: 8 }).catch(() => []);
  let html = `
    <div class="page-header">
      <h1 class="page-title">Home</h1>
      <button type="button" id="refreshHomeBtn" class="pill-btn">Refresh</button>
    </div>
  `;

  if (history.length > 0) {
    html += `
      <section class="section-block">
        <h2 class="section-title">Recently Played</h2>
        <div class="card-grid" id="recentGrid">
          ${history
            .map(
              (t, idx) => `
            <button type="button" class="media-card" data-recent-idx="${idx}">
              <img class="media-card-img" src="${escapeHtml(t.thumbnail)}" alt="" loading="lazy" />
              <span class="media-card-title">${escapeHtml(t.title)}</span>
              <span class="media-card-sub">${escapeHtml(t.artist)}</span>
            </button>
          `,
            )
            .join("")}
        </div>
      </section>
    `;
  }

  if (state.homeLoading) {
    html += `<div class="skeleton-grid">${'<div class="skeleton-card"></div>'.repeat(8)}</div>`;
  } else if (state.homeError) {
    html += `
      <div class="state-box">
        <p>Could not load YouTube Music home feed: ${escapeHtml(state.homeError)}</p>
        <button type="button" id="retryHomeBtn" class="accent-btn">Retry</button>
      </div>
    `;
  } else if (state.homeSections?.length) {
    state.homeSections.forEach((sec, sIdx) => {
      const tracks = sec.items.filter((i) => i.kind === "track");
      const cards = sec.items.filter((i) => i.kind === "card");
      html += `<section class="section-block"><h2 class="section-title">${escapeHtml(sec.title)}</h2>`;
      if (tracks.length > 0 && cards.length === 0) {
        html += `<div data-home-tracks="${sIdx}">${renderTrackList(tracks.slice(0, 8))}</div>`;
      } else {
        html += `
          <div class="card-grid">
            ${sec.items
              .map((item, iIdx) => {
                const round = item.kind === "card" && item.card_type === "artist" ? "is-round" : "";
                const sub = item.kind === "track" ? item.artist : item.subtitle;
                return `
                  <button type="button" class="media-card" data-sec="${sIdx}" data-item="${iIdx}">
                    <img class="media-card-img ${round}" src="${escapeHtml(item.thumbnail)}" alt="" loading="lazy" />
                    <span class="media-card-title">${escapeHtml(item.title)}</span>
                    <span class="media-card-sub">${escapeHtml(sub || "")}</span>
                  </button>
                `;
              })
              .join("")}
          </div>
        `;
      }
      html += `</section>`;
    });
  } else {
    html += `<div class="state-box">No sections returned. Try Search to discover music immediately.</div>`;
  }

  mainEl.innerHTML = html;

  document.getElementById("refreshHomeBtn")?.addEventListener("click", () => {
    state.homeSections = null;
    renderHome();
  });
  document.getElementById("retryHomeBtn")?.addEventListener("click", () => {
    state.homeSections = null;
    renderHome();
  });
  mainEl.querySelectorAll("[data-recent-idx]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const idx = Number(btn.dataset.recentIdx);
      playTrack(history[idx], history, idx);
    });
  });
  state.homeSections?.forEach((sec, sIdx) => {
    const trackWrap = mainEl.querySelector(`[data-home-tracks="${sIdx}"]`);
    if (trackWrap) {
      const tracks = sec.items.filter((i) => i.kind === "track").slice(0, 8);
      bindTrackListActions(trackWrap, tracks);
    }
  });
  mainEl.querySelectorAll("[data-sec]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const sec = state.homeSections[Number(btn.dataset.sec)];
      const item = sec.items[Number(btn.dataset.item)];
      if (item.kind === "track") {
        const tracks = sec.items.filter((i) => i.kind === "track");
        const start = Math.max(0, tracks.findIndex((t) => t.video_id === item.video_id));
        playTrack(item, tracks, start);
      } else {
        openCollection(item.id);
      }
    });
  });
}

function renderSearch() {
  const filters = [
    ["all", "All"],
    ["songs", "Songs"],
    ["albums", "Albums"],
    ["artists", "Artists"],
    ["playlists", "Playlists"],
    ["videos", "Videos"],
  ];

  let html = `
    <div class="page-header"><h1 class="page-title">Search</h1></div>
    <div class="search-wrap">
      <form id="searchForm" class="search-form">
        <input id="searchInput" class="search-input" type="search" aria-label="Search songs, artists, albums" placeholder="Search songs, artists, albums... (Ctrl+K)" value="${escapeHtml(state.searchQuery)}" />
        <button type="submit" class="accent-btn">Search</button>
      </form>
      <div id="suggestionsBox" class="suggestions-box hidden"></div>
    </div>
    <div class="chip-bar">
      ${filters
        .map(
          ([key, label]) => `
        <button type="button" class="chip-btn ${state.searchFilter === key ? "is-active" : ""}" data-sfilter="${key}">${label}</button>
      `,
        )
        .join("")}
    </div>
  `;

  if (state.searchLoading) {
    html += `<div class="skeleton-grid">${'<div class="skeleton-card"></div>'.repeat(6)}</div>`;
  } else if (state.searchResults) {
    const { tracks, cards } = state.searchResults;
    if (tracks.length === 0 && cards.length === 0) {
      html += `<div class="state-box">No results found for "${escapeHtml(state.searchQuery)}".</div>`;
    } else {
      if (tracks.length > 0) {
        html += `<section class="section-block"><h2 class="section-title">Songs & Videos</h2><div id="searchTracksWrap">${renderTrackList(tracks)}</div></section>`;
      }
      if (cards.length > 0) {
        html += `
          <section class="section-block">
            <h2 class="section-title">Albums, Artists & Playlists</h2>
            <div class="card-grid">
              ${cards
                .map(
                  (c, idx) => `
                <button type="button" class="media-card" data-scard="${idx}">
                  <img class="media-card-img ${c.card_type === "artist" ? "is-round" : ""}" src="${escapeHtml(c.thumbnail)}" alt="" loading="lazy" />
                  <span class="media-card-title">${escapeHtml(c.title)}</span>
                  <span class="media-card-sub">${escapeHtml(c.subtitle || c.card_type)}</span>
                </button>
              `,
                )
                .join("")}
            </div>
          </section>
        `;
      }
    }
  } else {
    html += `<div class="state-box">Type a track, artist, or album name above and press Enter.</div>`;
  }

  mainEl.innerHTML = html;

  const input = document.getElementById("searchInput");
  const sugBox = document.getElementById("suggestionsBox");
  let sugTimer = null;

  input.addEventListener("input", () => {
    state.searchQuery = input.value;
    clearTimeout(sugTimer);
    if (!input.value.trim()) {
      sugBox.classList.add("hidden");
      return;
    }
    sugTimer = setTimeout(async () => {
      try {
        const list = await invoke("search_suggestions", { query: input.value });
        if (!list.length || document.activeElement !== input) {
          sugBox.classList.add("hidden");
          return;
        }
        sugBox.innerHTML = list
          .map((s) => `<button type="button" class="suggestion-item" data-sug="${escapeHtml(s)}">${escapeHtml(s)}</button>`)
          .join("");
        sugBox.classList.remove("hidden");
        sugBox.querySelectorAll("[data-sug]").forEach((b) => {
          b.addEventListener("click", () => {
            state.searchQuery = b.dataset.sug;
            sugBox.classList.add("hidden");
            executeSearch();
          });
        });
      } catch {
        sugBox.classList.add("hidden");
      }
    }, 220);
  });

  document.getElementById("searchForm").addEventListener("submit", (e) => {
    e.preventDefault();
    sugBox.classList.add("hidden");
    state.searchQuery = input.value.trim();
    if (state.searchQuery) executeSearch();
  });

  mainEl.querySelectorAll("[data-sfilter]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.searchFilter = btn.dataset.sfilter;
      if (state.searchQuery.trim()) executeSearch();
      else renderSearch();
    });
  });

  if (state.searchResults?.tracks?.length) {
    const wrap = document.getElementById("searchTracksWrap");
    if (wrap) bindTrackListActions(wrap, state.searchResults.tracks);
  }
  mainEl.querySelectorAll("[data-scard]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const card = state.searchResults.cards[Number(btn.dataset.scard)];
      openCollection(card.id);
    });
  });
}

async function executeSearch() {
  state.searchLoading = true;
  renderSearch();
  try {
    state.searchResults = await invoke("search_music", {
      query: state.searchQuery,
      filter: state.searchFilter,
    });
  } catch (err) {
    showToast(`Search failed: ${err}`);
  } finally {
    state.searchLoading = false;
    if (state.view === "search") renderSearch();
  }
}

async function openCollection(browseId, localPlaylist = null) {
  state.view = "collection";
  updateRailActive();
  if (localPlaylist) {
    const tracks = await invoke("get_playlist_tracks", { playlistId: localPlaylist.id });
    state.collection = {
      localPlaylistId: localPlaylist.id,
      title: localPlaylist.name,
      subtitle: `${tracks.length} tracks • Local Playlist`,
      description: "",
      thumbnail: tracks[0]?.thumbnail || "",
      tracks,
      sections: [],
    };
    renderCollection();
    return;
  }

  state.collectionLoading = true;
  state.collection = null;
  renderCollection();
  try {
    state.collection = await invoke("get_collection", { browseId });
  } catch (err) {
    showToast(`Failed to open collection: ${err}`);
    state.collection = { title: "Unavailable", subtitle: String(err), description: "", thumbnail: "", tracks: [], sections: [] };
  } finally {
    state.collectionLoading = false;
    if (state.view === "collection") renderCollection();
  }
}

function renderCollection() {
  if (state.collectionLoading) {
    mainEl.innerHTML = `<div class="skeleton-grid">${'<div class="skeleton-card"></div>'.repeat(6)}</div>`;
    return;
  }
  const col = state.collection;
  if (!col) return;

  let html = `
    <div class="page-header">
      <button type="button" id="backFromCollection" class="pill-btn">← Back</button>
    </div>
    <div class="collection-hero">
      <img class="collection-art" src="${escapeHtml(col.thumbnail)}" alt="" />
      <div class="collection-meta">
        <h1>${escapeHtml(col.title)}</h1>
        <p>${escapeHtml(col.subtitle || "")}</p>
        <div class="hero-actions">
          ${col.tracks?.length ? `<button type="button" id="colPlayAllBtn" class="accent-btn">Play All</button><button type="button" id="colShuffleBtn" class="pill-btn">Shuffle</button>` : ""}
        </div>
      </div>
    </div>
    <div id="colTracksWrap">${renderTrackList(col.tracks || [], col.tracks || [], { playlistId: col.localPlaylistId })}</div>
  `;

  if (col.sections?.length) {
    col.sections.forEach((sec, sIdx) => {
      html += `
        <section class="section-block" style="margin-top:26px;">
          <h2 class="section-title">${escapeHtml(sec.title)}</h2>
          <div class="card-grid">
            ${sec.items
              .map((item, iIdx) => {
                const sub = item.kind === "track" ? item.artist : item.subtitle;
                return `
                  <button type="button" class="media-card" data-csec="${sIdx}" data-citem="${iIdx}">
                    <img class="media-card-img ${item.kind === "card" && item.card_type === "artist" ? "is-round" : ""}" src="${escapeHtml(item.thumbnail)}" alt="" loading="lazy" />
                    <span class="media-card-title">${escapeHtml(item.title)}</span>
                    <span class="media-card-sub">${escapeHtml(sub || "")}</span>
                  </button>
                `;
              })
              .join("")}
          </div>
        </section>
      `;
    });
  }

  mainEl.innerHTML = html;

  document.getElementById("backFromCollection").addEventListener("click", () => {
    state.view = state.searchResults ? "search" : "home";
    updateRailActive();
    renderCurrentView();
  });

  if (col.tracks?.length) {
    bindTrackListActions(document.getElementById("colTracksWrap"), col.tracks, {
      playlistId: col.localPlaylistId,
    });
    document.getElementById("colPlayAllBtn").addEventListener("click", () => {
      state.shuffle = false;
      playTrack(col.tracks[0], col.tracks, 0);
    });
    document.getElementById("colShuffleBtn").addEventListener("click", () => {
      state.shuffle = true;
      const start = Math.floor(Math.random() * col.tracks.length);
      playTrack(col.tracks[start], col.tracks, start);
    });
  }

  mainEl.querySelectorAll("[data-csec]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const sec = col.sections[Number(btn.dataset.csec)];
      const item = sec.items[Number(btn.dataset.citem)];
      if (item.kind === "track") {
        const tracks = sec.items.filter((i) => i.kind === "track");
        playTrack(item, tracks, Math.max(0, tracks.findIndex((t) => t.video_id === item.video_id)));
      } else {
        openCollection(item.id);
      }
    });
  });
}

async function renderLibrary() {
  const tabs = [
    ["liked", "Liked Songs"],
    ["playlists", "Playlists"],
    ["history", "History"],
  ];

  let html = `
    <div class="page-header">
      <h1 class="page-title">Library</h1>
      ${state.libraryTab === "history" ? `<button type="button" id="clearHistoryBtn" class="pill-btn">Clear History</button>` : ""}
    </div>
    <div class="chip-bar">
      ${tabs
        .map(
          ([k, l]) => `<button type="button" class="chip-btn ${state.libraryTab === k ? "is-active" : ""}" data-ltab="${k}">${l}</button>`,
        )
        .join("")}
    </div>
    <div id="libraryBody"></div>
  `;
  mainEl.innerHTML = html;

  mainEl.querySelectorAll("[data-ltab]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.libraryTab = btn.dataset.ltab;
      renderLibrary();
    });
  });

  const body = document.getElementById("libraryBody");
  if (state.libraryTab === "liked") {
    const liked = await invoke("list_liked");
    body.innerHTML = renderTrackList(liked);
    if (liked.length) bindTrackListActions(body, liked);
  } else if (state.libraryTab === "history") {
    const hist = await invoke("list_history", { limit: 100 });
    body.innerHTML = renderTrackList(hist);
    if (hist.length) bindTrackListActions(body, hist);
    document.getElementById("clearHistoryBtn")?.addEventListener("click", async () => {
      await invoke("clear_history");
      renderLibrary();
    });
  } else {
    const pls = await invoke("list_playlists");
    body.innerHTML = `
      <form id="newPlForm" class="search-form" style="max-width:420px;margin-bottom:18px;">
        <input id="newPlInput" class="search-input" type="text" aria-label="Create new playlist" placeholder="Create new playlist..." required />
        <button type="submit" class="accent-btn">Create</button>
      </form>
      ${
        pls.length === 0
          ? `<div class="state-box">No playlists yet. Create one above!</div>`
          : `<div class="card-grid">${pls
              .map(
                (p, idx) => `
              <div class="media-card">
                <button type="button" data-open-pl="${idx}" style="text-align:left;display:flex;flex-direction:column;gap:8px;">
                  <img class="media-card-img" src="${escapeHtml(p.thumbnail || "")}" alt="" />
                  <span class="media-card-title">${escapeHtml(p.name)}</span>
                  <span class="media-card-sub">${p.track_count} tracks</span>
                </button>
                <button type="button" class="pill-btn" data-del-pl="${p.id}">Delete</button>
              </div>
            `,
              )
              .join("")}</div>`
      }
    `;
    document.getElementById("newPlForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      const name = document.getElementById("newPlInput").value.trim();
      if (!name) return;
      await invoke("create_playlist", { name });
      renderLibrary();
    });
    body.querySelectorAll("[data-open-pl]").forEach((btn) => {
      btn.addEventListener("click", () => openCollection(null, pls[Number(btn.dataset.openPl)]));
    });
    body.querySelectorAll("[data-del-pl]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        await invoke("delete_playlist", { playlistId: Number(btn.dataset.delPl) });
        renderLibrary();
      });
    });
  }
}

async function renderDownloads() {
  const list = await invoke("list_downloads");
  mainEl.innerHTML = `
    <div class="page-header">
      <h1 class="page-title">Downloads</h1>
      <span class="chip-badge">${list.length} offline tracks</span>
    </div>
    <div id="dlWrap">${renderTrackList(list, list, { allowDeleteDownload: true })}</div>
  `;
  if (list.length) bindTrackListActions(document.getElementById("dlWrap"), list);
}

function renderSettings() {
  const gains = JSON.parse(state.settings.eq_gains || "[0,0,0,0,0]");
  const pureBlack = state.settings.theme_mode === "pure_black";
  const dyn = state.settings.dynamic_color === "true";
  const quality = state.settings.audio_quality || "high";

  mainEl.innerHTML = `
    <div class="page-header"><h1 class="page-title">Settings</h1></div>
    <div class="settings-grid">
      <div class="settings-card">
        <h2>Appearance & Theme</h2>
        <div class="setting-row">
          <span>Pure Black AMOLED Surface</span>
          <button type="button" id="togglePureBlack" class="chip-btn ${pureBlack ? "is-active" : ""}">${pureBlack ? "On" : "Off"}</button>
        </div>
        <div class="setting-row">
          <span>Dynamic Color from Album Art</span>
          <button type="button" id="toggleDynamicColor" class="chip-btn ${dyn ? "is-active" : ""}">${dyn ? "On" : "Off"}</button>
        </div>
      </div>

      <div class="settings-card">
        <h2>Playback & Sleep Timer</h2>
        <div class="setting-row">
          <span>Audio Quality</span>
          <div style="display:flex;gap:8px;">
            <button type="button" class="chip-btn ${quality === "high" ? "is-active" : ""}" data-qual="high">High</button>
            <button type="button" class="chip-btn ${quality === "low" ? "is-active" : ""}" data-qual="low">Data Saver</button>
          </div>
        </div>
        <div class="setting-row">
          <span>Sleep Timer</span>
          <div style="display:flex;gap:6px;flex-wrap:wrap;">
            ${[0, 15, 30, 45, 60]
              .map((m) => `<button type="button" class="chip-btn" data-sleep="${m}">${m === 0 ? "Off" : m + "m"}</button>`)
              .join("")}
          </div>
        </div>
      </div>

      <div class="settings-card">
        <h2>5-Band Equalizer</h2>
        <div class="eq-sliders">
          ${EQ_LABELS.map(
            (lbl, idx) => `
            <label class="eq-band">
              <span id="eqVal${idx}">${gains[idx] > 0 ? "+" : ""}${gains[idx]} dB</span>
              <input type="range" min="-10" max="10" step="1" value="${gains[idx] || 0}" data-eq="${idx}" />
              <span>${lbl}</span>
            </label>
          `,
          ).join("")}
        </div>
        <button type="button" id="resetEqBtn" class="pill-btn">Reset Flat</button>
      </div>

      <div class="settings-card">
        <h2>YouTube Music Account Cookie (Optional)</h2>
        <p style="margin:0;font-size:12px;color:var(--text-secondary);">Paste Cookie header from music.youtube.com if you want personalized recommendations.</p>
        <input id="cookieField" class="cookie-input" type="password" aria-label="YouTube Music Cookie" placeholder="SAPISID=...; ..." value="${escapeHtml(state.settings.yt_cookie || "")}" />
        <button type="button" id="saveCookieBtn" class="accent-btn">Save Cookie</button>
      </div>
    </div>
  `;

  document.getElementById("togglePureBlack").addEventListener("click", async () => {
    const next = state.settings.theme_mode === "pure_black" ? "dark" : "pure_black";
    await saveSetting("theme_mode", next);
    document.body.classList.toggle("pure-black", next === "pure_black");
    renderSettings();
  });

  document.getElementById("toggleDynamicColor").addEventListener("click", async () => {
    const next = state.settings.dynamic_color === "true" ? "false" : "true";
    await saveSetting("dynamic_color", next);
    if (next === "false") resetDefaultThemeColor();
    else if (currentTrack()) applyDynamicPalette(currentTrack().thumbnail, state.proxyPort, true);
    renderSettings();
  });

  mainEl.querySelectorAll("[data-qual]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      await saveSetting("audio_quality", btn.dataset.qual);
      renderSettings();
    });
  });

  mainEl.querySelectorAll("[data-sleep]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const mins = Number(btn.dataset.sleep);
      const badge = document.getElementById("sleepTimerBadge");
      if (mins === 0) {
        state.sleepTimerEnd = null;
        badge.classList.add("hidden");
        showToast("Sleep timer cancelled");
      } else {
        state.sleepTimerEnd = Date.now() + mins * 60_000;
        badge.textContent = `Sleep ${mins}m`;
        badge.classList.remove("hidden");
        showToast(`Sleep timer set for ${mins} minutes`);
      }
    });
  });

  mainEl.querySelectorAll("[data-eq]").forEach((input) => {
    input.addEventListener("input", () => {
      const idx = Number(input.dataset.eq);
      gains[idx] = Number(input.value);
      document.getElementById(`eqVal${idx}`).textContent = `${gains[idx] > 0 ? "+" : ""}${gains[idx]} dB`;
      applyEqGains(gains);
    });
    input.addEventListener("change", () => {
      saveSetting("eq_gains", JSON.stringify(gains));
    });
  });

  document.getElementById("resetEqBtn").addEventListener("click", async () => {
    const flat = [0, 0, 0, 0, 0];
    applyEqGains(flat);
    await saveSetting("eq_gains", JSON.stringify(flat));
    renderSettings();
  });

  document.getElementById("saveCookieBtn").addEventListener("click", async () => {
    const val = document.getElementById("cookieField").value.trim();
    await saveSetting("yt_cookie", val);
    state.homeSections = null;
    showToast("YouTube Music cookie saved");
  });
}

async function saveSetting(key, value) {
  state.settings[key] = value;
  await invoke("save_setting", { key, value });
}

/* Now Playing Overlay */
function openNowPlaying(tab = state.npTab) {
  state.npOpen = true;
  state.npTab = tab;
  const overlay = document.getElementById("nowPlayingOverlay");
  overlay.classList.remove("hidden");
  overlay.setAttribute("aria-hidden", "false");
  switchNpTab(tab);
  updatePlayerChrome();
}

function closeNowPlaying() {
  state.npOpen = false;
  const overlay = document.getElementById("nowPlayingOverlay");
  overlay.classList.add("hidden");
  overlay.setAttribute("aria-hidden", "true");
}

function switchNpTab(tab) {
  state.npTab = tab;
  document.getElementById("tabQueueBtn").classList.toggle("is-active", tab === "queue");
  document.getElementById("tabLyricsBtn").classList.toggle("is-active", tab === "lyrics");
  document.getElementById("npQueuePanel").classList.toggle("hidden", tab !== "queue");
  document.getElementById("npLyricsPanel").classList.toggle("hidden", tab !== "lyrics");
  if (tab === "queue") renderNpQueue();
  else renderNpLyrics();
}

function renderNpQueue() {
  const panel = document.getElementById("npQueuePanel");
  if (!state.queue.length) {
    panel.innerHTML = `<div class="state-box">Queue is empty.</div>`;
    return;
  }
  panel.innerHTML = `
    <div class="track-list">
      ${state.queue
        .map(
          (t, idx) => `
        <div class="track-row ${idx === state.queueIndex ? "is-playing" : ""}">
          <button type="button" class="track-play-btn" data-qjump="${idx}">
            <img class="track-thumb" src="${escapeHtml(t.thumbnail)}" alt="" />
            <span class="track-info">
              <span class="track-title">${escapeHtml(t.title)}</span>
              <span class="track-sub">${escapeHtml(t.artist)}</span>
            </span>
          </button>
          <div class="track-actions">
            <button type="button" class="icon-btn" data-qdel="${idx}" title="Remove">✕</button>
          </div>
        </div>
      `,
        )
        .join("")}
    </div>
  `;
  panel.querySelectorAll("[data-qjump]").forEach((b) => {
    b.addEventListener("click", () => {
      state.queueIndex = Number(b.dataset.qjump);
      startCurrentQueueTrack(false);
    });
  });
  panel.querySelectorAll("[data-qdel]").forEach((b) => {
    b.addEventListener("click", () => {
      const idx = Number(b.dataset.qdel);
      state.queue.splice(idx, 1);
      if (idx < state.queueIndex) state.queueIndex -= 1;
      else if (idx === state.queueIndex) startCurrentQueueTrack(false);
      renderNpQueue();
    });
  });
}

function renderNpLyrics() {
  const panel = document.getElementById("npLyricsPanel");
  if (state.lyricsLoading) {
    panel.innerHTML = `<div class="state-box">Fetching synced lyrics from LrcLib...</div>`;
    return;
  }
  const lyr = state.lyrics;
  if (!lyr || (!lyr.lines?.length && !lyr.plain)) {
    panel.innerHTML = `<div class="state-box">No lyrics found for this track.</div>`;
    return;
  }
  if (lyr.synced && lyr.lines.length > 0) {
    panel.innerHTML = lyr.lines
      .map(
        (line, idx) => `
      <button type="button" class="lyric-line ${idx === state.activeLyricIndex ? "is-active" : ""}" data-ltime="${line.time_ms}">
        ${escapeHtml(line.text || "♪")}
      </button>
    `,
      )
      .join("");
    panel.querySelectorAll("[data-ltime]").forEach((btn) => {
      btn.addEventListener("click", () => {
        audio.currentTime = Number(btn.dataset.ltime) / 1000;
      });
    });
    return;
  }
  panel.innerHTML = `<pre class="lyric-plain">${escapeHtml(lyr.plain || "")}</pre>`;
}

/* Playlist Modal */
async function openPlaylistModal(track) {
  state.modalTrack = toStoredTrack(track);
  const modal = document.getElementById("playlistModal");
  const listEl = document.getElementById("plModalList");
  const pls = await invoke("list_playlists");
  listEl.innerHTML = pls.length
    ? pls
        .map((p) => `<button type="button" class="pill-btn" data-pick-pl="${p.id}">${escapeHtml(p.name)} (${p.track_count})</button>`)
        .join("")
    : `<p style="font-size:13px;color:var(--text-secondary);">No playlists yet. Create one below.</p>`;
  listEl.querySelectorAll("[data-pick-pl]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      await invoke("add_to_playlist", {
        playlistId: Number(btn.dataset.pickPl),
        track: state.modalTrack,
      });
      modal.classList.add("hidden");
      showToast(`Added "${state.modalTrack.title}" to playlist`);
    });
  });
  modal.classList.remove("hidden");
}

document.getElementById("plModalClose").addEventListener("click", () => {
  document.getElementById("playlistModal").classList.add("hidden");
});
document.getElementById("plQuickCreateForm").addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = document.getElementById("plQuickName");
  const name = input.value.trim();
  if (!name || !state.modalTrack) return;
  const pl = await invoke("create_playlist", { name });
  await invoke("add_to_playlist", { playlistId: pl.id, track: state.modalTrack });
  input.value = "";
  document.getElementById("playlistModal").classList.add("hidden");
  showToast(`Created "${pl.name}" and added track`);
});

/* Navigation & Chrome Wiring */
function updateRailActive() {
  document.querySelectorAll(".rail-btn").forEach((b) => {
    b.classList.toggle("is-active", b.dataset.view === state.view);
  });
}

function renderCurrentView() {
  updateRailActive();
  if (state.view === "home") renderHome();
  else if (state.view === "search") renderSearch();
  else if (state.view === "library") renderLibrary();
  else if (state.view === "downloads") renderDownloads();
  else if (state.view === "settings") renderSettings();
  else if (state.view === "collection") renderCollection();
}

document.querySelectorAll(".rail-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.view = btn.dataset.view;
    renderCurrentView();
  });
});

document.getElementById("miniMetaBtn").addEventListener("click", () => openNowPlaying());
document.getElementById("miniExpandBtn").addEventListener("click", () => openNowPlaying());
document.getElementById("miniLyricsBtn").addEventListener("click", () => openNowPlaying("lyrics"));
document.getElementById("miniQueueBtn").addEventListener("click", () => openNowPlaying("queue"));
document.getElementById("npCloseBtn").addEventListener("click", closeNowPlaying);
document.getElementById("tabQueueBtn").addEventListener("click", () => switchNpTab("queue"));
document.getElementById("tabLyricsBtn").addEventListener("click", () => switchNpTab("lyrics"));

document.getElementById("miniPlayBtn").addEventListener("click", togglePlayPause);
document.getElementById("npPlayBtn").addEventListener("click", togglePlayPause);
document.getElementById("miniNextBtn").addEventListener("click", playNext);
document.getElementById("npNextBtn").addEventListener("click", playNext);
document.getElementById("miniPrevBtn").addEventListener("click", playPrev);
document.getElementById("npPrevBtn").addEventListener("click", playPrev);

document.getElementById("miniLikeBtn").addEventListener("click", () => {
  if (currentTrack()) toggleLikeTrack(currentTrack());
});
document.getElementById("npLikeBtn").addEventListener("click", () => {
  if (currentTrack()) toggleLikeTrack(currentTrack());
});
document.getElementById("npDownloadBtn").addEventListener("click", () => {
  if (currentTrack()) downloadTrackItem(currentTrack());
});
document.getElementById("npAddPlBtn").addEventListener("click", () => {
  if (currentTrack()) openPlaylistModal(currentTrack());
});

document.getElementById("npShuffleBtn").addEventListener("click", () => {
  state.shuffle = !state.shuffle;
  updatePlayerChrome();
});
document.getElementById("npRepeatBtn").addEventListener("click", () => {
  state.repeat = state.repeat === "off" ? "all" : state.repeat === "all" ? "one" : "off";
  showToast(`Repeat: ${state.repeat}`);
  updatePlayerChrome();
});

const volEl = document.getElementById("volumeSlider");
volEl.addEventListener("input", () => {
  audio.volume = Number(volEl.value);
});
audio.volume = Number(volEl.value);

/* Keyboard Shortcuts */
document.addEventListener("keydown", (e) => {
  const tag = document.activeElement?.tagName;
  const typing = tag === "INPUT" || tag === "TEXTAREA";
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    state.view = "search";
    closeNowPlaying();
    renderCurrentView();
    setTimeout(() => document.getElementById("searchInput")?.focus(), 20);
    return;
  }
  if (e.key === "Escape") {
    if (!document.getElementById("playlistModal").classList.contains("hidden")) {
      document.getElementById("playlistModal").classList.add("hidden");
    } else if (state.npOpen) {
      closeNowPlaying();
    }
    return;
  }
  if (typing) return;
  if (e.code === "Space") {
    e.preventDefault();
    togglePlayPause();
  } else if (e.key === "ArrowRight") {
    playNext();
  } else if (e.key === "ArrowLeft") {
    playPrev();
  } else if (e.key.toLowerCase() === "l") {
    if (currentTrack()) toggleLikeTrack(currentTrack());
  } else if (e.key.toLowerCase() === "q") {
    state.npOpen ? closeNowPlaying() : openNowPlaying("queue");
  }
});

/* Sleep timer check */
setInterval(() => {
  if (!state.sleepTimerEnd) return;
  const rem = state.sleepTimerEnd - Date.now();
  const badge = document.getElementById("sleepTimerBadge");
  if (rem <= 0) {
    state.sleepTimerEnd = null;
    badge.classList.add("hidden");
    audio.pause();
    showToast("Sleep timer paused playback");
  } else {
    badge.textContent = `Sleep ${Math.ceil(rem / 60_000)}m`;
  }
}, 5000);

/* Boot */
async function boot() {
  try {
    state.proxyPort = await invoke("get_proxy_port");
    const settings = await invoke("get_settings");
    state.settings = { ...state.settings, ...settings };
    document.body.classList.toggle("pure-black", state.settings.theme_mode === "pure_black");
    try {
      applyEqGains(JSON.parse(state.settings.eq_gains || "[0,0,0,0,0]"));
    } catch {
      // ignore invalid saved gains
    }
    const liked = await invoke("list_liked");
    state.likedIds = new Set(liked.map((t) => t.video_id));
  } catch (err) {
    showToast(`Init warning: ${err}`);
  }
  renderCurrentView();
  requestAnimationFrame(animLoop);
}

boot();
