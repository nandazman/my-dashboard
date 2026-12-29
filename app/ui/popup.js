// The toasts, the list and the menu of the sprite. This window never gets the mouse or the keyboard:
// the app sends what the mouse does as messages, and is told which parts of the window should catch it (popup.rs).
const $ = (q, n = document) => n.querySelector(q);
const el = (tag, className = '', text = '') => Object.assign(document.createElement(tag), { className, textContent: text });
const send = (message) => window.__TAURI_INTERNALS__
  ? window.__TAURI_INTERNALS__.invoke('popup', { message })
  : window.webkit.messageHandlers.calico.postMessage(JSON.stringify(message));
const ICONS = {
  permission: '<circle cx="8" cy="8" r="6.5"/><path d="M8 4.8v3.9M8 11.2v.01" stroke-width="1.9"/>',
  answer: '<circle cx="8" cy="8" r="6.5"/><path d="M6.2 6.3a1.8 1.8 0 1 1 2.6 1.6c-.5.3-.8.6-.8 1.1M8 11.2v.01" stroke-width="1.7"/>',
  finished: '<path d="m4 8.5 2.7 2.7L12 5.5"/>',
  working: '<circle cx="8" cy="8" r="6" opacity=".25" stroke-width="2"/><path class="arc" d="M8 2a6 6 0 0 1 6 6" stroke-width="2"/><g class="still"><circle cx="8" cy="8" r="6" stroke-width="2"/><circle cx="8" cy="8" r="2.2" fill="currentColor" stroke="none"/></g>', // as in public/nav.js
  idle: '<circle cx="8" cy="8" r="6"/>', close: '<path d="m4 4 8 8M12 4l-8 8"/>', fold: '<path d="m4 6 4 4 4-4"/>', more: '<path d="M3.5 8h.01M8 8h.01M12.5 8h.01" stroke-width="2.4"/>',
};
function icon(name) {
  const box = document.createElement('template');
  box.innerHTML = `<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[name]}</svg>`;
  return box.content.firstChild;
}
const WORD = { permission: 'Permission', answer: 'Question', finished: 'Finished', working: 'Working', idle: 'Idle' };
const TITLE = { permission: 'Needs permission', answer: 'Needs your answer', finished: 'Finished' }; // src/notify.rs
const asks = (kind) => kind === 'permission' || kind === 'answer';
const label = (source) => Object.assign(el('span', 'src', source), { translate: false });

// How many composers are open. While any is, the popup takes the keyboard (popup.rs); the last to
// close gives it back. A panel that closes resets this without a message: the app already gave it back.
let typing = 0;
const setTyping = (n, tell = true) => {
  const was = typing > 0;
  typing = Math.max(0, n);
  if (tell && (typing > 0) !== was) send({ do: 'focus', on: typing > 0 });
};

const root = document.documentElement, toastBox = $('#toasts'), list = $('#list'), menu = $('#menu');
let toasts = [], fan = false, away = false;
const less = matchMedia('(prefers-reduced-motion: reduce)');
less.onchange = () => root.classList.toggle('calm', less.matches);
less.onchange();

/* ---------- Which parts catch the mouse ---------- */
const GAP = 8, SHOWN = 3, PEEK = 9;
let told = '';
function shape(stackHeight = 0) {
  const rects = [];
  if (toasts.length && !away) rects.push([toastBox.offsetLeft, root.classList.contains('under') ? toastBox.offsetTop : toastBox.offsetTop - stackHeight, toastBox.offsetWidth, stackHeight]);
  for (const panel of [list, menu]) if (!panel.classList.contains('off')) rects.push([panel.offsetLeft, panel.offsetTop, panel.offsetWidth, panel.offsetHeight]);
  if (told === JSON.stringify(rects)) return;
  told = JSON.stringify(rects);
  send({ do: 'shape', rects });
}

/* ---------- Toasts ---------- */
const FINISHED_MS = 8000;
const calm = () => root.classList.contains('calm');
const under = () => root.classList.contains('under');
function stack() {
  const dir = under() ? 1 : -1, front = toasts[0]?.node.offsetHeight || 0;
  let y = 0;
  toasts.forEach((t, i) => {
    const n = t.node, seen = i < SHOWN, back = Math.min(i, SHOWN - 1);
    n.style.height = 'auto';
    const tall = n.offsetHeight;
    if (!fan && i) n.style.height = `${front}px`;
    // Position must survive reduced motion; only the travel goes.
    n.style.transform = fan ? `translateY(${dir * y}px)` : `translateY(${dir * back * PEEK}px) scale(${1 - back * 0.05})`;
    n.style.opacity = seen ? 1 : 0; n.style.zIndex = 50 - i; n.style.pointerEvents = seen ? '' : 'none';
    n.classList.toggle('back', !fan && i > 0); n.inert = !seen || (!fan && i > 0);
    if (seen) y += tall + GAP;
  });
  // The gaps of the open stack catch the mouse too, so that it stays open while the mouse crosses them.
  shape(fan ? y - GAP : front + Math.min(Math.max(toasts.length - 1, 0), SHOWN - 1) * PEEK);
}
// Time stands still while the mouse is on the stack.
let since = 0, clock;
function count() {
  const now = performance.now(), past = now - since;
  since = now;
  clearTimeout(clock);
  for (const t of [...toasts]) if (!fan && (t.left -= past) <= 0) drop(t);
  const next = Math.min(...toasts.map((t) => t.left));
  if (!fan && next < Infinity) clock = setTimeout(count, next);
}
function open(on) {
  if (fan === on) return;
  count(); // with the old value
  fan = on;
  count();
  stack();
}
function drop(t, x = 0, replaced = false) {
  if (!toasts.includes(t)) return;
  toasts = toasts.filter((o) => o !== t);
  t.node.classList.remove('pull'); t.node.classList.add('out'); t.node.inert = true;
  t.node.style.opacity = 0;
  // Back into the sprite, or on in the direction of the swipe.
  if (!calm()) t.node.style.transform = x ? `translateX(${x}px)` : `translateY(${under() ? -40 : 40}px) scale(0.95)`;
  setTimeout(() => t.node.remove(), 220);
  if (!toasts.length) fan = false;
  if (!replaced) send({ do: 'gone', id: t.s.id });
  stack();
}
function toast(s) {
  const same = toasts.find((t) => t.s.id === s.id);
  if (same) drop(same, 0, true);
  const n = el('div', `toast ${s.kind}`), body = el('button', 'open'), slot = el('span', 'slot'), k = el('span', 'k'), x = el('button', 'icon');
  body.type = x.type = 'button';
  body.dataset.testId = 'sprite-toast-open'; x.dataset.testId = 'sprite-toast-dismiss';
  slot.append(icon(s.kind)); k.append(TITLE[s.kind], label(s.source));
  body.append(slot, k, el('span', 't cut', s.session), el('span', 'd', (s.kind === 'answer' && s.detail) || s.folder));
  x.setAttribute('aria-label', `Dismiss: ${s.session}`); x.append(icon('close'));
  n.append(body, x);
  const t = { s, node: n, left: s.kind === 'finished' ? FINISHED_MS : Infinity };
  body.onclick = () => { drop(t); send({ do: 'open', id: s.id }); };
  x.onclick = () => drop(t);
  n.style.opacity = 0;
  if (!calm()) n.style.transform = `translateY(${under() ? -60 : 60}px) scale(0.94)`;
  count(); // the others, before this one starts
  toastBox.append(n); toasts.unshift(t);
  n.getBoundingClientRect(); // the start of the transition
  stack();
  count();
  $('#say').textContent = `${TITLE[s.kind]}, ${s.source}: ${s.session}`;
}

/* ---------- The list and the menu ---------- */
// As in public/nav.js: nodes are kept by key, so a new reading closes nothing and starts nothing again.
function sync(parent, items, key, make, update) {
  const old = new Map([...parent.children].map((n) => [n.dataset.key, n]));
  items.forEach((item, i) => {
    const k = key(item);
    let n = old.get(k);
    if (n) old.delete(k);
    else { n = make(item); n.dataset.key = k; }
    update(n, item);
    if (parent.children[i] !== n) parent.insertBefore(n, parent.children[i] || null);
  });
  old.forEach((n) => n.remove());
}
function mark(slot, kind) {
  if (slot.dataset.kind === kind) return;
  slot.dataset.kind = kind;
  slot.replaceChildren(icon(kind));
}
const put = (node, text) => { if (node.textContent !== text) node.textContent = text; };
function button(className, testId, act, text = '') {
  const b = Object.assign(el('button', className, text), { type: 'button', onclick: act });
  b.dataset.testId = testId;
  return b;
}

// The two steps of the page (makeConfirm in public/draw.js): the first click asks, the second acts.
// ready: whether a click counts now.
function confirmed([text, sure, busy], testId, act, ready = () => true) {
  const box = el('div', 'halt'), about = el('p');
  const show = (asks) => { first.hidden = asks; about.hidden = no.hidden = yes.hidden = !asks; box.classList.toggle('asks', asks); };
  const first = button('btn risk', testId, () => { if (ready()) { show(true); box.scrollIntoView({ block: 'nearest' }); changed(); } }, text);
  const no = button('btn', `${testId}-cancel`, () => { show(false); changed(); }, 'Cancel');
  const yes = button('btn risk', `${testId}-confirm`, () => { if (ready()) { box.wait(true); act(); changed(); } }, sure);
  box.append(first, about, no, yes);
  box.role = 'group';
  box.wait = (on) => { show(false); first.disabled = on; put(first, on ? busy : text); };
  box.reset = () => show(false);
  box.update = (on, name, more = '') => {
    if (!on) box.wait(false);
    box.hidden = !on;
    put(about, more);
    box.ariaLabel = first.ariaLabel = name;
    yes.ariaLabel = `Confirm: ${name[0].toLowerCase()}${name.slice(1)}`;
  };
  show(false);
  return box;
}

const WHAT_CLOSES = ({ only, dash }, name) => [
  `Ends ${name} and what it started.`,
  only ? 'Nothing is recorded yet, so it cannot be resumed.' : 'The history stays, so you can resume it.',
  dash && window.__TAURI_INTERNALS__ && 'Its terminal tab closes too, with everything that runs in that tab.',
].filter(Boolean).join(' ');

/* What a program asks. A prompt never changes, so its card is made once and keeps what the user chose.
   answer: sends the numbers of the options, nothing else. The server takes one answer to each prompt. */
// Characters that show nothing, or turn the text around, are written out.
const plain = (text) => String(text ?? '').replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Zs}]/gu, (c) => (' \n\t'.includes(c) ? c : `\\u{${c.codePointAt(0).toString(16)}}`));
const PROMPTS = {
  permission(p, answer, open) {
    const box = el('li', 'prompt'), what = el('div', 'what'), acts = el('div', 'acts'), more = el('dl');
    const note = el('p', 'note', 'Too long to show here in full, so it can only be allowed in the app.');
    const given = p.input && typeof p.input === 'object' ? p.input : { input: p.input ?? '' };
    if (JSON.stringify(given, null, 2) !== p.detail) for (const [name, value] of Object.entries(given)) {
      if (value === p.detail && ['command', 'file_path', 'notebook_path', 'url'].includes(name)) continue;
      more.append(el('dt', /^dangerous/i.test(name) && value !== false ? 'risky' : '', plain(name)), el('dd', '', value === '' ? '(empty)' : plain(typeof value === 'string' ? value : JSON.stringify(value, null, 2))));
    }
    what.append(el('b', '', `Allow ${plain(p.tool)}?`), el('pre', '', plain(p.detail)), more);
    // All of it must be in view, before the first click and before the second.
    const inView = () => {
      const own = box.getBoundingClientRect(), all = $('ul', list).getBoundingClientRect();
      if (own.top >= all.top - 1 && own.bottom <= all.bottom + 1) return true;
      box.scrollIntoView({ block: 'nearest' });
      changed();
      return false;
    };
    const once = (p.options ?? []).indexOf('Allow once'), no = (p.options ?? []).indexOf('Deny');
    const allow = confirmed(['Allow once', 'Confirm allow', 'Answering…'], 'sprite-allow', () => answer(once), inView);
    const deny = button('btn', 'sprite-deny', () => answer(no), 'Deny');
    deny.hidden = no < 0;
    acts.append(allow, deny, open);
    box.append(what, note, acts);
    box.reset = allow.reset;
    box.wait = (on) => { allow.wait(on); deny.disabled = on; };
    // 90: the buttons in two lines, and the gaps.
    box.fit = (room) => { const fits = once >= 0 && what.offsetHeight + 90 <= room; allow.update(fits, `Allow ${p.tool} once`); note.hidden = fits; };
    return box;
  },
  question(p, answer, open) {
    const box = el('li', 'prompt'), acts = el('div', 'acts'), picked = p.questions.map(() => new Set());
    const typed = p.questions.map(() => false), areas = [], toggles = [];
    const ok = button('btn main', 'sprite-send-answer', () => answer(picked.map((set, i) => typed[i] ? areas[i].value : [...set].sort((a, b) => a - b))), 'Send answer');
    const ready = () => picked.every((set, i) => typed[i] ? areas[i].value.trim() : set.size);
    // The one place where the popup takes the keyboard: a text of the user's own.
    const setText = (i, on) => {
      if (typed[i] === on) return;
      typed[i] = on;
      const part = box.children[i];
      for (const n of part.querySelectorAll('.pick')) n.hidden = on;
      areas[i].hidden = !on;
      toggles[i].ariaExpanded = on;
      put(toggles[i], on ? 'Choose an option' : 'Type your own answer');
      if (on) { picked[i].clear(); for (const n of part.querySelectorAll('.pick')) n.ariaChecked = false; setTyping(typing + 1); areas[i].focus(); }
      else { areas[i].value = ''; setTyping(typing - 1); }
      box.wait(false);
      changed();
    };
    p.questions.forEach((q, i) => {
      const part = el('div', 'question'), head = el('p', 'q', q.question), opts = el('div', 'options');
      part.role = q.multiSelect ? 'group' : 'radiogroup';
      part.ariaLabel = q.question;
      const options = q.options.map((o, k) => {
        const b = button('pick', 'sprite-option', () => {
          const was = picked[i].has(k);
          if (!q.multiSelect) picked[i].clear();
          if (was && q.multiSelect) picked[i].delete(k); else picked[i].add(k);
          options.forEach((n, at) => { n.ariaChecked = picked[i].has(at); });
          box.wait(false);
        });
        b.role = q.multiSelect ? 'checkbox' : 'radio';
        b.ariaChecked = false;
        const tick = el('span', 'tick');
        tick.append(icon('finished'));
        b.append(tick, el('span', 'n', o.label));
        if (o.description) b.append(el('span', 'd', o.description));
        if (o.preview) b.append(el('span', 'preview', o.preview));
        opts.append(b);
        return b;
      });
      const area = el('textarea', 'answer-text');
      Object.assign(area, { rows: 2, hidden: true, maxLength: 12000, autocomplete: 'off' });
      area.ariaLabel = q.question;
      area.dataset.testId = 'sprite-answer-text';
      area.oninput = () => box.wait(false);
      area.onkeydown = (e) => { if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); setText(i, false); } };
      areas.push(area);
      const toggle = button('btn small', 'sprite-type-answer', () => setText(i, !typed[i]), 'Type your own answer');
      toggle.ariaExpanded = false;
      toggles.push(toggle);
      part.append(el('p', 'k', [q.header, q.multiSelect && 'choose one or more'].filter(Boolean).join(' · ')), head, opts, area, toggle);
      box.append(part);
    });
    acts.append(ok, open);
    box.append(acts);
    box.fit = () => {};
    box.reset = () => { for (let i = 0; i < typed.length; i++) setText(i, false); };
    box.wait = (on) => {
      for (const b of box.querySelectorAll('.pick')) b.disabled = on;
      for (const a of areas) a.disabled = on;
      for (const t of toggles) t.disabled = on;
      ok.disabled = on || !ready();
      put(ok, on ? 'Answering…' : 'Send answer');
    };
    box.wait(false);
    return box;
  },
};

// A session: the row that opens it, and under it, when unfolded, what it asks, its sub-agents and what stops it.
function card() {
  const li = el('li'), b = button('item', 'sprite-session', () => send({ do: 'open', id: now.id })), sub = el('span', 's'), src = label('');
  const fold = button('icon fold', 'sprite-session-details', () => { li.fold(inside.hidden); if (!inside.hidden) li.scrollIntoView({ block: 'nearest' }); changed(); });
  const inside = el('div', 'inside'), prompts = el('ul', 'prompts'), alone = el('div', 'alone'), subs = el('ul', 'subs'), acts = el('div', 'acts');
  let now;
  const tell = (message) => { said(''); send(message); };
  const makeStop = (text, testId, agent) => confirmed([text, 'Confirm stop', 'Stopping…'], testId, () => tell({ do: 'stop', id: now.id, agent }));
  li.stop = makeStop('Stop main chat', 'sprite-stop', null);
  li.close = confirmed(['Close session', 'Confirm close', 'Closing…'], 'sprite-close-session', () => tell({ do: 'close', id: now.id, terminal: now.close.terminal }));
  li.close.firstChild.classList.remove('risk');
  // Without the question of the others: nothing ends, and the page shows it again.
  li.forget = button('btn', 'sprite-hide-session', () => { li.forget.wait(true); tell({ do: 'forget', id: now.id }); }, 'Hide');
  li.forget.wait = (on) => { li.forget.disabled = on; };
  // A new message to the program: the second place where the popup takes the keyboard.
  const messageBtn = button('btn', 'sprite-message', () => li.message.toggle(), 'Message');
  messageBtn.ariaExpanded = false;
  const composer = el('div', 'composer'), mArea = el('textarea', 'message-text'), mActs = el('div', 'acts');
  Object.assign(mArea, { rows: 2, maxLength: 12000, autocomplete: 'off', placeholder: 'Message this session…' });
  mArea.ariaLabel = 'Message';
  mArea.dataset.testId = 'sprite-message-text';
  const mSend = button('btn main', 'sprite-send-message', () => {
    const text = mArea.value;
    if (!text.trim()) return;
    composer.wait(true);
    tell({ do: 'message', id: now.id, terminal: now.close.terminal, text });
    changed();
  }, 'Send');
  const mCancel = button('btn', 'sprite-message-cancel', () => li.message.close(), 'Cancel');
  mArea.onkeydown = (e) => {
    if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); li.message.close(); }
    else if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); mSend.click(); }
  };
  mActs.append(mSend, mCancel);
  composer.append(mArea, mActs);
  composer.hidden = true;
  composer.wait = (on) => { mArea.disabled = on; mSend.disabled = on; mCancel.disabled = on; put(mSend, on ? 'Sending…' : 'Send'); };
  composer.close = () => { if (composer.hidden) return; composer.hidden = true; messageBtn.ariaExpanded = false; mArea.value = ''; composer.wait(false); setTyping(typing - 1); changed(); };
  composer.toggle = () => {
    if (composer.hidden) { composer.hidden = false; messageBtn.ariaExpanded = true; setTyping(typing + 1); mArea.focus(); changed(); }
    else composer.close();
  };
  composer.reset = () => composer.close();
  li.message = composer;
  const openIt = () => button('btn', 'sprite-open-in-app', () => send({ do: 'open', id: now.id }), 'Open in the app');
  const makePrompt = (p) => {
    const box = PROMPTS[p.kind](p, (choice) => { box.wait(true); tell({ do: 'answer', id: now.id, terminal: now.close.terminal, ask: p.id, choice }); changed(); }, openIt());
    return box;
  };
  prompts.ariaLabel = 'Waiting for your answer';
  alone.append(el('p', 'q'), el('p', 'd'), openIt());
  sub.append(el('b'), el('span'));
  b.append(el('span', 'slot'), el('span', 't'), src, sub);
  fold.append(icon('fold'));
  subs.ariaLabel = 'Sub-agents';
  acts.append(li.stop, li.close, li.forget, messageBtn); inside.append(prompts, alone, subs, acts, composer); li.append(b, fold, inside);
  li.fold = (on) => { inside.hidden = !on; fold.ariaExpanded = on; li.classList.toggle('on', on); for (const n of [li.stop, li.close, li.message, ...prompts.children]) n.reset(); for (const one of subs.children) one.stop.reset(); };
  li.stopOf = (agent) => (agent ? [...subs.children].find((one) => one.dataset.key === agent)?.stop : li.stop);
  li.prompts = () => [...prompts.children];
  li.fold(false);
  li.update = (s) => {
    now = s;
    const n = s.agents.length;
    b.className = `item ${s.kind}${b === hovered ? ' hover' : ''}`;
    mark(b.children[0], s.kind); put(b.children[1], s.session); put(src, s.source);
    put(sub.children[0], WORD[s.kind]);
    put(sub.children[1], ` · ${s.folder}${n ? ` · ${n} sub-agent${n > 1 ? 's' : ''}` : ''}`);
    sync(subs, s.agents, (a) => a.id, (a) => {
      const one = el('li');
      one.stop = makeStop('Stop', 'sprite-stop-agent', a.id);
      one.append(el('span', 'slot'), el('span', 'n'), el('span', 'd'), one.stop);
      return one;
    }, (one, a) => {
      one.className = a.kind;
      mark(one.children[0], a.kind); put(one.children[1], a.name);
      put(one.children[2], a.kind === 'working' ? ['Running', a.detail].filter(Boolean).join(', ') : a.kind === 'answer' && a.detail || WORD[a.kind]);
      one.stop.update(!!s.close && s.close.tool !== 'codex', `Stop ${a.name}`);
    });
    li.stop.update(s.stop, 'Stop the main chat');
    li.close.update(!!s.close, 'Close session', s.close ? WHAT_CLOSES(s.close, s.source) : '');
    li.forget.hidden = !!s.close; li.forget.ariaLabel = `Hide: ${s.session}`;
    messageBtn.hidden = !s.close; messageBtn.ariaLabel = `Message: ${s.session}`;
    if (messageBtn.hidden) composer.close();
    const asked = s.close ? s.asks.filter((p) => Object.hasOwn(PROMPTS, p.kind)) : [];
    sync(prompts, asked, (p) => p.id, makePrompt, () => {});
    prompts.hidden = !asked.length;
    alone.hidden = !!asked.length || !asks(s.kind);
    put(alone.children[0], s.detail);
    put(alone.children[1], s.close ? 'This can only be answered in its terminal, which the app shows.' : `Answer in the ${s.folder} terminal. The app only shows the session.`);
    subs.hidden = !n;
    fold.ariaLabel = `Details and actions: ${s.session}`;
  };
  return li;
}
const cards = () => [...$('ul', list).children];

// What the server said, below the list. It stays until the list was closed or something else is asked.
let read = false;
function said(text, title = '') {
  const [name, what] = $('#told').children;
  read = false;
  put(name, title); put(what, text);
  $('#told').hidden = !text;
}

// A click right after a button came or moved was meant for what was there before.
const SETTLE_MS = 600;
let moved = -SETTLE_MS;
function changed() {
  // As high as the rows can get: #list in popup.css, without what is around them.
  const room = Math.min(440, innerHeight - 22) - (list.offsetHeight - $('ul', list).offsetHeight);
  for (const li of cards()) for (const box of li.prompts()) box.fit(room);
  let other = false;
  for (const b of list.querySelectorAll('button')) {
    // A hidden button cannot be clicked, so it must not start the settle time again.
    if (!b.offsetParent) continue;
    let x = 0, y = -$('ul', list).scrollTop;
    for (let n = b; n; n = n.offsetParent) { x += n.offsetLeft; y += n.offsetTop; }
    if (b.spot !== `${x},${y}`) { b.spot = `${x},${y}`; other = true; }
  }
  if (other && !list.classList.contains('off')) moved = performance.now();
  // A mark that is new or moved starts its turn again: all of them keep one time.
  for (const svg of list.querySelectorAll('.working > .slot svg')) for (const a of svg.getAnimations()) a.startTime = 0;
  if (!hovered?.isConnected) hovered = null;
  stack();
}
function show(panel, on) { panel.classList.toggle('off', !on); }
const choose = (id, message) => { $(id).onclick = () => send(message()); };
const ticked = (id) => $(id).getAttribute('aria-checked') === 'true';
choose('#more', () => ({ do: 'menu' }));
choose('#m-top', () => ({ do: 'top', on: !ticked('#m-top') }));
choose('#m-mute', () => ({ do: 'mute', on: !ticked('#m-mute') }));
choose('#m-64', () => ({ do: 'size', px: 64 }));
choose('#m-96', () => ({ do: 'size', px: 96 }));
choose('#m-walk', () => ({ do: 'walk', on: !ticked('#m-walk') }));
choose('#m-hide', () => ({ do: 'hide' }));
$('#more').append(icon('more'));
for (const tick of document.querySelectorAll('.tick')) tick.append(icon('finished'));

/* ---------- The mouse ---------- */
let hovered = null, pressed = null, swipe = null;
function hover(node) {
  if (node === hovered) return;
  hovered?.classList.remove('hover');
  hovered = node;
  hovered?.classList.add('hover');
}
function pointer({ kind, x, y, by }) {
  const at = kind === 'leave' ? null : document.elementFromPoint(x, y), button = at?.closest('button') || null;
  if (kind === 'wheel') return $('ul', list).scrollBy({ top: by });
  if (!swipe) hover(button);
  if (kind === 'leave') { pressed = null; endSwipe(0); return open(false); }
  // The whole stack counts, not only the toast under the mouse: they move while it opens.
  if (toasts.length && !fan && !away && list.classList.contains('off') && menu.classList.contains('off')) open(true);
  if (kind === 'down') {
    pressed = list.contains(button) && performance.now() - moved < SETTLE_MS ? null : button;
    const t = toasts.find((o) => o.node.contains(at));
    if (t && !at.closest('.icon')) swipe = { t, from: x, at: performance.now(), base: t.node.style.transform, on: false };
  } else if (kind === 'move' && swipe) {
    const dx = x - swipe.from;
    if (!swipe.on && Math.abs(dx) < 6) return;
    swipe.on = true;
    swipe.t.node.classList.add('pull');
    swipe.t.node.style.transform = `translateX(${dx}px) ${swipe.base}`;
  } else if (kind === 'up') {
    const swiped = swipe?.on, was = pressed;
    pressed = null;
    endSwipe(x);
    if (!swiped && was && was === button) was.click();
  }
}
// Sideways and far or fast enough: gone.
function endSwipe(x) {
  const s = swipe;
  swipe = null;
  if (!s?.on) return;
  const dx = x - s.from;
  s.t.node.classList.remove('pull');
  if (x && (Math.abs(dx) > 90 || Math.abs(dx) / (performance.now() - s.at) > 0.4)) drop(s.t, Math.sign(dx) * 420);
  else stack();
}

/* ---------- Messages from the app ---------- */
const DO = {
  // Everything opens toward the middle of the screen: up from the bottom half, left from the right half.
  place({ right, below }) { root.classList.toggle('lefty', !right); root.classList.toggle('under', !below); told = ''; stack(); },
  rows({ rows: all }) {
    const rows = all.filter((s) => !s.hidden);
    $('h2', list).textContent = `Active now (${rows.length})`;
    sync($('ul', list), rows, (s) => s.id, card, (li, s) => li.update(s));
    $('ul', list).hidden = !rows.length; $('.empty', list).hidden = !!rows.length;
    // Answered somewhere else.
    for (const t of [...toasts]) if (asks(t.s.kind) && !all.some((r) => r.id === t.s.id && asks(r.kind))) drop(t);
    changed();
  },
  did({ what, id, agent, ok, message }) {
    const li = cards().find((n) => n.dataset.key === id);
    if (what === 'stop') li?.stopOf(agent)?.wait(false);
    else if (what === 'message') { li?.message.wait(false); if (ok) li?.message.close(); }
    else if (what !== 'answer') li?.[what].wait(false);
    // An answer that was taken leaves with the next reading; its composer closes at once.
    else if (ok) li?.prompts().forEach((box) => box.reset());
    else li?.prompts().forEach((box) => box.wait(false));
    said(ok || what !== 'close' ? message : `Not closed. ${message}`, li ? $('.t', li).textContent : '');
    changed();
  },
  toasts({ toasts: all }) { all.forEach((s, i) => setTimeout(toast, i * 120, s)); },
  panel({ open: name }) {
    if (name) for (const t of [...toasts]) drop(t);
    const was = !list.classList.contains('off');
    if (was && name !== 'list') {
      read = true;
      // The app gave the focus back when it closed the list; the composers only fold here.
      setTyping(0, false);
      for (const li of cards()) { li.message.reset(); for (const box of li.prompts()) box.reset(); }
    }
    if (!was && name === 'list') { 
      // What can be answered here is open at once.
      for (const li of cards()) li.fold(li.prompts().length > 0);
      if (read) said('');
      changed();
      if ($('.prompt', list)) moved = performance.now();
    }
    show(list, name === 'list'); show(menu, name === 'menu');
    stack();
  },
  options({ top, muted, size, walk }) {
    for (const [id, on] of [['#m-top', top], ['#m-mute', muted], ['#m-walk', walk], ['#m-64', size === 64], ['#m-96', size === 96]]) $(id).setAttribute('aria-checked', on);
  },
  clear() { for (const t of [...toasts]) drop(t); },
  away({ on }) { away = on; toastBox.classList.toggle('away', on); stack(); },
  pointer,
};
window.popup = (message) => DO[message.do](message);
// When the window takes the focus for a composer, the text box that is open gets the keyboard.
window.addEventListener('focus', () => {
  const area = [...document.querySelectorAll('.answer-text, .message-text')].find((n) => n.offsetParent && !n.disabled);
  area?.focus();
});
// Esc closes a composer wherever the focus is in the popup, and gives the focus back.
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Escape' || e.isComposing || typing === 0) return;
  for (const li of cards()) { li.message.close(); for (const box of li.prompts()) box.reset(); }
});
if (!window.__TAURI_INTERNALS__) {
  // GTK delivers native clicks. Keep the same protection as Windows for rows that move.
  list.addEventListener('click', e => {
    if (e.detail && performance.now() - moved < SETTLE_MS) e.stopImmediatePropagation();
  }, true);
  toastBox.onmouseenter = () => open(true);
  toastBox.onmouseleave = () => open(false);
  document.addEventListener('mouseover', e => hover(e.target.closest('button')));
  document.addEventListener('mouseleave', () => hover(null));
  addEventListener('keydown', e => {
    if (e.key === 'Escape' && !typing) send({ do: 'dismiss' });
  }, true);
}
send({ do: 'ready' });
