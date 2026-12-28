"use strict";
// Paineis encaixaveis, como no Premiere: arraste a aba para o meio de outro grupo (vira aba) ou para um lado (divide).
// Arvore: { dir: "row" | "col", kids, w } ou { tabs: [ids], on: id, w }. `w` e o peso do espaco.
window.FreyDock = function (root, panels) {
  const ids = Object.keys(panels), MIN = 110, EDGE = 14;
  const make = (className, ...children) => { const node = document.createElement("div"); node.className = className; node.append(...children); return node; };
  let tree, initial, key, active;

  // ---- arvore

  const walk = (node, visit, parent) => { visit(node, parent); node.kids?.forEach((kid) => walk(kid, visit, node)); };
  function find(test) { let found; walk(tree, (node, parent) => { if (!found && test(node)) found = [node, parent]; }); return found; }
  const groupOf = (id) => find((n) => n.tabs?.includes(id));
  // Todo painel aparece uma vez, e todo grupo tem uma aba aberta.
  function valid(node) {
    const seen = [];
    const ok = (n) => n && n.w > 0 && (n.tabs ? n.tabs.length > 0 && n.tabs.includes(n.on) && seen.push(...n.tabs) > 0 : (n.dir === "row" || n.dir === "col") && n.kids?.length > 1 && n.kids.every(ok));
    return ok(node) && seen.length === ids.length && ids.every((id) => seen.includes(id));
  }
  function remove(id) {
    const [group, parent] = groupOf(id), at = group.tabs.indexOf(id);
    group.tabs.splice(at, 1);
    if (group.tabs.length) { if (group.on === id) group.on = group.tabs[Math.max(0, at - 1)]; return; }
    parent.kids.splice(parent.kids.indexOf(group), 1);
    if (parent.kids.length > 1) return;
    // Sobrou um filho: ele ocupa o lugar da divisao.
    const only = parent.kids[0], w = parent.w;
    delete parent.kids; delete parent.dir;
    Object.assign(parent, only, { w });
  }
  function split(target, side, id) {
    const dir = side === "left" || side === "right" ? "row" : "col", first = side === "left" || side === "top", added = { tabs: [id], on: id };
    const parent = target === tree ? null : find((n) => n === target)[1];
    if (parent?.dir === dir) {
      added.w = target.w /= 2;
      parent.kids.splice(parent.kids.indexOf(target) + (first ? 0 : 1), 0, added);
      return;
    }
    // A divisao entra no lugar do alvo; na borda da janela, o painel novo fica com um quarto.
    const old = { ...target, w: target === tree ? 3 : 1 }, w = target.w;
    for (const name of ["tabs", "on", "kids", "dir"]) delete target[name];
    added.w = 1;
    Object.assign(target, { dir, w, kids: first ? [added, old] : [old, added] });
  }
  function drop(id, to) {
    const [from] = groupOf(id);
    if (to.group === from && (from.tabs.length === 1 || to.side === "tabs")) {
      if (to.side !== "tabs") return;
      const at = from.tabs.indexOf(id);
      from.tabs.splice(at, 1);
      from.tabs.splice(to.index > at ? to.index - 1 : to.index, 0, id);
      from.on = id;
    } else {
      // Tirar o painel pode juntar divisoes: o alvo e achado de novo por uma aba dele.
      const anchor = to.group?.tabs.find((tab) => tab !== id);
      remove(id);
      const target = to.group ? groupOf(anchor)[0] : tree;
      if (to.side === "tabs") { target.tabs.splice(to.index, 0, id); target.on = id; } else split(target, to.side, id);
    }
    save();
    render();
  }

  // ---- tela

  const nodes = new WeakMap();
  const save = () => localStorage.setItem(key, JSON.stringify(tree));
  function build(node) {
    let box;
    if (node.kids) {
      box = make(`split split--${node.dir}`);
      node.kids.forEach((kid, i) => { if (i) box.append(bar(node, i)); box.append(build(kid)); });
    } else {
      const strip = make("tabs"), content = make("content");
      strip.setAttribute("role", "tablist");
      strip.dir = document.documentElement.dir;
      for (const id of node.tabs) {
        const tab = document.createElement("button"), on = id === node.on, { node: panel, label } = panels[id];
        tab.type = "button";
        tab.dataset.panel = id;
        tab.setAttribute("role", "tab");
        tab.setAttribute("aria-selected", String(on));
        tab.setAttribute("aria-controls", panel.id);
        tab.append(label);
        tab.onpointerdown = (e) => drag(e, id);
        tab.onclick = () => show(id);
        tab.onkeydown = (e) => {
          const by = { ArrowLeft: -1, ArrowRight: 1 }[e.key], next = node.tabs[node.tabs.indexOf(id) + by];
          if (!by) return;
          e.preventDefault();
          e.stopPropagation();
          if (next) { show(next); root.querySelector(`[data-panel="${next}"]`).focus(); }
        };
        panel.hidden = !on;
        strip.append(tab);
        content.append(panel);
      }
      box = make(`group${node.tabs.includes(active) ? " is-active" : ""}`, strip, content);
    }
    box.style.flex = `${node.w} 1 0`;
    nodes.set(box, node);
    return box;
  }
  function render() {
    // Mover um painel de lugar zera a rolagem dele.
    const scrolled = [...root.querySelectorAll("*")].filter((n) => n.scrollTop).map((n) => [n, n.scrollTop]);
    root.replaceChildren(build(tree));
    for (const [n, top] of scrolled) n.scrollTop = top;
  }
  root.addEventListener("pointerdown", (e) => {
    const box = e.target.closest(".group");
    if (!box) return;
    active = e.target.closest("[data-panel]")?.dataset.panel || nodes.get(box).on;
    root.querySelectorAll(".group").forEach((g) => g.classList.toggle("is-active", g === box));
  }, true);
  function show(id) {
    const [group] = groupOf(id);
    if (group.on === id) return;
    group.on = id;
    save();
    render();
  }
  function bar(node, i) {
    const line = make(`gutter gutter--${node.dir}`), axis = node.dir === "row" ? "clientX" : "clientY", size = node.dir === "row" ? "width" : "height";
    line.onpointerdown = (e) => {
      if (e.button) return;
      e.preventDefault();
      line.setPointerCapture(e.pointerId);
      line.classList.add("is-on");
      const [a, b] = [line.previousSibling, line.nextSibling], [first, second] = [node.kids[i - 1], node.kids[i]];
      const [pa, pb] = [a, b].map((n) => n.getBoundingClientRect()[size]), total = first.w + second.w, low = Math.min(MIN, (pa + pb) / 2);
      line.onpointermove = (m) => {
        const px = Math.min(Math.max(pa + m[axis] - e[axis], low), pa + pb - low);
        first.w = total * px / (pa + pb);
        second.w = total - first.w;
        a.style.flex = `${first.w} 1 0`;
        b.style.flex = `${second.w} 1 0`;
      };
      line.onpointerup = line.onpointercancel = () => { line.onpointermove = line.onpointerup = line.onpointercancel = null; line.classList.remove("is-on"); save(); };
    };
    return line;
  }

  // ---- arrastar a aba

  // Onde o painel cairia: borda da janela, lado do grupo ou uma posicao entre as abas. `area` e o azul mostrado.
  function targetAt(x, y) {
    const all = root.getBoundingClientRect();
    if (x < all.left || x > all.right || y < all.top || y > all.bottom) return null;
    const side = (r, dx, dy) => {
      const near = [["left", (x - r.left) / dx], ["right", (r.right - x) / dx], ["top", (y - r.top) / dy], ["bottom", (r.bottom - y) / dy]].sort((a, b) => a[1] - b[1])[0];
      return near[1] < 1 ? near[0] : "";
    };
    const slice = (r, at, part) => ({ left: at === "right" ? r.right - r.width * part : r.left, top: at === "bottom" ? r.bottom - r.height * part : r.top, width: at === "left" || at === "right" ? r.width * part : r.width, height: at === "top" || at === "bottom" ? r.height * part : r.height });
    const outer = side(all, EDGE, EDGE);
    if (outer) return { side: outer, area: slice(all, outer, .25) };
    const box = document.elementFromPoint(x, y)?.closest(".group");
    if (!box) return null;
    const r = box.getBoundingClientRect(), group = nodes.get(box), strip = box.firstChild.getBoundingClientRect();
    if (y < strip.bottom) {
      const tabs = [...box.firstChild.children], rtl = box.firstChild.dir === "rtl";
      const index = tabs.filter((tab) => { const t = tab.getBoundingClientRect(), middle = t.left + t.width / 2; return rtl ? middle > x : middle < x; }).length;
      return { group, side: "tabs", index, area: strip };
    }
    const inner = side(r, r.width * .28, r.height * .28);
    return inner ? { group, side: inner, area: slice(r, inner, .5) } : { group, side: "tabs", index: group.tabs.length, area: r };
  }
  function drag(e, id) {
    if (e.button) return;
    const ghost = make("ghost"), area = make("drop");
    let moving = false, to = null;
    const move = (m) => {
      if (!moving) {
        if (Math.hypot(m.clientX - e.clientX, m.clientY - e.clientY) < 6) return;
        moving = true;
        ghost.textContent = panels[id].label.textContent;
        document.body.append(area, ghost);
        document.body.classList.add("is-docking");
      }
      ghost.style.transform = `translate(${m.clientX + 12}px, ${m.clientY + 10}px)`;
      to = targetAt(m.clientX, m.clientY);
      if (to?.group && to.side !== "tabs" && to.group.tabs.length === 1 && to.group.tabs[0] === id) to = null;
      area.hidden = !to;
      if (to) for (const name of ["left", "top", "width", "height"]) area.style[name] = `${to.area[name]}px`;
    };
    const end = (cancelled) => {
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", up);
      removeEventListener("pointercancel", cancel);
      removeEventListener("keydown", escape, true);
      if (!moving) return;
      ghost.remove();
      area.remove();
      document.body.classList.remove("is-docking");
      // O clique que vem depois de soltar nao troca de aba.
      addEventListener("click", stop, { capture: true, once: true });
      setTimeout(() => removeEventListener("click", stop, true));
      if (!cancelled && to) drop(id, to);
    };
    const stop = (c) => { c.stopPropagation(); c.preventDefault(); };
    const up = () => end(false), cancel = () => end(true);
    const escape = (k) => { if (k.key === "Escape" && moving) { k.stopPropagation(); end(true); } };
    addEventListener("pointermove", move);
    addEventListener("pointerup", up);
    addEventListener("pointercancel", cancel);
    addEventListener("keydown", escape, true);
  }

  return {
    show,
    // Cada formato de video tem o seu arranjo, guardado neste computador; `layout()` devolve o padrao.
    use(name, layout) {
      key = `clips-dock-${name}`;
      initial = layout;
      try { tree = JSON.parse(localStorage.getItem(key)); } catch { tree = null; }
      if (!valid(tree)) tree = initial();
      render();
    },
    reset() { if (!initial) return; localStorage.removeItem(key); tree = initial(); render(); }
  };
};
