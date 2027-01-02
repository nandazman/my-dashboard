// Where the terminals are: tabs, and in each a tree of split panes. The server keeps it for every window
// (src/layout.rs). A tab is { id, name, root }, a pane { id, terminal } and a split { dir, ratio, a, b }.
const Panes = (() => {
  /* ---------- Reading a tree ---------- */
  const leaves = (n) => (n.dir ? [...leaves(n.a), ...leaves(n.b)] : [n]);
  // The nodes from the root down to a pane.
  function way(n, id) {
    if (!n.dir) return n.id === id ? [n] : null;
    const rest = way(n.a, id) ?? way(n.b, id);
    return rest && [n, ...rest];
  }
  // A split has no id. The two panes at its line name it, also after changes elsewhere.
  const seam = (n) => `${leaves(n.a).at(-1).id} ${leaves(n.b)[0].id}`;
  const splits = (n) => (n.dir ? [n, ...splits(n.a), ...splits(n.b)] : []);
  // The nearest other pane that shows a terminal: it gets the room, and an empty pane its folder.
  function beside(root, id) {
    const up = way(root, id)?.reverse() ?? [];
    for (let i = 1; i < up.length; i++) {
      const found = leaves(up[i].a === up[i - 1] ? up[i].b : up[i].a).find((p) => p.terminal);
      if (found) return found;
    }
    return null;
  }
  // The places of the panes and of the lines between them, as parts of the whole. moved: { key, ratio } of a line that is dragged.
  function places(root, moved = null) {
    const panes = [], lines = [];
    (function walk(n, x, y, w, h) {
      if (!n.dir) return panes.push({ pane: n, x, y, w, h });
      const key = seam(n), r = moved?.key === key ? moved.ratio : n.ratio, row = n.dir === 'row';
      lines.push({ key, row, ratio: r, x, y, w, h });
      walk(n.a, x, y, row ? w * r : w, row ? h : h * r);
      if (row) walk(n.b, x + w * r, y, w * (1 - r), h); else walk(n.b, x, y + h * r, w, h * (1 - r));
    })(root, 0, 0, 1, 1);
    return { panes, lines };
  }
  // The pane next to one, on the side of an arrow key: the one with the longest common edge.
  function next(root, id, key) {
    const { panes } = places(root), me = panes.find((p) => p.pane.id === id), near = (a, b) => Math.abs(a - b) < 1e-6;
    if (!me) return null;
    const touches = { ArrowLeft: (p) => near(p.x + p.w, me.x), ArrowRight: (p) => near(me.x + me.w, p.x), ArrowUp: (p) => near(p.y + p.h, me.y), ArrowDown: (p) => near(me.y + me.h, p.y) }[key];
    const [at, size] = key === 'ArrowLeft' || key === 'ArrowRight' ? ['y', 'h'] : ['x', 'w'];
    const common = (p) => Math.min(p[at] + p[size], me[at] + me[size]) - Math.max(p[at], me[at]);
    return panes.filter((p) => touches(p) && common(p) > 1e-6).sort((a, b) => common(b) - common(a))[0]?.pane ?? null;
  }

  /* ---------- Changes ---------- */
  // Each works on a copy, and returns false if it does not fit the layout.
  const become = (n, other) => { for (const k of Object.keys(n)) delete n[k]; Object.assign(n, other); };
  const UNNAMED = 'New tab', MOST = 32; // tabs, as on the server
  // The server refuses a name that is longer, or has control characters, as a folder on Linux can.
  const clean = (name) => [...name.replace(/\p{Cc}/gu, '').trim()].slice(0, 80).join('') || 'Terminal';
  const findPane = (l, test) => { for (const tab of l.tabs) { const pane = leaves(tab.root).find(test); if (pane) return { tab, pane }; } return null; };
  const make = {
    // A tab with one pane. Without a terminal, the pane asks what it should show.
    tab: (id, pane, shown, name, terminal = homeOf(shown)) => (l) => {
      if (terminal && findPane(l, (p) => p.terminal === terminal)) return false;
      l.tabs.push({ id, name: clean(name), root: { id: pane, terminal } });
    },
    rename: (id, name) => (l) => {
      const tab = l.tabs.find((t) => t.id === id);
      if (!tab) return false;
      tab.name = clean(name);
    },
    // What runs in it goes on.
    close: (id) => (l) => {
      const at = l.tabs.findIndex((t) => t.id === id);
      if (at < 0) return false;
      l.tabs.splice(at, 1);
    },
    // fresh: the id of the new pane.
    split: (id, dir, fresh) => (l) => {
      const pane = findPane(l, (p) => p.id === id)?.pane;
      if (!pane) return false;
      become(pane, { dir, ratio: 0.5, a: { ...pane }, b: { id: fresh, terminal: null } });
    },
    remove: (id) => (l) => {
      const found = findPane(l, (p) => p.id === id);
      if (!found) return false;
      const parent = way(found.tab.root, id).at(-2);
      if (parent) become(parent, parent.a === found.pane ? parent.b : parent.a);
      // As on the server: a tab goes with its last terminal.
      if (!parent || (found.pane.terminal && !leaves(found.tab.root).some((p) => p.terminal))) l.tabs.splice(l.tabs.indexOf(found.tab), 1);
    },
    // A terminal is in one pane only, so it leaves the one it was in. name: for a tab that has none of its own yet.
    put: (id, shown, name, terminal = homeOf(shown)) => (l) => {
      const to = findPane(l, (p) => p.id === id);
      if (!to) return false;
      const old = findPane(l, (p) => p.terminal === terminal);
      if (old?.pane.id === id) return;
      if (to.tab.name === UNNAMED) to.tab.name = clean(name);
      // Set first: a tab whose last terminal moves within it has to stay.
      findPane(l, (p) => p.id === id).pane.terminal = terminal;
      if (old) make.remove(old.pane.id)(l);
    },
    ratio: (key, ratio) => (l) => {
      const split = l.tabs.flatMap((tab) => splits(tab.root)).find((n) => seam(n) === key);
      if (!split) return false;
      split.ratio = ratio;
    },
  };

  /* ---------- Keeping it ---------- */
  // base: the layout of the server. now: with the changes that it does not have yet.
  let base = { rev: 0, tabs: [] }, now = base, waits = [], sending = false, on = {}; // post(), changed(), failed()
  // An agent that was typed in a shell has the pane of that shell until it ends. The layout keeps the shell, and
  // only `now` has the agent in its place.
  let typed = []; // { id, shell } of such terminals
  const homeOf = (terminal) => typed.find((t) => t.id === terminal)?.shell ?? terminal;
  function settle(layout) {
    base = layout;
    now = structuredClone(waits.reduce(apply, base));
    for (const { root } of now.tabs) for (const p of leaves(root)) p.terminal = typed.find((t) => t.shell === p.terminal)?.id ?? p.terminal;
  }
  const apply = (layout, change) => { const copy = structuredClone(layout); return change(copy) === false ? layout : copy; };
  async function send() {
    if (sending) return;
    sending = true;
    for (let late = 0; waits.length;) {
      const count = waits.length, { tabs } = waits.reduce(apply, base);
      try {
        const { layout } = await on.post('/api/layout', { rev: base.rev, tabs });
        waits.splice(0, count);
        settle(layout);
        late = 0;
      } catch (e) {
        // Another window was first: the same changes, on its layout.
        const again = e.answer?.layout && ++late < 5;
        if (!again) waits = [];
        settle(e.answer?.layout ?? base);
        if (!again) on.failed(e.message);
      }
      on.changed();
    }
    sending = false;
  }

  return {
    leaves, beside, places, next, make, UNNAMED, MOST,
    setup(handlers) { on = handlers; },
    // What a poll read. An answer from before the last change is older.
    read(layout, sessions) {
      typed = sessions.map((s) => s.terminal).filter((t) => t?.shell);
      settle(!sending && layout.rev >= base.rev ? layout : base);
    },
    // Shows at once, and is saved in the background.
    change(change) { waits.push(change); settle(base); send(); on.changed(); },
    tabOf: (terminal) => findPane(now, (p) => p.terminal === terminal)?.tab ?? null,
    tabs: () => now.tabs,
    tab: (id) => now.tabs.find((t) => t.id === id) ?? null,
  };
})();
