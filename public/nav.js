// What the pages share: colours, the left sidebar, the side panel, the canvas and the toast.
// Each page loads this first thing in <body>, so the sidebar is drawn before the page.
const Dash = (() => {
  document.head.append(Object.assign(document.createElement('style'), { textContent: `
:root {
  color-scheme: light dark;
  --bg: light-dark(#f6f7f8, #101214);
  --surface: light-dark(#fff, #181b1e);
  --text: light-dark(#15181b, #e8eaed);
  --muted: light-dark(#5d656e, #98a1ab);
  --line: light-dark(#e2e5e9, #2a2f35);
  --accent: light-dark(#0b7a62, #3ecfaa);
  --tint: light-dark(#e6f3ef, #16302a);
  --warn: light-dark(#8a5a00, #e0b050);
  --done: light-dark(#8a949e, #6b747e);
  --wait: #ffc533;
  --on-wait: #1d1400;
  --wait-edge: light-dark(#9a4d00, #ffc533);
  --wait-tint: light-dark(#fff0c2, #3d2e05);
  --danger: light-dark(#b3261e, #ff8a80);
  --ease-out: cubic-bezier(0.23, 1, 0.32, 1);
  --ease-drawer: cubic-bezier(0.32, 0.72, 0, 1);
  --mono: "Cascadia Code", Consolas, ui-monospace, monospace;
  font-size: 87.5%;
}
@media (min-width: 2300px) { :root { font-size: 100%; } }
* { box-sizing: border-box; }
html, body { height: 100%; }
body { margin: 0; display: grid; grid-template-columns: 14rem minmax(0, 1fr); grid-template-rows: auto minmax(0, 1fr); font: 400 1rem/1.5 system-ui, sans-serif; background: var(--bg); color: var(--text); -webkit-tap-highlight-color: transparent; }
h1, h2, h3, h4, p, ul, ol { margin: 0; padding: 0; }
ul, ol { list-style: none; }
[hidden] { display: none !important; }
button { font: inherit; color: inherit; background: none; border: 0; padding: 0; text-align: left; cursor: pointer; touch-action: manipulation; }
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
svg { display: block; flex: none; }
.num { font-variant-numeric: tabular-nums; }
.cut { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
.skip { position: absolute; left: 8px; top: -60px; z-index: 9; padding: 8px 12px; background: var(--accent); color: var(--bg); border-radius: 6px; }
.skip:focus { top: 8px; }
.scroll { overflow: auto; overscroll-behavior: contain; scrollbar-width: thin; scrollbar-color: var(--done) transparent; }
.empty { color: var(--muted); }
kbd { font: inherit; font-weight: 600; color: var(--text); }

.btn { display: inline-flex; align-items: center; justify-content: center; gap: 0.45rem; height: 2.15rem; padding: 0 0.75rem; border-radius: 6px; font-weight: 600; white-space: nowrap; text-decoration: none; transition: transform 140ms var(--ease-out), background-color 120ms ease; }
.btn:active { transform: scale(0.97); }
.btn.main { background: var(--accent); color: var(--bg); }
.btn.soft { background: var(--tint); color: var(--accent); }
.btn.icon { width: 2.15rem; padding: 0; color: var(--muted); }
.btn.quiet { color: var(--muted); font-weight: 400; }
.btn:disabled, .btn[aria-disabled="true"] { opacity: 0.4; cursor: default; }
.btn[aria-disabled="true"]:active { transform: none; }

.top { grid-area: 1 / 1 / 3 / 2; display: flex; flex-direction: column; gap: 1.25rem; min-height: 0; overflow: auto; padding: 1.1rem 0.8rem; background: var(--surface); border-right: 1px solid var(--line); }
.brand { padding: 0 0.6rem; font-weight: 600; white-space: nowrap; }
.top .btn.main { justify-content: space-between; width: 100%; padding: 0 0.6rem; }
.top .btn.main kbd { color: inherit; font-weight: 400; }
.top nav ul { display: grid; gap: 0.15rem; }
.top nav a { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; height: 2.15rem; padding: 0 0.6rem; border-radius: 6px; color: var(--muted); text-decoration: none; font-weight: 600; white-space: nowrap; }
.top nav a[aria-current] { background: var(--tint); color: var(--accent); }
.badge { padding: 0.05rem 0.5rem; border-radius: 99px; background: var(--wait); color: var(--on-wait); font-size: 0.86rem; }
.top > .btn.icon { margin-top: auto; flex: none; }

/* Active now: the sessions that run or need the user. */
.live { display: flex; flex-direction: column; flex: 1; min-height: 9rem; margin: -0.35rem -0.4rem 0; border-top: 1px solid var(--line); }
.live > summary { display: flex; align-items: center; gap: 0.5rem; padding: 0.7rem 1rem 0.35rem; list-style: none; color: var(--muted); font-size: 0.93rem; font-weight: 600; pointer-events: none; }
.live > summary::-webkit-details-marker { display: none; }
.live > summary svg, .live > summary .badge { display: none; }
.live::details-content { display: flex; flex-direction: column; flex: 1; min-height: 0; }
.live > ul { flex: 1; min-height: 0; padding: 0.15rem 0.4rem 0.4rem; display: flex; flex-direction: column; gap: 2px; }
.live > ul > li { flex: none; display: grid; grid-template-columns: minmax(0, 1fr) auto; border: 1px solid transparent; border-radius: 7px; }
.live li:has(> [aria-expanded="true"]) { border-color: var(--line); }
.live li:has(> :is(.permission, .answer)) { background: var(--wait-tint); border-color: var(--wait-edge); }
.live li:has(> [aria-current]) { box-shadow: 0 0 0 2px var(--accent); }
.item { display: grid; grid-template-columns: 1rem minmax(0, 1fr); column-gap: 0.55rem; width: 100%; padding: 0.4rem 0.5rem; border-radius: 6px; scroll-margin: 0.5rem; }
.item .slot { margin-top: 0.15rem; color: var(--done); }
.item .t { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden; overflow-wrap: anywhere; line-height: 1.35; }
.item .s { grid-column: 2; min-width: 0; overflow-wrap: anywhere; color: var(--muted); font-size: 0.86rem; }
.item .s b { font-weight: 600; }
.item:is(.working, .finished) :is(.slot, b) { color: var(--accent); }
.item.finished .t { font-weight: 600; }
.item:is(.permission, .answer) .slot { color: var(--wait-edge); }
.item:is(.permission, .answer) .t { font-weight: 600; }
.item:is(.permission, .answer) .s { color: var(--text); }
.btn.fold { width: 1.7rem; height: 1.7rem; margin: 0.2rem 0.2rem 0 0; } .fold[aria-expanded="true"] svg { transform: rotate(180deg); }
.item:is(.permission, .answer) + .fold { color: var(--text); }
.subs { grid-column: 1 / -1; display: flex; flex-direction: column; gap: 0.35rem; padding: 0.1rem 0.5rem 0.5rem 1.2rem; }
.subs li { display: grid; grid-template-columns: 1rem minmax(0, 1fr); column-gap: 0.55rem; font-size: 0.93rem; line-height: 1.4; overflow-wrap: anywhere; }
.subs .slot { margin-top: 0.1rem; color: var(--wait-edge); } .subs .working .slot { color: var(--accent); }
.subs .d { grid-column: 2; color: var(--muted); font-size: 0.86rem; } .subs :is(.permission, .answer) .d, .item:is(.permission, .answer) ~ .subs .d { color: var(--text); }
.live .none { padding: 0.3rem 1rem; color: var(--muted); font-size: 0.93rem; }
/* Grey bars until the sessions are read. */
.ghosts i { display: block; height: 0.72rem; border-radius: 4px; background: var(--line); }
.live .ghosts { padding: 0.8rem 1rem; } .live .ghosts i + i { margin-top: 1.3rem; }

/* This computer, next to the heading of each page. */
.host { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 0.4rem; max-width: 100%; padding: 0.2rem 0.7rem; border: 1px solid var(--line); border-radius: 99px; background: var(--surface); font-family: var(--mono); font-size: 0.86rem; overflow-wrap: anywhere; }
.flag { padding: 0 0.5rem; border-radius: 99px; background: var(--wait); color: var(--on-wait); font: 600 0.86rem system-ui, sans-serif; }
/* In the tab bar, only while a terminal hides the heading. */
.strip > .host { flex: none; flex-wrap: nowrap; align-self: center; max-width: 40%; margin-left: auto; }
.strip > .host > :first-child { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.strip > .host > .flag { flex: none; }
.strip > .host + .back { margin-left: 0.5rem; }
body:not(.split) .strip > .host { display: none; }

.toggle { display: flex; padding: 2px; border-radius: 7px; background: var(--bg); box-shadow: inset 0 0 0 1px var(--line); }
.toggle button { height: 1.8rem; padding: 0 0.8rem; border-radius: 5px; color: var(--muted); }
.toggle button[aria-pressed="true"] { background: var(--tint); color: var(--accent); font-weight: 600; }

#body { position: relative; grid-area: 2 / 2; min-width: 0; min-height: 0; outline: 0; }
#body.page { padding: 1.75rem 1.5rem 5rem; }

.mark { width: 1rem; height: 1rem; flex: none; }
.mark.running { color: var(--accent); animation: spin 900ms linear infinite; }
.mark .still { display: none; }
@keyframes spin { to { transform: rotate(360deg); } }

/* Side panel: a modal drawer over the page, which keeps its full width. */
#view { position: fixed; inset: 0 0 0 auto; margin: 0; width: min(42rem, 100vw); max-width: none; height: 100dvh; max-height: none; padding: 0; border: 0; border-left: 1px solid var(--line); background: var(--surface); color: var(--text); box-shadow: 0 24px 64px #0004; transform: translateX(100%); transition: transform 220ms var(--ease-drawer), overlay 220ms allow-discrete, display 220ms allow-discrete; }
#view[open] { display: flex; flex-direction: column; transform: none; transition-duration: 300ms; @starting-style { transform: translateX(100%); } }
#view::backdrop { background: #0000; transition: background-color 220ms ease, overlay 220ms allow-discrete, display 220ms allow-discrete; }
#view[open]::backdrop { background: #0005; @starting-style { background: #0000; } }
#view.instant, #view.instant::backdrop { transition: none; }
#view > header { padding: 0.9rem 0.9rem 0.8rem 1.25rem; border-bottom: 1px solid var(--line); }
#view h2 { margin-top: 0.4rem; font-size: 1.14rem; line-height: 1.4; font-weight: 600; overflow-wrap: anywhere; }
#view header p { color: var(--muted); overflow-wrap: anywhere; }
#view header p.running { color: var(--accent); }
.pager { display: flex; align-items: center; gap: 0.3rem; }
.pager .num { color: var(--muted); margin-right: auto; white-space: nowrap; }
.side-body { flex: 1; min-height: 0; }
.side-body:focus-visible { outline-offset: -2px; }
.side-body > section { padding: 0.9rem 1.25rem 1.1rem; }
.side-body > section + section { border-top: 1px solid var(--line); }
.side-body > section > h3 { margin: 0 0 0.35rem; font-size: 1rem; font-weight: 400; color: var(--muted); }
.md { overflow-wrap: anywhere; }
.md ul { list-style: disc; } .md ol { list-style: decimal; }
.md.plain { white-space: pre-wrap; }

/* Canvas */
.stage { position: relative; height: 100%; overflow: clip; cursor: grab; touch-action: none; user-select: none; background: radial-gradient(circle, light-dark(#d3d8dd, #2a2f35) 0.8px, transparent 1.2px); }
.stage.drag { cursor: grabbing; }
.stage:focus-visible { outline-offset: -3px; }
.world { position: absolute; left: 0; top: 0; transform-origin: 0 0; }
.world .cap, .world .node, .wires { position: absolute; }
.wires { left: 0; top: 0; width: 1px; height: 1px; overflow: visible; pointer-events: none; fill: none; stroke: var(--done); stroke-width: 1.4; }
.wires path { opacity: 0.55; transition: opacity 120ms ease; }
.wires .run, .wires .lit { stroke: var(--accent); opacity: 1; } .wires .ask { stroke: var(--wait-edge); stroke-width: 2; opacity: 1; }
.wires.picked path:not(.lit) { opacity: 0.18; }
.cap { color: var(--muted); font-size: 12.5px; line-height: 18px; }
.node { display: flex; align-items: center; gap: 7px; padding: 0 11px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface); font-size: 13.5px; line-height: 18px; box-shadow: 0 1px 2px #0000000d; }
.node .words { min-width: 0; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; overflow: hidden; overflow-wrap: anywhere; }
.node.running { border-color: var(--accent); background: var(--tint); color: var(--accent); }
.node.waiting { border: 2px solid var(--wait-edge); background: var(--wait-tint); }
.node.unknown { border-style: dashed; border-color: var(--warn); }
.node.root { background: var(--bg); font-weight: 600; }
.node.leaf { justify-content: space-between; }
.node.leaf .words { -webkit-line-clamp: 1; }
.node .num { display: flex; align-items: center; gap: 0.2rem; flex: none; color: var(--muted); font-size: 12.5px; }
.node .num svg { width: 0.95rem; height: 0.95rem; }
.node.unused { color: var(--muted); }
.node[aria-pressed="true"], .node[aria-expanded="true"] { border-color: var(--accent); background: var(--tint); box-shadow: 0 0 0 1px var(--accent); }
.node.dim { opacity: 0.35; }
.far .node.job, .far .node.end { padding: 0 8px; font-size: 16.5px; line-height: 19px; } .far .node.job .words { -webkit-line-clamp: 3; } .far .cap { font-size: 15.5px; }
.node.asks { display: block; padding: 14px 16px; border-color: var(--wait-edge); background: var(--wait-tint); cursor: inherit; font-size: 14.5px; line-height: 20px; font-weight: 600; }
.node.asks .words { -webkit-line-clamp: 6; }
.node.asks::before { content: "Waiting for you"; display: block; margin-bottom: 8px; width: max-content; padding: 1px 9px; border-radius: 99px; background: var(--wait); color: var(--on-wait); font-size: 12.5px; }
.zoom { position: absolute; left: 0.75rem; bottom: 0.75rem; display: flex; padding: 2px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface); cursor: default; }
.zoom .btn { height: 1.9rem; min-width: 1.9rem; padding: 0 0.55rem; color: var(--muted); font-weight: 400; }

#keys { position: fixed; inset: auto auto 3.8rem 0.8rem; margin: 0; width: 20rem; max-height: calc(100dvh - 4.6rem); overflow: auto; padding: 0.9rem 1.1rem; border: 1px solid var(--line); border-radius: 9px; background: var(--surface); color: var(--text); box-shadow: 0 8px 28px #0003; }
#keys h2 { margin-bottom: 0.4rem; font-size: 1rem; font-weight: 600; }
#keys dl { margin: 0; display: grid; grid-template-columns: 1fr auto; gap: 0.25rem; } #keys dt { color: var(--muted); } #keys dd { margin: 0; } #keys p { margin-top: 0.6rem; color: var(--muted); font-size: 0.93rem; }

.halt { display: flex; flex-wrap: wrap; gap: 0.35rem; }
.halt p { flex: 1 1 100%; }
.halt p:empty { display: none; }
.halt .risk { color: var(--danger); box-shadow: inset 0 0 0 1px var(--danger); }

.toast { position: fixed; inset: auto auto 1.5rem 50%; margin: 0; border: 0; display: flex; align-items: center; gap: 1rem; min-height: 2.6rem; max-width: calc(100vw - 2rem); padding: 0.3rem 1rem; border-radius: 8px; background: var(--text); color: var(--bg); transform: translate(-50%, 0); transition: transform 240ms var(--ease-out), opacity 240ms var(--ease-out), visibility 240ms; }
.toast:not(:popover-open) { display: none; }
.toast.off { opacity: 0; visibility: hidden; transform: translate(-50%, 60%); transition-duration: 160ms; }
.toast p { overflow-wrap: anywhere; }
.toast button { font-weight: 600; text-decoration: underline; text-underline-offset: 3px; }

@media (hover: hover) and (pointer: fine) {
  .top nav a:hover, .toggle button:not([aria-pressed="true"]):hover { color: var(--text); }
  .btn:not(.main, .soft, :disabled, [aria-disabled="true"]):hover { background: var(--tint); }
  .btn.main:hover { background: color-mix(in srgb, var(--accent) 88%, var(--text)); }
  .btn.soft:hover { background: color-mix(in srgb, var(--accent) 18%, var(--tint)); }
  button.node:hover { border-color: var(--accent); }
  .item:not(.permission, .answer):hover { background: var(--tint); }
}
@media (pointer: coarse) { .btn, .toggle button, .top nav a { min-height: 44px; } .btn.icon { min-width: 44px; } .item { min-height: 44px; } .btn.fold { height: 44px; margin: 0; } }
@media (max-width: 760px) {
  body { grid-template-columns: minmax(0, 1fr); grid-template-rows: auto auto minmax(0, 1fr); }
  .top { grid-area: 1 / 1; flex-direction: row; flex-wrap: wrap; align-items: center; gap: 0.5rem; overflow: visible; padding: 0.6rem 1rem 0; border-right: 0; border-bottom: 1px solid var(--line); } .brand { width: 100%; padding: 0; }
  .top nav ul { display: flex; } .top .btn.main { width: auto; } .top .btn.main kbd { display: none; } .top > .btn.icon { margin: 0 0 0 auto; order: 1; }
  .live { order: 2; flex: none; min-height: 0; width: calc(100% + 2rem); margin: 0.1rem -1rem 0; }
  .live > summary { pointer-events: auto; cursor: pointer; min-height: 44px; padding: 0 1rem; }
  .live > summary svg { display: block; margin-left: auto; }
  .live > summary .badge { display: inline; }
  .live[open] > summary svg { transform: rotate(180deg); }
  .live > ul { max-height: 55dvh; padding: 0 0.6rem 0.6rem; }
  #body { grid-area: 3 / 1; } #body.page { padding: 1rem 0.75rem 4rem; }
}
@media (prefers-reduced-motion: reduce) {
  .mark.running { animation: none; } .mark .arc { display: none; } .mark .still { display: block; }
  .btn, .toast { transition: opacity 160ms ease; } .btn:active { transform: none; }
  #view, #view[open] { transform: none; transition: opacity 160ms ease, overlay 160ms allow-discrete, display 160ms allow-discrete; }
  #view { opacity: 0; } #view[open] { opacity: 1; @starting-style { opacity: 0; transform: none; } }
  .toast.off { transform: translate(-50%, 0); }
}
` }));

  const $ = (q, n = document) => n.querySelector(q), $$ = (q, n = document) => [...n.querySelectorAll(q)];
  // Log text is untrusted: it only ever goes in through textContent. innerHTML is for fixed markup only.
  const el = (tag, className = '', text = '') => Object.assign(document.createElement(tag), { className, textContent: text });
  const put = (node, text) => { text = String(text); if (node.textContent !== text) node.textContent = text; };
  const set = (node, attrs) => { for (const [k, v] of Object.entries(attrs)) if (node.getAttribute(k) !== String(v)) node.setAttribute(k, v); };
  const count = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

  const ICONS = {
    waiting: '<circle cx="8" cy="8" r="6.5"/><path d="M8 4.8v3.9M8 11.2v.01" stroke-width="1.9"/>',
    running: '<circle cx="8" cy="8" r="6" opacity=".25" stroke-width="2"/><path class="arc" d="M8 2a6 6 0 0 1 6 6" stroke-width="2"/><g class="still"><circle cx="8" cy="8" r="6" stroke-width="2"/><circle cx="8" cy="8" r="2.2" fill="currentColor" stroke="none"/></g>',
    done: '<path d="m4 8.5 2.7 2.7L12 5.5"/>',
    idle: '<path d="M5 8h6"/>',
    stopped: '<rect x="4.5" y="4.5" width="7" height="7" rx="1"/>',
    answer: '<circle cx="8" cy="8" r="6.5"/><path d="M6.2 6.3a1.8 1.8 0 1 1 2.6 1.6c-.5.3-.8.6-.8 1.1M8 11.2v.01" stroke-width="1.7"/>',
    unknown: '<path d="M5.8 6.1a2.2 2.2 0 1 1 3.3 1.9c-.7.4-1.1.8-1.1 1.6M8 12v.01" stroke-width="1.7"/>',
    plus: '<path d="M8 3v10M3 8h10"/>', minus: '<path d="M3 8h10"/>',
    hide: '<path d="M2 2l12 12M6.3 4A6.6 6.6 0 0 1 8 3.8c3.6 0 6 4.2 6 4.2a11 11 0 0 1-1.7 2.2M4.2 5.3A11 11 0 0 0 2 8s2.4 4.2 6 4.2c1 0 1.9-.3 2.7-.7"/>',
    close: '<path d="m4 4 8 8M12 4l-8 8"/>', left: '<path d="m10 4-4 4 4 4"/>', right: '<path d="m6 4 4 4-4 4"/>',
    file: '<path d="M4 2h5l3 3v9H4zM9 2v3h3"/>', chev: '<path d="m4 6 4 4 4-4"/>',
    columns: '<rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M8 3v10"/>', rows: '<rect x="2" y="3" width="12" height="10" rx="1.5"/><path d="M2 8h12"/>',
    zoom: '<path d="M9.5 2.5h4v4M6.5 13.5h-4v-4M13.5 2.5 9 7M2.5 13.5 7 9"/>',
  };
  function icon(name, className = '') {
    const box = document.createElement('template');
    box.innerHTML = `<svg class="${className}" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name]}</svg>`;
    return box.content.firstChild;
  }
  // Rebuilt only when the status changes, so a poll never restarts the spinner.
  function mark(slot, status) {
    if (slot.dataset.status === status) return;
    slot.dataset.status = status;
    slot.replaceChildren(...(status ? [icon(status, `mark ${status}`)] : []));
  }
  // Moving a card restarts its CSS animation, so every spinner is pinned to the page clock.
  document.addEventListener('animationstart', (e) => { if (e.animationName === 'spin') for (const a of e.target.getAnimations()) a.startTime = 0; });

  // Updates a list in place by key, so focus, hover and scroll survive a poll.
  function sync(parent, items, key, make, update) {
    const old = new Map([...parent.children].map((n) => [n.dataset.key, n]));
    items.forEach((item, i) => {
      const k = String(key(item, i));
      let n = old.get(k);
      if (n) old.delete(k);
      else { n = make(item, i); n.dataset.key = k; }
      update(n, item, i);
      if (parent.children[i] !== n) parent.insertBefore(n, parent.children[i] || null);
    });
    old.forEach((n) => n.remove());
  }

  // Markdown when the renderer is loaded, else plain text. Unchanged text is left alone, so a poll keeps the selection.
  function md(node, text) {
    if (node.source === text) return;
    node.source = text;
    node.classList.toggle('plain', !window.renderMd);
    if (window.renderMd) window.renderMd(node, text);
    else node.textContent = text;
  }

  // True while the last input was a key: then nothing slides or glides.
  let keyed = false;
  document.addEventListener('keydown', () => { keyed = true; }, true);
  document.addEventListener('pointerdown', () => { keyed = false; }, true);

  /* ---------- Sidebar ---------- */
  const home = location.pathname === '/';
  const tab = (href, label, testId) => `<li><a href="${href}" data-test-id="${testId}"${location.pathname === href ? ' aria-current="page"' : ''}>${label}</a></li>`;
  // Only the Sessions page may open a session, so elsewhere the button leads there.
  const fresh = 'class="btn main" id="new-session" data-test-id="runs-new-session"';
  document.body.insertAdjacentHTML('afterbegin', `<a class="skip" href="#body">Skip to content</a>
  <header class="top">
    <div class="brand">Agent Dashboard</div>
    ${home ? `<button type="button" ${fresh}>New session<kbd aria-hidden="true">N</kbd></button>` : `<a href="/#new" ${fresh}>New session<kbd aria-hidden="true">N</kbd></a>`}
    <nav aria-label="Pages"><ul>${tab('/', 'Sessions', 'runs-overview')}${tab('/workflows', 'Workflows', 'runs-workflows')}${tab('/skills', 'Skills', 'runs-skills')}${tab('/tailscale', 'Tailscale', 'runs-tailscale')}</ul></nav>
    <details class="live" data-test-id="sidebar-live">
      <summary data-test-id="sidebar-live-toggle"><span>Active now</span><span class="badge num" hidden></span></summary>
      <ul class="scroll" aria-label="Active sessions" data-test-id="sidebar-live-list" hidden></ul>
      <div class="ghosts" aria-hidden="true"><i style="width: 80%"></i><i style="width: 62%"></i><i style="width: 71%"></i></div>
      <p class="none" data-test-id="sidebar-live-empty" hidden>Nothing is running. A session shows here when it works or needs you.</p>
    </details>
    <button type="button" class="btn icon" popovertarget="keys" aria-label="Keyboard shortcuts" title="Keyboard shortcuts (?)" data-test-id="nav-shortcuts">?</button>
  </header>`);
  document.body.insertAdjacentHTML('beforeend', `<div id="keys" popover><h2>Keyboard</h2><dl>
    <dt>Next, previous</dt><dd><kbd>J</kbd> <kbd>K</kbd></dd><dt>Step through side panel</dt><dd><kbd>←</kbd> <kbd>→</kbd> or <kbd>J</kbd> <kbd>K</kbd></dd><dt>Open or close</dt><dd><kbd>Enter</kbd> <kbd>Esc</kbd></dd>
    <dt>Switch view</dt><dd><kbd>V</kbd></dd><dt>Fit canvas</dt><dd><kbd>F</kbd></dd><dt>Zoom canvas</dt><dd><kbd>+</kbd> <kbd>−</kbd> or <kbd>Ctrl</kbd> scroll</dd><dt>Pan canvas</dt><dd>Drag or arrow keys</dd>
    <dt>Search skills</dt><dd><kbd>/</kbd></dd><dt>New session</dt><dd><kbd>N</kbd></dd><dt>Terminal here</dt><dd><kbd>T</kbd></dd><dt>Hide session</dt><dd><kbd>H</kbd></dd><dt>Terminal to reply box</dt><dd><kbd>F6</kbd></dd><dt>Split right, down</dt><dd><kbd>Alt</kbd> <kbd>Shift</kbd> <kbd>+</kbd> or <kbd>−</kbd></dd><dt>Move between panes</dt><dd><kbd>Alt</kbd> <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd></dd><dt>Close pane, in the desktop app</dt><dd><kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>W</kbd></dd></dl>
    <p>In a normal browser window, Ctrl+Shift+W closes the whole window, and a page cannot prevent that. Use the × of the pane there. Nothing is lost: the terminals and tabs stay on the server.</p></div>
  <div class="toast off" id="toast" role="status" popover="manual"><p></p><button type="button" id="undo" data-test-id="toast-undo">Undo</button></div>`);
  $('.skip').onclick = (e) => { e.preventDefault(); $('#body').focus(); };

  const TITLE = document.title;
  const badge = el('span', 'badge num');
  function waiting(n) {
    put(badge, `${n} waiting`);
    if (n && !badge.isConnected) $('.top nav a').append(badge);
    if (!n) badge.remove();
    document.title = n ? `(${n}) ${TITLE}` : TITLE;
  }

  /* ---------- Active now ---------- */
  // In display order: what needs the user first. [word, mark]
  const STATES = { permission: ['Permission', 'waiting'], answer: ['Question', 'answer'], finished: ['Finished', 'done'], working: ['Working', 'running'], idle: ['Idle', 'idle'] };
  // By session that worked and was not opened since, on this device: 0 while it works, then the time it stopped.
  const WORKED = 'runs-worked-sessions';
  // A stop counts once a later poll still sees it: between a sub-agent's report and the main chat reading it, nothing seems to work.
  const SETTLE_MS = 3500;
  const readWorked = () => { try { return new Map(Object.entries(JSON.parse(localStorage.getItem(WORKED)) || {})); } catch { return new Map(); } };
  // The same rule as the desktop notifications (app/src/watch.rs).
  const working = (s) => !s.terminal?.only && (s.source ? s.status === 'active'
    : !!s.mainWorking || s.agents.some((a) => a.status === 'running' || (s.status === 'active' && a.status === 'unknown')));

  // The sub-agents that work or wait, by the rule of the sprite (app/src/watch.rs).
  const openAgents = (s) => s.agents.flatMap(({ id, status, description, waitingFor }) => {
    const state = status === 'waiting' ? (waitingFor === 'Waiting for permission' ? 'permission' : 'answer')
      : status === 'running' || (status === 'unknown' && s.status === 'active') ? 'working' : '';
    const detail = state === 'answer' ? waitingFor || STATES.answer[0] : state === 'permission' ? STATES.permission[0] : status === 'unknown' ? 'Running, quiet for 2 minutes' : 'Running';
    return state ? [{ id, name: description?.trim() || 'Sub-agent with no description', state, detail }] : [];
  });
  // The sessions whose sub-agents show. Kept for this tab, because a click on the Skills page leaves the page.
  const UNFOLDED = 'runs-unfolded-sessions';
  const unfolded = new Set();
  try { for (const id of JSON.parse(sessionStorage.getItem(UNFOLDED)) || []) unfolded.add(id); } catch {}
  function unfold(id, on) {
    if (on) unfolded.add(id); else unfolded.delete(id);
    try { sessionStorage.setItem(UNFOLDED, JSON.stringify([...unfolded])); } catch {}
  }

  const box = $('.live'), summary = $('summary', box), list = $('ul', box), none = $('.none', box);
  summary.append(icon('chev'));
  // Always open on a wide screen. On a phone it is closed until asked for.
  const phone = matchMedia('(max-width: 760px)');
  const fit = () => { box.open = !phone.matches; summary.tabIndex = phone.matches ? 0 : -1; };
  phone.addEventListener('change', fit);
  fit();
  // The Sessions page replaces this: it opens the session in place.
  let openLive = (id) => { location.href = `/#sessions/${encodeURIComponent(id)}`; };
  const onLive = (open) => { openLive = open; };

  const ageOf = (ms) => (ms < 60000 ? 'now' : ms < 3600000 ? `${Math.floor(ms / 60000)} min` : ms < 86400000 ? `${Math.floor(ms / 3600000)} h` : `${Math.floor(ms / 86400000)} d`);
  function makeItem(row) {
    const li = el('li'), button = el('button', 'item'), fold = el('button', 'btn icon fold'), subs = el('ul', 'subs'), key = row.s.id.replace(/[^a-zA-Z0-9]+/g, '-');
    button.type = fold.type = 'button';
    button.dataset.testId = `sidebar-session-${key}`;
    button.append(el('span', 'slot'), el('span', 't'), el('span', 's'));
    button.lastChild.append(el('b'), el('span'));
    button.onclick = () => { unfold(row.s.id, true); li.fold(); if (phone.matches) box.open = false; else li.scrollIntoView({ block: 'nearest' }); openLive(row.s.id); };
    fold.dataset.testId = `sidebar-session-agents-${key}`;
    fold.append(icon('chev'));
    fold.onclick = () => { unfold(row.s.id, !unfolded.has(row.s.id)); li.fold(); if (!subs.hidden) li.scrollIntoView({ block: 'nearest' }); };
    // Nothing to unfold without a sub-agent that works or waits.
    li.fold = () => {
      const on = unfolded.has(row.s.id), some = !!subs.children.length;
      fold.hidden = !some;
      subs.hidden = !some || !on;
      set(fold, { 'aria-expanded': some && on });
    };
    li.append(button, fold, subs);
    return li;
  }

  // sessions: from /api/runs. open: ids the page shows now, so a finished one among them is seen. tabOf: the name of its tab.
  function live(sessions, open = new Set(), current = null, tabOf = () => null) {
    const worked = readWorked(), now = Date.now(), rows = [];
    for (const s of sessions) {
      const runs = s.terminal?.exited === null, age = Math.max(0, now - (Date.parse(s.lastActivity) || 0));
      let state = '';
      // Closed by the user, so its end is not news.
      if (s.terminal?.closed) worked.delete(s.id);
      if (s.status === 'waiting') { state = s.waitingFor === 'Waiting for permission' ? 'permission' : 'answer'; worked.delete(s.id); }
      else if (working(s)) { state = 'working'; worked.set(s.id, 0); }
      else if (worked.has(s.id)) {
        const since = worked.get(s.id) || now;
        worked.set(s.id, since);
        state = now - since < SETTLE_MS ? 'working' : 'finished';
        if (state === 'finished' && open.has(s.id) && !document.hidden) { worked.delete(s.id); state = ''; }
        // Older ones are not on the Sessions page, so they could not be opened.
        else if (!runs && age > 86400000) state = '';
      }
      if (!state && runs) state = 'idle';
      if (state && !s.hidden) rows.push({ s, state, age, runs });
    }
    try { localStorage.setItem(WORKED, JSON.stringify(Object.fromEntries([...worked].slice(-200)))); } catch {}

    const order = Object.keys(STATES);
    rows.sort((a, b) => order.indexOf(a.state) - order.indexOf(b.state) || a.age - b.age);
    const focused = list.contains(document.activeElement) && document.activeElement;
    sync(list, rows, (row) => row.s.id, makeItem, (li, { s, state, age, runs }) => {
      const [button, fold, subs] = li.children, agents = openAgents(s), [slot, title, sub] = button.children, name = s.title || 'No title';
      button.className = `item ${state}`;
      mark(slot, STATES[state][1]);
      put(title, name);
      button.title = name;
      put(sub.firstChild, STATES[state][0]);
      const folder = s.cwd?.split(/[\\/]/).filter(Boolean).pop() || s.project || 'no project';
      const tab = tabOf(s);
      put(sub.lastChild, [` · ${folder}`, tab && tab !== folder && `tab ${tab}`, agents.length && count(agents.length, 'sub-agent'), ageOf(age), !runs && 'view only'].filter(Boolean).join(' · '));
      if (s.id === current) button.setAttribute('aria-current', 'true');
      else button.removeAttribute('aria-current');
      set(fold, { 'aria-label': `Sub-agents of ${name}` });
      set(subs, { 'aria-label': `Sub-agents of ${name}` });
      sync(subs, agents, (a) => a.id, () => { const one = el('li'); one.append(el('span', 'slot'), el('span'), el('span', 'd')); return one; }, (one, a) => {
        one.className = a.state;
        mark(one.children[0], STATES[a.state][1]);
        put(one.children[1], a.name);
        put(one.children[2], a.detail);
      });
      li.fold();
    });
    if (focused && focused.isConnected && focused !== document.activeElement) focused.focus({ preventScroll: true });

    const n = rows.filter((r) => r.state === 'permission' || r.state === 'answer').length, waits = $('.badge', summary);
    put($('span', summary), `Active now (${rows.length})`);
    put(waits, `${n} waiting`);
    waits.hidden = !n;
    list.hidden = !rows.length;
    none.hidden = !!rows.length;
    $('.ghosts', box).hidden = true;
    waiting(n);
  }

  let toastTimer;
  function toast(text, undo) {
    const box = $('#toast');
    put($('p', box), text);
    $('#undo').hidden = !undo;
    $('#undo').onclick = () => { box.classList.add('off'); undo(); };
    if (box.matches(':popover-open')) box.hidePopover();
    box.showPopover();
    box.offsetWidth; // so that it slides in
    box.classList.remove('off');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => box.classList.add('off'), 6000);
  }

  /* ---------- Side panel ---------- */
  // noun: what Previous and Next step through. onStep(by) moves, onClose() runs after any kind of close.
  function makePanel({ noun, testIds, onStep, onClose }) {
    const dialog = el('dialog');
    dialog.id = 'view';
    dialog.innerHTML = `<header><div class="pager"><span class="num" aria-live="polite"></span>
      <button type="button" class="btn icon" aria-label="Previous ${noun}" title="Previous ${noun} (← or K)" data-test-id="details-previous"></button>
      <button type="button" class="btn icon" aria-label="Next ${noun}" title="Next ${noun} (→ or J)" data-test-id="details-next"></button>
      <button type="button" class="btn icon" id="close" aria-label="Close" title="Close (Esc)" data-test-id="${testIds.close}"></button></div>
      <h2 id="title"></h2></header><div class="side-body scroll" tabindex="0" autofocus role="region" aria-label="Details" data-test-id="${testIds.body}"></div>`;
    dialog.dataset.testId = testIds.panel;
    dialog.setAttribute('aria-labelledby', 'title');
    document.body.append(dialog);
    const [position, previous, next, close] = $('.pager', dialog).children, body = $('.side-body', dialog);
    previous.append(icon('left')); next.append(icon('right')); close.append(icon('close'));
    const step = (by) => { if ((by < 0 ? previous : next).getAttribute('aria-disabled') !== 'true') onStep(by); };
    previous.onclick = () => step(-1);
    next.onclick = () => step(1);
    close.onclick = () => dialog.close();
    dialog.onclick = (e) => { if (e.target === dialog) dialog.close(); };
    // Fires a moment later, when another item may already be open again.
    dialog.onclose = () => { if (!dialog.open) onClose(); };
    return {
      dialog, body, head: $('header', dialog),
      show(at, total, title) {
        put(position, `${at + 1} of ${total}`);
        set(previous, { 'aria-disabled': at <= 0 });
        set(next, { 'aria-disabled': at >= total - 1 });
        put($('#title'), title);
        if (dialog.open) return;
        dialog.classList.toggle('instant', keyed);
        dialog.showModal();
      },
      close() { if (dialog.open) { dialog.classList.toggle('instant', keyed); dialog.close(); } },
      // Arrows stay with code blocks, which scroll.
      key(e) {
        const by = (e.target.closest('pre, .md-table') || e.shiftKey ? 0 : { ArrowLeft: -1, ArrowRight: 1 }[e.key]) || { j: 1, k: -1 }[e.key.toLowerCase()];
        if (by) { step(by); e.preventDefault(); }
      },
    };
  }

  /* ---------- Canvas ---------- */
  // Draws { nodes, wires, caps } and handles pan and zoom. Nodes are kept by id, so a redraw keeps focus.
  // inList: sized to its graph, and a plain scroll still scrolls the page until the canvas has focus.
  function makeCanvas({ inList = false, onHover = () => {} } = {}) {
    const NS = 'http://www.w3.org/2000/svg';
    const stage = el('div', 'stage'), world = el('div', 'world'), wires = document.createElementNS(NS, 'svg'), caps = el('div'), nodes = el('div'), zoom = el('div', 'zoom');
    set(stage, { tabindex: 0, role: 'group', 'aria-label': 'Canvas. Arrow keys pan, plus and minus zoom, F fits everything.' });
    set(wires, { class: 'wires', 'aria-hidden': 'true' });
    set(zoom, { role: 'group', 'aria-label': 'Zoom' });
    const button = (label, testId, content, act) => {
      const b = el('button', 'btn');
      b.type = 'button';
      b.title = label;
      b.dataset.testId = testId;
      b.append(content);
      if (typeof content !== 'string') b.setAttribute('aria-label', label);
      b.onclick = act;
      return b;
    };
    zoom.append(button('Zoom out', 'canvas-zoom-out', icon('minus'), () => zoomMid(0.8)), button('Zoom in', 'canvas-zoom-in', icon('plus'), () => zoomMid(1.25)), button('Fit everything (F)', 'canvas-fit', 'Fit', () => fit()));
    world.append(wires, caps, nodes);
    stage.append(world, zoom);

    let graph = { nodes: [], wires: [], caps: [] }, cam = null, tween = 0, hold = null, dragged = false;
    const clamp = (z) => Math.min(2.5, Math.max(0.08, z));

    function draw(next) {
      graph = next;
      sync(caps, graph.caps, (c) => c.id, () => el('div', 'cap cut'), (n, c) => { put(n, c.text); Object.assign(n.style, { left: `${c.x}px`, top: `${c.y}px`, width: `${c.w}px` }); });
      sync(nodes, graph.nodes.filter((n) => !n.point), (n) => n.id, (n) => {
        const node = el(n.onclick ? 'button' : 'div');
        if (n.onclick) node.type = 'button';
        node.append(el('span', 'slot'), el('span', 'words'), el('span', 'num'));
        node.children[0].hidden = node.children[2].hidden = true;
        return node;
      }, (node, n) => {
        const [slot, words, num] = node.children;
        node.className = `node ${n.cls || ''}`;
        node.dataset.node = n.id;
        if (n.testId) node.dataset.testId = n.testId;
        if (n.title) node.title = n.title;
        node.onclick = n.onclick || null;
        set(node, n.attrs || {});
        mark(slot, n.mark || '');
        slot.hidden = !n.mark;
        put(words, n.text);
        num.hidden = !n.num;
        if (n.numIcon && !num.firstChild) num.append(icon(n.numIcon), el('span'));
        put(n.numIcon ? num.lastChild : num, n.num || '');
        Object.assign(node.style, { left: `${n.x}px`, width: `${n.w}px`, height: n.h ? `${n.h}px` : '' });
        if (!n.auto) node.style.top = `${n.y}px`;
      });
      // A node of unknown height is centred once it can be measured.
      for (const n of graph.nodes) if (n.auto) { const node = find(n.id); n.h = node.offsetHeight; n.y = -n.h / 2; node.style.top = `${n.y}px`; node.style.height = ''; }
      const at = new Map(graph.nodes.map((n) => [n.id, n]));
      wires.replaceChildren(...graph.wires.map(([a, b, cls]) => {
        const p = at.get(a), q = at.get(b), x = p.x + p.w, y = p.y + p.h / 2, v = q.y + q.h / 2, m = (x + q.x) / 2;
        const path = document.createElementNS(NS, 'path');
        set(path, { class: cls || '', d: `M${x} ${y}C${m} ${y} ${m} ${v} ${q.x} ${v}` });
        return path;
      }));
      if (inList) { const b = bounds(); stage.style.height = `${Math.min(innerHeight * 0.65, Math.max(220, b.h * scale(b) + 130))}px`; }
      if (cam && !cam.auto) paint(); else (cam?.auto || start)(true);
    }
    const find = (id) => $(`[data-node="${CSS.escape(id)}"]`, nodes);
    function bounds() {
      const all = [...graph.nodes, ...graph.caps.map((c) => ({ ...c, h: 18 }))], x = Math.min(...all.map((n) => n.x)), y = Math.min(...all.map((n) => n.y));
      return { x, y, w: Math.max(...all.map((n) => n.x + n.w)) - x, h: Math.max(...all.map((n) => n.y + n.h)) - y };
    }
    // Too wide to read when fitted: keep it readable and let the user pan.
    const scale = (b) => { const z = Math.min(1, (stage.clientWidth - 40) / b.w); return z < 0.45 ? 0.7 : z; };
    function paint() {
      const g = 22 * cam.z * (cam.z < 0.5 ? 2 : 1);
      world.style.transform = `translate(${cam.x}px,${cam.y}px) scale(${cam.z})`;
      world.classList.toggle('far', cam.z < 0.88);
      stage.style.backgroundSize = `${g}px ${g}px`;
      stage.style.backgroundPosition = `${cam.x}px ${cam.y}px`;
    }
    function fly(to, instant) {
      cancelAnimationFrame(tween);
      const from = cam;
      cam = to;
      if (!from || instant || keyed || matchMedia('(prefers-reduced-motion: reduce)').matches) return paint();
      const began = performance.now(), frame = (now) => {
        const t = Math.min(1, Math.max(0, (now - began) / 220)), e = 1 - (1 - t) ** 4;
        cam = t < 1 ? { x: from.x + (to.x - from.x) * e, y: from.y + (to.y - from.y) * e, z: from.z + (to.z - from.z) * e, auto: to.auto } : to;
        paint();
        if (t < 1) tween = requestAnimationFrame(frame);
      };
      cam = from;
      tween = requestAnimationFrame(frame);
    }
    function look(z, auto, instant) {
      const b = bounds(), W = stage.clientWidth, H = stage.clientHeight;
      if (!W || !graph.nodes.length) return;
      // Centred, or from its start where it does not fit.
      const x = b.w * z > W - 38 ? 20 : (W - b.w * z) / 2, y = b.h * z > H - 58 ? 30 : (H - b.h * z) / 2;
      fly({ z, x: x - b.x * z, y: y - b.y * z, auto }, instant);
    }
    const whole = () => { const b = bounds(); return clamp(Math.min(1, (stage.clientWidth - 40) / b.w, (stage.clientHeight - 60) / b.h)); };
    const fit = (instant) => look(whole(), fit, instant);
    // The first look: everything, unless that would be too small to read.
    const start = (instant) => { const z = whole(); look(z < 0.45 ? 0.7 : z, start, instant); };
    function zoomAt(px, py, k, instant) {
      const z = clamp(cam.z * k);
      fly({ z, x: px - (px - cam.x) * z / cam.z, y: py - (py - cam.y) * z / cam.z }, instant);
    }
    const zoomMid = (k) => zoomAt(stage.clientWidth / 2, stage.clientHeight / 2, k);
    function reveal(id) {
      const n = graph.nodes.find((x) => x.id === id);
      if (!n || !cam) return;
      const shift = (a, size, max) => (a < 16 ? 16 - a : a + size > max - 16 ? max - 16 - a - size : 0);
      const dx = shift(n.x * cam.z + cam.x, n.w * cam.z, stage.clientWidth), dy = shift(n.y * cam.z + cam.y, n.h * cam.z, stage.clientHeight);
      if (dx || dy) fly({ z: cam.z, x: cam.x + dx, y: cam.y + dy });
    }

    stage.addEventListener('pointerdown', (e) => {
      dragged = false;
      if (e.target.closest('.zoom') || e.button > 1 || hold || !cam) return;
      cancelAnimationFrame(tween);
      hold = { id: e.pointerId, x: e.clientX, y: e.clientY, cam: { ...cam } };
    });
    stage.addEventListener('pointermove', (e) => {
      if (!hold || e.pointerId !== hold.id) return;
      const dx = e.clientX - hold.x, dy = e.clientY - hold.y;
      // A few pixels of jitter still counts as a click.
      if (!dragged) { if (Math.hypot(dx, dy) < 4) return; dragged = true; stage.setPointerCapture(e.pointerId); stage.classList.add('drag'); }
      cam = { z: hold.cam.z, x: hold.cam.x + dx, y: hold.cam.y + dy };
      paint();
    });
    for (const type of ['pointerup', 'pointercancel']) addEventListener(type, () => { hold = null; stage.classList.remove('drag'); });
    // A drag must not also open the node it started on.
    stage.addEventListener('click', (e) => { if (dragged) { dragged = false; e.stopPropagation(); } }, true);
    stage.addEventListener('wheel', (e) => {
      if (!cam || (inList && !e.ctrlKey && !stage.contains(document.activeElement))) return;
      e.preventDefault();
      const r = stage.getBoundingClientRect();
      zoomAt(e.clientX - r.left, e.clientY - r.top, Math.exp(-e.deltaY * (e.deltaMode ? 0.05 : e.ctrlKey ? 0.004 : 0.0014)), true);
    }, { passive: false });
    for (const [on, off] of [['pointerover', 'pointerout'], ['focusin', 'focusout']]) {
      stage.addEventListener(on, (e) => { const n = e.target.closest('.node'); if (n) onHover(n.dataset.node); });
      stage.addEventListener(off, (e) => { if (e.target.closest('.node')) onHover(null); });
    }
    stage.addEventListener('focusin', (e) => { if (e.target.matches('.node:focus-visible')) reveal(e.target.dataset.node); });
    new ResizeObserver(() => { if (cam?.auto && stage.clientWidth) cam.auto(true); }).observe(stage);

    return {
      stage, draw, reveal, wires, find,
      get graph() { return graph; },
      reset() { cancelAnimationFrame(tween); cam = null; },
      // True when the key was used.
      key(e) {
        if (!cam) return false;
        const pan = e.target.closest('.stage') === stage && { ArrowLeft: [80, 0], ArrowRight: [-80, 0], ArrowUp: [0, 80], ArrowDown: [0, -80] }[e.key];
        if (pan) fly({ z: cam.z, x: cam.x + pan[0], y: cam.y + pan[1] });
        else if (e.key.toLowerCase() === 'f') fit();
        else if (e.key === '+' || e.key === '=') zoomMid(1.25);
        else if (e.key === '-') zoomMid(0.8);
        else return false;
        return true;
      },
    };
  }

  // The keys the pages treat alike. handle(key, event) returns false for a key it does not use.
  function onKeys(panel, handle) {
    document.addEventListener('keydown', (e) => {
      if (e.ctrlKey || e.metaKey || e.altKey || $('dialog[open]:not(#view)')) return;
      if (e.target.matches('input, textarea, select')) { if (e.key === 'Escape') e.target.blur(); return; }
      const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;
      if (panel.dialog.open) return panel.key(e);
      if (key === '?') return $('#keys').togglePopover();
      if ($('#keys').matches(':popover-open')) return;
      if (handle(key, e) !== false) e.preventDefault();
    });
  }
  // J and K walk the rows; Enter opens the one in focus.
  function walk(items, by) {
    const at = items.indexOf(document.activeElement), to = items[at < 0 ? 0 : Math.max(0, Math.min(items.length - 1, at + by))];
    to?.focus({ preventScroll: true });
    if (to && !to.closest('.stage')) to.scrollIntoView({ block: 'nearest' });
  }

  // On the other pages nothing else reads the sessions, so the list is kept here.
  if (!home) {
    let timer = 0;
    const poll = async () => {
      clearTimeout(timer);
      if (document.hidden) return;
      try {
        live((await (await fetch('/api/runs')).json()).sessions);
      } catch { $('.ghosts', box).hidden = true; /* the next poll tries again */ }
      clearTimeout(timer);
      timer = setTimeout(poll, 4000);
    };
    document.addEventListener('visibilitychange', poll);
    poll();
  }

  // The first click asks, the second acts. Cancel comes first, so that a double click does nothing.
  // words: the button, the button that confirms, and what shows meanwhile.
  function makeConfirm([text, confirm, busy], testId, act) {
    const box = el('div', 'halt'), add = (className, text, id, act) => {
      const b = el('button', `btn ${className}`, text);
      b.type = 'button';
      b.dataset.testId = id;
      b.onclick = act;
      box.append(b);
      return b;
    };
    const show = (asks) => { first.hidden = asks; cancel.hidden = sure.hidden = note.hidden = !asks; box.classList.toggle('asks', asks); };
    const first = add('risk', text, testId, () => { show(true); cancel.focus(); });
    const cancel = add('quiet', 'Cancel', `${testId}-cancel`, () => { show(false); first.focus(); });
    const sure = add('risk', confirm, `${testId}-confirm`, async () => {
      show(false);
      first.disabled = true;
      put(first, busy);
      await act();
      first.disabled = false;
      put(first, text);
    });
    const note = el('p');
    note.id = `${testId}-note`;
    first.after(note);
    box.onkeydown = (e) => { if (e.key === 'Escape' && first.hidden) { e.stopPropagation(); cancel.click(); } };
    set(box, { role: 'group' });
    show(false);
    // label: what it does, in full. about: what the user has to know before confirming.
    box.update = (on, label, about = '') => {
      if (!on) show(false);
      box.hidden = !on;
      put(note, about);
      if (about) set(sure, { 'aria-describedby': note.id });
      set(box, { 'aria-label': label });
      set(first, { 'aria-label': label });
      set(sure, { 'aria-label': `Confirm: ${label[0].toLowerCase()}${label.slice(1)}` });
    };
    return box;
  }

  return { $, $$, el, put, set, count, icon, mark, sync, md, live, working, onLive, toast, makePanel, makeCanvas, makeConfirm, onKeys, walk, keyed: () => keyed };
})();
