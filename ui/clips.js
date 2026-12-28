"use strict";
// Editor de clipes: escolher, ajustar e enquadrar. A camera vem do Rust (clips_camera), que faz a mesma conta do video final.
(async function () {
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const $ = (id) => document.getElementById(id);
  const make = (tag, props, ...children) => { const node = Object.assign(document.createElement(tag), props); node.append(...children); return node; };
  const TAGS = { pt: "pt-BR", en: "en", es: "es", fr: "fr", ja: "ja", zh: "zh-Hans", zht: "zh-Hant", ru: "ru", ar: "ar" };
  const SRC_W = 1920, SRC_H = 1080, MIN_PANEL = 80, MIN_CROP = 120, MAX_PANELS = 8;
  const SCENES = { split: "sceneSplit", follow: "sceneFollow", full: "sceneFull" };
  const ROLES = { game: "roleGame", face: "roleFace", screen: "roleScreen" };

  const live = new URLSearchParams(location.search).get("live");
  const video = $("video");
  let data, lang = "en", at = 0, selected = 0, wide = false, OUT_W = 1080, OUT_H = 1920, dirty = true, busy = false;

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
  const tip = (node, text) => { node.title = text; node.setAttribute("aria-label", text); };
  function translate() {
    document.documentElement.lang = TAGS[lang];
    const dir = document.documentElement.dir = lang === "ar" ? "rtl" : "ltr";
    // Os paineis ficam sempre no mesmo lugar; so o texto dentro deles vira.
    document.querySelectorAll("[data-dir]").forEach((n) => { n.dir = dir; });
    for (const [attribute, apply] of [["data-i18n", (n, x) => { n.textContent = x; }], ["data-i18n-aria", (n, x) => n.setAttribute("aria-label", x)], ["data-i18n-tip", tip], ["data-i18n-placeholder", (n, x) => { n.placeholder = x; }]]) {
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

  const timecode = (seconds) => { const tenths = Math.max(0, Math.round(seconds * 10)); return `${clock(Math.floor(tenths / 10))}.${tenths % 10}`; };

  // ---- escolhas

  const clip = () => data.clips[at];
  const choice = (c) => data.choices[c.id] ??= { start: c.start, end: c.end, vote: "" };
  let saveTimer = 0;
  function save() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => { saveTimer = 0; invoke("clips_choices", { id: live, choices: data.choices }).catch(fail); }, 150);
  }

  // ---- layout: x, y, w, h no tamanho do clipe (1080x1920, ou 1920x1080 na versao horizontal); sx, sy (centro) e sw (largura) do recorte em 1920x1080

  // Cada formato tem a sua camera e as suas escolhas.
  const PLANS = () => wide ? "wide_plans" : "plans", STORE = () => wide ? "wide" : "layouts";
  const planAt = (c, time) => c[PLANS()].find((p) => time < p.to) || c[PLANS()].at(-1);
  const scene = () => planAt(clip(), video.currentTime);
  const layoutOf = (c, plan) => choice(c)[STORE()]?.[plan.kind] || plan.layout;
  const widest = (p) => Math.min(SRC_W, SRC_H * p.w / p.h);
  const narrowest = (p) => Math.min(MIN_CROP, widest(p));
  const cropWidth = (p) => limit(p.sw, narrowest(p), widest(p));
  // Dois focos do mesmo tipo ganham numero: Rosto, Rosto 2.
  function panelName(p, i, list = panels()) {
    if (!ROLES[p.role]) return t("roleExtra", i + 1);
    const same = list.slice(0, i).filter((q) => q.role === p.role).length;
    return t(ROLES[p.role]) + (same ? ` ${same + 1}` : "");
  }
  const shownAt = (p, time) => time >= (p.from ?? 0) && time < (p.to ?? Infinity);
  // O horario vale so para este clipe: copias para outros clipes e modelos ficam sem ele.
  const timeless = (layout) => { const mine = copy(layout); for (const p of mine.panels) { delete p.from; delete p.to; } return mine; };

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
      if (wide) tinyContext.drawImage(image, 0, 0, SRC_W * f, SRC_H * f, 0, 0, tiny.width, tiny.height);
      else tinyContext.drawImage(image, 656 * f, 0, 608 * f, SRC_H * f, 0, 0, tiny.width, tiny.height);
      g.drawImage(tiny, 0, 0, canvas.width, canvas.height);
      g.fillStyle = "rgba(0, 0, 0, .2)";
    } else g.fillStyle = layout.background;
    g.fillRect(0, 0, canvas.width, canvas.height);
    layout.panels.forEach((p, i) => {
      if (!shownAt(p, time)) return;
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
    const now = JSON.stringify(data.clips.map((c) => [choice(c).layouts || null, choice(c).wide || null]));
    if (history.at(-1) !== now) history.push(now);
    if (history.length > 80) history.shift();
  }
  function undo() {
    const before = history.pop();
    if (!before) return;
    JSON.parse(before).forEach((stores, i) => ["layouts", "wide"].forEach((store, w) => {
      const c = data.clips[i], mine = choice(c);
      if (JSON.stringify(mine[store] || null) === JSON.stringify(stores[w])) return;
      if (stores[w]) mine[store] = stores[w]; else delete mine[store];
      refreshCamera(c, Boolean(w));
    }));
    selected = 0;
    changed();
    say(t("edUndone"));
  }
  // O layout desta cena pronto para mudar: na primeira vez, uma copia do que esta em uso.
  function editable() {
    const plan = scene(), mine = choice(clip());
    mine[STORE()] ??= {};
    return mine[STORE()][plan.kind] ??= copy(plan.layout);
  }
  const panels = () => layoutOf(clip(), scene()).panels;

  const requests = {};
  async function refreshCamera(c, horizontal = wide) {
    const name = `${c.id}${horizontal}`, mine = requests[name] = (requests[name] || 0) + 1;
    await new Promise((done) => setTimeout(done, 60));
    if (mine !== requests[name]) return;
    try {
      const plans = await invoke("clips_camera", { id: live, clip: c.id, layouts: choice(c)[horizontal ? "wide" : "layouts"] || null, wide: horizontal });
      if (mine !== requests[name]) return;
      c[horizontal ? "wide_plans" : "plans"] = plans;
      if (horizontal !== wide) return;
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
    if (wide) {
      const whole = (x, y, w) => ({ role: "screen", x, y, w, h: w * 9 / 16, camera: "fixed", sx: 960, sy: 540, sw: SRC_W });
      return [
        ["modelAuto", null],
        ["modelFaceCorner", layout(whole(0, 0, 1920), faceIn(1400, 640, 480, 400, 1.9))],
        ["modelGameLeft", layout(game(0, 0, 1280, 1080), faceIn(1280, 0, 640, 1080, 2.8))],
        ["modelFaceLeft", layout(faceIn(0, 0, 640, 1080, 2.8), game(640, 0, 1280, 1080))],
        ["modelFaceOnly", layout(faceIn(0, 0, 1920, 1080, 2.35))],
        ["modelScreenBack", layout(whole(192, 108, 1536))]
      ];
    }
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
    mine[STORE()] ??= {};
    if (layout) mine[STORE()][kind] = copy(layout); else delete mine[STORE()][kind];
    selected = 0;
    changed();
  }
  function icon(layout) {
    const node = (tag, attributes) => { const n = document.createElementNS("http://www.w3.org/2000/svg", tag); for (const k in attributes) n.setAttribute(k, attributes[k]); return n; };
    const svg = node("svg", { viewBox: `0 0 ${OUT_W} ${OUT_H}`, "aria-hidden": "true" });
    if (!layout) { const letter = node("text", { x: OUT_W / 2, y: OUT_H / 2 + 220 }); letter.textContent = "A"; svg.append(letter); }
    for (const p of layout?.panels || []) svg.append(node("rect", { x: p.x + 20, y: p.y + 20, width: p.w - 40, height: p.h - 40, rx: 50, class: p.role === "face" || p.camera === "person" ? "model__person" : "model__game" }));
    return svg;
  }
  let modelsShown = "";
  function renderModels() {
    const plan = scene(), key = clip().id + plan.kind + wide + JSON.stringify(data.saved);
    if (key === modelsShown) return;
    modelsShown = key;
    const button = (name, layout) => make("div", { className: "model" }, make("button", { className: "pick", type: "button", onclick: () => useModel(layout) }, icon(layout), make("span", { textContent: name })));
    const saved = data.saved.filter((model) => Boolean(model.wide) === wide).map((model) => {
      const box = button(model.name, model.layout), label = t("edDeleteModel", model.name);
      const remove = make("button", { className: "model__delete", type: "button", textContent: "×", title: label });
      remove.setAttribute("aria-label", label);
      remove.onclick = () => saveModels(data.saved.filter((other) => other !== model), t("edModelDeleted", model.name));
      box.append(remove);
      return box;
    });
    $("models").replaceChildren(...readyModels(plan).map(([key, layout]) => button(t(key), layout)), ...saved);
  }
  async function saveModels(saved, message) {
    try { await invoke("clips_layouts", { saved }); data.saved = saved; render(); say(message); return true; } catch (error) { fail(error); return false; }
  }

  // ---- quadros no palco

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
    const holder = $("boxes"), list = panels();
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
      box.classList.toggle("is-off", !shownAt(p, video.currentTime));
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
      box.classList.toggle("is-off", !shownAt(p, video.currentTime));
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
    return data.clips.filter((c) => c !== clip() && c[PLANS()].some((p) => p.kind === kind) && (!onlyApproved || choice(c).vote === "yes"));
  }
  const NUMBERS = [["numX", "x"], ["numY", "y"], ["numW", "w"], ["numH", "h"], ["numZ", "zoom"], ["numFrom", "from"], ["numTo", "to"]];
  const zoomOf = (p) => widest(p) / cropWidth(p);
  // Entrada e saida de um quadro, em segundos do trecho, sem passar do corte.
  const cut = () => { const c = clip(), mine = choice(c); return [mine.start - c.base, mine.end - c.base]; };
  function span(p) { const [a, b] = cut(); return [limit(p.from ?? a, a, b), limit(p.to ?? b, a, b)]; }
  const SHORTEST = .2;
  function setTime(p, key, time) {
    const [a, b] = cut(), tenth = Math.round(time * 100) / 100;
    if (key === "from") { const at = Math.min(tenth, (p.to ?? b) - SHORTEST); if (at <= a + .02) delete p.from; else p.from = at; }
    else { const at = Math.max(tenth, (p.from ?? a) + SHORTEST); if (at >= b - .02) delete p.to; else p.to = at; }
  }
  const valueOf = (p, key) => key === "zoom" ? Math.round(zoomOf(p) * 100) : key === "from" || key === "to" ? +(span(p)[key === "to" ? 1 : 0] - cut()[0]).toFixed(1) : p[key];
  function render() {
    dirty = true;
    renderBoxes();
    renderModels();
    const plan = scene(), layout = layoutOf(clip(), plan), p = layout.panels[selected], name = panelName(p, selected);
    // A lista mostra a frente em cima, como as trilhas de video.
    $("panelList").replaceChildren(...layout.panels.map((q, i) => {
      const row = make("button", { className: `layer${i === selected ? " is-on" : ""}`, type: "button", onclick: () => { selected = i; render(); } }, make("span", { className: `chip chip--${q.role}` }), make("span", { textContent: panelName(q, i) }));
      if (q.from != null || q.to != null) row.append(make("small", { textContent: `${number(valueOf(q, "from"), 1)} – ${t("edSeconds", number(valueOf(q, "to"), 1))}` }));
      row.classList.toggle("is-off", !shownAt(q, video.currentTime));
      row.setAttribute("aria-pressed", String(i === selected));
      return row;
    }).reverse());
    $("panelName").textContent = name;
    $("cropTitle").textContent = $("cropTitle").title = t("edCrop", name);
    $("camera").value = p.camera;
    const person = $("camera").options[1];
    person.disabled = !plan.face;
    person.title = person.disabled ? t("camNoFace") : "";
    const zoom = zoomOf(p);
    $("zoom").value = Math.log(zoom) / Math.log(widest(p) / narrowest(p) + 1e-6) * 100;
    for (const [id, key] of NUMBERS) if (document.activeElement !== $(id)) $(id).value = valueOf(p, key);
    $("addPanel").disabled = layout.panels.length >= MAX_PANELS;
    $("removePanel").disabled = layout.panels.length < 2;
    $("toFront").disabled = selected === layout.panels.length - 1;
    $("toBack").disabled = selected === 0;
    $("fill").disabled = p.x === 0 && p.y === 0 && p.w === OUT_W && p.h === OUT_H;
    $("addPanel").options[1].disabled = !plan.face;
    $("always").disabled = p.from == null && p.to == null;
    renderFocus(layout);
    const blur = layout.background === "blur";
    $("background").value = blur ? "blur" : "color";
    $("color").hidden = blur;
    if (!blur) $("color").value = layout.background;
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
    for (const c of others) { (choice(c)[STORE()] ??= {})[plan.kind] = timeless(layout); refreshCamera(c); }
    save();
    render();
    say(t("edApplied", others.length));
  }

  // Novo foco: entra na frente, na posicao da agulha, e fica ate o fim do corte.
  $("addPanel").onchange = () => {
    const role = $("addPanel").value, face = scene().face, screen = role === "screen";
    $("addPanel").value = "";
    remember();
    const list = editable().panels, w = screen ? 1080 : wide ? 420 : 560, h = screen ? 608 : w, sw = role === "face" ? face.h * 1.9 : screen ? SRC_W : SRC_H;
    const p = { role, x: (OUT_W - w) / 2, y: (OUT_H - h) / 2, w, h, camera: { face: "person", game: "game" }[role] || "fixed", sx: face && role === "face" ? face.x : 960, sy: face && role === "face" ? face.y : 540, sw };
    p.sw = cropWidth(p);
    setTime(p, "from", video.currentTime);
    list.push(p);
    selected = list.length - 1;
    changed();
    say(t("edFocusAdded", panelName(p, selected)));
  };
  function reorder(to) {
    remember();
    const list = editable().panels;
    list.splice(to, 0, list.splice(selected, 1)[0]);
    selected = to;
    changed();
  }
  $("toFront").onclick = () => reorder(panels().length - 1);
  $("toBack").onclick = () => reorder(0);
  $("fill").onclick = () => {
    remember();
    const p = editable().panels[selected], high = cropWidth(p) * p.h / p.w;
    Object.assign(p, { x: 0, y: 0, w: OUT_W, h: OUT_H });
    p.sw = high * OUT_W / OUT_H;
    p.sw = cropWidth(p);
    changed();
  };
  const timeHere = (key) => { remember(); setTime(editable().panels[selected], key, video.currentTime); changed(); };
  $("enterHere").onclick = () => timeHere("from");
  $("leaveHere").onclick = () => timeHere("to");
  $("always").onclick = () => { remember(); const p = editable().panels[selected]; delete p.from; delete p.to; changed(); };

  // ---- trilhas dos quadros: a de cima e a da frente

  let dragging = false;
  function renderFocus(layout) {
    const c = clip(), count = layout.panels.length;
    $("trim").style.setProperty("--cut", `${28 + count * 24}px`);
    const order = layout.panels.map((_, i) => i).reverse();
    $("focusHeads").replaceChildren(...order.map((i) => make("button", { type: "button", className: "head-button", onclick: () => { selected = i; render(); } }, make("b", { className: i === selected ? "is-on" : "", textContent: panelName(layout.panels[i], i, layout.panels), title: panelName(layout.panels[i], i, layout.panels) }))));
    if (dragging) { order.forEach((i, row) => placeBar($("focusLanes").children[row].firstChild, layout.panels[i], c)); return; }
    $("focusLanes").replaceChildren(...order.map((i) => {
      const p = layout.panels[i], bar = make("div", { className: `bar bar--${p.role}${i === selected ? " is-on" : ""}` }, panelName(p, i, layout.panels), make("i"), make("i"));
      bar.onpointerdown = (e) => dragBar(e, i, { [0]: "from", [1]: "to" }[[...bar.querySelectorAll("i")].indexOf(e.target)]);
      placeBar(bar, p, c);
      return make("div", { className: "focus" }, bar);
    }));
  }
  function placeBar(bar, p, c) {
    const [a, b] = span(p);
    bar.hidden = b <= a;
    bar.style.left = `${a / c.length * 100}%`;
    bar.style.width = `${(b - a) / c.length * 100}%`;
  }
  // Pontas mudam a entrada e a saida; o meio leva as duas. A agulha puxa o que chega perto.
  function dragBar(e, i, key) {
    if (e.button) return;
    e.preventDefault();
    e.stopPropagation();
    selected = i;
    render();
    const lanes = $("trim"), c = clip(), k = c.length / lanes.clientWidth, first = copy(panels()[i]), [a, b] = span(first), [low, high] = cut();
    const pull = (time) => Math.abs(time - video.currentTime) < 6 * k ? video.currentTime : time;
    let moving = false;
    const move = (m) => {
      const by = (m.clientX - e.clientX) * k;
      if (!moving) {
        if (Math.abs(m.clientX - e.clientX) < 3 || (!key && first.from == null && first.to == null)) return;
        remember();
        moving = dragging = true;
        video.pause();
      }
      const p = editable().panels[i];
      if (key) setTime(p, key, pull((key === "from" ? a : b) + by));
      else {
        const start = limit(pull(a + by), low, high - (b - a));
        delete p.from;
        delete p.to;
        setTime(p, "to", start + b - a);
        setTime(p, "from", start);
      }
      changed();
    };
    const stop = () => { removeEventListener("pointermove", move); removeEventListener("pointerup", stop); removeEventListener("pointercancel", stop); dragging = false; render(); };
    addEventListener("pointermove", move);
    addEventListener("pointerup", stop);
    addEventListener("pointercancel", stop);
  }
  $("applyApproved").onclick = () => applyToOthers(true);
  $("applyAll").onclick = () => applyToOthers(false);
  $("undo").onclick = undo;
  $("removePanel").onclick = removePanel;
  $("camera").onchange = () => {
    const plan = scene(), r = cropOf(plan, layoutOf(clip(), plan), selected, video.currentTime), camera = $("camera").value;
    remember();
    const p = editable().panels[selected];
    p.sw = r.sw;
    if (camera === "fixed") { p.sx = r.x + r.sw / 2; p.sy = r.y + r.sh / 2; }
    p.camera = camera;
    changed();
  };
  $("zoom").onpointerdown = remember;
  $("zoom").oninput = () => { const p = panels()[selected], max = widest(p); setZoom(max / Math.pow(max / narrowest(p), $("zoom").value / 100)); };
  function setNumber(p, key, value) {
    if (key === "zoom") { setZoom(widest(p) / Math.max(value, 100) * 100); return; }
    if (key === "from" || key === "to") { setTime(p, key, cut()[0] + value); changed(); return; }
    const [axis, size] = key === "x" || key === "w" ? ["x", "w"] : ["y", "h"], total = axis === "x" ? OUT_W : OUT_H, before = copy(p);
    if (key === axis) p[axis] = even(limit(value, 0, total - p[size]));
    else {
      const wanted = even(limit(value, MIN_PANEL, total));
      p[axis] = Math.min(before[axis], total - wanted);
      moveEdge(p, { ...before, [axis]: p[axis] }, key === "w" ? "e" : "s", p[axis] + wanted);
    }
    changed();
  }
  for (const [id, key] of NUMBERS) {
    const input = $(id);
    input.onchange = () => {
      const value = input.valueAsNumber;
      if (isFinite(value)) { remember(); setNumber(editable().panels[selected], key, value); }
      input.blur();
      render();
    };
    input.onkeydown = (e) => { if (e.key === "Enter") input.blur(); };
    // Numero azul: arrastar muda o valor, clicar deixa digitar. Shift anda 10x mais rapido.
    input.onpointerdown = (e) => {
      if (e.button || document.activeElement === input) return;
      e.preventDefault();
      document.activeElement?.blur();
      input.setPointerCapture(e.pointerId);
      const first = copy(panels()[selected]);
      let value = input.valueAsNumber, last = e.clientX, moving = false;
      input.onpointermove = (m) => {
        if (!moving) {
          if (Math.abs(m.clientX - last) < 3) return;
          remember();
          moving = true;
        }
        value += (m.clientX - last) * (m.shiftKey ? 10 : 1) * (key === "zoom" ? 1 : key === "from" || key === "to" ? .05 : 2);
        last = m.clientX;
        setNumber(Object.assign(editable().panels[selected], copy(first)), key, value);
      };
      input.onpointerup = input.onpointercancel = (u) => {
        input.onpointermove = input.onpointerup = input.onpointercancel = null;
        if (!moving && u.type === "pointerup") { input.focus(); input.select(); }
      };
    };
  }
  $("background").onchange = () => { remember(); editable().background = $("background").value === "blur" ? "blur" : $("color").value; changed(); };
  $("color").onclick = remember;
  $("color").oninput = () => { editable().background = $("color").value; changed(); };
  function toggleSaveForm(open) { $("saveForm").hidden = !open; $("saveModel").setAttribute("aria-expanded", String(open)); if (open) $("modelName").focus(); }
  $("saveModel").onclick = () => toggleSaveForm($("saveForm").hidden);
  $("saveForm").onsubmit = async (e) => {
    e.preventDefault();
    const name = $("modelName").value.trim();
    if (!name) return;
    const layout = timeless(layoutOf(clip(), scene()));
    if (await saveModels(data.saved.filter((m) => m.name !== name || Boolean(m.wide) !== wide).concat({ name, layout, wide }), t("edModelSaved", name))) { $("modelName").value = ""; toggleSaveForm(false); }
  };

  // ---- lista, corte e votos

  function renderList() {
    data.clips.forEach((c, i) => {
      const mine = choice(c), state = mine.vote ? ` is-${mine.vote}` : "", on = i === at ? " is-on" : "";
      c.button.className = `clip${state}${on}`;
      c.button.querySelector(".clip__start").textContent = clock(mine.start);
      c.button.querySelector(".clip__length").textContent = t("edSeconds", Math.round(mine.end - mine.start));
      c.button.querySelector("small").textContent = mine.vote === "yes" ? t("edApproved") : mine.vote === "no" ? t("edRejected") : "";
      c.marker.className = `${state}${on}`.trim();
    });
    $("approve").classList.toggle("is-on", choice(clip()).vote === "yes");
    $("reject").classList.toggle("is-on", choice(clip()).vote === "no");
    const approved = data.clips.filter((c) => choice(c).vote === "yes").length;
    $("generate").textContent = t("edGenerate", approved * shapes().length);
    $("generate").disabled = !approved || busy;
    $("stop").hidden = !busy;
    $("dest").disabled = busy;
  }
  function renderTrim() {
    const c = clip(), mine = choice(c), percent = (time) => (time - c.base) / c.length * 100;
    const from = percent(mine.start), to = percent(mine.end);
    $("gripStart").style.left = $("range").style.left = $("shadeBefore").style.width = `${from}%`;
    $("gripEnd").style.left = $("shadeAfter").style.left = `${to}%`;
    $("shadeAfter").style.right = 0;
    $("range").style.width = `${to - from}%`;
    // O nome da cena comeca dentro do corte, nao na parte apagada.
    for (const node of $("scenes").children) node.style.textIndent = `${Math.max(0, from / 100 * $("scenes").clientWidth - node.offsetLeft)}px`;
    $("timeLength").textContent = t("edSeconds", number(mine.end - mine.start, 1));
  }
  function open(i, play = true) {
    at = i;
    selected = 0;
    const c = clip();
    video.src = convertFileSrc(c.video);
    // Em 0 exato nao ha busca, e o video escondido nunca entrega o primeiro quadro.
    video.currentTime = Math.max(.01, choice(c).start - c.base);
    if (play) video.play().catch(() => {});
    $("clipName").textContent = t("edClipScore", c.id, c.score);
    $("why").replaceChildren(...c.why.map((reason) => make("li", { textContent: tr(reason) })));
    $("speech").textContent = c.speech || t("edNoSpeech");
    renderList();
    renderTracks();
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
    render();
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
  const seek = (time) => { video.currentTime = limit(time, 0, clip().length - .05); };
  $("trim").onpointerdown = (e) => {
    if (e.button || e.target.classList.contains("grip")) return;
    const lanes = $("trim"), r = lanes.getBoundingClientRect(), go = (m) => seek((m.clientX - r.left) / r.width * clip().length);
    lanes.setPointerCapture(e.pointerId);
    go(e);
    lanes.onpointermove = (m) => { video.pause(); go(m); };
    lanes.onpointerup = lanes.onpointercancel = () => { lanes.onpointermove = null; };
  };
  const markAt = (key) => trimTo(key, clip().base + video.currentTime);
  const step = (by) => { video.pause(); seek(video.currentTime + by / 30); };
  const goTo = (key) => { video.pause(); seek(choice(clip())[key] - clip().base); };
  $("markIn").onclick = () => markAt("start");
  $("markOut").onclick = () => markAt("end");
  $("goIn").onclick = () => goTo("start");
  $("goOut").onclick = () => goTo("end");
  $("stepBack").onclick = () => step(-1);
  $("stepNext").onclick = () => step(1);

  // ---- trilhas: regua, cenas e som do trecho baixado

  function sized(canvas) {
    const k = devicePixelRatio || 1, w = canvas.clientWidth, h = canvas.clientHeight, g = canvas.getContext("2d");
    canvas.width = Math.round(w * k);
    canvas.height = Math.round(h * k);
    g.scale(k, k);
    return [g, w, h];
  }
  function renderTracks() {
    const c = clip(), groups = [];
    // Cenas seguidas do mesmo tipo usam o mesmo layout: viram um bloco so.
    for (const p of c[PLANS()]) if (groups.at(-1)?.kind === p.kind) groups.at(-1).to = p.to; else groups.push({ kind: p.kind, from: p.from, to: p.to });
    $("scenes").replaceChildren(...groups.map((s) => {
      const name = t(SCENES[s.kind]), node = make("div", { className: `scene`, textContent: name, title: name });
      node.style.left = `${s.from / c.length * 100}%`;
      node.style.width = `${(Math.min(s.to, c.length) - s.from) / c.length * 100}%`;
      return node;
    }));
    renderTrim();
    const [g, w] = sized($("ruler")), every = [1, 2, 5, 10, 15, 30, 60, 120].find((n) => n / c.length * w >= 76) || 300;
    g.font = "11px 'Segoe UI', sans-serif";
    for (let second = Math.ceil(c.base); second <= c.base + c.length; second++) {
      const x = Math.round((second - c.base) / c.length * w) + .5, big = second % every === 0;
      g.fillStyle = big ? "#8d8d8d" : "#4b4b4b";
      if (big || w / c.length > 4) g.fillRect(x, big ? 17 : 21, 1, 9);
      if (big && x < w - 50) g.fillText(clock(second), x + 4, 11);
    }
    drawWave(c);
  }
  function drawWave(c) {
    const [g, w, h] = sized($("wave"));
    if (!c.wave) { loadWave(c); return; }
    g.fillStyle = "#6fbf9a";
    for (let x = 0; x < w; x++) {
      const from = Math.floor(x / w * c.wave.length), to = Math.max(from + 1, Math.floor((x + 1) / w * c.wave.length));
      let top = 0;
      for (let i = from; i < to; i++) top = Math.max(top, c.wave[i]);
      const height = Math.max(1, top * (h - 6));
      g.fillRect(x, (h - height) / 2, 1, height);
    }
  }
  // So os picos ficam na memoria: 100 por segundo. Sem som, a trilha fica vazia.
  async function loadWave(c) {
    if (c.waveAsked) return;
    c.waveAsked = true;
    try {
      const file = await (await fetch(convertFileSrc(c.video))).arrayBuffer();
      const sound = await new OfflineAudioContext(1, 1, 16000).decodeAudioData(file), samples = sound.getChannelData(0), size = 160;
      c.wave = new Float32Array(Math.ceil(samples.length / size));
      for (let i = 0; i < samples.length; i++) { const v = Math.abs(samples[i]); if (v > c.wave[i / size | 0]) c.wave[i / size | 0] = v; }
      if (c === clip()) drawWave(c);
    } catch { /* trecho sem som */ }
  }

  // ---- video

  video.ontimeupdate = () => {
    const c = clip();
    if (!video.paused && video.currentTime >= choice(c).end - c.base) { video.pause(); video.currentTime = choice(c).start - c.base; }
  };
  video.onseeked = video.onloadeddata = () => { dirty = true; };
  video.onerror = () => { if (video.getAttribute("src")) fail("err.clipsGone"); };
  video.onplay = video.onpause = () => { tip($("play"), t(video.paused ? "edPlay" : "edPause")); $("playIcon").setAttribute("href", video.paused ? "#i-play" : "#i-pause"); document.body.classList.toggle("is-playing", !video.paused); };
  const toggle = () => { if (video.paused) video.play().catch(() => {}); else video.pause(); };
  $("play").onclick = toggle;
  let sceneShown = "";
  function frame() {
    if (!data || video.readyState < 2) return;
    $("needle").style.left = `${video.currentTime / clip().length * 100}%`;
    $("timeNow").textContent = $("timeHead").textContent = timecode(clip().base + video.currentTime);
    if (!dirty && video.paused) return;
    dirty = false;
    draw($("picture"), video, video.videoWidth, clip(), video.currentTime);
    const now = clip().id + scene().kind + panels().map((p) => +shownAt(p, video.currentTime));
    if (now !== sceneShown) { sceneShown = now; render(); }
    $("sourcePicture").getContext("2d").drawImage(video, 0, 0, 1280, 720);
    renderCrops();
  }
  (function loop() { requestAnimationFrame(loop); frame(); }());

  document.addEventListener("keydown", (e) => {
    const key = e.key.toLowerCase();
    if (!data || e.target.matches?.("input:not([type=range]), select")) return;
    if ((e.ctrlKey || e.metaKey) && key === "z") { e.preventDefault(); undo(); return; }
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    if (key === " ") { e.preventDefault(); toggle(); return; }
    if (e.target.type === "range") return;
    if (key === "a") vote("yes");
    else if (key === "r") vote("no");
    else if (key === "i") markAt("start");
    else if (key === "o") markAt("end");
    else if (key === "arrowleft") { e.preventDefault(); step(e.shiftKey ? -5 : -1); }
    else if (key === "arrowright") { e.preventDefault(); step(e.shiftKey ? 5 : 1); }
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
    const clips = data.clips.filter((c) => choice(c).vote === "yes").flatMap((c) => shapes().map((w) => ({ id: c.id, start: choice(c).start, end: choice(c).end, layouts: choice(c)[w ? "wide" : "layouts"] || null, wide: w })));
    try { await invoke("clips_render", { id: live, clips }); } catch (error) { fail(error); }
  };
  $("stop").onclick = () => invoke("clips_cancel", { job: "render" });
  $("openDir").onclick = () => invoke("clips_open_dir");
  $("dest").onclick = async () => { const path = await invoke("clips_pick_dir"); if (path) showDest(path); };
  function showDest(path) { $("dest").textContent = $("dest").title = path; }

  // ---- inicio

  function drawTimeline() {
    const [g, w, h] = sized($("timeline").querySelector("canvas")), top = Math.max(...data.curve, 1e-6), step = w / data.curve.length;
    g.fillStyle = "#4b4b4b";
    data.curve.forEach((v, i) => { const height = v / top * (h - 4); g.fillRect(i * step, h - height, Math.max(1, step), height); });
  }

  // ---- paineis e formato

  const dock = window.FreyDock($("workspace"), {
    panels: { node: $("panelSide"), label: $("labelPanels") },
    models: { node: $("modelSide"), label: $("labelModels") },
    clip: { node: $("clipSide"), label: $("labelClip") },
    origin: { node: $("originPane"), label: $("cropTitle") },
    program: { node: $("programPane"), label: $("clipName") },
    bin: { node: $("binPane"), label: $("labelBin") },
    timeline: { node: $("timelinePane"), label: $("labelTimeline") }
  });
  const group = (w, ...tabs) => ({ w, tabs, on: tabs[0] }), split = (w, dir, ...kids) => ({ w, dir, kids });
  // Vertical: o programa ocupa a altura toda. Horizontal: os dois monitores lado a lado.
  // A soma das larguras e 1320; em janela pequena, a coluna da esquerda guarda 285 px para os textos.
  function workspace() {
    const left = Math.max(330, 285 * 1320 / innerWidth), rest = 1320 - left;
    return wide
      ? split(1, "col", split(490, "row", group(left, "panels", "models", "clip"), group(rest * 4 / 9, "origin"), group(rest * 5 / 9, "program")), split(310, "row", group(left, "bin"), group(rest, "timeline")))
      : split(1, "row", split(920, "col", split(500, "row", group(left, "panels", "models", "clip"), group(920 - left, "origin")), split(300, "row", group(left, "bin"), group(920 - left, "timeline"))), group(400, "program"));
  }
  const shapes = () => ({ tall: [false], wide: [true], both: [false, true] })[$("format").value];
  function useShape(horizontal) {
    wide = horizontal;
    [OUT_W, OUT_H] = wide ? [1920, 1080] : [1080, 1920];
    document.body.classList.toggle("is-wide", wide);
    [$("picture").width, $("picture").height] = wide ? [1280, 720] : [720, 1280];
    [tiny.width, tiny.height] = wide ? [48, 27] : [27, 48];
    [...$("shape").children].forEach((button, i) => button.setAttribute("aria-pressed", String(Boolean(i) === wide)));
    localStorage.setItem("clips-shape", wide ? "wide" : "tall");
    dock.use(wide ? "wide" : "tall", workspace);
    selected = 0;
    for (const c of data.clips) {
      const canvas = c.button.querySelector("canvas");
      [canvas.width, canvas.height] = wide ? [152, 86] : [84, 152];
      thumbnail(c);
    }
  }
  ["9:16", "16:9"].forEach((name, i) => {
    $("shape").children[i].textContent = $("format").options[i].textContent = name;
    $("shape").children[i].onclick = () => { if (data && wide !== Boolean(i)) { useShape(Boolean(i)); renderTracks(); render(); } };
  });
  $("format").value = localStorage.getItem("clips-format") || "tall";
  if (!$("format").value) $("format").value = "tall";
  $("format").onchange = () => {
    localStorage.setItem("clips-format", $("format").value);
    if (!data) return;
    const only = shapes();
    if (only.length === 1 && only[0] !== wide) { useShape(only[0]); renderTracks(); render(); }
    renderList();
    $("format").blur();
  };
  $("resetPanels").onclick = () => dock.reset();

  function start(loaded) {
    data = loaded;
    lang = window.FreyStrings[loaded.language] ? loaded.language : "en";
    translate();
    $("title").textContent = $("title").title = data.title;
    say([t("edSummary", clock(data.duration), data.clips.length), t(data.has_chat ? "edKeys" : "edNoChat")].join(" · "));
    video.onpause();
    $("numX").setAttribute("aria-label", `${t("edPosition")} X`);
    $("numY").setAttribute("aria-label", `${t("edPosition")} Y`);
    showDest(data.dest);
    data.clips.forEach((c, i) => {
      c.button = make("button", { type: "button", onclick: () => { open(i); c.button.blur(); } }, make("span", { className: "clip__thumb" }, make("span", { className: "chip" }), make("canvas", { width: 84, height: 152 })), make("span", { className: "clip__name" }, make("b", { textContent: t("edClip", c.id) }), make("small")), make("span", { className: "clip__start" }), make("span", { className: "clip__length" }), make("span", { textContent: c.score }));
      c.marker = make("button", { type: "button", title: t("edClip", c.id), onclick: () => { open(i); c.marker.blur(); } });
      c.marker.setAttribute("aria-label", c.marker.title);
      Object.assign(c.marker.style, { left: `${c.start / data.duration * 100}%`, width: `${(c.end - c.start) / data.duration * 100}%` });
      $("list").append(c.button);
      $("timeline").append(c.marker);
      c.image = new Image();
      c.image.onload = () => thumbnail(c);
      c.image.src = convertFileSrc(c.photo);
    });
    useShape(localStorage.getItem("clips-shape") === "wide");
    open(0, false);
    new ResizeObserver(() => { drawTimeline(); renderTracks(); }).observe($("trim"));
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
