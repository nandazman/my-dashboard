// The terminal of a session that the server runs: the screen, a reply box and keys. Used by the Sessions page.
const TermView = (() => {
  const { $, el, put, set, icon } = Dash;
  const nonce = document.currentScript.nonce;
  document.head.append(Object.assign(document.createElement('style'), { textContent: `
  #pane { --term: #0c0e10; grid-area: 2 / 3; display: flex; flex-direction: column; min-width: 0; min-height: 0; background: var(--bg); }
  #pane > header { position: relative; display: flex; align-items: center; gap: 0.6rem 1rem; padding: 0.8rem 1rem; background: var(--surface); border-bottom: 1px solid var(--line); }
  #pane > header > div { min-width: 0; flex: 1; }
  #pane > header > .shut { flex: none; }
  #pane > .toggle { align-self: flex-start; margin: 0.45rem 0.75rem; }
  #pane h2 { font-size: 1.14rem; line-height: 1.4; font-weight: 600; }
  #pane header p { display: flex; align-items: center; gap: 0.4rem; color: var(--muted); }
  #pane .back { display: none; }
  /* Over the terminal, so that asking does not change its size. */
  #pane .shut.asks { position: absolute; inset: 100% 0 auto; z-index: 2; padding: 0.7rem 1rem 0.8rem; background: var(--surface); border-bottom: 1px solid var(--line); }
  .tag { padding: 0 0.4rem; border-radius: 4px; box-shadow: inset 0 0 0 1px var(--done); font-size: 0.86rem; white-space: nowrap; }
  .ask { padding: 0.6rem 1rem; background: var(--wait-tint); border-bottom: 1px solid var(--line); font-weight: 600; overflow-wrap: anywhere; }
  .screen { position: relative; flex: 1; min-height: 0; margin: 0; padding: 0.7rem 0.4rem 0.7rem 0.9rem; background: var(--term); color-scheme: dark; }
  .screen > div { height: 100%; }
  .screen > div.held { overflow: auto; }
  .screen > div.held .xterm { width: max-content; min-width: 100%; }
  /* A touch drag scrolls the buffer through the shim below; the browser must not pan it away. */
  .screen > div:not(.held) .xterm { touch-action: pan-x pinch-zoom; }
  .screen .jump { position: absolute; right: 1.6rem; bottom: 1.1rem; z-index: 2; background: var(--surface); box-shadow: inset 0 0 0 1px var(--line), 0 2px 8px #0008; }
  .screen:focus-within { outline: 2px solid var(--accent); outline-offset: -2px; }
  .composer { padding: 0.7rem 1rem 0.8rem; background: var(--surface); border-top: 1px solid var(--line); }
  .composer .note { margin-bottom: 0.55rem; color: var(--muted); font-size: 0.93rem; }
  /* Beside a keyboard the terminal itself takes the typing. */
  .reply { display: none; gap: 0.5rem; align-items: flex-end; }
  @media (max-width: 760px), (pointer: coarse) { .reply { display: flex; } .reply + .keys { margin-top: 0.55rem; } }
  .reply textarea { flex: 1; min-width: 0; field-sizing: content; min-height: 2.6rem; max-height: 8rem; resize: none; padding: 0.5rem 0.65rem; border: 1px solid var(--done); border-radius: 6px; background: var(--surface); color: inherit; font: inherit; }
  .reply textarea:disabled { opacity: 0.55; }
  .reply .btn { height: 2.6rem; }
  .keys { display: flex; flex-wrap: wrap; gap: 0.35rem; }
  .keys .btn { min-width: 3rem; font-weight: 400; box-shadow: inset 0 0 0 1px var(--line); background: var(--bg); }
  .keys .btn.risk { margin-left: auto; color: var(--danger); box-shadow: inset 0 0 0 1px var(--danger); }
  .keys .btn.stop { color: var(--danger); box-shadow: inset 0 0 0 1px var(--danger); }
  body.split { grid-template-columns: 14rem 22rem minmax(0, 1fr); }
  body.split #body.page { padding: 1.1rem 0.8rem; border-right: 1px solid var(--line); }
  @media (max-width: 1100px) {
    body.split { grid-template-columns: 14rem minmax(0, 1fr); }
    body.split #body { display: none; }
    #pane { grid-area: 2 / 2; } #pane .back { display: inline-flex; }
  }
  /* On a phone the session takes the whole screen. */
  @media (max-width: 760px) {
    body.split { grid-template-columns: minmax(0, 1fr); }
    #pane { position: fixed; inset: 0; z-index: 5; padding: env(safe-area-inset-top) env(safe-area-inset-right) env(safe-area-inset-bottom) env(safe-area-inset-left); background: var(--surface); }
    #pane > header { gap: 0.5rem; padding: 0.6rem 0.75rem; } #pane h2 { font-size: 1.07rem; } #pane header p { flex-wrap: wrap; row-gap: 0.1rem; font-size: 0.93rem; }
    .screen { padding: 0.5rem 0.2rem 0.5rem 0.6rem; }
    .composer { padding: 0.6rem 0.75rem 0.7rem; }
    .reply textarea { min-height: 44px; font-size: 16px; } .reply .btn { height: 44px; }
    .keys { display: grid; grid-template-columns: repeat(4, 1fr); } .keys .btn { height: 44px; min-width: 0; } .keys .btn.risk { margin: 0; }
    .keys .btn.stop { grid-column: 1 / -1; }
  }
  /* The buttons go below the title, which would have no room beside them. */
  @media (max-width: 30rem) { #pane > header { flex-wrap: wrap; } #pane > header > div:not(.shut) { flex-basis: calc(100% - 60px); } }
` }));

  // Loaded with the first terminal: the library is large.
  let library;
  const script = (src) => new Promise((done, failed) => {
    document.head.append(Object.assign(document.createElement('script'), { src, nonce, onload: done, onerror: () => failed(new Error(`${src} did not load`)) }));
  });
  async function load() {
    const [css] = await Promise.all([fetch('/vendor/xterm.css').then((r) => r.text()), script('/vendor/xterm.js'), script('/vendor/addon-fit.js')]);
    document.head.append(Object.assign(document.createElement('style'), { textContent: css }));
  }

  const arrow = (letter) => () => (term.modes.applicationCursorKeysMode ? '\x1bO' : '\x1b[') + letter;
  const KEYS = [['Enter', 'Enter', '\r'], ['Esc', 'Esc', '\x1b'], ['Tab', 'Tab', '\t'], ['←', 'Left arrow', arrow('D')], ['↑', 'Up arrow', arrow('A')], ['↓', 'Down arrow', arrow('B')], ['→', 'Right arrow', arrow('C')], ['Ctrl+C', 'Ctrl+C', '\x03']];

  /* ---------- The parts around the screen ---------- */
  let go = {}; // back(), details(), stop()
  const pane = el('section');
  pane.id = 'pane';
  pane.hidden = true;
  pane.dataset.testId = 'session-terminal';
  set(pane, { 'aria-labelledby': 'pane-title' });
  const head = el('header'), names = el('div'), title = el('h2', 'cut'), line = el('p'), tag = el('span', 'tag'), sid = RunsDraw.makeId('session-copy-id'), where = el('span', 'cut');
  title.id = 'pane-title';
  tag.translate = false;
  line.append(tag, sid, where);
  names.append(title, line);
  const button = (className, text, testId, act) => {
    const b = el('button', className, text);
    b.type = 'button';
    b.dataset.testId = testId;
    b.onclick = act;
    return b;
  };
  const back = button('btn icon back', '', 'session-back', () => go.back());
  back.append(icon('left'));
  set(back, { 'aria-label': 'Back to sessions' });
  const showDetails = button('btn quiet', 'Details', 'session-details', () => go.details('steps'));
  showDetails.title = 'Steps, timeline, canvas and references';
  const details = el('div', 'toggle');
  set(details, { role: 'group', 'aria-label': 'Session views' });
  for (const mode of RunsDraw.MODES) {
    details.append(button('', mode[0].toUpperCase() + mode.slice(1), `terminal-view-${mode}`, () => go.details(mode)));
  }
  const here = RunsDraw.makeHere('session-terminal-here');
  let shut = el('div'); // Close session, made again for each terminal
  head.append(back, names, showDetails, here, shut);
  const ask = el('p', 'ask');
  ask.setAttribute('role', 'status');
  // Not a .scroll: the screen itself never overflows, and overscroll-behavior would trap the
  // wheel on the padding around the terminal instead of letting it through to the page.
  const screen = el('div', 'screen'), composer = el('div', 'composer'), note = el('p', 'note'), form = el('form', 'reply'), keys = el('div', 'keys');
  note.setAttribute('role', 'status');
  // Shown only while the buffer is scrolled up, over the bottom-right corner of the screen.
  const jump = button('btn icon jump', '', 'terminal-jump-to-bottom', () => {
    term?.scrollToBottom();
    // Not on a phone, where focusing the terminal opens the keyboard.
    if (!matchMedia('(pointer: coarse)').matches) term?.focus();
  });
  jump.append(icon('chev'));
  jump.hidden = true;
  set(jump, { 'aria-label': 'Scroll to bottom' });
  const jumpShow = () => { jump.hidden = !term || term.buffer.active.viewportY >= term.buffer.active.baseY; };
  const label = el('label', 'sr', 'Reply'), reply = el('textarea'), submit = el('button', 'btn main', 'Send');
  label.htmlFor = reply.id = 'reply';
  Object.assign(reply, { rows: 1, autocomplete: 'off', placeholder: 'Reply to this session…' });
  reply.dataset.testId = 'session-reply';
  submit.type = 'submit';
  submit.dataset.testId = 'session-send';
  form.append(label, reply, submit);
  set(keys, { role: 'group', 'aria-label': 'Terminal keys' });
  for (const [text, name, data] of KEYS) {
    const b = button(`btn${text === 'Ctrl+C' ? ' risk' : ''}`, text, `key-${name.toLowerCase().replace(/[^a-z]+/g, '-')}`, () => type(typeof data === 'string' ? data : data()));
    b.translate = false;
    set(b, { 'aria-label': name });
    keys.append(b);
  }
  // Claude: a sub-agent is stopped with x while it is selected in the list below the prompt (anywhere else x is
  // typed), or with Esc while it is viewed. So the screen says which key is safe to send. Otherwise, and for
  // opencode, the server stops the main turn, or says why not.
  const STOP = {
    codex: ['Stop turn', 'Interrupt the current Codex turn'],
    claude: ['Stop agent', 'Stop the selected sub-agent, or else the main chat'],
    opencode: ['Stop turn', 'Stop the running turn and its sub-agents'],
  };
  const stop = button('btn stop', '', 'key-stop', () => {
    if (!open()) return;
    if (session.terminal.tool === 'claude') {
      const buffer = term.buffer.active;
      // The last lines of the live screen, where Claude says what its keys do.
      const foot = Array.from({ length: term.rows }, (_, i) => buffer.getLine(buffer.baseY + i)?.translateToString(true).trim())
        .filter(Boolean).slice(-20).join('\n');
      if (/· x to stop/.test(foot)) return type('x');
      if (/· esc to stop/.test(foot)) return type('\x1b');
    }
    const mine = shown;
    go.stop().then((text) => { if (shown === mine) say(text); });
  });
  keys.append(stop);
  // Focus stays where it was, so a phone keyboard stays open.
  keys.onpointerdown = (e) => e.preventDefault();
  composer.append(note, form, keys);
  pane.append(head, details, ask, screen, composer);
  // The page has keys of its own.
  pane.addEventListener('keydown', (e) => e.stopPropagation());

  /* ---------- The terminal ---------- */
  // As in the styles: only here is the reply box shown.
  const boxed = matchMedia('(max-width: 760px), (pointer: coarse)');
  let wants = false; // the focus, once the terminal is there
  function focus() {
    // Not on a phone, where it opens the keyboard.
    if (matchMedia('(pointer: coarse)').matches) return;
    wants = !boxed.matches && !term;
    if (boxed.matches) reply.focus(); else term?.focus();
  }
  let shown = null, session = null, term = null, fit = null, socket = null, watch = null;
  // held: a real terminal shows the session (through dash), so it keeps that terminal's size.
  let held = false;
  const SMALLEST_FONT = 8; // below this a phone shows a part and scrolls sideways
  const fontSize = () => (matchMedia('(max-width: 760px)').matches ? 12 : 14);
  let live = false, problem = '', ended = null, timer = 0, asked = '', hint = '', hintTimer = 0;
  function say(text) {
    clearTimeout(hintTimer);
    hint = text;
    if (text) hintTimer = setTimeout(() => say(''), 8000);
    drawState();
  }
  const encoder = new TextEncoder();
  const open = () => live && ended === null && socket?.readyState === WebSocket.OPEN;
  // Queries inside a replay were answered long ago; answering again would type into the program.
  const type = (data) => { if (open()) socket.send(encoder.encode(data)); };

  // The server gives the terminal the size of the client that typed or changed last, and tells all of them.
  function offerSize() {
    if (!live || !term || !screen.clientWidth) return;
    if (held) return shrink();
    if (term.options.fontSize !== fontSize()) term.options.fontSize = fontSize();
    const size = fit.proposeDimensions();
    if (!size || !(size.cols >= 2 && size.rows >= 2)) return;
    const text = `resize ${size.cols} ${size.rows}`;
    if (text !== asked && socket?.readyState === WebSocket.OPEN) socket.send(asked = text);
  }

  // The largest text at which the whole width and height of the session still fit.
  function shrink() {
    for (let px = fontSize(); px >= SMALLEST_FONT; px--) {
      term.options.fontSize = px;
      const fits = fit.proposeDimensions();
      if (fits && fits.cols >= term.cols && fits.rows >= term.rows) break;
    }
  }
  function hold(on) {
    held = on;
    screen.firstChild?.classList.toggle('held', on);
    asked = '';
    offerSize();
  }

  function connect(id, again) {
    clearTimeout(timer);
    const mine = socket = new WebSocket(`ws://${location.host}/ws?terminal=${encodeURIComponent(id)}`, ['terminal', $('meta[name="open-token"]').content]);
    mine.binaryType = 'arraybuffer';
    // ponytail: a retry keeps the buffer and the scroll position and skips the replay, which
    // would only repeat what is already there. Output made while disconnected is lost until the
    // program writes again; a replay offset in the protocol is the upgrade if that ever matters.
    let skip = !!again;
    mine.onopen = () => { if (socket === mine) { if (!again) term.reset(); hold(false); } };
    mine.onmessage = ({ data }) => {
      if (socket !== mine) return;
      if (typeof data !== 'string') { if (!skip) term.write(new Uint8Array(data)); return; }
      const [what, ...rest] = data.split(' '), [a, b] = rest.map(Number);
      if (what === 'live') skip = false;
      if (skip && what === 'replay') return;
      // A callback runs after the writes before it and before the next one.
      if (what === 'replay' || what === 'size') term.write('', () => { if (socket === mine) { term.resize(a, b); if (held) offerSize(); } });
      if (what === 'dash') term.write('', () => { if (socket === mine) hold(a === 1); });
      if (what === 'live') {
        term.write('', () => {
          if (socket !== mine) return;
          term.resize(a, b);
          live = true;
          problem = '';
          offerSize();
          drawState();
        });
      }
      if (what === 'exit') { ended = a; drawState(); }
    };
    mine.onclose = () => {
      if (socket !== mine) return;
      live = false;
      if (ended !== null) return;
      problem = 'Disconnected. Trying again…';
      drawState();
      timer = setTimeout(() => connect(id, true), 1000);
    };
  }

  function leave() {
    clearTimeout(timer);
    watch?.disconnect();
    const old = socket;
    socket = null;
    old?.close();
    term?.dispose();
    screen.replaceChildren();
    jump.hidden = true;
    shown = term = fit = watch = ended = null;
    live = wants = false;
    clearTimeout(hintTimer);
    hint = '';
  }

  async function enter(id) {
    leave();
    shown = id;
    problem = 'Connecting…';
    try {
      await (library ??= load());
    } catch (e) {
      library = null;
      if (shown !== id) return;
      problem = `The terminal did not load (${e.message}). Reload the page.`;
      return drawState();
    }
    if (shown !== id) return;
    const box = el('div');
    screen.append(box, jump);
    term = new Terminal({
      fontFamily: '"Cascadia Mono", "Cascadia Code", Consolas, "Roboto Mono", monospace',
      fontSize: fontSize(),
      scrollback: 5000,
      theme: { background: '#0c0e10', foreground: '#d8dde3' },
      // The ConPTY in vendor/conpty expects the terminal to reflow lines on a resize, as Windows does
      // from build 21376 on. This is about that ConPTY, not about the Windows version.
      ...(document.documentElement.dataset.os === 'windows' && { windowsPty: { backend: 'conpty', buildNumber: 21376 } }),
    });
    fit = new FitAddon.FitAddon();
    term.loadAddon(fit);
    term.open(box);
    set(term.textarea, { 'aria-label': boxed.matches ? 'Terminal. F6 goes to the reply box.' : 'Terminal. F6 goes to the keys below.' });
    if (wants) focus();
    term.onData(type);
    term.onBinary((data) => { if (open()) socket.send(Uint8Array.from(data, (c) => c.charCodeAt(0))); });
    term.attachCustomKeyEventHandler((e) => {
      const key = e.ctrlKey && !e.altKey && !e.shiftKey ? e.key.toLowerCase() : '';
      // Tab belongs to the program, so there has to be another way out for the keyboard.
      if (e.key === 'F6') { if (e.type === 'keydown') (boxed.matches ? reply : keys.firstChild).focus(); e.preventDefault(); return false; }
      // The browser pastes, and copies what is selected.
      return !(key === 'v' || (key === 'c' && term.hasSelection()));
    });
    term.onScroll(jumpShow);
    term.onResize(jumpShow);
    // The vendored xterm never calls Gesture.addTarget, so a touch drag does not scroll it, and
    // it turns shift+wheel into horizontal scroll, which is hidden here. Both are done from outside.
    const cell = () => term.element.querySelector('.xterm-screen').clientHeight / term.rows || 20;
    let drag = null, wheelRest = 0;
    term.element.addEventListener('pointerdown', (e) => {
      // Held mode scrolls the wrapper natively; the scrollbar slider keeps its own drag.
      if (e.pointerType !== 'touch' || drag || held || e.target.closest('.scrollbar')) return;
      drag = { id: e.pointerId, y: e.clientY, cell: cell() };
    });
    term.element.addEventListener('pointermove', (e) => {
      if (!drag || e.pointerId !== drag.id) return;
      const steps = Math.trunc((drag.y - e.clientY) / drag.cell);
      if (!steps) return;
      e.preventDefault();
      term.scrollLines(steps);
      drag.y -= steps * drag.cell;
    });
    const endDrag = (e) => { if (drag && e.pointerId === drag.id) drag = null; };
    term.element.addEventListener('pointerup', endDrag);
    term.element.addEventListener('pointercancel', endDrag);
    // Capture, so the wheel is decided before the vendored handlers; they skip a prevented event.
    box.addEventListener('wheel', (e) => {
      if (!term || e.ctrlKey || !e.deltaY) return;
      const dy = e.deltaMode === 1 ? e.deltaY * cell() : e.deltaY;
      if (e.shiftKey) {
        e.preventDefault();
        e.stopPropagation();
        wheelRest += dy / cell();
        const lines = Math.trunc(wheelRest);
        if (lines) { term.scrollLines(lines); wheelRest -= lines; }
        return;
      }
      // Held and taller than the app: at the buffer's edge the wheel goes to the wrapper.
      if (held && !e.altKey && box.scrollHeight > box.clientHeight) {
        const b = term.buffer.active;
        if (e.deltaY > 0 ? b.viewportY >= b.baseY : b.viewportY <= 0) {
          e.preventDefault();
          e.stopPropagation();
          box.scrollTop += dy;
        }
      }
    }, { capture: true, passive: false });
    watch = new ResizeObserver(() => { clearTimeout(watch.wait); watch.wait = setTimeout(offerSize, 100); });
    watch.observe(screen);
    connect(id);
  }

  function drawState() {
    if (!session) return;
    const code = ended ?? session.terminal.exited;
    const off = !open();
    put(where, [session.where, session.opened, code !== null && 'ended'].filter(Boolean).join(' · '));
    put(note, code !== null ? `This session has ended${code ? ` (code ${code})` : ''}. It stays here for 10 minutes.` : live ? hint : problem);
    note.hidden = !note.textContent;
    for (const b of [submit, ...keys.children]) b.disabled = off;
    // Not while the connection is only being made again: that would close a phone keyboard.
    reply.disabled = code !== null;
  }

  function send() {
    if (!open()) return;
    const text = reply.value.replace(/\x1b/g, '');
    reply.value = '';
    if (!text) return type('\r');
    // As one paste, so that a line break inside does not send the first half.
    term.paste(text);
    const mine = socket;
    setTimeout(() => { if (socket === mine) type('\r'); }, 100);
  }
  form.onsubmit = (e) => { e.preventDefault(); send(); };
  reply.onkeydown = (e) => {
    // The box has no use for it, and it is the key that stops claude and opencode.
    if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); return type('\x1b'); }
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing || matchMedia('(pointer: coarse)').matches) return;
    e.preventDefault();
    send();
  };

  return {
    pane,
    setup(handlers) { go = handlers; },
    // s: the session, where: its folder, title.
    show(s, about) {
      session = { terminal: s.terminal, where: about.where, opened: RunsDraw.openedOf(s) };
      put(title, about.title);
      put(tag, RunsDraw.toolName(s));
      sid.update(s);
      here.update(s);
      showDetails.hidden = details.hidden = s.terminal.only;
      const [text, name] = STOP[s.terminal.tool] ?? [];
      stop.hidden = !text;
      if (text) { put(stop, text); set(stop, { 'aria-label': name }); }
      ask.hidden = !s.waiting || s.terminal.exited !== null;
      put(ask, s.waiting ? `${s.waitingFor || 'Waiting for your answer'} · Answer with the keys below.` : '');
      pane.hidden = false;
      document.body.classList.add('split');
      if (shown !== s.terminal.id) {
        reply.value = '';
        const made = RunsDraw.makeClose('session-close', s.terminal.tool === 'shell');
        shut.replaceWith(made);
        shut = made;
        enter(s.terminal.id);
      }
      shut.update(s);
      drawState();
    },
    hide() {
      if (pane.hidden) return;
      leave();
      session = null;
      pane.hidden = true;
      document.body.classList.remove('split');
    },
    focus,
  };
})();
