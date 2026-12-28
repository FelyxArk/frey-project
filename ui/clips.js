"use strict";
// Editor de clipes: escolher, ajustar e enquadrar. A camera vem do Rust (clips_camera), que faz a mesma conta do video final.
(async function () {
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const $ = (id) => document.getElementById(id);
  const make = (tag, props, ...children) => { const node = Object.assign(document.createElement(tag), props); node.append(...children); return node; };
  const TAGS = { pt: "pt-BR", en: "en", es: "es", fr: "fr", ja: "ja", zh: "zh-Hans", zht: "zh-Hant", ru: "ru", ar: "ar" };
  const OUT_W = 1080, OUT_H = 1920, SRC_W = 1920, SRC_H = 1080, MIN_PANEL = 80, MIN_CROP = 120, MAX_PANELS = 8;
  const SCENES = { split: "sceneSplit", follow: "sceneFollow", full: "sceneFull" };
  const ROLES = { game: "roleGame", face: "roleFace", screen: "roleScreen" };

  const live = new URLSearchParams(location.search).get("live");
  const video = $("video");
  let data, lang = "en", at = 0, selected = 0, editing = false, dirty = true, busy = false;

  // ---- textos

  const number = (value, digits) => Number(value).toLocaleString(TAGS[lang], { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false });
  function t(key, ...args) {
    const text = window.FreyStrings[lang][key];
    return text == null ? `[[${key}]]` : text.replace(/\{(\d)\}/g, (all, n) => args[n] ?? all);
  }
  // Mensagem do Rust: "chave<separador>argumento", ou texto cru do ffmpeg.
  function tr(message) {
    const [key, ...args] = String(message).split("\u001f");
    if (!(key in window.FreyStrings[lang])) return String(message);
    return t(key, ...args.map((a) => /^\d+\.\d+$/.test(a) ? number(a, a.split(".")[1].length) : a));
  }
  function translate() {
    document.documentElement.lang = TAGS[lang];
    document.documentElement.dir = lang === "ar" ? "rtl" : "ltr";
    for (const [attribute, apply] of [["data-i18n", (n, x) => { n.textContent = x; }], ["data-i18n-aria", (n, x) => n.setAttribute("aria-label", x)], ["data-i18n-placeholder", (n, x) => { n.placeholder = x; }]]) {
      document.querySelectorAll(`[${attribute}]`).forEach((n) => apply(n, t(n.getAttribute(attribute))));
    }
  }
  function say(text, error) { $("message").textContent = text; $("message").title = text; $("message").className = error ? "is-error" : ""; }
  const fail = (error) => say(tr(error), true);

  // ---- pequenas contas

  const limit = (x, a, b) => Math.min(Math.max(x, a), b);
  const even = (x) => Math.round(x / 2) * 2;
  const copy = (x) => JSON.parse(JSON.stringify(x));
  function clock(seconds) {
    const s = Math.max(0, Math.round(seconds));
    return `${s / 3600 | 0}:${String((s / 60 | 0) % 60).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
  }

  // ---- escolhas

  const clip = () => data.clips[at];
  const choice = (c) => data.choices[c.id] ??= { start: c.start, end: c.end, vote: "" };
  let saveTimer = 0;
  function save() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => { saveTimer = 0; invoke("clips_choices", { id: live, choices: data.choices }).catch(fail); }, 150);
  }

  // ---- layout: x, y, w, h em 1080x1920; sx, sy (centro) e sw (largura) do recorte em 1920x1080

  const planAt = (c, time) => c.plans.find((p) => time < p.to) || c.plans.at(-1);
  const scene = () => planAt(clip(), video.currentTime);
  const layoutOf = (c, plan) => choice(c).layouts?.[plan.kind] || plan.layout;
  const widest = (p) => Math.min(SRC_W, SRC_H * p.w / p.h);
  const narrowest = (p) => Math.min(MIN_CROP, widest(p));
  const cropWidth = (p) => limit(p.sw, narrowest(p), widest(p));
  const panelName = (p, i) => ROLES[p.role] ? t(ROLES[p.role]) : t("roleExtra", i + 1);

  function along(path, time) {
    let x = path[0];
    for (const [t0, t1, a, b] of path[1]) {
      if (time < t1) { const u = limit((time - t0) / (t1 - t0), 0, 1); return a + (b - a) * u * u * (3 - 2 * u); }
      x = b;
    }
    return x;
  }

  function cropOf(plan, layout, i, time) {
    const p = layout.panels[i], sw = cropWidth(p), sh = sw * p.h / p.w, placed = plan.panels[i];
    let x = p.sx, y = p.sy;
    if (p.camera !== "fixed" && placed && plan.layout.panels[i].camera === p.camera) {
      x = along(placed.cx, time - plan.from) + placed.sw / 2;
      y = along(placed.cy, time - plan.from) + placed.sh / 2;
    }
    return { x: limit(x - sw / 2, 0, SRC_W - sw), y: limit(y - sh / 2, 0, SRC_H - sh), sw, sh };
  }

  const tiny = make("canvas", { width: 27, height: 48 }), tinyContext = tiny.getContext("2d");
  function draw(canvas, image, width, c, time) {
    const g = canvas.getContext("2d"), k = canvas.width / OUT_W, f = width / SRC_W, plan = planAt(c, time), layout = layoutOf(c, plan);
    g.imageSmoothingQuality = "high";
    if (layout.background === "blur") {
      tinyContext.imageSmoothingQuality = "high";
      tinyContext.drawImage(image, 656 * f, 0, 608 * f, SRC_H * f, 0, 0, 27, 48);
      g.drawImage(tiny, 0, 0, canvas.width, canvas.height);
      g.fillStyle = "rgba(0, 0, 0, .2)";
    } else g.fillStyle = layout.background;
    g.fillRect(0, 0, canvas.width, canvas.height);
    layout.panels.forEach((p, i) => {
      const r = cropOf(plan, layout, i, time);
      g.drawImage(image, r.x * f, r.y * f, r.sw * f, r.sh * f, p.x * k, p.y * k, p.w * k, p.h * k);
    });
  }
  function thumbnail(c) {
    if (c.image?.complete && c.image.naturalWidth) draw(c.button.querySelector("canvas"), c.image, c.image.naturalWidth, c, c.peak - c.base);
  }

  // ---- mudancas no layout, com desfazer

  const history = [];
  function remember() {
    const now = JSON.stringify(data.clips.map((c) => choice(c).layouts || null));
    if (history.at(-1) !== now) history.push(now);
    if (history.length > 80) history.shift();
  }
  function undo() {
    const before = history.pop();
    if (!before) return;
    JSON.parse(before).forEach((layouts, i) => {
      const c = data.clips[i], mine = choice(c);
      if (JSON.stringify(mine.layouts || null) === JSON.stringify(layouts)) return;
      if (layouts) mine.layouts = layouts; else delete mine.layouts;
      refreshCamera(c);
    });
    selected = 0;
    changed();
    say(t("edUndone"));
  }
  // O layout desta cena pronto para mudar: na primeira vez, uma copia do que esta em uso.
  function editable() {
    const plan = scene(), mine = choice(clip());
    mine.layouts ??= {};
    return mine.layouts[plan.kind] ??= copy(plan.layout);
  }
  const panels = () => layoutOf(clip(), scene()).panels;

  const requests = {};
  async function refreshCamera(c) {
    const mine = requests[c.id] = (requests[c.id] || 0) + 1;
    await new Promise((done) => setTimeout(done, 60));
    if (mine !== requests[c.id]) return;
    try {
      const plans = await invoke("clips_camera", { id: live, clip: c.id, layouts: choice(c).layouts || null });
      if (mine !== requests[c.id]) return;
      c.plans = plans;
      thumbnail(c);
      render();
    } catch (error) { fail(error); }
  }
  function changed() { render(); refreshCamera(clip()); save(); }

  // ---- modelos prontos: usam o tamanho do rosto encontrado na cena

  function readyModels(plan) {
    const face = plan.face;
    const faceIn = (x, y, w, h, room = 2.35) => {
      const height = limit((face?.h || 300) * room, 240, SRC_H);
      return { role: "face", x, y, w, h, camera: face ? "person" : "fixed", sx: face?.x || 960, sy: face?.y || 540, sw: height * w / h };
    };
    const game = (x, y, w, h) => ({ role: "game", x, y, w, h, camera: "game", sx: 960, sy: 540, sw: SRC_W });
    const screen = (y) => ({ role: "screen", x: 0, y, w: OUT_W, h: 608, camera: "fixed", sx: 960, sy: 540, sw: SRC_W });
    const layout = (...list) => ({ background: "blur", panels: list });
    return [
      ["modelAuto", null],
      ["modelGameTop", layout(game(0, 0, 1080, 1060), faceIn(0, 1060, 1080, 860))],
      ["modelFaceTop", layout(faceIn(0, 0, 1080, 860), game(0, 860, 1080, 1060))],
      ["modelScreenFace", layout(screen(0), faceIn(0, 608, 1080, 1312, 2.8))],
      ["modelFaceCorner", layout(game(0, 0, 1080, 1920), faceIn(640, 1240, 400, 400, 1.9))],
      ["modelFaceOnly", layout(faceIn(0, 0, 1080, 1920, 4))],
      ["modelGameOnly", layout(game(0, 0, 1080, 1920))],
      ["modelScreenBack", layout(screen(656))]
    ];
  }
  function useModel(layout) {
    remember();
    const mine = choice(clip()), kind = scene().kind;
    mine.layouts ??= {};
    if (layout) mine.layouts[kind] = copy(layout); else delete mine.layouts[kind];
    selected = 0;
    changed();
  }
  function icon(layout) {
    const node = (tag, attributes) => { const n = document.createElementNS("http://www.w3.org/2000/svg", tag); for (const k in attributes) n.setAttribute(k, attributes[k]); return n; };
    const svg = node("svg", { viewBox: `0 0 ${OUT_W} ${OUT_H}`, "aria-hidden": "true" });
    if (!layout) { const letter = node("text", { x: 540, y: 1180 }); letter.textContent = "A"; svg.append(letter); }
    for (const p of layout?.panels || []) svg.append(node("rect", { x: p.x + 20, y: p.y + 20, width: p.w - 40, height: p.h - 40, rx: 50, class: p.role === "face" || p.camera === "person" ? "model__person" : "model__game" }));
    return svg;
  }
  let modelsShown = "";
  function renderModels() {
    const plan = scene(), key = clip().id + plan.kind + JSON.stringify(data.saved);
    if (key === modelsShown) return;
    modelsShown = key;
    const button = (name, layout) => make("div", { className: "model" }, make("button", { className: "btn", type: "button", onclick: () => useModel(layout) }, icon(layout), make("span", { textContent: name })));
    const saved = data.saved.map((model, i) => {
      const box = button(model.name, model.layout), label = t("edDeleteModel", model.name);
      const remove = make("button", { className: "model__delete", type: "button", textContent: "×", title: label });
      remove.setAttribute("aria-label", label);
      remove.onclick = () => saveModels(data.saved.filter((_, j) => j !== i), t("edModelDeleted", model.name));
      box.append(remove);
      return box;
    });
    $("models").replaceChildren(...readyModels(plan).map(([key, layout]) => button(t(key), layout)), ...saved);
  }
  async function saveModels(saved, message) {
    try { await invoke("clips_layouts", { saved }); data.saved = saved; render(); say(message); return true; } catch (error) { fail(error); return false; }
  }

  // ---- quadros no palco 9:16

  const HANDLES = { nw: [0, 0], n: [.5, 0], ne: [1, 0], e: [1, .5], se: [1, 1], s: [.5, 1], sw: [0, 1], w: [0, .5] };
  const CURSORS = { nw: "nwse", se: "nwse", ne: "nesw", sw: "nesw", n: "ns", s: "ns", e: "ew", w: "ew" };
  const OPPOSITE = { n: "s", s: "n", e: "w", w: "e" };
  function place(node, x, y, w, h) { Object.assign(node.style, { left: `${x * 100}%`, top: `${y * 100}%`, width: `${w * 100}%`, height: `${h * 100}%` }); }
  function handle(side, inset) {
    const node = make("div", { className: "handle" }), [x, y] = HANDLES[side];
    node.dataset.side = side;
    Object.assign(node.style, { left: `${x * 100}%`, top: `${y * 100}%`, cursor: `${CURSORS[side]}-resize` });
    // Na imagem original o recorte encosta na borda: as alcas ficam do lado de dentro.
    if (inset) node.style.margin = `${y ? -13 : 1}px 0 0 ${x ? -13 : 1}px`;
    return node;
  }
  function mark(node, on, sides, inset) {
    if (on === node.classList.contains("is-on")) return;
    node.classList.toggle("is-on", on);
    node.querySelectorAll(".handle").forEach((h) => h.remove());
    if (on) node.append(...sides.map((s) => handle(s, inset)));
  }
  function renderBoxes() {
    const holder = $("boxes"), list = editing ? panels() : [];
    selected = limit(selected, 0, Math.max(0, list.length - 1));
    while (holder.children.length > list.length) holder.lastChild.remove();
    while (holder.children.length < list.length) {
      const box = make("div", { className: "box", tabIndex: 0 }, make("span"));
      const index = () => [...holder.children].indexOf(box);
      box.setAttribute("role", "group");
      box.onpointerdown = (e) => dragPanel(e, index(), e.target.dataset.side);
      box.onkeydown = panelKey;
      box.onfocus = () => { if (index() !== selected) { selected = index(); render(); } };
      box.onwheel = (e) => { e.preventDefault(); selected = index(); setZoom(cropWidth(panels()[selected]) * (e.deltaY > 0 ? 1.06 : 1 / 1.06), true); };
      holder.append(box);
    }
    list.forEach((p, i) => {
      const box = holder.children[i];
      place(box, p.x / OUT_W, p.y / OUT_H, p.w / OUT_W, p.h / OUT_H);
      box.firstChild.textContent = panelName(p, i);
      box.setAttribute("aria-label", t("edPanelAria", panelName(p, i)));
      mark(box, i === selected, Object.keys(HANDLES), false);
    });
  }
  function guides(list = []) {
    document.querySelectorAll(".guide").forEach((g) => g.remove());
    for (const [axis, at] of list) {
      const node = make("div", { className: "guide" });
      Object.assign(node.style, axis === "x" ? { left: `${at / OUT_W * 100}%`, top: 0, bottom: 0, width: "1px" } : { top: `${at / OUT_H * 100}%`, left: 0, right: 0, height: "1px" });
      $("stage").append(node);
    }
  }
  // Ima: a borda, o meio e as bordas dos outros quadros puxam o que chega perto.
  function snap(axis, points, except, reach) {
    const size = axis === "x" ? OUT_W : OUT_H, targets = [0, size / 2, size];
    panels().forEach((p, i) => { if (!except.includes(i)) targets.push(p[axis], p[axis] + (axis === "x" ? p.w : p.h)); });
    let best = null;
    for (const point of points) for (const to of targets) if (Math.abs(to - point) <= reach && (!best || Math.abs(to - point) < Math.abs(best.by))) best = { by: to - point, to };
    return best;
  }
  // Muda uma borda. A escala do conteudo fica: o quadro mostra mais ou menos imagem.
  function moveEdge(p, before, side, to) {
    const axis = "ew".includes(side) ? "x" : "y", size = axis === "x" ? "w" : "h", end = before[axis] + before[size];
    const sw0 = cropWidth(before), sh0 = sw0 * before.h / before.w;
    if ("es".includes(side)) p[size] = even(to - before[axis]);
    else { p[axis] = even(to); p[size] = even(end - to); }
    p.sw = sw0 * p.w / before.w;
    p.sw = cropWidth(p);
    const sh = p.sw * p.h / p.w;
    p.sx = limit(before.sx + (p.sw - sw0) / 2 * (side === "e" ? 1 : side === "w" ? -1 : 0), p.sw / 2, SRC_W - p.sw / 2);
    p.sy = limit(before.sy + (sh - sh0) / 2 * (side === "s" ? 1 : side === "n" ? -1 : 0), sh / 2, SRC_H - sh / 2);
  }
  function dragPanel(e, i, side) {
    if (e.button) return;
    e.preventDefault();
    e.stopPropagation();
    selected = i;
    render();
    const box = $("boxes").children[i], k = OUT_W / $("stage").clientWidth, startX = e.clientX, startY = e.clientY;
    const before = copy(panels()), first = before[i], partners = [];
    box.focus({ preventScroll: true });
    box.setPointerCapture(e.pointerId);
    // Vizinhos que dividem a mesma borda crescem e encolhem junto.
    if (side?.length === 1) {
      const vertical = "ns".includes(side), edge = { s: first.y + first.h, n: first.y, e: first.x + first.w, w: first.x }[side];
      before.forEach((p, j) => {
        const other = { s: p.y, n: p.y + p.h, e: p.x, w: p.x + p.w }[side];
        const aligned = vertical ? Math.abs(p.x - first.x) + Math.abs(p.w - first.w) : Math.abs(p.y - first.y) + Math.abs(p.h - first.h);
        if (j !== i && Math.abs(edge - other) <= 4 && aligned <= 8) partners.push(j);
      });
    }
    let moving = false;
    box.onpointermove = (m) => {
      const dx = (m.clientX - startX) * k, dy = (m.clientY - startY) * k;
      if (!moving) {
        if (Math.hypot(dx, dy) < 4 * k) return;
        remember();
        moving = true;
      }
      const list = editable().panels, p = list[i], reach = m.altKey ? 0 : 7 * k, lines = [];
      if (!side) {
        let x = first.x + dx, y = first.y + dy;
        const sx = reach && snap("x", [x, x + first.w / 2, x + first.w], [i], reach), sy = reach && snap("y", [y, y + first.h / 2, y + first.h], [i], reach);
        if (sx) { x += sx.by; lines.push(["x", sx.to]); }
        if (sy) { y += sy.by; lines.push(["y", sy.to]); }
        p.x = even(limit(x, 0, OUT_W - first.w));
        p.y = even(limit(y, 0, OUT_H - first.h));
      } else if (side.length === 1) {
        const axis = "ew".includes(side) ? "x" : "y", size = axis === "x" ? "w" : "h", far = "es".includes(side);
        let to = (far ? first[axis] + first[size] : first[axis]) + (axis === "x" ? dx : dy);
        const pull = reach && snap(axis, [to], [i, ...partners], reach);
        if (pull) { to = pull.to; lines.push([axis, to]); }
        let low = far ? first[axis] + MIN_PANEL : 0, high = far ? (axis === "x" ? OUT_W : OUT_H) : first[axis] + first[size] - MIN_PANEL;
        for (const j of partners) {
          const n = before[j];
          if (far) high = Math.min(high, n[axis] + n[size] - MIN_PANEL); else low = Math.max(low, n[axis] + MIN_PANEL);
        }
        to = even(limit(to, low, high));
        moveEdge(p, first, side, to);
        for (const j of partners) moveEdge(list[j], before[j], OPPOSITE[side], to);
      } else {
        const right = side.includes("e"), bottom = side.includes("s"), ax = right ? first.x : first.x + first.w, ay = bottom ? first.y : first.y + first.h;
        const wanted = Math.max((first.w + (right ? dx : -dx)) / first.w, (first.h + (bottom ? dy : -dy)) / first.h);
        const f = limit(wanted, Math.max(MIN_PANEL / first.w, MIN_PANEL / first.h), Math.min((right ? OUT_W - ax : ax) / first.w, (bottom ? OUT_H - ay : ay) / first.h));
        p.w = even(first.w * f);
        p.h = even(first.h * f);
        p.x = limit(right ? ax : ax - p.w, 0, OUT_W - p.w);
        p.y = limit(bottom ? ay : ay - p.h, 0, OUT_H - p.h);
      }
      guides(lines);
      changed();
    };
    box.onpointerup = box.onpointercancel = () => { box.onpointermove = box.onpointerup = box.onpointercancel = null; guides(); };
  }
  function panelKey(e) {
    const step = e.shiftKey ? 40 : 4, move = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
    if (!move && e.key !== "Delete" && e.key !== "Backspace") return;
    e.preventDefault();
    e.stopPropagation();
    if (!move) { removePanel(); return; }
    if (!e.repeat) remember();
    const p = editable().panels[selected];
    p.x = limit(p.x + move[0], 0, OUT_W - p.w);
    p.y = limit(p.y + move[1], 0, OUT_H - p.h);
    changed();
  }
  function removePanel() {
    if (panels().length < 2) { say(t("edNeedPanel")); return; }
    remember();
    editable().panels.splice(selected, 1);
    selected = 0;
    changed();
  }

  // ---- recorte na imagem original

  let zoomedAt = 0;
  function setZoom(sw, wheel) {
    const now = performance.now();
    if (wheel && now - zoomedAt > 600) remember();
    zoomedAt = now;
    const p = editable().panels[selected];
    p.sw = limit(sw, narrowest(p), widest(p));
    const sh = p.sw * p.h / p.w;
    p.sx = limit(p.sx, p.sw / 2, SRC_W - p.sw / 2);
    p.sy = limit(p.sy, sh / 2, SRC_H - sh / 2);
    changed();
  }
  function renderCrops() {
    const holder = $("crops"), plan = scene(), layout = layoutOf(clip(), plan), n = layout.panels.length;
    while (holder.children.length > n) holder.lastChild.remove();
    while (holder.children.length < n) {
      const box = make("div", { className: "box" }, make("span"));
      box.onpointerdown = (e) => dragCrop(e, [...holder.children].indexOf(box), e.target.dataset.side);
      holder.append(box);
    }
    layout.panels.forEach((p, i) => {
      const box = holder.children[i], r = cropOf(plan, layout, i, video.currentTime), name = panelName(p, i);
      place(box, r.x / SRC_W, r.y / SRC_H, r.sw / SRC_W, r.sh / SRC_H);
      if (box.firstChild.textContent !== name) box.firstChild.textContent = name;
      mark(box, i === selected, ["nw", "ne", "se", "sw"], true);
    });
  }
  function dragCrop(e, i, side) {
    if (e.button) return;
    e.preventDefault();
    selected = i;
    render();
    const box = $("crops").children[i], plan = scene(), r = cropOf(plan, layoutOf(clip(), plan), i, video.currentTime);
    const area = $("source").getBoundingClientRect(), k = SRC_W / area.width, cx = r.x + r.sw / 2, cy = r.y + r.sh / 2;
    const reach = (m) => Math.hypot((m.clientX - area.left) * k - cx, (m.clientY - area.top) * k - cy), reach0 = reach(e);
    let moving = false;
    box.setPointerCapture(e.pointerId);
    box.onpointermove = (m) => {
      const dx = (m.clientX - e.clientX) * k, dy = (m.clientY - e.clientY) * k;
      if (!moving) {
        if (Math.hypot(dx, dy) < 3 * k) return;
        remember();
        moving = true;
        video.pause();
      }
      if (side) { setZoom(r.sw * reach(m) / reach0); return; }
      const p = editable().panels[i];
      if (p.camera !== "fixed") say(t("edFixedNote"));
      Object.assign(p, { camera: "fixed", sw: r.sw, sx: limit(cx + dx, r.sw / 2, SRC_W - r.sw / 2), sy: limit(cy + dy, r.sh / 2, SRC_H - r.sh / 2) });
      changed();
    };
    box.onpointerup = box.onpointercancel = () => { box.onpointermove = null; };
  }

  // ---- lateral

  function similar(onlyApproved) {
    const kind = scene().kind;
    return data.clips.filter((c) => c !== clip() && c.plans.some((p) => p.kind === kind) && (!onlyApproved || choice(c).vote === "yes"));
  }
  const NUMBERS = [["numX", "x"], ["numY", "y"], ["numW", "w"], ["numH", "h"]];
  function render() {
    dirty = true;
    $("clipSide").hidden = editing;
    $("panelSide").hidden = !editing;
    $("tabClip").setAttribute("aria-selected", String(!editing));
    $("tabPanels").setAttribute("aria-selected", String(editing));
    renderBoxes();
    if (!editing) return;
    renderModels();
    const plan = scene(), layout = layoutOf(clip(), plan), p = layout.panels[selected];
    const add = make("button", { className: "btn btn--small", type: "button", textContent: t("edAddPanel"), disabled: layout.panels.length >= MAX_PANELS });
    add.onclick = () => {
      remember();
      const list = editable().panels;
      list.push({ role: "extra", x: 290, y: 760, w: 500, h: 400, camera: "fixed", sx: 960, sy: 540, sw: 960 });
      selected = list.length - 1;
      changed();
    };
    $("panelList").replaceChildren(...layout.panels.map((q, i) => make("button", { className: `btn btn--small${i === selected ? " is-on" : ""}`, type: "button", textContent: panelName(q, i), onclick: () => { selected = i; render(); } })), add);
    $("cropTitle").textContent = t("edCrop", panelName(p, selected));
    for (const button of $("camera").children) {
      button.classList.toggle("is-on", button.dataset.camera === p.camera);
      button.disabled = button.dataset.camera === "person" && !plan.face;
      button.title = button.disabled ? t("camNoFace") : "";
    }
    const zoom = widest(p) / cropWidth(p);
    $("zoom").value = Math.log(zoom) / Math.log(widest(p) / narrowest(p) + 1e-6) * 100;
    $("zoomValue").textContent = `${number(zoom, 1)}x`;
    for (const [id, key] of NUMBERS) if (document.activeElement !== $(id)) $(id).value = p[key];
    $("removePanel").disabled = layout.panels.length < 2;
    $("toFront").disabled = selected === layout.panels.length - 1;
    $("blurBack").classList.toggle("is-on", layout.background === "blur");
    $("colorBack").classList.toggle("is-on", layout.background !== "blur");
    if (layout.background !== "blur") $("color").value = layout.background;
    const approved = similar(true).length, all = similar(false).length;
    $("applyApproved").textContent = t("edApplyApproved", approved);
    $("applyApproved").disabled = !approved;
    $("applyAll").textContent = t("edApplyAll", all);
    $("applyAll").disabled = !all;
    $("undo").disabled = !history.length;
    $("sceneNote").textContent = t("edSceneNote", t(SCENES[plan.kind]));
  }
  function applyToOthers(onlyApproved) {
    remember();
    const plan = scene(), layout = layoutOf(clip(), plan), others = similar(onlyApproved);
    for (const c of others) { (choice(c).layouts ??= {})[plan.kind] = copy(layout); refreshCamera(c); }
    save();
    render();
    say(t("edApplied", others.length));
  }

  $("tabClip").onclick = () => { editing = false; render(); };
  $("tabPanels").onclick = () => { editing = true; render(); };
  $("applyApproved").onclick = () => applyToOthers(true);
  $("applyAll").onclick = () => applyToOthers(false);
  $("undo").onclick = undo;
  $("removePanel").onclick = removePanel;
  $("toFront").onclick = () => { remember(); const list = editable().panels; list.push(list.splice(selected, 1)[0]); selected = list.length - 1; changed(); };
  for (const button of $("camera").children) button.onclick = () => {
    const plan = scene(), r = cropOf(plan, layoutOf(clip(), plan), selected, video.currentTime);
    remember();
    const p = editable().panels[selected];
    p.sw = r.sw;
    if (button.dataset.camera === "fixed") { p.sx = r.x + r.sw / 2; p.sy = r.y + r.sh / 2; }
    p.camera = button.dataset.camera;
    changed();
  };
  $("zoom").onpointerdown = remember;
  $("zoom").oninput = () => { const p = panels()[selected], max = widest(p); setZoom(max / Math.pow(max / narrowest(p), $("zoom").value / 100)); };
  for (const [id, key] of NUMBERS) $(id).onchange = () => {
    const value = $(id).valueAsNumber, [axis, size] = key === "x" || key === "w" ? ["x", "w"] : ["y", "h"], total = axis === "x" ? OUT_W : OUT_H;
    if (!isFinite(value)) { render(); return; }
    remember();
    const p = editable().panels[selected], before = copy(p);
    if (key === axis) p[axis] = even(limit(value, 0, total - p[size]));
    else {
      const wanted = even(limit(value, MIN_PANEL, total));
      p[axis] = Math.min(before[axis], total - wanted);
      moveEdge(p, { ...before, [axis]: p[axis] }, key === "w" ? "e" : "s", p[axis] + wanted);
    }
    $(id).value = p[key];
    changed();
  };
  $("blurBack").onclick = () => { remember(); editable().background = "blur"; changed(); };
  $("colorBack").onclick = () => { remember(); editable().background = $("color").value; changed(); };
  $("color").onclick = remember;
  $("color").oninput = () => { editable().background = $("color").value; changed(); };
  function toggleSaveForm(open) { $("saveForm").hidden = !open; $("saveModel").setAttribute("aria-expanded", String(open)); if (open) $("modelName").focus(); }
  $("saveModel").onclick = () => toggleSaveForm($("saveForm").hidden);
  $("saveForm").onsubmit = async (e) => {
    e.preventDefault();
    const name = $("modelName").value.trim();
    if (!name) return;
    const layout = copy(layoutOf(clip(), scene()));
    if (await saveModels(data.saved.filter((m) => m.name !== name).concat({ name, layout }), t("edModelSaved", name))) { $("modelName").value = ""; toggleSaveForm(false); }
  };

  // ---- lista, corte e votos

  function renderList() {
    data.clips.forEach((c, i) => {
      const mine = choice(c), state = mine.vote ? ` is-${mine.vote}` : "", on = i === at ? " is-on" : "";
      c.button.className = `clip${state}${on}`;
      c.button.querySelector("small").textContent = `${clock(mine.start)} · ${t("edSeconds", Math.round(mine.end - mine.start))}`;
      c.button.querySelector(".clip__state").textContent = mine.vote === "yes" ? t("edApproved") : mine.vote === "no" ? t("edRejected") : c.score;
      c.marker.className = on.trim() || (mine.vote === "no" ? "is-no" : "");
    });
    const approved = data.clips.filter((c) => choice(c).vote === "yes").length;
    $("generate").textContent = t("edGenerate", approved);
    $("generate").disabled = !approved || busy;
    $("stop").hidden = !busy;
    $("dest").disabled = busy;
  }
  function renderTrim() {
    const c = clip(), mine = choice(c), percent = (time) => (time - c.base) / c.length * 100;
    $("gripStart").style.left = $("range").style.left = `${percent(mine.start)}%`;
    $("gripEnd").style.left = `${percent(mine.end)}%`;
    $("range").style.width = `${percent(mine.end) - percent(mine.start)}%`;
    $("timeStart").textContent = clock(mine.start);
    $("timeEnd").textContent = clock(mine.end);
    $("timeLength").textContent = t("edSeconds", number(mine.end - mine.start, 1));
  }
  function open(i, play = true) {
    at = i;
    selected = 0;
    const c = clip();
    video.src = convertFileSrc(c.video);
    video.currentTime = choice(c).start - c.base;
    if (play) video.play().catch(() => {});
    $("clipName").textContent = t("edClipScore", c.id, c.score);
    $("why").replaceChildren(...c.why.map((reason) => make("li", { textContent: tr(reason) })));
    $("speech").textContent = c.speech || t("edNoSpeech");
    renderList();
    renderTrim();
    render();
    c.button.scrollIntoView({ block: "nearest" });
  }
  function vote(value) {
    const mine = choice(clip());
    mine.vote = mine.vote === value ? "" : value;
    save();
    if (mine.vote && at < data.clips.length - 1) open(at + 1); else renderList();
  }
  function trimTo(key, time) {
    const c = clip(), mine = choice(c);
    mine[key] = key === "start" ? limit(time, c.base, mine.end - 2) : limit(time, mine.start + 2, c.base + c.length);
    renderTrim();
    renderList();
    save();
    video.currentTime = mine[key] - c.base;
  }
  for (const [id, key] of [["gripStart", "start"], ["gripEnd", "end"]]) {
    const grip = $(id);
    grip.onpointerdown = (e) => {
      e.stopPropagation();
      grip.setPointerCapture(e.pointerId);
      video.pause();
      grip.onpointermove = (m) => { const r = $("trim").getBoundingClientRect(), c = clip(); trimTo(key, c.base + (m.clientX - r.left) / r.width * c.length); };
    };
    grip.onpointerup = grip.onpointercancel = () => { grip.onpointermove = null; };
    grip.onkeydown = (e) => {
      const step = { ArrowLeft: -.5, ArrowRight: .5 }[e.key];
      if (step) { e.preventDefault(); e.stopPropagation(); trimTo(key, choice(clip())[key] + step); }
    };
  }
  $("trim").onpointerdown = (e) => {
    if (e.target.classList.contains("trim__grip")) return;
    const r = $("trim").getBoundingClientRect();
    video.currentTime = (e.clientX - r.left) / r.width * clip().length;
  };

  // ---- video

  video.ontimeupdate = () => {
    const c = clip();
    if (!video.paused && video.currentTime >= choice(c).end - c.base) { video.pause(); video.currentTime = choice(c).start - c.base; }
  };
  video.onseeked = video.onloadeddata = () => { dirty = true; };
  video.onerror = () => { if (video.getAttribute("src")) fail("err.clipsGone"); };
  video.onplay = video.onpause = () => { $("play").textContent = t(video.paused ? "edPlay" : "edPause"); };
  const toggle = () => { if (video.paused) video.play().catch(() => {}); else video.pause(); };
  $("play").onclick = (e) => { toggle(); e.currentTarget.blur(); };
  $("picture").onclick = () => { if (!editing) toggle(); };
  let sceneShown = "";
  function frame() {
    if (!data || video.readyState < 2) return;
    $("needle").style.left = `${video.currentTime / clip().length * 100}%`;
    if (!dirty && video.paused) return;
    dirty = false;
    draw($("picture"), video, video.videoWidth, clip(), video.currentTime);
    if (!editing) return;
    const now = clip().id + scene().kind;
    if (now !== sceneShown) { sceneShown = now; render(); }
    $("sourcePicture").getContext("2d").drawImage(video, 0, 0, 736, 414);
    renderCrops();
  }
  (function loop() { requestAnimationFrame(loop); frame(); }());

  document.addEventListener("keydown", (e) => {
    const key = e.key.toLowerCase();
    if (!data || e.target.matches?.("input:not([type=range])")) return;
    if ((e.ctrlKey || e.metaKey) && key === "z") { e.preventDefault(); undo(); return; }
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    if (key === " ") { e.preventDefault(); toggle(); return; }
    if (e.target.type === "range") return;
    if (key === "a" && !editing) vote("yes");
    else if (key === "r" && !editing) vote("no");
    else if (key === "arrowdown") { e.preventDefault(); open(Math.min(at + 1, data.clips.length - 1)); }
    else if (key === "arrowup") { e.preventDefault(); open(Math.max(at - 1, 0)); }
  });
  document.addEventListener("keyup", (e) => { if (e.key === " " && e.target.tagName === "BUTTON") e.preventDefault(); });
  $("approve").onclick = () => vote("yes");
  $("reject").onclick = () => vote("no");

  // ---- gerar

  function onRender(p) {
    if (p.job !== "render" || p.id !== live) return;
    busy = p.state === "running";
    renderList();
    if (p.state === "running") say(t("edRendering", p.done, p.total, Math.floor(p.percent || 0)));
    else if (p.state === "done") say(t("edDone", p.done));
    else if (p.state === "cancelled") say(t("edStopped", p.done));
    else fail(p.message);
  }
  $("generate").onclick = async () => {
    const clips = data.clips.filter((c) => choice(c).vote === "yes").map((c) => ({ id: c.id, start: choice(c).start, end: choice(c).end, layouts: choice(c).layouts || null }));
    try { await invoke("clips_render", { id: live, clips }); } catch (error) { fail(error); }
  };
  $("stop").onclick = () => invoke("clips_cancel", { job: "render" });
  $("openDir").onclick = () => invoke("clips_open_dir");
  $("dest").onclick = async () => { const path = await invoke("clips_pick_dir"); if (path) showDest(path); };
  function showDest(path) { $("dest").textContent = $("dest").title = path; }

  // ---- inicio

  function drawTimeline() {
    const canvas = $("timeline").querySelector("canvas"), g = canvas.getContext("2d"), top = Math.max(...data.curve, 1e-6), step = canvas.width / data.curve.length;
    g.fillStyle = "#59606b";
    data.curve.forEach((v, i) => { const height = v / top * 104; g.fillRect(i * step, canvas.height - height, step * .7, height); });
  }
  function start(loaded) {
    data = loaded;
    lang = window.FreyStrings[loaded.language] ? loaded.language : "en";
    translate();
    $("title").textContent = $("title").title = data.title;
    $("subtitle").textContent = [t("edSummary", clock(data.duration), data.clips.length), t(data.has_chat ? "edKeys" : "edNoChat")].join(" · ");
    showDest(data.dest);
    data.clips.forEach((c, i) => {
      c.button = make("button", { type: "button", onclick: () => { open(i); c.button.blur(); } }, make("canvas", { width: 88, height: 156 }), make("span", {}, make("b", { textContent: t("edClip", c.id) }), make("small")), make("span", { className: "clip__state" }));
      c.marker = make("button", { type: "button", title: t("edClip", c.id), onclick: () => { open(i); c.marker.blur(); } });
      c.marker.setAttribute("aria-label", c.marker.title);
      Object.assign(c.marker.style, { left: `${c.start / data.duration * 100}%`, width: `${(c.end - c.start) / data.duration * 100}%` });
      $("list").append(c.button);
      $("timeline").append(c.marker);
      c.image = new Image();
      c.image.onload = () => thumbnail(c);
      c.image.src = convertFileSrc(c.photo);
    });
    drawTimeline();
    open(0, false);
    if (data.render) onRender(data.render);
  }

  await listen("clips", (e) => { if (data) onRender(e.payload); });
  // O painel pediu outra live: troca so depois de gravar a ultima mudanca desta.
  await listen("clips-open", async (e) => {
    if (e.payload === live) return;
    if (saveTimer) { clearTimeout(saveTimer); await invoke("clips_choices", { id: live, choices: data.choices }).catch(() => {}); }
    location.search = `?live=${encodeURIComponent(e.payload)}`;
  });
  try { start(await invoke("clips_data", { id: live })); } catch (error) { translate(); fail(typeof error === "string" ? error : String(error)); }
}());
