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
// Word <span>s of the line on screen and which one is being sung.
let wordEls = [];
let activeWord = -2;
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

// Shows a lyric line as one <span> per word so each can fill on its own.
function setWords(line, { animate = true } = {}) {
  current.replaceChildren();
  wordEls = line.words.map((w) => {
    const span = document.createElement("span");
    span.className = "w";
    span.textContent = w.text;
    current.appendChild(span);
    return span;
  });
  activeWord = -2;
  current.classList.remove("dim");
  if (animate) {
    current.classList.remove("enter");
    void current.offsetWidth;
    current.classList.add("enter");
  }
}

function setLine(el, text, { animate = false, dim = false } = {}) {
  if (el === current) wordEls = [];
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
        const line = lines[i];
        if (line.words.length) {
          setWords(line);
          // Without real word timings a word-by-word sweep would only be a
          // guess and drift from the singing, so light the whole line at once.
          if (!line.synced) lightWholeLine();
        }
        else setLine(current, "♪", { dim: true, animate: true });
        setLine(next, text(i + 1), { animate: true });
      }
    }

    if (i >= 0 && wordEls.length && lines[i].synced) fillWords(lines[i], pos);
  }
  requestAnimationFrame(frame);
}

function lightWholeLine() {
  wordEls.forEach((el) => el.style.setProperty("--p", "100%"));
}

// Colours the words that have been sung and sweeps through the one being
// sung, using each word's own start time. Only the active word changes
// between frames, so this stays cheap.
function fillWords(line, pos) {
  const words = line.words;
  let k = -1;
  while (k + 1 < words.length && words[k + 1].t <= pos) k++;

  if (k !== activeWord) {
    wordEls.forEach((el, j) => {
      el.classList.toggle("sung", j < k);
      el.classList.toggle("active", j === k);
      if (j !== k) el.style.setProperty("--p", j < k ? "100%" : "0%");
    });
    activeWord = k;
  }
  if (k >= 0) {
    const start = words[k].t;
    const end = k + 1 < words.length ? words[k + 1].t : Math.max(line.end, start + 1);
    const p = Math.min(1, Math.max(0, (pos - start) / Math.max(1, end - start)));
    wordEls[k].style.setProperty("--p", `${(p * 100).toFixed(1)}%`);
  }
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
