// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 DVS-code
/* GTA6Lens phone page.
 *
 * About 60 times a second the page sends one message to /pose (see
 * gta6lens/rig.py read_message): where the phone looks, where it is (AR
 * phones), CAR VIEW or FREECAM, the Car View, zoom, the sticks and the
 * settings that shape the camera. Everything is sent as current state, so a
 * dropped message changes nothing. One-shot commands (recenter, save) ride
 * along as ev: [number, name]; the number changes once per command.
 */
(function () {
  const $ = (id) => document.getElementById(id);
  const store = {
    get(k, d) { try { const v = localStorage.getItem("hl_" + k); return v === null ? d : JSON.parse(v); } catch (e) { return d; } },
    set(k, v) { try { localStorage.setItem("hl_" + k, JSON.stringify(v)); } catch (e) {} },
  };

  // Car View presets in the carousel's order (ids are this phone's saved choice).
  const PRESETS = [
    { id: 1, name: "PASSENGER", view: "passenger" },
    { id: 5, name: "DRIVER", view: "driver" },
    { id: 2, name: "WINDOW", view: "window" },
    { id: 3, name: "BUMPER", view: "bumper" },
    { id: 4, name: "WHEEL", view: "wheel" },
    { id: 6, name: "GAP", view: "gap" },          // behind the car, wide lens
  ];
  // Each Car View preset keeps its own zoom; GAP starts on the widest lens
  // the game camera accepts (0.5x = 120 degrees), the Insta360 look.
  const PRESET_DEFAULT_ZOOM = { 6: 0.5 };

  let cfg = null, ws = null, pc = null;
  // The session token from /pair. The PC refuses everything else without it,
  // so every same-origin request carries it.
  let hlToken = "";
  const rawFetch = window.fetch.bind(window);
  window.fetch = (url, opts) => {
    if (typeof url === "string" && url.startsWith("/") && hlToken) {
      opts = Object.assign({}, opts);
      opts.headers = Object.assign({}, opts.headers || {}, { "X-HL-Token": hlToken });
    }
    return rawFetch(url, opts).then((r) => {
      if (r.status === 401 && hlToken && typeof url === "string" && url.startsWith("/")) pairingExpired();
      return r;
    });
  };
  // GTA6Lens restarted on the PC: its new code means pairing again.
  function pairingExpired() {
    if (pairingExpired.done) return;
    pairingExpired.done = true;
    store.set("code", "");
    location.href = location.pathname + "?expired=1";
  }
  let freecam = store.get("freecam", false);
  let preset = store.get("preset", 1);
  let adjust = store.get("adjust", true);
  let zoomFactor = 1.0;                       // 0.5x .. 3x, 1x = native
  const opts = Object.assign(
    { run: false, steadycam: false, drone: false, ignoreGround: false,
      motionFx: false, walkingFx: false, fovBase: 70, moveScale: 1.5, zoomRail: true,
      // 1.2: Controls, Lens and Recording settings
      floatStick: false, lookMode: "motion", lookSens: 0.25, lookInvert: false,
      grid: false, recHold: false, smoothVideo: false,
      // 1.3: Free Zoom and Stabilization
      freeZoom: false, level: false, stab: "off", handheld: "off" },
    store.get("opts", {}));

  // the latest one-shot command; numbered from a random start so a reloaded
  // page never repeats the number of the PC's last command
  let ev = null, evN = Math.floor(Math.random() * 1e9);
  const pad = [0, 0];       // x (right +), forward (+)
  let lift = 0;             // HEIGHT (up +)
  let stickDirty = false;

  function toast(msg) {
    const t = $("toast"); t.textContent = msg; t.classList.add("show");
    clearTimeout(t._h); t._h = setTimeout(() => t.classList.remove("show"), 1500);
  }
  const presetName = (id) => (PRESETS.find((p) => p.id === id) || PRESETS[0]).name;

  // ---------------- zoom ----------------
  const maxZoom = () => (opts.freeZoom ? 8 : 3);
  // GAP can zoom out past the game's 120 degree limit (the camera DLL
  // rejects wider FOVs): below 0.5x the PC sends a wider slice of the game
  // picture, from the 9:16 portrait slice out to the full 16:9 frame, which
  // the phone shows letterboxed. Steps, because each one restarts capture.
  const WIDE_STEPS = [
    { f: 0.5, a: null }, { f: 0.38, a: [3, 4] }, { f: 0.28, a: [1, 1] },
    { f: 0.21, a: [4, 3] }, { f: 0.16, a: [16, 9] },
  ];
  const wideAllowed = () => !freecam && preset === 6 && window.innerHeight >= window.innerWidth;
  let wideSent = "null";
  function requestWide(aspect) {
    const want = JSON.stringify(aspect);
    clearTimeout(requestWide._t);
    requestWide._t = setTimeout(() => {
      if (want === wideSent) return;
      wideSent = want;
      expectStreamChange();
      fetch("/viewport", { method: "POST", headers: { "Content-Type": "application/json" },
                           body: JSON.stringify({ wide: aspect }) }).catch(() => {});
    }, 400);
  }
  function setZoom(f, show) {
    zoomFactor = Math.max(wideAllowed() ? 0.16 : 0.5, Math.min(maxZoom(), f));
    let wide = null;
    if (zoomFactor < 0.5) {
      const step = WIDE_STEPS.reduce((b, s) => Math.abs(s.f - zoomFactor) < Math.abs(b.f - zoomFactor) ? s : b);
      zoomFactor = step.f; wide = step.a;
    }
    requestWide(wide);
    if (!freecam && typeof zoomFor !== "undefined") { zoomFor[preset] = zoomFactor; store.set("zoomFor", zoomFor); }
    const label = (zoomFactor < 0.5 ? zoomFactor.toFixed(2) : zoomFactor.toFixed(1)) + "×";
    $("zoomLabel").textContent = label; $("optZoomV").textContent = label;
    $("optZoom").min = wideAllowed() ? 0.16 : 0.5;
    $("optZoom").max = maxZoom();
    $("optZoom").value = zoomFactor;
    renderZoomRail();
    if (show) {
      const r = $("reticle"); r.classList.add("show");
      clearTimeout(r._h); r._h = setTimeout(() => r.classList.remove("show"), 900);
    }
  }

  // ---------------- on-screen zoom slider ----------------
  // A vertical slider beside the picture (Car View: right, Freecam: left),
  // log scale so 1x sits in a sensible place: top 3x, bottom 0.5x (GAP's
  // wide steps below that too). Double-tap goes back to 1x.
  const railMin = () => (wideAllowed() ? 0.16 : 0.5);
  const railPos = (f) => Math.log(f / railMin()) / Math.log(maxZoom() / railMin());
  function renderZoomRail() {
    const rail = $("zoomRail");
    if (!rail) return;
    const t = Math.max(0, Math.min(1, railPos(Math.max(railMin(), zoomFactor))));
    rail.style.setProperty("--t", t.toFixed(4));
  }
  function bindZoomRail() {
    const rail = $("zoomRail"), track = rail.querySelector(".track");
    let dragging = false;
    const fromY = (y) => {
      const r = track.getBoundingClientRect();
      const t = Math.max(0, Math.min(1, (r.bottom - y) / r.height));
      setZoom(railMin() * Math.pow(maxZoom() / railMin(), t), true);
    };
    rail.addEventListener("pointerdown", (e) => {
      dragging = true; rail.classList.add("drag"); rail.setPointerCapture(e.pointerId); fromY(e.clientY);
      e.preventDefault();
    });
    rail.addEventListener("pointermove", (e) => { if (dragging) fromY(e.clientY); });
    const end = () => { dragging = false; rail.classList.remove("drag"); };
    rail.addEventListener("pointerup", end);
    rail.addEventListener("pointercancel", end);
    rail.addEventListener("dblclick", () => { setZoom(1, true); toast("Zoom 1.0×"); });
    renderZoomRail();
  }

  // ---------------- Lock (cinematic / dolly) ----------------
  // Freezes the camera in all six directions in any view: moving or
  // turning the phone (AR position included) no longer moves it, while the
  // stick and HEIGHT still do, so a stick push is a straight dolly / slider
  // move. Static Gap Cam does the same for GAP on its own.
  let lockLook = null, lockPos = null;
  // Touch look (... > Controls > Look): a drag on the picture turns the
  // camera on top of the phone's motion ("Phone + drag"), or instead of it
  // ("Touch only", for no room to move or a steady pan). Degrees.
  let lookOff = [0, 0];
  function currentLook(p) {
    const touchOnly = opts.lookMode === "touch";
    const base = touchOnly ? [0, 0, 0] : (p.tracking ? p.euler : [0, 0, 0]);
    return opts.lookMode === "motion" ? base.slice() : [base[0] + lookOff[0], base[1] + lookOff[1], base[2]];
  }
  const scaledPosition = (p) => p.position && p.position.map((v) => Math.round(v * opts.moveScale * 1000) / 1000);
  function setLock(on) {
    if (on) {
      const p = window.HLTracking.getPose();
      lockLook = currentLook(p);
      lookOff = [0, 0];                  // later drags turn the locked camera from here
      lockPos = scaledPosition(p) || null;
    } else lockLook = lockPos = null;
    renderLock();
  }
  function renderLock() {
    renderGap();                     // also places the Lock button and zoom slider
  }

  // ---------------- Gap Cam (Settings > Gap Cam) ----------------
  // Static: GAP holds the look it had when switched on (saved on this phone)
  // instead of following the phone; the sticks still move it. Dynamic: the
  // PC widens the lens with the car's speed.
  const gapPrefs = Object.assign({ static: false, dynamic: false, look: null, start: 100, out: 0.3 },
                                 store.get("gap", {}));
  let gapInfo = null;                          // the PC's live Dynamic Gap Cam zoom
  const gapStaticActive = () => gapPrefs.static && !freecam && preset === 6;
  function gapSave() { store.set("gap", gapPrefs); renderGap(); }
  function gapFreeze() {
    const p = window.HLTracking.getPose();
    gapPrefs.look = p.tracking ? p.euler.slice() : [0, 0, 0];
  }
  function renderGap() {
    $("swGapStatic").classList.toggle("on", gapPrefs.static);
    $("gapMore").classList.toggle("hidden", !gapPrefs.static);
    $("swGapDynamic").classList.toggle("on", gapPrefs.dynamic);
    $("gapLockRow").classList.toggle("hidden", !gapPrefs.static);
    $("gapDynMore").classList.toggle("hidden", !gapPrefs.dynamic);
    $("gapStart").value = gapPrefs.start; $("gapStartV").textContent = `${gapPrefs.start} mph`;
    $("gapOut").value = gapPrefs.out; $("gapOutV").textContent = `${(+gapPrefs.out).toFixed(2)}× at 250 mph`;
    const live = vidOn || camOwned === true;
    $("btnLock").classList.toggle("hidden", !live || gapStaticActive());
    $("btnLock").classList.toggle("on", !!lockLook);
    $("btnKey").classList.toggle("hidden", !live || !synthOn);
    ["btnLock", "btnKey", "zoomRail"].forEach((id) => $(id).classList.toggle("left", freecam));
    $("zoomRail").classList.toggle("hidden", !live || !opts.zoomRail);
    const locked = !!lockLook && !gapStaticActive();
    $("gapBadge").classList.toggle("hidden", !live || !(gapStaticActive() || locked));
    if (locked) { $("gapBadgeText").textContent = "LOCKED · TAP TO RE-AIM"; return; }
    let text = "STATIC";
    if (gapPrefs.dynamic) text += gapInfo && gapInfo.zoom ? ` · AUTO ${gapInfo.zoom.toFixed(2)}×` : " · AUTO";
    $("gapBadgeText").textContent = text;
  }
  function bindGap() {
    $("swGapStatic").onclick = () => {
      gapPrefs.static = !gapPrefs.static;
      // freeze now in GAP; otherwise wherever it points when GAP is picked
      if (gapPrefs.static) { if (gapStaticActive()) gapFreeze(); else gapPrefs.look = null; }
      gapSave();
      toast(gapPrefs.static ? (preset === 6 && !freecam ? "GAP locked in place" : "Static Gap Cam on · pick GAP")
                            : "GAP follows the phone again");
    };
    $("swGapDynamic").onclick = () => {
      gapPrefs.dynamic = !gapPrefs.dynamic; gapSave();
      if (gapPrefs.dynamic && !freecam && preset === 6) setZoom(1, false);   // 1.0x parked, as designed
      toast(gapPrefs.dynamic ? "Dynamic Gap Cam on · zooms out with speed" : "Dynamic Gap Cam off");
    };
    const slider = (id, key, parse) => $(id).addEventListener("input", (e) => {
      const v = parse(e.target.value);
      if (Number.isFinite(v)) { gapPrefs[key] = v; gapSave(); }
    });
    slider("gapStart", "start", (v) => parseInt(v, 10));
    slider("gapOut", "out", (v) => Math.round(parseFloat(v) * 100) / 100);
    // lock again where the phone points, without switching Static off and on
    const relock = () => {
      if (!gapStaticActive()) { toast("Pick Car View › GAP first"); return; }
      gapFreeze(); gapSave(); toast("GAP locked here");
    };
    $("gapLock").onclick = relock;
    $("gapBadge").onclick = () => {
      if (lockLook && !gapStaticActive()) { setLock(true); toast("Locked here"); return; }
      relock();
    };
    renderGap();
  }

  // ---------------- messages to the PC ----------------
  function message() {
    const p = window.HLTracking.getPose();
    const frozen = gapStaticActive();
    if (frozen && !gapPrefs.look) { gapFreeze(); store.set("gap", gapPrefs); }
    return {
      // Static Gap Cam: the held look stands in for the phone, which may be
      // lying on the desk (so it also counts as live). Lock does the same in
      // any view (AR position still moves it: dolly by walking).
      look: withTouchLook(frozen ? (gapPrefs.look || [0, 0, 0]) : lockLook, p),
      live: frozen || !!lockLook || opts.lookMode === "touch" || p.tracking,
      // AR only: metres moved since recenter (x right, y up, +z toward you),
      // times the Movement Scale; Lock holds the position it had too
      pos: frozen || opts.lookMode === "touch" ? null : lockLook ? lockPos : scaledPosition(p),
      mode: freecam ? "free" : "car",
      view: (PRESETS.find((x) => x.id === preset) || PRESETS[0]).view,
      zoom: Math.max(0.5, zoomFactor),
      lens: opts.fovBase,                  // degrees at 1x (Field of View)
      stick: adjust || freecam ? [pad[0], lift, pad[1]] : [0, 0, 0],
      opts: { run: !!opts.run, steady: !!opts.steadycam, drone: !!opts.drone, fly: !!opts.ignoreGround,
              motion: !!opts.motionFx, walk: !!opts.walkingFx, level: !!opts.level,
              smooth: opts.stab, handheld: opts.handheld },
      gap: frozen && gapPrefs.dynamic ? { start: gapPrefs.start, out: gapPrefs.out } : null,
      ev,
    };
  }
  function withTouchLook(held, p) {
    if (!held) return currentLook(p);
    return opts.lookMode === "motion" ? held : [held[0] + lookOff[0], held[1] + lookOff[1], held[2]];
  }
  function sendSample() {
    if (ws && ws.readyState === 1) ws.send(JSON.stringify(message()));
  }
  function command(name) {
    evN = (evN + 1) >>> 0;
    ev = [evN, name];
    sendSample();
  }
  function flushStick() {
    if (!stickDirty) return;
    stickDirty = false;
    sendSample();
  }

  // ---------------- pairing ----------------
  async function doPair() {
    const code = $("codeInput").value.trim().toUpperCase().replace(/-/g, "");
    $("pairErr").textContent = "";
    if (code.length < 4) { $("pairErr").textContent = "Enter the code from GTA6Lens on your PC."; return; }
    $("pairBtn").disabled = true;
    try {
      const r = await fetch("/pair?code=" + encodeURIComponent(code)).then((x) => x.json());
      if (!r.ok) {
        $("pairErr").textContent = "That code doesn't match the one GTA6Lens shows now. It changes " +
          "every time you press Start: scan the newest QR code, or type the code shown under it.";
        return;
      }
      store.set("code", code);
      hlToken = r.token || "";
      await startSession();
    } catch (e) {
      $("pairErr").textContent = "Can't reach the PC. Is this phone on the same Wi-Fi?";
    } finally { $("pairBtn").disabled = false; }
  }

  async function startSession() {
    $("pair").classList.add("hidden");
    $("live").classList.remove("hidden");
    if (cfg) { $("setPcName").textContent = cfg.pcName || "This PC"; $("setHubId").textContent = cfg.hubId || "—"; $("setGame").textContent = cfg.game || "Grand Theft Auto VI"; }
    buildPresets();
    applyView(false);
    renderOptions();
    // In the iPhone app ARKit supplies rotation and position: no motion prompt.
    const ok = window.HLTracking.native ? true
      : await (window._orientP || window.HLTracking.enableOrientation());
    if (window._xrP) {
      const ar = await window._xrP;
      phoneReport(ar ? "ar-started" : "ar-failed", ar ? null : window.HLTracking.xrError);
      if (!ar) toast("Position tracking unavailable · rotation only");
    } else if (!ok) toast("Allow Motion & Orientation Access in Safari settings");
    window.HLTracking.recenter();
    reportViewport();
    sendQuality();
    window.addEventListener("resize", () => {
      clearTimeout(reportViewport._t); reportViewport._t = setTimeout(reportViewport, 600);
    });
    startWhep();
    openPoseWs();
    setInterval(() => { flushStick(); sendSample(); }, 1000 / 60);
    statsLoop();
    healthLoop();
  }

  // The PC crops the live view (and so recordings) to this screen's shape,
  // on the GPU, before encoding.
  // Settings > Recording Quality (live view + recordings bitrate)
  let recQuality = store.get("recQuality", "standard");
  function sendQuality() {
    document.querySelectorAll("#recQuality button").forEach((b) => b.classList.toggle("on", b.dataset.v === recQuality));
    fetch("/viewport", { method: "POST", headers: { "Content-Type": "application/json" },
                         body: JSON.stringify({ quality: recQuality }) }).catch(() => {});
  }
  function bindQuality() {
    document.querySelectorAll("#recQuality button").forEach((b) => (b.onclick = () => {
      if (b.dataset.v === recQuality) return;
      recQuality = b.dataset.v; store.set("recQuality", recQuality);
      if (!recording) expectStreamChange();
      sendQuality();
      toast(recording ? "Quality changes after this recording" : `Recording quality: ${b.textContent}`);
    }));
    document.querySelectorAll("#recQuality button").forEach((b) => b.classList.toggle("on", b.dataset.v === recQuality));
  }

  function reportViewport() {
    // Only the orientation matters (9:16 portrait / 16:9 landscape).
    const portrait = window.innerHeight >= window.innerWidth;
    setZoom(zoomFactor, false);            // GAP's wide slice is portrait-only
    if (reportViewport._sent === portrait) return;
    reportViewport._sent = portrait;
    expectStreamChange();
    fetch("/viewport", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ width: Math.round(window.innerWidth), height: Math.round(window.innerHeight) }),
    }).catch(() => {});
  }

  // ---------------- status pill + waiting state ----------------
  let fps = 0, rtt = 0, vidOn = false, frames = 0, framesAt = 0, recording = false, recAt = 0;
  let camOwned = null;      // PC reports the game camera is ours (null = unknown)
  let synthOn = false;      // the PC's Synthesizer is in use: show the Key button
  let camWait = null;       // why the game camera is held back (a mission camera, a cutscene...)
  function fmtTime(s) { const m = Math.floor(s / 60); return m + ":" + String(Math.floor(s % 60)).padStart(2, "0"); }
  // The PC restarts its capture for a rotation or a GAP wide step; the old
  // WebRTC session then just stops sending and would only time out after
  // seconds on a frozen frame. Its restart counter tells us to reconnect now.
  let streamGen = null, fastHealthUntil = 0, switching = false;

  function expectStreamChange() { fastHealthUntil = Date.now() + 8000; }
  async function healthLoop() {
    try {
      const h = await fetch("/health").then((r) => r.json());
      camOwned = !!(h.companionLinked && h.pipelineActive);
      camModule = h.cameraModule || null;
      camWait = h.cameraWait || null;
      if (!!h.synth !== synthOn) { synthOn = !!h.synth; renderGap(); }
      if (h.streamGen != null) {
        if (streamGen != null && h.streamGen !== streamGen) {
          switching = true; vidOn = false; renderStatus();
          clearTimeout(whepOnce._noFrames);    // a restart is not a failed stream
          if (pc) { try { pc.close(); } catch (e) {} }
          setTimeout(startWhep, 700);        // let the new stream reach the media server
        }
        streamGen = h.streamGen;
      }
      // REC follows the PC's real state (a recording can end on its own)
      if (typeof h.recording === "boolean" && h.recording !== recording) {
        recording = h.recording;
        recAt = recording ? (recAt || Date.now()) : 0;
        $("btnRecord").classList.toggle("on", recording);
        renderStatus();
      }
      gapInfo = h.gap || null;
      renderGap();
      if (gapStaticActive() && gapPrefs.dynamic) fastHealthUntil = Math.max(fastHealthUntil, Date.now() + 600);
    } catch (e) { camOwned = null; }
    setTimeout(healthLoop, Date.now() < fastHealthUntil ? 300 : 2000);
  }
  function renderStatus() {
    const st = $("status");
    const motion = window.HLTracking.isLive();
    st.classList.toggle("rec", recording);
    st.querySelector(".led").classList.toggle("off", !(ws && ws.readyState === 1) || !motion);
    let text = "Waiting for GTA VI";
    if (vidOn) text = camOwned === false ? "Connecting to the game…" : `${fps} FPS · ${rtt} ms`;
    else if (switching) text = "Switching view…";
    else if (camOwned) text = "Starting Live View…";
    if (!motion && ws && ws.readyState === 1 && opts.lookMode !== "touch") text = "Motion off · tap here for help";
    else if (vidOn && camModule === "no response") text = "Camera control paused · in-game link lost";
    else if (vidOn && camWait) text = "Camera waiting · " + camWait;
    else if (window.HLTracking.xrActive && !window.HLTracking.positionOk && vidOn)
      text = "AR tracking limited · point at the room";
    if (recording) text = "REC " + fmtTime((Date.now() - recAt) / 1000) + (vidOn ? ` · ${fps} FPS` : "");
    $("statusText").textContent = text;
    $("setVideo").textContent = vidOn ? `${fps} FPS · ${rtt} ms` : "Waiting";
    const connected = ws && ws.readyState === 1;
    $("pcDot").classList.toggle("off", !connected);
    $("pcState").textContent = connected ? "PC Receiving Camera Data" : "Not Connected";
    $("waiting").classList.toggle("hidden", vidOn || camOwned === true);
    applyView(false);
    renderGap();
    if (typeof renderV12 === "function") renderV12();
  }
  async function statsLoop() {
    if (pc && vidOn) {
      try {
        const stats = await pc.getStats();
        stats.forEach((s) => {
          if (s.type === "inbound-rtp" && s.kind === "video") {
            const now = performance.now();
            if (framesAt && now - framesAt > 400) {
              fps = Math.max(0, Math.round((s.framesDecoded - frames) / ((now - framesAt) / 1000)));
              frames = s.framesDecoded; framesAt = now;
            } else if (!framesAt) { frames = s.framesDecoded; framesAt = now; }
          }
          if (s.type === "candidate-pair" && s.state === "succeeded" && typeof s.currentRoundTripTime === "number")
            rtt = Math.round(s.currentRoundTripTime * 1000);
        });
      } catch (e) {}
    }
    renderStatus();
    setTimeout(statsLoop, 500);
  }

  // ---------------- WHEP live view ----------------
  let whepBusy = false;
  let reportedAt = 0;
  // Tell the PC what the player saw, for the self-test report: the codec
  // negotiated, packets/frames received and decoded, and the decoder used.
  async function phoneReport(event, error) {
    const info = { event, error: error ? String(error).slice(0, 200) : undefined,
                   video: { w: $("video").videoWidth, h: $("video").videoHeight,
                            ready: $("video").readyState } };
    try {
      if (pc) {
        info.ice = pc.iceConnectionState; info.conn = pc.connectionState;
        const stats = await pc.getStats(), codecs = {};
        stats.forEach((s) => { if (s.type === "codec") codecs[s.id] = s; });
        stats.forEach((s) => {
          if (s.type === "inbound-rtp" && s.kind === "video") {
            const c = codecs[s.codecId] || {};
            Object.assign(info, { codec: c.mimeType, fmtp: c.sdpFmtpLine,
              packets: s.packetsReceived, frames: s.framesReceived,
              decoded: s.framesDecoded, keyframes: s.keyFramesDecoded,
              dropped: s.framesDropped, decoder: s.decoderImplementation,
              size: s.frameWidth ? `${s.frameWidth}x${s.frameHeight}` : undefined });
          }
        });
      }
    } catch (e) {}
    try {
      await fetch("/phonelog", { method: "POST", headers: { "Content-Type": "application/json" },
                                 body: JSON.stringify(info) });
    } catch (e) {}
  }
  // Settings > Live View > Smooth Video: hold ~0.15 s of video so uneven
  // Wi-Fi delivery plays back evenly (less stutter, a little more delay).
  function applySmoothVideo() {
    if (!pc) return;
    pc.getReceivers().forEach((r) => {
      if (!r.track || r.track.kind !== "video") return;
      try { r.jitterBufferTarget = opts.smoothVideo ? 150 : null; } catch (e) {}
      try { r.playoutDelayHint = opts.smoothVideo ? 0.15 : 0; } catch (e) {}
    });
  }
  async function startWhep() {
    if (whepBusy) return;
    whepBusy = true;
    try {
      for (;;) {
        try { await whepOnce(); return; } catch (e) {
          console.warn("WHEP", e);
          if (Date.now() - reportedAt > 30000) { reportedAt = Date.now(); phoneReport("whep-error", e); }
        }
        await new Promise((r) => setTimeout(r, 1500));
      }
    } finally { whepBusy = false; }
  }
  function iceGathered(p) {
    if (p.iceGatheringState === "complete") return Promise.resolve();
    return new Promise((res) => {
      const to = setTimeout(res, 1500);
      p.onicegatheringstatechange = () => { if (p.iceGatheringState === "complete") { clearTimeout(to); res(); } };
    });
  }
  async function whepOnce() {
    if (pc) { try { pc.close(); } catch (e) {} }
    pc = new RTCPeerConnection({ iceServers: [] });
    pc.addTransceiver("video", { direction: "recvonly" });
    pc.addTransceiver("audio", { direction: "recvonly" });
    pc.ontrack = (e) => {
      const v = $("video");
      // Live only once a frame has actually decoded, not at negotiation.
      // No picture within 8 s: ask the PC for its other capture path.
      clearTimeout(whepOnce._noFrames);
      whepOnce._noFrames = setTimeout(async () => {
        if (vidOn) return;
        await phoneReport("no-picture");
        fetch("/livefail", { method: "POST" }).catch(() => {});
      }, 8000);
      v.onloadeddata = () => {
        clearTimeout(whepOnce._noFrames);
        vidOn = true; switching = false; framesAt = 0; renderStatus();
        setTimeout(() => phoneReport("playing"), 2000);
      };
      if (v.srcObject !== e.streams[0]) { v.srcObject = e.streams[0]; v.play().catch(() => {}); }
      applySmoothVideo();
    };
    const mine = pc;
    pc.onconnectionstatechange = () => {
      // The PC restarts the stream on rotation or after a capture fallback;
      // any drop reconnects (once per connection).
      if (mine !== pc || mine._retrying) return;
      if (["failed", "disconnected", "closed"].includes(mine.connectionState)) {
        mine._retrying = true;
        vidOn = false; renderStatus();
        setTimeout(startWhep, 1000);
      }
    };
    await pc.setLocalDescription(await pc.createOffer());
    await iceGathered(pc);
    const ctl = new AbortController();
    const to = setTimeout(() => ctl.abort(), 6000);
    let res;
    try {
      res = await fetch(cfg.whepUrl, { method: "POST", headers: { "Content-Type": "application/sdp" },
                                       body: pc.localDescription.sdp, signal: ctl.signal });
    } finally { clearTimeout(to); }
    if (!res.ok) throw new Error("WHEP " + res.status);
    await pc.setRemoteDescription({ type: "answer", sdp: await res.text() });
  }

  // ---------------- pose socket ----------------
  function openPoseWs() {
    ws = new WebSocket(cfg.poseWs + "?t=" + encodeURIComponent(hlToken));
    ws.onopen = () => { sendSample(); renderStatus(); };
    ws.onclose = () => { renderStatus(); setTimeout(openPoseWs, 1500); };
  }

  // ---------------- CAR VIEW / FREECAM ----------------
  function applyView(changed) {
    // The camera controls show once GTA6Lens holds the game camera,
    // whether or not the picture has arrived yet.
    const live = vidOn || camOwned === true;
    $("tabCar").classList.toggle("active", !freecam);
    $("tabFree").classList.toggle("active", freecam);
    $("carControls").classList.toggle("hidden", !live || freecam || !adjust);
    const rowWasHidden = $("carRow").classList.contains("hidden");
    $("carRow").classList.toggle("hidden", !live || freecam);
    // the carousel can only be centred once it has a layout
    if (rowWasHidden && live && !freecam) requestAnimationFrame(centerPreset);
    $("freeControls").classList.toggle("hidden", !live || !freecam);
    $("runBadge").classList.toggle("hidden", !live || !freecam || !opts.run);
    $("btnAdjust").classList.toggle("off", !adjust);
    if (typeof renderLock === "function") renderLock();
    if (changed) {
      resetSticks();
      store.set("freecam", freecam);
      sendSample();
      if (freecam) setZoom(1, false); else applyPresetZoom(false);
      window.HLTracking.recenter();
      requestAnimationFrame(centerPreset);
    }
  }
  function setFreecam(on) { if (on !== freecam) { freecam = on; applyView(true); renderLock(); } }

  // ---------------- preset carousel ----------------
  function buildPresets() {
    const track = $("presetTrack"); track.innerHTML = "";
    PRESETS.forEach((p) => {
      const b = document.createElement("button");
      b.className = "preset"; b.textContent = p.name; b.dataset.id = p.id;
      b.onclick = () => selectPreset(p.id);
      track.appendChild(b);
    });
    // swipe the carousel to step presets
    let sx = null;
    $("presetRow").addEventListener("touchstart", (e) => { sx = e.touches[0].clientX; }, { passive: true });
    $("presetRow").addEventListener("touchend", (e) => {
      if (sx === null) return;
      const dx = e.changedTouches[0].clientX - sx; sx = null;
      if (Math.abs(dx) < 40) return;
      const i = PRESETS.findIndex((p) => p.id === preset);
      const j = Math.max(0, Math.min(PRESETS.length - 1, i + (dx < 0 ? 1 : -1)));
      if (j !== i) selectPreset(PRESETS[j].id);
    });
    window.addEventListener("resize", centerPreset);
    markPreset();
  }
  function markPreset() {
    [...$("presetTrack").children].forEach((b) => b.classList.toggle("active", +b.dataset.id === preset));
    $("saveName").textContent = presetName(preset);
    requestAnimationFrame(centerPreset);
  }
  function centerPreset() {
    const active = $("presetTrack").querySelector(".preset.active");
    if (!active || !active.offsetWidth) return;
    // centre the active preset on the screen, like the iOS carousel
    const center = window.innerWidth / 2;
    $("presetTrack").style.transform =
      `translateX(${center - (active.offsetLeft + active.offsetWidth / 2)}px)`;
  }
  function selectPreset(id) {
    if (id === preset) return;
    zoomFor[preset] = zoomFactor;
    preset = id; store.set("preset", id);
    resetSticks();
    sendSample();
    markPreset();
    applyPresetZoom();
    renderGap();
  }
  const zoomFor = store.get("zoomFor", {});
  function applyPresetZoom(show = true) {
    if (freecam) return;
    setZoom(zoomFor[preset] ?? PRESET_DEFAULT_ZOOM[preset] ?? 1, show);
  }

  // ---------------- spring-return sticks ----------------
  function resetSticks() {
    pad[0] = 0; pad[1] = 0; lift = 0;
    document.querySelectorAll(".pad .knob").forEach((k) => { k.style.transform = "translate(-50%,-50%)"; });
    document.querySelectorAll(".height .knob").forEach((k) => { k.style.top = "50%"; });
    stickDirty = true; flushStick();
  }
  function bindPad(el) {
    const knob = el.querySelector(".knob");
    let id = null, cx = 0, cy = 0;
    const R = () => el.clientWidth * 0.31;
    const set = (x, y) => {
      let dx = x - cx, dy = y - cy;
      const r = R(), d = Math.hypot(dx, dy);
      if (d > r) { dx *= r / d; dy *= r / d; }
      knob.style.transform = `translate(calc(-50% + ${dx}px), calc(-50% + ${dy}px))`;
      pad[0] = dx / r; pad[1] = -dy / r; stickDirty = true;
    };
    el.addEventListener("pointerdown", (e) => {
      id = e.pointerId; el.setPointerCapture(id); el.classList.add("drag");
      const b = el.getBoundingClientRect(); cx = b.left + b.width / 2; cy = b.top + b.height / 2;
      set(e.clientX, e.clientY);
    });
    el.addEventListener("pointermove", (e) => { if (e.pointerId === id) set(e.clientX, e.clientY); });
    const end = (e) => {
      if (e.pointerId !== id) return;
      id = null; el.classList.remove("drag");
      knob.style.transform = "translate(-50%,-50%)";
      pad[0] = 0; pad[1] = 0; stickDirty = true; flushStick();
    };
    el.addEventListener("pointerup", end); el.addEventListener("pointercancel", end);
  }
  function bindHeight(el) {
    const track = el.querySelector(".track"), knob = el.querySelector(".knob");
    let id = null;
    const set = (y) => {
      const b = track.getBoundingClientRect();
      const travel = (b.height - knob.offsetHeight) / 2;
      const dy = Math.max(-travel, Math.min(travel, y - (b.top + b.height / 2)));
      knob.style.top = `calc(50% + ${dy}px)`;
      lift = -dy / travel; stickDirty = true;
    };
    el.addEventListener("pointerdown", (e) => {
      id = e.pointerId; el.setPointerCapture(id); el.classList.add("drag"); set(e.clientY);
    });
    el.addEventListener("pointermove", (e) => { if (e.pointerId === id) set(e.clientY); });
    const end = (e) => {
      if (e.pointerId !== id) return;
      id = null; el.classList.remove("drag"); knob.style.top = "50%";
      lift = 0; stickDirty = true; flushStick();
    };
    el.addEventListener("pointerup", end); el.addEventListener("pointercancel", end);
  }

  // ---------------- pinch zoom on the live view ----------------
  function bindPinch() {
    const touches = new Map();
    let base = null;
    const v = $("live");
    const spread = () => { const [a, b] = [...touches.values()]; return Math.hypot(a.x - b.x, a.y - b.y); };
    v.addEventListener("pointerdown", (e) => {
      if (e.target !== $("video") && e.target !== $("waiting") && e.target !== v) return;
      touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (touches.size === 2) base = { d: spread(), z: zoomFactor };
    });
    v.addEventListener("pointermove", (e) => {
      if (!touches.has(e.pointerId)) return;
      const prev = touches.get(e.pointerId);
      touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (touches.size === 2 && base) setZoom(base.z * spread() / base.d, true);
      else if (touches.size === 1 && opts.lookMode !== "motion") {
        // drag right / up = look right / up (Invert flips it)
        const k = Number(opts.lookSens) * (opts.lookInvert ? -1 : 1);
        lookOff[1] -= (e.clientX - prev.x) * k;
        lookOff[0] = Math.max(-80, Math.min(80, lookOff[0] - (e.clientY - prev.y) * k));
      }
    });
    const end = (e) => { touches.delete(e.pointerId); if (touches.size < 2) base = null; };
    v.addEventListener("pointerup", end); v.addEventListener("pointercancel", end);
    // double-tap the view resets to 1x
    let last = 0;
    $("video").addEventListener("click", () => {
      const now = Date.now(); if (now - last < 300) setZoom(1, true); last = now;
    });
  }

  // ---------------- sheets ----------------
  function openSheet(id) { $(id).classList.add("show"); }
  function closeSheets() { document.querySelectorAll(".scrim.show").forEach((s) => s.classList.remove("show")); }
  // ---------------- AR position tracking (Android Chrome + ARCore) ----------------
  let xrOk = false;
  function renderTracking() {
    // Android Chrome (WebXR) or the iPhone app (ARKit; always on, no switch)
    const ar = xrOk || window.HLTracking.native;
    $("arGroup").classList.toggle("hidden", !ar);
    $("arSec").classList.toggle("hidden", !ar);
    $("arRow").classList.toggle("hidden", !xrOk);
    $("swAR").classList.toggle("on", window.HLTracking.xrActive);
    $("setTracking").textContent = window.HLTracking.xrActive ? "Position + rotation (AR)" : "Rotation only";
  }
  async function toggleAR() {
    if (window.HLTracking.xrActive) {
      opts.ar = false; store.set("opts", opts);
      await window.HLTracking.stopXR();
    } else {
      opts.ar = true; store.set("opts", opts);
      const ok = await window.HLTracking.startXR(document.body);   // this tap allows it
      phoneReport(ok ? "ar-started" : "ar-failed", ok ? null : window.HLTracking.xrError);
      if (!ok) toast("AR unavailable: " + (window.HLTracking.xrError || "unknown"));
    }
    renderTracking();
  }
  window.HLTracking.onXRChange = (on) => {
    // The AR and motion-sensor headings differ: start both afresh, like a
    // recenter, so the game camera doesn't jump sideways.
    window.HLTracking.recenter();
    command("recenter");
    renderTracking();
    if (!on) toast(window.HLTracking.native ? "Tracking paused"
                                            : "Position tracking stopped · turn it on in ⋯");
  };

  function renderOptions() {
    document.querySelectorAll("#options .sw").forEach((s) => s.classList.toggle("on", !!opts[s.dataset.opt]));
    $("runBadge").classList.toggle("hidden", !vidOn || !freecam || !opts.run);
  }
  function setOption(key, on) {
    opts[key] = on; store.set("opts", opts); renderOptions();
    sendSample();
    if (key === "zoomRail") renderLock();
    else if (key === "grid" || key === "lookInvert") renderV12();
    else if (key === "freeZoom") setZoom(zoomFactor, false);
    else if (key === "level") toast(on ? "Level Horizon on" : "Level Horizon off");
  }
  async function loadRecordings() {
    const list = $("recList");
    list.innerHTML = '<div class="empty">Loading…</div>';
    try {
      const r = await fetch("/recordings").then((x) => x.json());
      if (!r.recordings || !r.recordings.length) {
        list.innerHTML = '<div class="empty">No recordings yet. Tap the red button to record.</div>';
        return;
      }
      list.innerHTML = "";
      r.recordings.forEach((rec) => {
        const a = document.createElement("a");
        a.className = "rec";
        a.href = "/recordings/" + encodeURIComponent(rec.name) + "?t=" + encodeURIComponent(hlToken);
        a.setAttribute("download", rec.name);
        const when = new Date(rec.modified * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });
        a.innerHTML = `<span class="n"></span><span class="m">${rec.sizeMb} MB</span>`;
        a.querySelector(".n").textContent = when;
        list.appendChild(a);
      });
    } catch (e) { list.innerHTML = '<div class="empty">Couldn\'t reach the PC.</div>'; }
  }

  // ---------------- wire up ----------------
  // ---------------- 1.2 settings: Controls, Grid, Record button, Live View ----------------
  let camModule = null;                      // the camera module in the game: ok / no response / off
  function renderV12() {
    document.querySelectorAll("#optStick button").forEach((b) => b.classList.toggle("on", (b.dataset.v === "float") === !!opts.floatStick));
    document.querySelectorAll("#optLook button").forEach((b) => b.classList.toggle("on", b.dataset.v === opts.lookMode));
    document.querySelectorAll("#recMode button").forEach((b) => b.classList.toggle("on", (b.dataset.v === "hold") === !!opts.recHold));
    document.querySelectorAll("#optStab button").forEach((b) => b.classList.toggle("on", b.dataset.v === opts.stab));
    document.querySelectorAll("#optHandheld button").forEach((b) => b.classList.toggle("on", b.dataset.v === opts.handheld));
    $("lookMore").classList.toggle("hidden", opts.lookMode === "motion");
    $("optLookSens").value = opts.lookSens;
    $("optLookSensV").textContent = Number(opts.lookSens).toFixed(2) + "°";
    $("swSmooth").classList.toggle("on", !!opts.smoothVideo);
    const live = vidOn || camOwned === true;
    $("stickZone").classList.toggle("hidden", !live || !opts.floatStick);
    ["padCar", "padFree"].forEach((id) => {
      const el = $(id);
      el.classList.toggle("floating", !!opts.floatStick);
      if (!opts.floatStick) { el.style.left = el.style.top = el.style.bottom = ""; el.classList.remove("show"); }
    });
    $("grid").classList.toggle("hidden", !opts.grid || !vidOn);
    placeGrid();
  }
  function saveOpt(key, value) { opts[key] = value; store.set("opts", opts); renderV12(); }
  // the grid covers the picture itself, not the black bars around it
  function placeGrid() {
    const v = $("video"), g = $("grid");
    if (g.classList.contains("hidden")) return;
    const r = v.getBoundingClientRect();
    const vw = v.videoWidth || 9, vh = v.videoHeight || 16;
    const s = Math.min(r.width / vw, r.height / vh);
    const w = vw * s, h = vh * s;
    Object.assign(g.style, { left: `${r.left + (r.width - w) / 2}px`, top: `${r.top + (r.height - h) / 2}px`,
                             width: `${w}px`, height: `${h}px` });
  }
  // Floating joystick (... > Controls > Joystick): the stick appears where
  // the thumb lands in the lower left of the screen, centred on it.
  function bindStickZone() {
    const zone = $("stickZone");
    let id = null, cx = 0, cy = 0, el = null, knob = null;
    const R = () => el.clientWidth * 0.31;
    const set = (x, y) => {
      let dx = x - cx, dy = y - cy;
      const r = R(), d = Math.hypot(dx, dy);
      if (d > r) { dx *= r / d; dy *= r / d; }
      knob.style.transform = `translate(calc(-50% + ${dx}px), calc(-50% + ${dy}px))`;
      pad[0] = dx / r; pad[1] = -dy / r; stickDirty = true;
    };
    zone.addEventListener("pointerdown", (e) => {
      if (id !== null) return;
      id = e.pointerId;
      try { zone.setPointerCapture(id); } catch (err) {}
      el = freecam ? $("padFree") : $("padCar"); knob = el.querySelector(".knob");
      cx = e.clientX; cy = e.clientY;
      Object.assign(el.style, { left: `${cx - el.offsetWidth / 2}px`, top: `${cy - el.offsetHeight / 2}px`, bottom: "auto" });
      el.classList.add("show", "drag");
      set(cx, cy);
    });
    zone.addEventListener("pointermove", (e) => { if (e.pointerId === id) set(e.clientX, e.clientY); });
    const end = (e) => {
      if (e.pointerId !== id) return;
      id = null;
      knob.style.transform = "translate(-50%,-50%)";
      el.classList.remove("show", "drag");
      pad[0] = 0; pad[1] = 0; stickDirty = true; flushStick();
    };
    zone.addEventListener("pointerup", end); zone.addEventListener("pointercancel", end);
  }
  function bindV12() {
    document.querySelectorAll("#optStick button").forEach((b) => (b.onclick = () => {
      resetSticks(); saveOpt("floatStick", b.dataset.v === "float");
      toast(opts.floatStick ? "Floating joystick: touch the lower left to steer" : "Fixed joystick");
    }));
    document.querySelectorAll("#optLook button").forEach((b) => (b.onclick = () => {
      lookOff = [0, 0]; saveOpt("lookMode", b.dataset.v);
      toast({ motion: "Look with the phone", drag: "Look with the phone, drag the picture to turn",
              touch: "Touch only: drag the picture to look" }[opts.lookMode]);
    }));
    $("optLookSens").addEventListener("input", (e) => {
      const v = parseFloat(e.target.value); if (Number.isFinite(v)) saveOpt("lookSens", v);
    });
    document.querySelectorAll("#recMode button").forEach((b) => (b.onclick = () => saveOpt("recHold", b.dataset.v === "hold")));
    document.querySelectorAll("#optStab button").forEach((b) => (b.onclick = () => {
      saveOpt("stab", b.dataset.v);
      toast({ off: "Smoothing off", standard: "Smoothing: Standard", cinematic: "Smoothing: Cinematic" }[opts.stab]);
    }));
    document.querySelectorAll("#optHandheld button").forEach((b) => (b.onclick = () => {
      saveOpt("handheld", b.dataset.v);
      toast({ off: "Handheld feel off", subtle: "Handheld feel: Subtle", strong: "Handheld feel: Strong" }[opts.handheld]);
    }));
    $("swSmooth").onclick = () => { saveOpt("smoothVideo", !opts.smoothVideo); applySmoothVideo();
      toast(opts.smoothVideo ? "Smooth video on (about 0.15 s more delay)" : "Smooth video off"); };
    $("setRestartLive").onclick = async () => {
      expectStreamChange();
      try {
        await fetch("/viewport", { method: "POST", headers: { "Content-Type": "application/json" },
                                   body: JSON.stringify({ restart: true }) });
        toast("Restarting the live view…");
      } catch (e) { toast("Can't reach the PC"); }
    };
    // Motion help: tap the status pill while motion is off
    $("status").addEventListener("click", async () => {
      if (window.HLTracking.isLive() || opts.lookMode === "touch") return;
      const ok = await window.HLTracking.enableOrientation();
      window.HLTracking.rearm();
      toast(ok ? "Motion: turn on Location, and allow motion sensors for this site" : "Allow Motion & Orientation access for this site");
    });
    // Android sometimes stops sending motion: subscribe again when it goes quiet
    setInterval(() => {
      const T = window.HLTracking;
      if (document.visibilityState !== "visible" || T.xrActive || T.native || !T._on) return;
      if (T.motionAge() > 2 && performance.now() - (T.rearmedAt || 0) > 3000) T.rearm();
    }, 1000);
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "visible" && window.HLTracking._on && !window.HLTracking.native) window.HLTracking.rearm();
    });
    window.addEventListener("resize", placeGrid);
    $("video").addEventListener("loadedmetadata", placeGrid);
    // this page belongs on the phone
    if (!/Android|iPhone|iPad|iPod|Mobile/i.test(navigator.userAgent)) $("pairPcNote").classList.remove("hidden");
    bindStickZone();
    renderV12();
  }

  window.addEventListener("DOMContentLoaded", async () => {
    try { cfg = await fetch("/config.json").then((r) => r.json()); } catch (e) {}
    document.body.classList.toggle("plain", !store.get("glass", true));
    $("swGlass").classList.toggle("on", store.get("glass", true));

    // iOS only grants motion access from inside a tap: ask on the pair tap.
    const askOrient = () => {
      if (!window._orientP && !window.HLTracking.native)
        window._orientP = window.HLTracking.enableOrientation().then((ok) => { if (!ok) window._orientP = null; return ok; });
    };
    $("pairBtn").addEventListener("pointerdown", askOrient);
    $("pairBtn").addEventListener("click", askOrient, true);
    // Android: Chrome starts AR only from a tap, so start it on this one
    // (pairing finishes afterwards). Off if the player turned it off.
    $("pairBtn").addEventListener("click", () => {
      if (xrOk && opts.ar !== false && !window._xrP)
        window._xrP = window.HLTracking.startXR(document.body);
    }, true);
    window.HLTracking.xrSupported().then((ok) => { xrOk = ok; renderTracking(); });
    $("swAR").onclick = toggleAR;
    $("pairBtn").onclick = doPair;
    $("codeInput").addEventListener("keydown", (e) => { if (e.key === "Enter") doPair(); });
    const urlCode = new URLSearchParams(location.search).get("code") || store.get("code", "");
    if (new URLSearchParams(location.search).get("expired"))
      $("pairErr").textContent = "GTA6Lens restarted on the PC. Scan its new QR code to reconnect.";
    if (urlCode) { $("codeInput").value = urlCode.toUpperCase(); $("pairBtn").textContent = "Tap to Start"; }

    $("tabCar").onclick = () => setFreecam(false);
    $("tabFree").onclick = () => setFreecam(true);
    $("btnAdjust").onclick = () => {
      adjust = !adjust; store.set("adjust", adjust);
      if (!adjust) resetSticks();
      applyView(false);
    };
    $("btnSave").onclick = () => {
      resetSticks();
      command("save");
      const b = $("btnSave"); b.classList.add("flash"); setTimeout(() => b.classList.remove("flash"), 500);
      toast("Saved " + presetName(preset).charAt(0) + presetName(preset).slice(1).toLowerCase());
    };
    $("btnRecenter").onclick = () => {
      window.HLTracking.recenter();
      resetSticks();
      command("recenter");
      if (gapStaticActive()) {
        // straight ahead over the car, keeping the tilt it had
        gapPrefs.look = [(gapPrefs.look || [0])[0] || 0, 0, 0]; gapSave();
        toast("Static GAP pointed straight ahead");
        return;
      }
      lookOff = [0, 0];
      if (lockLook) {
        lockLook = [lockLook[0] || 0, 0, 0]; renderLock();
        toast("Locked · pointed straight ahead");
        return;
      }
      toast(freecam ? "Recentered" : "Recentered · unsaved framing reset");
    };
    $("runBadge").onclick = () => { setOption("run", false); toast("Run off"); };

    let recBusy = false;
    // Settings > Recording > Record Button: Tap (start / stop) or Hold
    // (records while held, Snapchat style)
    let holdStart = null;
    $("btnRecord").addEventListener("pointerdown", () => {
      if (opts.recHold && !recording && !recBusy) holdStart = toggleRecord();
    });
    const holdEnd = async () => {
      if (!opts.recHold || !holdStart) return;
      const started = holdStart; holdStart = null;
      await started;
      if (recording) toggleRecord();
    };
    $("btnRecord").addEventListener("pointerup", holdEnd);
    $("btnRecord").addEventListener("pointercancel", holdEnd);
    $("btnRecord").addEventListener("pointerleave", holdEnd);
    $("btnRecord").onclick = () => { if (!opts.recHold) toggleRecord(); };
    const toggleRecord = async () => {
      if (recBusy) return; recBusy = true;
      try {
        const r = await fetch("/record", { method: "POST" }).then((x) => x.json());
        if (!r.ok) { toast("Recording unavailable"); return; }
        recording = !!r.recording; recAt = Date.now();
        $("btnRecord").classList.toggle("on", recording);
        toast(recording ? "Recording on the PC" : "Saved to Recordings on the PC");
        renderStatus();
      } catch (e) { toast("Recording unavailable"); }
      finally { recBusy = false; }
    };

    $("btnSettings").onclick = () => openSheet("settings");
    $("btnGrid").onclick = () => openSheet("options");
    $("btnGallery").onclick = () => { openSheet("gallery"); loadRecordings(); };
    document.querySelectorAll("[data-close]").forEach((b) => (b.onclick = closeSheets));
    document.querySelectorAll(".scrim").forEach((s) =>
      s.addEventListener("click", (e) => { if (e.target === s) closeSheets(); }));
    document.querySelectorAll("#options .sw").forEach((s) =>
      (s.onclick = () => setOption(s.dataset.opt, !opts[s.dataset.opt])));
    $("optZoom").addEventListener("input", (e) => setZoom(parseFloat(e.target.value), false));
    const renderSliders = () => {
      $("optFov").value = opts.fovBase; $("optFovV").textContent = Math.round(opts.fovBase) + "°";
      $("optMove").value = opts.moveScale; $("optMoveV").textContent = Number(opts.moveScale).toFixed(2) + "×";
    };
    $("optFov").addEventListener("input", (e) => {
      opts.fovBase = Math.max(50, Math.min(100, parseFloat(e.target.value) || 70));
      store.set("opts", opts); renderSliders();
    });
    $("optMove").addEventListener("input", (e) => {
      opts.moveScale = Math.max(0.25, Math.min(5, parseFloat(e.target.value) || 1.5));
      store.set("opts", opts); renderSliders();
    });
    renderSliders();
    $("swGlass").onclick = () => {
      const on = !$("swGlass").classList.contains("on");
      $("swGlass").classList.toggle("on", on); store.set("glass", on);
      document.body.classList.toggle("plain", !on);
    };
    // In the iPhone app, pairing again means scanning a QR code in the app.
    const toApp = (cmd) => window.HLTracking.bridge.postMessage({ cmd });
    $("setPairAgain").onclick = () => {
      store.set("code", "");
      if (window.HLTracking.native) toApp("scan"); else location.href = location.pathname;
    };
    $("setForget").onclick = () => {
      if (!confirm("Forget this PC? You'll need to pair again from GTA6Lens.")) return;
      try { Object.keys(localStorage).filter((k) => k.startsWith("hl_")).forEach((k) => localStorage.removeItem(k)); } catch (e) {}
      if (window.HLTracking.native) toApp("forget"); else location.href = location.pathname;
    };

    bindPad($("padFree")); bindPad($("padCar"));
    bindHeight($("heightFree")); bindHeight($("heightCar"));
    bindPinch();
    bindGap();
    bindZoomRail();
    bindQuality();
    bindV12();
    // Hide button (Settings > Appearance)
    const renderHide = () => {
      const on = store.get("hideBtn", false);
      $("swHideBtn").classList.toggle("on", on);
      $("btnHide").classList.toggle("hidden", !on);
      if (!on) $("live").classList.remove("clean");
    };
    $("swHideBtn").onclick = () => {
      store.set("hideBtn", !store.get("hideBtn", false)); renderHide();
      toast(store.get("hideBtn", false) ? "Hide button added (top left)" : "Hide button removed");
    };
    $("btnHide").onclick = () => {
      const clean = $("live").classList.toggle("clean");
      $("btnHide").setAttribute("aria-label", clean ? "Show controls" : "Hide controls");
      if (clean) { resetSticks(); }
    };
    renderHide();
    $("btnKey").onclick = () => {
      command("key");
      toast("Key added on the PC");
    };
    $("btnLock").onclick = () => {
      setLock(!lockLook);
      toast(lockLook ? "Locked in place · only the stick and HEIGHT move it" : "Unlocked · follows the phone");
    };
    if (freecam) setZoom(1, false); else applyPresetZoom(false);
  });
})();
