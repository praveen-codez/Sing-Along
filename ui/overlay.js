// Draws the lyrics sent by the Rust side.
// "track" arrives when the song or its lyrics change; "clock" ~10x a second.

const { listen, emit } = window.__TAURI__.event;

const stage = document.getElementById("stage");
const info = document.getElementById("info");
const current = document.getElementById("current");
const next = document.getElementById("next");

let track = null;
// Local clock: the last reported position and when we received it.
let base = { pos: 0, at: performance.now(), playing: false };
let shownIndex = -2;
let noticeTimer = null;

function positionNow() {
  return base.playing ? base.pos + (performance.now() - base.at) : base.pos;
}

function indexAt(lines, ms) {
  // Last line that has started; -1 before the first one.
  let lo = 0, hi = lines.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (lines[mid].t <= ms) lo = mid + 1; else hi = mid;
  }
  return lo - 1;
}

function setLine(el, text, { animate = false, dim = false } = {}) {
  el.textContent = text;
  el.classList.toggle("dim", dim);
  if (animate) {
    el.classList.remove("enter");
    void el.offsetWidth; // restart the animation
    el.classList.add("enter");
  }
}

function show(visible) {
  stage.classList.toggle("hidden", !visible);
}

function onTrack(t) {
  track = t;
  shownIndex = -2;
  clearTimeout(noticeTimer);
  current.style.setProperty("--p", "0%");
  info.textContent = t.title ? `${t.title}  ·  ${t.artist}` : "";

  switch (t.status) {
    case "idle":
      // Nothing playing: stay invisible unless there is a problem to report.
      if (t.message) {
        setLine(current, "Sing-Along can't see your music", { dim: true });
        setLine(next, t.message);
      }
      show(!!t.message);
      return;
    case "ready":
      show(true);
      return; // the frame loop takes over
    case "loading":
      setLine(current, "♪", { dim: true });
      setLine(next, "Finding lyrics…");
      show(true);
      return;
    case "instrumental":
      setLine(current, "♪  instrumental  ♪", { dim: true, animate: true });
      setLine(next, "");
      show(true);
      return;
    default: {
      // not_found or error: say so briefly, then get out of the way.
      const msg = t.status === "error" ? "Couldn't reach the lyrics service" : "No synced lyrics for this song";
      setLine(current, msg, { dim: true, animate: true });
      setLine(next, "");
      show(true);
      noticeTimer = setTimeout(() => show(false), 5000);
    }
  }
}

function frame() {
  if (track && track.status === "ready" && track.lines.length) {
    const lines = track.lines;
    const pos = positionNow();
    const i = indexAt(lines, pos);

    if (i !== shownIndex) {
      shownIndex = i;
      const text = (k) => (lines[k] ? lines[k].text : "");
      if (i < 0) {
        setLine(current, "♪", { dim: true, animate: true });
        setLine(next, text(0));
      } else {
        const t = text(i);
        setLine(current, t || "♪", { dim: !t, animate: true });
        setLine(next, text(i + 1), { animate: true });
      }
    }

    // Fill the current line from left to right over its duration.
    if (i >= 0) {
      const start = lines[i].t;
      const end = lines[i + 1] ? lines[i + 1].t : start + 4000;
      const p = Math.min(1, Math.max(0, (pos - start) / Math.max(1, end - start)));
      current.style.setProperty("--p", `${(p * 100).toFixed(1)}%`);
    }
  }
  requestAnimationFrame(frame);
}

listen("track", (e) => onTrack(e.payload));
listen("clock", (e) => {
  const { position_ms, playing } = e.payload;
  const drift = Math.abs(positionNow() - position_ms);
  // Re-sync on seeks, pauses and real drift; ignore tiny jitter.
  if (playing !== base.playing || drift > 120) {
    base = { pos: position_ms, at: performance.now(), playing };
  }
});

emit("overlay-ready");
requestAnimationFrame(frame);
