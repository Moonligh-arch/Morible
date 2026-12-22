const DEFAULT_ACCENT = "#ed5564";

function rgbToHsv(r, g, b) {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const d = max - min;
  let h = 0;
  if (d !== 0) {
    if (max === rn) h = ((gn - bn) / d) % 6;
    else if (max === gn) h = (bn - rn) / d + 2;
    else h = (rn - gn) / d + 4;
    h *= 60;
    if (h < 0) h += 360;
  }
  const s = max === 0 ? 0 : d / max;
  const v = max;
  return [h, s, v];
}

function hsvToRgb(h, s, v) {
  const c = v * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = v - c;
  let r = 0, g = 0, b = 0;
  if (h < 60) [r, g, b] = [c, x, 0];
  else if (h < 120) [r, g, b] = [x, c, 0];
  else if (h < 180) [r, g, b] = [0, c, x];
  else if (h < 240) [r, g, b] = [0, x, c];
  else if (h < 300) [r, g, b] = [x, 0, c];
  else [r, g, b] = [c, 0, x];
  return [
    Math.round((r + m) * 255),
    Math.round((g + m) * 255),
    Math.round((b + m) * 255),
  ];
}

function ensureComfortableColor([r, g, b], minSat = 0.32, minVal = 0.16, maxVal = 0.54) {
  const [h, s, v] = rgbToHsv(r, g, b);
  return hsvToRgb(h, Math.max(s, minSat), Math.min(maxVal, Math.max(minVal, v)));
}

function toHex([r, g, b]) {
  return "#" + [r, g, b].map((n) => n.toString(16).padStart(2, "0")).join("");
}

export function resetDefaultThemeColor() {
  const root = document.documentElement.style;
  root.setProperty("--accent", DEFAULT_ACCENT);
  root.setProperty("--accent-soft", "rgba(237, 85, 100, 0.18)");
  root.setProperty("--np-grad-1", "rgba(96, 36, 46, 0.92)");
  root.setProperty("--np-grad-2", "rgba(54, 24, 32, 0.94)");
  root.setProperty("--np-grad-3", "rgba(16, 14, 18, 0.98)");
}

export async function applyDynamicPalette(thumbUrl, proxyPort, enabled) {
  if (!enabled || !thumbUrl || !proxyPort) {
    resetDefaultThemeColor();
    return;
  }

  try {
    const img = new Image();
    img.crossOrigin = "anonymous";
    const proxied = `http://127.0.0.1:${proxyPort}/thumb?url=${encodeURIComponent(thumbUrl)}`;
    await new Promise((resolve, reject) => {
      img.onload = resolve;
      img.onerror = reject;
      img.src = proxied;
    });

    const canvas = document.createElement("canvas");
    canvas.width = 24;
    canvas.height = 24;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.drawImage(img, 0, 0, 24, 24);
    const data = ctx.getImageData(0, 0, 24, 24).data;

    let bestVibrant = [237, 85, 100];
    let bestScore = -1;
    let sumR = 0, sumG = 0, sumB = 0, count = 0;

    for (let i = 0; i < data.length; i += 4) {
      const r = data[i], g = data[i + 1], b = data[i + 2];
      sumR += r; sumG += g; sumB += b; count++;
      const [, s, v] = rgbToHsv(r, g, b);
      const score = s * (1 - Math.abs(v - 0.62));
      if (score > bestScore) {
        bestScore = score;
        bestVibrant = [r, g, b];
      }
    }

    const avg = count ? [Math.round(sumR / count), Math.round(sumG / count), Math.round(sumB / count)] : bestVibrant;
    const [ah, as, av] = rgbToHsv(...bestVibrant);
    const accentRgb = hsvToRgb(ah, Math.max(as, 0.45), Math.max(0.78, Math.min(0.95, av + 0.2)));
    const bg1 = ensureComfortableColor(bestVibrant, 0.32, 0.18, 0.48);
    const bg2 = ensureComfortableColor(avg, 0.28, 0.14, 0.34);

    const root = document.documentElement.style;
    root.setProperty("--accent", toHex(accentRgb));
    root.setProperty("--accent-soft", `rgba(${accentRgb[0]}, ${accentRgb[1]}, ${accentRgb[2]}, 0.18)`);
    root.setProperty("--np-grad-1", `rgba(${bg1[0]}, ${bg1[1]}, ${bg1[2]}, 0.94)`);
    root.setProperty("--np-grad-2", `rgba(${bg2[0]}, ${bg2[1]}, ${bg2[2]}, 0.94)`);
    root.setProperty("--np-grad-3", "rgba(12, 11, 14, 0.98)");
  } catch {
    resetDefaultThemeColor();
  }
}
