/* The calico cat: two sprite packs with the same six states. The flat one can also walk.
   catArt(pack, state) returns SVG markup. The page only knows pack and state names, so a pack can be swapped. */
const CAT_STATES = ['idle', 'sleeping', 'working', 'asking', 'finished', 'dragged'];
const CAT_PACKS = { flat: 'Soft flat', pixel: 'Pixel art' };
let catIds = 0;

/* ---------- Soft flat, drawn on 96 x 96 ---------- */
function catFlat(state) {
  const id = `cat${catIds++}`, C = { white: '#fffaf4', shade: '#d9cbbd', ginger: '#f0913a', gingerD: '#c8651b', dark: '#4b4648', darkD: '#292527', pink: '#f6a9a3', nose: '#ee7f83', rim: '#bcd98b', eye: '#1c181a', collar: '#e8482c', bell: '#e23a92' };
  const line = (d, color, width, more = '') => `<path d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round" ${more}/>`;
  const paw = (x, y, w = 5.6) => `<ellipse cx="${x}" cy="${y}" rx="${w}" ry="3.9" fill="${C.white}"/>${line(`M${x - 1.8} ${y + 0.4}v2M${x + 1.8} ${y + 0.4}v2`, C.shade, 1)}`;

  const tail = (d) => `<g class="c-tail">${line(d, C.dark, 7.5)}${line(d, C.darkD, 7.5, 'stroke-dasharray="3 7" stroke-dashoffset="-5" style="stroke-linecap:butt"')}</g>`;

  const ear = (flip) => `<g class="c-ear"${flip ? ' transform="matrix(-1 0 0 1 92 0)"' : ''}><path d="M22.5 36C20 24 20.5 11 24.5 4.5Q25.5 3 27 4C34 9 39.5 15.5 43 24Z" fill="${flip ? C.ginger : C.dark}"/><path d="M26 28C24.8 20 25 13.5 27 9.5C31.5 13 35 17.5 37.3 23Z" fill="${C.pink}"/><path d="M21.7 13C22.4 9 23.3 6.4 24.5 4.5Q25.5 3 27 4C29.3 5.6 31.4 7.4 33.3 9.3C29 9.3 25 10.5 21.7 13Z" fill="${C.darkD}"/></g>`;

  const EYES = {
    open: `<g class="c-lids"><g fill="${C.rim}"><circle cx="35" cy="39.5" r="7"/><circle cx="57" cy="39.5" r="7"/></g><g class="eyes"><g fill="${C.eye}"><circle cx="35" cy="39.7" r="5.5"/><circle cx="57" cy="39.7" r="5.5"/></g><g fill="#fff"><circle cx="33" cy="37.4" r="1.9"/><circle cx="55" cy="37.4" r="1.9"/><circle cx="37" cy="42" r=".9"/><circle cx="59" cy="42" r=".9"/></g></g></g>`,
    down: `<g class="c-lids"><g fill="${C.rim}"><circle cx="35" cy="39.5" r="7"/><circle cx="57" cy="39.5" r="7"/></g><g fill="${C.eye}"><circle cx="36" cy="41.4" r="5"/><circle cx="56" cy="41.4" r="5"/></g><g fill="#fff"><circle cx="34.6" cy="39.7" r="1.6"/><circle cx="54.6" cy="39.7" r="1.6"/></g></g>`,
    shut: line('M29 39.5q6 5 12 0M51 39.5q6 5 12 0', C.eye, 2.4),
    happy: line('M29 42q6-8 12 0M51 42q6-8 12 0', C.eye, 2.7),
  };
  const MOUTH = { calm: line('M46 49.5v1.6M46 51.1q-2.7 3-5 .8M46 51.1q2.7 3 5 .8', '#8b6f66', 1.3), oh: '<ellipse cx="46" cy="52.3" rx="2" ry="2.3" fill="#8a3b3f"/>', smile: '<path d="M41 50.3q5 1.4 10 0q-.8 5.4-5 5.4t-5-5.4Z" fill="#a8434a"/>' };
  const head = (eyes, mouth) => `<g class="c-head">${ear(false)}${ear(true)}<clipPath id="${id}h"><path d="M20 39C20 26 31 19 46 19S72 26 72 39S61 57.5 46 57.5S20 52 20 39Z"/></clipPath>
    <g clip-path="url(#${id}h)"><path d="M25 26H67V44H74V59H18V44H25Z" fill="${C.white}"/>
      <path d="M18 17H44C44 25 42.5 30 40 34C36 40 30 46 18 47Z" fill="${C.dark}"/><path d="M74 17H48C48 26 50 30 53 34C58 41 63 45 74 45Z" fill="${C.ginger}"/>
      <path d="M40.5 17H51.5C51.5 25 49 33 46 38C43 33 40.5 25 40.5 17Z" fill="${C.ginger}"/>
      ${line('M46 19.5v7M41.2 20.5l1 6M50.8 20.5l-1 6', C.gingerD, 1.7)}${line('M35.5 21l1.5 6M29.5 24l2.5 5.2M20.5 38l5 .8M21.5 43.5l4.5-1', C.darkD, 1.9)}${line('M56.5 21l-1.5 6M62.5 24l-2.5 5.2M71.5 38l-5 .8', C.gingerD, 1.9)}
    </g>${EYES[eyes]}<path d="M43.4 46.3h5.2q.8 0 .4.8L46.8 49.8q-.8.7-1.6 0L43 47.1q-.4-.8.4-.8Z" fill="${C.nose}"/>${MOUTH[mouth]}</g>`;
  // Whiskers sit outside the outline filter, or they would turn into thick bars.
  const whiskers = `<g class="c-head c-whiskers">${['#2b252966', '#fff'].map((c, i) => line('M27 48.5L10 45M27 51.5L11 53.5M65 48.5L82 45M65 51.5L81 53.5', c, i ? 1.1 : 2.3)).join('')}</g>`;

  const torso = `<path d="M33 52C27 62 24.5 74 25 87H67C67.5 74 65 62 59 52Z" fill="${C.white}"/><path d="M33.5 52C27 62 24.5 72 25 87H35C36 76 34 66 37 56Z" fill="${C.dark}"/><path d="M58.5 52C65 62 67.5 72 67 87H57C56 76 58 66 55 56Z" fill="${C.ginger}"/>`;
  const hips = `<ellipse cx="28.5" cy="80" rx="8.5" ry="10" fill="${C.dark}"/><ellipse cx="63.5" cy="80" rx="8.5" ry="10" fill="${C.ginger}"/>${line('M22.5 75.5q4 1 6.5 4M21.8 81q3.5 .3 5.5 2.5M29.5 64.5l4 1.5', C.darkD, 1.8)}${line('M69.5 75.5q-4 1-6.5 4M70.2 81q-3.5 .3-5.5 2.5M62.5 64.5l-4 1.5', C.gingerD, 1.8)}`;
  const leg = (x, side) => `<g class="c-leg ${side}"><path d="M${x - 5} 64h10l.4 24h-10.8Z" fill="${C.white}"/>${paw(x, 88)}</g>`;
  const hind = paw(28, 89, 6) + paw(64, 89, 6);
  const legs = (right = true) => `${leg(40.6, 'l')}${right ? leg(51.4, 'r') : ''}${line('M46 71v15', C.shade, 1.2)}`;
  const collar = `${line('M34 56.5Q46 63.5 58 56.5', C.collar, 4.6)}<g class="c-bell"><circle cx="46" cy="64" r="4.7" fill="${C.bell}"/><circle cx="44.5" cy="62.3" r="1.4" fill="#ffb3da"/>${line('M46 65v2.3', '#7d1650', 1.5)}</g>`;
  const SIT_TAIL = 'M29 86C15 89 9 81 12 72C13.5 67 12.5 63 9.5 60.5';

  const star = (x, y, r, c, k) => `<path class="c-star" style="--k:${k}" d="M${x} ${y - r}Q${x + r * 0.2} ${y - r * 0.2} ${x + r} ${y}Q${x + r * 0.2} ${y + r * 0.2} ${x} ${y + r}Q${x - r * 0.2} ${y + r * 0.2} ${x - r} ${y}Q${x - r * 0.2} ${y - r * 0.2} ${x} ${y - r}Z" fill="${c}"/>`;
  let body, over = whiskers;
  if (state === 'sleeping') {
    // Curled up: the head rests on the front paws, the tail comes round.
    body = `<g class="c-breath"><path d="M22 91C16 74 28 58 50 57C74 56 90 68 89 82Q88.5 91 79 91Z" fill="${C.white}"/><clipPath id="${id}b"><path d="M22 91C16 74 28 58 50 57C74 56 90 68 89 82Q88.5 91 79 91Z"/></clipPath><g clip-path="url(#${id}b)"><path d="M40 50H70C70 66 62 73 50 70C44 68 40 60 40 50Z" fill="${C.ginger}"/><path d="M68 50H96V92H76C70 82 66 66 68 50Z" fill="${C.dark}"/>${line('M54 58l-1 6M61 58l-.5 6', C.gingerD, 2)}${line('M75 62l-2 6M82 67l-4 5M87 75l-6 3', C.darkD, 2)}</g></g>
      ${line('M83 87C72 92 62 90 54 88', C.dark, 7.5)}${line('M83 87C72 92 62 90 54 88', C.darkD, 7.5, 'stroke-dasharray="3 7" stroke-dashoffset="-6" style="stroke-linecap:butt"')}
      ${paw(29, 88.5, 6)}${paw(43, 88.5, 6)}<g transform="translate(-4 41) scale(.86)">${line('M34 55.5Q46 62 58 55.5', C.collar, 4.6)}${head('shut', 'calm')}</g>`;
    over = `<g transform="translate(-4 41) scale(.86)">${whiskers}</g>${[[66, 46, 7], [75, 34, 9], [85, 20, 11]].map(([x, y, s], i) => `<g class="c-z" style="--k:${i}">${['#2b2529', '#fff'].map((c, j) => line(`M${x - s / 2.4} ${y - s / 2}h${s / 1.2}l-${s / 1.2} ${s}h${s / 1.2}`, c, j ? 1.9 : 4)).join('')}</g>`).join('')}`;
  } else if (state === 'dragged') {
    body = `<g transform="translate(0 -1)">${tail('M37 80C31 84 27 87 27 94')}<path d="M34 52C30 62 31 76 35 84Q46 90 57 84C61 76 62 62 58 52Z" fill="${C.white}"/><path d="M34 52C30 62 31 76 35 84L39 86C41 74 36 66 38 56Z" fill="${C.dark}"/><path d="M58 52C62 62 61 76 57 84L53 86C51 74 56 66 54 56Z" fill="${C.ginger}"/>
      <g class="c-leg l">${line('M39 82L37.5 90', C.white, 8)}</g><g class="c-leg r">${line('M53 82L54.5 90', C.white, 8)}</g>${line('M36.5 65L33.5 74', C.white, 7.5)}${line('M55.5 65L58.5 74', C.white, 7.5)}${line('M40 66L37.3 74.5M52 66L54.7 74.5', C.shade, 1.2)}${collar}${head('open', 'oh')}</g>`;
    over = `<g transform="translate(0 -1)">${whiskers}</g>`;
  } else if (state === 'walking') {
    // From the side, to the right. The far legs are in the shade, and step with the near one of the other end.
    const step = (x, beat, color) => `<g class="c-step ${beat}"><path d="M${x - 4.6} 66h9.2l-.4 21h-8.4Z" fill="${color}"/><ellipse cx="${x + 1}" cy="87.6" rx="5.4" ry="3.7" fill="${color}"/></g>`;
    const side = 'M12 62C12 50 24 47 38 48H62C72 49 76 57 75 66C74 75 66 77 56 76.5H26C16 76.5 12 71 12 62Z';
    body = `${tail('M16 60C5 55 4 44 8 36C10 31 9 27 6 24')}${step(28, 'b', C.shade)}${step(68, 'a', C.shade)}${step(21, 'a', C.white)}${step(61, 'b', C.white)}
      <path d="${side}" fill="${C.white}"/><clipPath id="${id}s"><path d="${side}"/></clipPath><g clip-path="url(#${id}s)"><path d="M8 44H33C35 54 32 64 25 70C20 74 14 73 8 72Z" fill="${C.dark}"/><path d="M37 44H62C61 56 56 65 48 65C41 65 37 56 37 44Z" fill="${C.ginger}"/>${line('M16 53l4 5M23 50l2 6M14 62l5 2', C.darkD, 1.9)}${line('M43 50l1 6M49 50v7', C.gingerD, 1.9)}</g>
      <g transform="translate(26 9) scale(.86)">${collar}${head('open', 'calm')}</g>`;
    over = `<g transform="translate(26 9) scale(.86)">${whiskers}</g>`;
  } else {
    const working = state === 'working', asking = state === 'asking', glad = state === 'finished';
    const arm = asking ? `<g class="c-wave">${line('M56 68Q72 68 78 51', C.white, 9.5)}<ellipse cx="79" cy="47" rx="7" ry="7.4" fill="${C.white}"/><ellipse cx="79" cy="49" rx="2.9" ry="2.3" fill="${C.pink}"/><g fill="${C.pink}"><circle cx="75.3" cy="45" r="1.3"/><circle cx="79" cy="43.5" r="1.3"/><circle cx="82.7" cy="45" r="1.3"/></g></g>` : '';
    const keys = working ? `<rect x="11" y="83" width="70" height="10" rx="3" fill="#1d2b29"/><g fill="#3ecfaa">${[14.5, 21, 27.5, 60, 66.5, 73].map((x, i) => `<rect class="c-key" style="--k:${i * 5 % 7}" x="${x}" y="86.2" width="4.6" height="3.4" rx="1"/>`).join('')}</g>` : '';
    body = `${tail(glad ? 'M29 86C13 88 8 76 10 64C11 58 13 55 17 53' : SIT_TAIL)}${torso}${hips}${working ? '' : hind}${keys}<g${working ? ' transform="translate(0 -2.5)"' : ''}>${legs(!asking)}</g>${collar}${head(glad ? 'happy' : working ? 'down' : 'open', glad ? 'smile' : asking ? 'oh' : 'calm')}${arm}`;
    if (glad) over += star(84, 24, 6, '#ffc533', 0) + star(9, 30, 4.5, '#3ecfaa', 1) + star(84, 62, 4, '#3ecfaa', 2);
  }
  return `<svg class="cat flat ${state}" viewBox="0 0 96 96" aria-hidden="true"><g class="c-all"><g class="c-line">${body}</g>${over}</g></svg>`;
}

/* ---------- Pixel art, drawn on 32 x 32 ---------- */
const PX = { W: '#fffaf4', w: '#d8c9bb', O: '#f0913a', o: '#c8651b', D: '#4b4648', d: '#292527', P: '#f6a9a3', N: '#ee7f83', G: '#bcd98b', K: '#1c181a', H: '#ffffff', R: '#e8482c', M: '#e23a92', m: '#ffb3da', B: '#1d2b29', T: '#3ecfaa', Y: '#ffc533', e: '#a8434a', Z: '#6d93c4' };
const PIX = {
  head: ['.dd..............dd.', '.dDd............dOd.', '.DPDD..........OOPO.', '.DPPDD........OOPPO.', '.DPPDDDOOOOOOOOOPPO.', 'DDDDdDDOoOOoOOoOOOOO', 'DDdDdDDOoOOoOOoOoOOO', 'DDdDDDDOOOOOOOOOoOOO', 'DDDDDDDDOOOOOOOOOOOO', 'DDDDDDDDWOOWOOOOOOOO', 'dDDDDDDDWWWWOOOOOOOo', 'DDDDDDDWWWWWWOOOOOOO', 'WWWWWWWWWNNWWWWWWWWW', '.WWWWWWwWWWWwWWWWWW.', '..WWWWWWwwwwWWWWWW..', '....WWWWWWWWWWWW....'],
  open: ['.GGG........GGG.', 'GHKKG......GHKKG', 'GKKKG......GKKKG', 'GKKKG......GKKKG', '.GGG........GGG.'],
  down: ['.GGG........GGG.', 'GGGGG......GGGGG', 'GHKKG......GHKKG', 'GKKKG......GKKKG', '.KKK........KKK.'],
  shut: ['................', '................', '................', 'K...K......K...K', '.KKK........KKK.'],
  happy: ['................', '.KKK........KKK.', 'K...K......K...K', '................', '................'],
  oh: ['ee', 'ee'], smile: ['WWWW', 'eeee', '.ee.'],
  body: ['...RRRRRRRRRR...', '...DRRRmMRRRO...', '...DWWWMMWWWO...', '..DDWWWWWWWWOO..', '..DDWWWWWWWWOO..', '..DdWWWWWWWWoO..', '.DDDWWWWWWWWOOO.', '.DdDWWWwWWWWOoO.', 'DDDDWWWwWWWWOOOO', 'DddDWWWwWWWWOooO', 'DDDDWWWwWWWWOOOO', 'WWWWWWWwWWWWWWWW', 'WwWWWwWwWwWWWWwW'],
  tail: ['dd....', 'dd....', '.DD...', '.DD...', '.dd...', '.DD...', '.DDDDD', '..DDDD'], flick: ['......', 'dd....', 'ddD...', '..DD..', '..dd..', '.DD...', '.DDDDD', '..DDDD'], tailUp: ['.dd...', 'dd....', 'DD....', 'DD....', 'dd....', 'DD....', 'DD....', '.dd...', '.DD...', '.DDDDD', '..DDDD'],
  arm: ['....WWW.', '...WPWPW', '...WWWWW', '...WPPPW', '....WWW.', '....WWW.', '...WWW..', '..WWWW..', 'WWWWW...', 'WWWW....'], arm2: ['.....WWW', '....WPWP', '....WWWW', '....WPPP', '.....WWW', '....WWW.', '...WWWW.', '..WWWW..', 'WWWWW...', 'WWWW....'],
  keys: ['BBBBBBBBBBBBBBBBBB', 'BTBTBTBTBTBTBTBTTB', 'BBBBBBBBBBBBBBBBBB'], pawUp: ['WWWW', 'WWWW', 'wwww'], pawDown: ['WWWW', 'WwWw'],
  curl: ['.......OOOOOO..........', '.....OOOoOOoOODDD......', '...WWOOOoOOoOODdDDD....', '..WWWWOOOOOOOODdDDdD...', '.WWWWWWOOOOOOWDDDDdDDD.', '.WWWWWWWWOOWWWWDDDDDdD.', 'WWWWWWWWWWWWWWWWDDDDDDD', 'WWWWWWWWWWWWWWWWWDDDDDD', 'WWWWWWWWWWWWWWWWWWDDDDD', 'WWWWWWWWWDDdDDdDDdDDDDD', 'WWWWWWWWWDDdDDdDDdDDDD.'],
  hang: ['..RRRRRRRRRR..', '..DRRRmMRRRO..', '..DWWWMMWWWO..', '.WWDWWWWWWOWW.', '.WWDWWWWWWOWW.', '.WWDWWWWWWOWW.', '.WWDWWWWWWOWW.', '..DDWWWWWWOO..', '..DDWWWWWWOO..', '..DWWWWWWWWO..'],
  feet: ['WWW..WWW', 'WWW..WWW', 'WwW..WwW'], limp: ['.DD', 'DD.', 'dd.', 'DD.', 'dd.'], limp2: ['.DD', '.DD', 'dd.', 'dd.', 'DD.'],
  Z: ['ZZZZ', '..Z.', '.Z..', 'ZZZZ'], star: ['..Y..', '..Y..', 'YYYYY', '..Y..', '..Y..'], dot: ['.T.', 'TTT', '.T.'],
};
// Layers are [name, x, y]. Same colours in a row become one <rect>.
function pixels(layers) {
  const grid = Array.from({ length: 32 }, () => Array(32).fill('.'));
  for (const [name, x, y] of layers) PIX[name].forEach((row, j) => [...row].forEach((c, i) => { if (c !== '.' && grid[y + j]?.[x + i]) grid[y + j][x + i] = c; }));
  return grid.map((row, y) => { let out = ''; for (let x = 0, n; x < 32; x += n) { n = 1; while (x + n < 32 && row[x + n] === row[x]) n++; if (row[x] !== '.') out += `<rect x="${x}" y="${y}" width="${n}" height="1" fill="${PX[row[x]]}"/>`; } return out; }).join('');
}
function catPixel(state) {
  const face = (eyes, x = 6, y = 1, mouth) => [['head', x, y], [eyes, x + 2, y + 7], ...(mouth ? [[mouth, mouth === 'oh' ? x + 9 : x + 8, y + 13]] : [])];
  const sit = (tail, eyes, mouth, up = 0) => [[tail, 3, tail === 'tailUp' ? 19 : 22], ['body', 8, 17], ...face(eyes, 6, 1 - up, mouth)];
  const FRAMES = {
    idle: [sit('tail', 'open'), sit('flick', 'open'), sit('tail', 'shut')],
    sleeping: [[['curl', 8, 20], ...face('shut', 1, 15)], [['curl', 8, 19], ['curl', 8, 20], ...face('shut', 1, 15)]],
    working: [[...sit('tail', 'down'), ['keys', 7, 28], ['pawDown', 11, 27], ['pawDown', 17, 27]], [...sit('tail', 'down'), ['keys', 7, 28], ['pawUp', 11, 25], ['pawDown', 17, 27]], [...sit('tail', 'down'), ['keys', 7, 28], ['pawDown', 11, 27], ['pawUp', 17, 25]]],
    asking: [[...sit('tail', 'open', 'oh'), ['arm', 21, 11]], [...sit('flick', 'open', 'oh'), ['arm2', 21, 11]]],
    finished: [[...sit('tailUp', 'happy', 'smile')], [...sit('tailUp', 'happy', 'smile', 1)]],
    dragged: [[['limp', 9, 26], ['hang', 9, 17], ['feet', 12, 27], ...face('open', 6, 1, 'oh')], [['limp2', 9, 26], ['hang', 9, 17], ['feet', 13, 27], ...face('open', 6, 1, 'oh')]],
  };
  // Loose marks stay outside the outline filter: it would fill their gaps.
  const MARKS = { sleeping: [[['Z', 23, 12]], [['Z', 22, 11], ['Z', 27, 5]]], finished: [[['star', 27, 13]], [['star', 27, 12], ['dot', 1, 11]]] }[state];
  return `<svg class="cat pixel ${state}" viewBox="0 0 32 32" shape-rendering="crispEdges" aria-hidden="true"><g class="c-line">${FRAMES[state].map((f, i) => `<g class="f${i}">${pixels(f)}</g>`).join('')}</g>${MARKS ? MARKS.map((f, i) => `<g class="f${i}">${pixels(f)}</g>`).join('') : ''}</svg>`;
}
const catArt = (pack, state) => (pack === 'pixel' ? catPixel : catFlat)(state);
