'use strict';

const { listen } = window.__TAURI__.event;
const { invoke } = window.__TAURI__.core;

const card = document.getElementById('card');
const content = document.getElementById('content');

let view = null;
let seq = 0;
let icons = {};

const COPY_GLYPH = '<svg viewBox="0 0 14 14"><rect x="1.5" y="4.5" width="8" height="8" rx="1.5"/><rect x="4.5" y="1.5" width="8" height="8" rx="1.5"/></svg>';

const FLAG_GLYPH = '<svg viewBox="0 0 14 14"><path d="M3 12.5V2M3 2.5h7.5L9 5l1.5 2.5H3"/></svg>';

const GLYPHS = {
  copy: COPY_GLYPH,
  copy_tooltip: COPY_GLYPH,
  book: '<svg viewBox="0 0 14 14"><path d="M7 3.6a2.4 2.4 0 0 0-2-1H1.6v9H5a2 2 0 0 1 2 1 2 2 0 0 1 2-1h3.4v-9H9a2.4 2.4 0 0 0-2 1z"/><path d="M7 3.6v9"/></svg>',
  minus: '<svg viewBox="0 0 14 14"><path d="M3 7h8"/></svg>',
  plus: '<svg viewBox="0 0 14 14"><path d="M3 7h8M7 3v8"/></svg>',
  list: '<svg viewBox="0 0 14 14"><path d="M7 11V3M3.5 6.5L7 3l3.5 3.5M2 12.5h10"/></svg>',
  stata: '<svg viewBox="0 0 14 14"><path d="M7 2H2v10h10V7M8.5 1.5h4v4M12.5 1.5L6.5 7.5"/></svg>',
  verbose: '<svg viewBox="0 0 14 14"><path d="M2 3.5h10M2 7h10M2 10.5h6"/></svg>',
  fixed: '<svg viewBox="0 0 14 14"><circle cx="7" cy="7" r="3.5"/><path d="M7 1.5v3M7 9.5v3M1.5 7h3M9.5 7h3"/></svg>',
  pin: '<svg viewBox="0 0 14 14"><path d="M5 2h4l-.5 3.5 2 1.5v1h-7V7l2-1.5zM7 8v4"/></svg>',
  close: '<svg viewBox="0 0 14 14"><path d="M3 3l8 8M11 3l-8 8"/></svg>',
  report: FLAG_GLYPH,
  auto_reports: FLAG_GLYPH,
  tz: '<svg viewBox="0 0 14 14"><path d="M3.5 10V6.5a3.5 3.5 0 0 1 7 0V10l1 1.5h-9zM5.8 12.5a1.3 1.3 0 0 0 2.4 0"/></svg>',
  more: '<svg class="dots" viewBox="0 0 14 14"><circle cx="2.8" cy="7" r="1.25"/><circle cx="7" cy="7" r="1.25"/><circle cx="11.2" cy="7" r="1.25"/></svg>',
};

const CHECK = '<svg viewBox="0 0 14 14"><path d="M2.5 7.5l3 3 6-7"/></svg>';
const CHEVRON = '<svg class="chev" viewBox="0 0 14 14"><path d="M5 3l4 4-4 4"/></svg>';
const OPEN_ARROW = '<svg class="parrow" viewBox="0 0 14 14"><path d="M8 2.5h3.5V6M11.5 2.5 6 8M10 8.5v3H2.5V4h3"/></svg>';

function esc(s) {
  return String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

const attr = (name, value) => value == null ? '' : ` ${name}="${esc(value)}"`;

function run(r, extra = '') {
  const cls = ['r'];
  if (r.part) cls.push(r.part);
  if (r.part === 'note' && r.ink === 'good') cls.push('top');
  if (extra) cls.push(extra);
  if (r.ink) cls.push('t-' + r.ink);
  if (r.strong) cls.push('b');
  if (r.dim) cls.push('dim');
  if (r.gap) cls.push('gap');
  const style = r.color ? attr('style', `color:${r.color}`) : '';
  const src = r.icon && icons[r.icon];
  if (src) cls.push('unit');
  const icon = src ? `<img class="ico" src="${src}" alt="">` : '';
  return `<span class="${cls.join(' ')}"${attr('title', r.hint)}${style}>${icon}${esc(r.text)}</span>`;
}

const runs = list => list.map(r => run(r)).join('');

const ROLL = { low: 'lo', range: 'mid', good: 'max' };

const pct = f => +(Math.min(1, Math.max(0, f)) * 100).toFixed(1) + '%';

function rollBar(roll) {
  const at = Math.min(1, Math.max(0, roll.at));
  const full = Math.round(at * 8);
  const band = roll.from > 0 || roll.to < 1;
  let inBand = i => true;
  if (band) {
    const mid = i => (i + .5) / 8;
    const any = [...Array(8).keys()].some(i => mid(i) >= roll.from && mid(i) <= roll.to);
    const only = Math.min(7, Math.floor((roll.from + roll.to) / 2 * 8));
    inBand = any ? i => mid(i) >= roll.from && mid(i) <= roll.to : i => i === only;
  }
  let cells = '';
  for (let i = 0; i < 8;) {
    let j = i;
    while (j < 8 && inBand(j) === inBand(i)) j++;
    const run = [...Array(j - i).keys()].map(k => i + k < full ? '█' : '░').join('');
    cells += inBand(i) ? run : `<span class="out">${run}</span>`;
    i = j;
  }
  const data = attr('data-pct', Math.round(at * 100) + '%') + attr('data-min', roll.min) + attr('data-max', roll.max);
  const style = `--p: ${pct(at)}` + (band ? `; --from: ${pct(roll.from)}; --to: ${pct(roll.to)}` : '');
  return `<i class="bar${band ? ' band' : ''}" style="${style}"${data}><span class="ticks">[${cells}]</span></i>`;
}

function rollInk(at) {
  const a = Math.min(1, Math.max(0, at));
  const [from, to, t] = a <= .5 ? ['lo', 'mid', a * 2] : ['mid', 'hi', a * 2 - 1];
  return `color-mix(in oklch, var(--roll-${from}), var(--roll-${to}) ${+(t * 100).toFixed(1)}%)`;
}

function rolled(roll, cls) {
  if (!roll) return { bar: '', style: '' };
  const above = roll.ink === 'stat' && roll.in_tier >= 1;
  const inRange = above ? 'max' : ROLL[roll.ink];
  if (inRange) cls.push(inRange);
  const ink = rollInk(roll.at);
  const style = `--roll: ${ink}; --roll-bar: ${ink}`;
  return { bar: rollBar(roll), style: inRange ? attr('style', style) : '' };
}

function priceBar(l) {
  const b = l.bar;
  const at = x => `left:${pct(x)}`;
  let h = '<div class="pb-track"></div>';
  if (b.range) h += `<i class="pb-box"${attr('title', b.range.hint)} style="${at(b.range.from)};width:${pct(b.range.to - b.range.from)}"></i>`;
  for (const d of b.dots) {
    h += `<i class="pb-dot${d.count > 1 ? ' stack' : ''}"${attr('title', d.hint)} style="${at(d.at)}">${d.count > 1 ? `<b>×${d.count}</b>` : ''}</i>`;
  }
  if (b.tick) h += `<i class="pb-tick"${attr('title', b.tick.hint)} style="${at(b.tick.at)}"></i>`;
  for (const r of b.runes) h += `<span class="pb-rune" data-at="${r.at}" style="${at(r.at)}">${esc(r.name)}</span>`;
  let focus = b.tick ? b.tick.at : .5;
  return `<div class="txt k-bar${l.small ? ' small' : ''}"><div class="pbar" data-focus="${focus}">${h}</div></div>`;
}

function thinBars() {
  for (const bar of content.querySelectorAll('.pbar')) {
    const w = bar.clientWidth, focus = +bar.dataset.focus;
    const labels = [...bar.querySelectorAll('.pb-rune')];
    labels.forEach(el => el.classList.remove('off'));
    const placed = labels.map(el => ({ el, at: +el.dataset.at, w: el.offsetWidth }))
      .sort((a, b) => Math.abs(a.at - focus) - Math.abs(b.at - focus));
    const kept = [];
    for (const p of placed) {
      const x = p.at * w;
      const fits = x - p.w / 2 >= 0 && x + p.w / 2 <= w;
      const clear = kept.every(k => Math.abs(k.at * w - x) >= Math.max(40, (k.w + p.w) / 2 + 4));
      if (kept.length < 5 && fits && clear) kept.push(p);
      else p.el.classList.add('off');
    }
  }
}

function line(l) {
  if (l.kind === 'bar' && l.bar) return priceBar(l);
  const price = l.kind === 'price';
  const cls = [price ? 'row' : 'txt'];
  if (price && l.two) cls.push('two');
  if (l.small) cls.push('small');
  if (l.kind) cls.push('k-' + l.kind);
  const { bar, style } = rolled(l.roll, cls);
  const head = `<div class="${cls.join(' ')}"${attr('title', l.hint)}${style}>`;
  if (!price) {
    const body = l.kind === 'scale' ? segments(l.runs) : runs(l.runs);
    return `${head}${body}${bar}</div>`;
  }
  const dot = l.two ? l.runs.findIndex(r => r.text === ' · ') : -1;
  const pcs = dot < 0 ? asided(l.runs)
    : `<span class="half">${asided(l.runs.slice(0, dot))}</span>${run(l.runs[dot])}<span class="half">${asided(l.runs.slice(dot + 1))}</span>`;
  return `${head}<span class="pcs">${pcs}</span></div>`;
}

function segments(list) {
  const parts = [[]];
  for (const r of list) {
    if (r.text === ' · ') parts.push(r, []);
    else parts[parts.length - 1].push(r);
  }
  return parts.map(p => Array.isArray(p) ? `<span class="seg">${runs(p)}</span>` : run(p, 'dot')).join('');
}

function asided(pieces) {
  const from = pieces.findIndex(r => /^\s*\(/.test(r.text));
  if (from < 0) return pieces.map(r => run(r)).join('');
  const close = pieces.findIndex((r, i) => i >= from && r.text.includes(')'));
  const to = close < 0 ? pieces.length : close + 1;
  return pieces.slice(0, from).map(r => run(r)).join('')
    + `<span class="whole">${pieces.slice(from, to).map(r => run(r, 'aside')).join('')}</span>`
    + pieces.slice(to).map(r => run(r)).join('');
}

const off = enabled => enabled ? '' : ' aria-disabled="true"';

function tab(t, data) {
  const cls = ['tab'];
  if (t.latched) cls.push('on');
  if (!t.enabled) cls.push('disabled');
  return `<button class="${cls.join(' ')}" ${data}="${t.index}"${off(t.enabled)}>${esc(t.label)}</button>`;
}

const ROW = ['list', 'stata', 'minus', 'plus', 'book', 'pin', 'close'];

const GROUP = { more: 0, list: 1, stata: 1, minus: 2, plus: 2, book: 3, pin: 3, close: 3 };

let menuOpen = false;

let copiedAt = 0;
const COPY_FLASH = 1000;

function faceOf(b) {
  if (b.id === 'more' && Date.now() - copiedAt < COPY_FLASH) return CHECK;
  return GLYPHS[b.id] || esc(b.text || '');
}

function flashCopy() {
  copiedAt = Date.now();
  if (view) render(seq, view);
  setTimeout(() => { if (view) render(seq, view); }, COPY_FLASH + 50);
}

let codeCopiedAt = 0;
const CODE_FLASH = 1500;

function flashCodeCopy() {
  codeCopiedAt = Date.now();
  if (view) render(seq, view);
  setTimeout(() => { if (view) render(seq, view); }, CODE_FLASH + 50);
}

function cornerButtons(buttons) {
  const row = ROW.map(id => buttons.find(b => b.id === id)).filter(Boolean);
  const rest = buttons.filter(b => !ROW.includes(b.id));
  if (!rest.length) menuOpen = false;
  const more = rest.length ? [{ id: 'more', enabled: true, latched: menuOpen, hint: 'More' }] : [];
  let h = '<div class="btns" data-hit="buttons">';
  let group = null;
  for (const b of [...more, ...row]) {
    if (group != null && GROUP[b.id] !== group) h += '<span class="split"></span>';
    group = GROUP[b.id];
    if (b.apart) h += '<span class="gap"></span>';
    const cls = 'btn' + (b.latched ? ' on' : '') + (b.enabled ? '' : ' disabled');
    const face = faceOf(b);
    const expanded = b.id === 'more' ? attr('aria-expanded', menuOpen) : '';
    h += `<button class="${cls}" data-id="${esc(b.id)}"${attr('title', b.hint)}${off(b.enabled)}${expanded}>${face}</button>`;
  }
  if (rest.length) h += menu(rest);
  return h + '</div>';
}

function menu(list) {
  let h = `<div class="menu${menuOpen ? ' open' : ''}" role="menu">`;
  for (const b of list) {
    const choices = b.choices || [], children = b.children || [];
    const parent = choices.length || children.length;
    const cls = 'mi' + (b.latched ? ' on' : '') + (b.enabled ? '' : ' disabled') + (parent ? ' parent' : '');
    const face = GLYPHS[b.id] || esc(b.text || '');
    const data = parent ? `data-sub="${esc(b.id)}"` : `data-id="${esc(b.id)}"`;
    const mark = parent ? CHEVRON : b.latched ? CHECK : '';
    h += `<button class="${cls}${subOpen === b.id ? ' expanded' : ''}" ${data} role="menuitem"${attr('title', b.hint)}${off(b.enabled)}>`
      + `<span class="mg">${face}</span><span class="ml">${esc(b.label || b.text || b.id)}</span>`
      + `<span class="mc">${mark}</span></button>`;
    if (!parent) continue;
    h += `<div class="msub${subOpen === b.id ? ' open' : ''}" data-of="${esc(b.id)}">`;
    const now = String(view && view.skin || '').toLowerCase();
    for (const c of choices) {
      const on = b.id === 'skin' && c.toLowerCase() === now;
      h += `<button class="mi${on ? ' on' : ''}" data-id="${esc(b.id)}:${esc(c)}" role="menuitemradio" aria-checked="${on}">`
        + `<span class="mg"></span><span class="ml">${esc(c)}</span><span class="mc">${on ? CHECK : ''}</span></button>`;
    }
    for (const c of children) {
      const ccls = 'mi' + (c.latched ? ' on' : '') + (c.enabled ? '' : ' disabled');
      h += `<button class="${ccls}" data-id="${esc(c.id)}" data-keep role="menuitemcheckbox" aria-checked="${!!c.latched}"`
        + `${attr('title', c.hint)}${off(c.enabled)}><span class="mg"></span><span class="ml">${esc(c.label || c.id)}</span>`
        + `<span class="mc">${c.latched ? CHECK : ''}</span></button>`;
    }
    h += '</div>';
  }
  return h + '</div>';
}

let subOpen = null;

function setSub(id) {
  subOpen = subOpen === id ? null : id;
  for (const s of content.querySelectorAll('.msub')) s.classList.toggle('open', s.dataset.of === subOpen);
  for (const p of content.querySelectorAll('.mi[data-sub]')) p.classList.toggle('expanded', p.dataset.sub === subOpen);
  fitMenu();
  reportHits();
}

function setMenu(open) {
  if (menuOpen === open) return;
  menuOpen = open;
  if (!open) setSub(null);
  const m = content.querySelector('.menu');
  const more = content.querySelector('.btn[data-id="more"]');
  if (m) m.classList.toggle('open', open);
  if (more) {
    more.classList.toggle('on', open);
    more.setAttribute('aria-expanded', open);
  }
  fitMenu();
  reportHits();
}

function fitMenu() {
  const m = content.querySelector('.menu.open');
  if (!m) return;
  m.style.maxHeight = '';
  const room = window.innerHeight - m.getBoundingClientRect().top - 6;
  if (m.offsetHeight > room) m.style.maxHeight = Math.max(40, room) + 'px';
}

function stat(st) {
  const cls = ['stat'];
  const { bar, style } = rolled(st.roll, cls);
  return `<div class="${cls.join(' ')}"${style}>${runs(st.runs)}${bar}</div>`;
}

const value = v => run(v, v.text === '?' && v.hint ? 'q' : '');

const FOLDS = { islands: true, mooamp: true };
let folds = false;
let amped = false;
let sectionMore = '';
let sectionHead = '';

const FOLDING = ['stats', 'market'];
function section(it, key, cls, head, count, body) {
  const foldable = FOLDING.includes(key);
  const folded = folds && foldable && (it.folded || []).includes(key) && !(amped && key === 'market');
  const fold = folds && !amped && foldable ? attr('data-fold', key) : '';
  const n = count ? attr('data-count', count) : '';
  head += sectionHead;
  sectionHead = '';
  const more = sectionMore;
  sectionMore = '';
  return `<section class="${cls}${folded ? ' folded' : ''}"${more} data-sec="${key}"${n}>`
    + `<div class="h"${n}${fold}>${head}</div>${body}</section>`;
}

function priceRuns(list) {
  return list.map(r => {
    const m = r.icon && /^((?:\d+[x×] )?(?!\d+[x×] )\S+)(\s[\s\S]*)$/.exec(r.text);
    return m ? run({ ...r, text: m[1] }, 'head') + run({ ...r, icon: null, gap: false, text: m[2] }) : run(r);
  }).join('');
}

const NOTES = ':scope > :is(.others, .relist)';
function apartNotes() {
  for (const t of content.querySelectorAll('.trow')) {
    if (!t.querySelector(NOTES)) continue;
    t.classList.remove('apart');
    t.classList.add('whole');
    const r = t.getBoundingClientRect();
    const left = r.left + parseFloat(getComputedStyle(t).paddingLeft);
    const end = r.right - parseFloat(getComputedStyle(t).paddingRight);
    const over = Math.max(...[...t.children].map(c => c.getBoundingClientRect().right)) > end + .5;
    t.classList.remove('whole');
    if (!over) continue;
    const price = t.querySelector(':scope > .price');
    t.style.setProperty('--under', (price ? price.getBoundingClientRect().left - left : 0) + 'px');
    t.classList.add('apart');
  }
}

function trades(it, key, b) {
  let h = '';
  if (b.why) h += `<div class="mut">${esc(b.why)}</div>`;
  if (b.header) h += `<div class="mut">${esc(b.header)}</div>`;
  if (b.note) h += `<div class="mut it">${esc(b.note)}</div>`;
  if (b.paid) h += line(b.paid);
  if (b.labels) h += `<div class="lbls">${esc(b.labels)}</div>`;
  let count = b.rows.length;
  for (const r of b.rows) {
    let cls = 'trow';
    h += `<div class="${cls}"><span class="date">${esc(r.date)}</span>`;
    if (r.amount) h += `<span class="mut">${esc(r.amount)}</span>`;
    h += `<span class="price">${priceRuns(r.price)}</span>`;
    if (r.values.length) {
      h += `<span class="vals">${r.values.map(value).join('<span class="t-stat"> / </span>')}</span>`;
    }
    if (r.others) h += `<span class="others">${esc(r.others)}</span>`;
    if (r.sold) h += '<span class="sold">sold</span>';
    if (r.up) h += run(r.up, 'up');
    if (r.relist) h += `<span class="relist">${esc(r.relist)}</span>`;
    h += '</div>';
  }
  const title = b.hint ? `<span${attr('title', b.hint)}>${esc(b.title)}</span>` : esc(b.title);
  return section(it, key, 'sec trades', title, count, h);
}

function meta(it) {
  const cls = ['meta'];
  let style = '';
  const pieces = it.subtitle.map(r => run(r, r.part === 'tag' ? it.rarity : ''));
  let h = `<span class="sub">${pieces.join(run({ text: ' · ', part: 'sep' }))}</span>`;
  const b = it.basics;
  if (b) {
    cls.push('basics');
    const r = rolled(b.roll, cls);
    style = r.style;
    h += `<span class="sub sep"> · </span><span class="txt">${runs(b.runs)}</span>${r.bar}`;
  }
  return `<div class="${cls.join(' ')}"${style}>${h}</div>`;
}

function lines(list) {
  return list.map(l => line(l)).join('');
}

function item(it) {
  const head = `<h1 class="name ${it.rarity}">${esc(it.name)}</h1>`;
  return [head, meta(it) + sections(it)];
}

function sections(it) {
  let h = '';
  const m = it.market;
  if (m) {
    const title = m.title_note ? `<span class="ttl">${esc(m.title)} <span class="tnote">(${esc(m.title_note)})</span></span>` : esc(m.title);
    const meter = `<span class="meter">${[1, 2, 3, 4].map(n => `<i${n <= m.level ? ' class="on"' : ''}></i>`).join('')}</span>`;
    const conf = m.confidence ? ` <span class="conf">${esc(m.confidence)}${meter}</span>` : '';
    sectionHead = conf;
    sectionMore = attr('data-level', m.level);
    h += section(it, 'market', 'sec market', title, m.lines.length, lines(m.lines));
  }
  if (it.stats.length) {
    h += section(it, 'stats', 'sec stats', 'Stats', it.stats.length, it.stats.map(stat).join(''));
  }
  if (it.open) h += trades(it, 'open', it.open);
  if (it.sold) h += trades(it, 'sold', it.sold);
  return h;
}

function wiki(w) {
  const h = `<h1 class="name wiki-title">${esc(w.title)}</h1><div class="sub">${esc(w.about)}</div>`;
  return [h + wikiTabs(w), `<div class="wpage">${blocks(w.blocks, w.picker)}</div>`];
}

function wikiTabs(w) {
  let h = '<div class="whead" data-hit="wiki">';
  h += `<div class="wtabs">${w.tabs.map(t => tab(t, 'data-topic')).join('')}</div>`;
  if (w.pages.length) h += `<div class="wgrid" style="grid-template-columns:repeat(${w.pages.length}, 1fr)">`
    + `${w.pages.map(t => tab(t, 'data-page')).join('')}</div>`;
  if (w.classes.length) h += `<div class="wgrid">${w.classes.map(t => tab(t, 'data-class')).join('')}</div>`;
  return h + '</div>';
}

function blocks(list, picker) {
  return list.map(b => block(b, picker)).join('');
}

function block(b, picker) {
  switch (b.kind) {
    case 'heading': return `<div class="wh">${esc(b.text)}</div>`;
    case 'line': return line(b.line);
    case 'recipe':
      return `<div class="recipe"><div class="b">${esc(b.name)}</div>${line(b.ingredients)}`
        + (b.result ? `<div class="mut">${esc(b.result)}</div>` : '') + '</div>';
    case 'table': {
      let h = b.title ? `<div class="wt">${esc(b.title)}</div>` : '';
      h += b.wide ? '<table class="grid wide">' : '<table class="grid">';
      if (b.head.length) h += `<tr>${b.head.map(c => `<th>${run(c)}</th>`).join('')}</tr>`;
      for (const row of b.rows) h += `<tr>${row.map(c => `<td>${run(c)}</td>`).join('')}</tr>`;
      return h + '</table>';
    }
    case 'odds':
      return b.rows.map(o => `<div class="odds"><span class="ol">${esc(o.label)}</span>`
        + `<span class="obar"><i style="width:${(o.share * 100).toFixed(1)}%"></i></span>`
        + `<b class="op">${esc(o.percent)}</b></div>`).join('');
    case 'columns':
      return '<div class="cols">' + b.columns.map(c => {
        const tables = c.blocks.length && c.blocks.every(x => x.kind === 'table');
        const style = c.share ? `flex:0 0 calc(${(c.share * 100).toFixed(1)}% - 7px)` : tables ? 'flex:0 0 auto' : 'flex:1 1 0';
        return `<div class="col" style="${style}">${blocks(c.blocks, picker)}</div>`;
      }).join('') + '</div>';
    case 'picker': return picker ? basePicker(picker) : '';
    case 'space': return `<div style="height:calc(${b.size}px * var(--s))"></div>`;
    default: return '';
  }
}

function basePicker(p) {
  let h = '<div data-hit="picker"><div class="picker">';
  h += `<button class="tab dd${p.open ? ' on' : ''}" data-picker="0">${esc(p.base)}<span class="arrow">${p.open ? '▴' : '▾'}</span></button>`;
  h += `<div class="bands">${p.bands.map(t => tab(t, 'data-band')).join('')}</div></div>`;
  if (p.open) {
    h += '<div class="bases">' + p.columns.map(c => `<div class="bcol"><div class="mut small">${esc(c.heading)}</div>`
      + c.bases.map(t => (t.rule ? '<hr>' : '') + tab(t, 'data-base')).join('') + '</div>').join('') + '</div>';
  }
  return h + '</div>';
}

let pairHelpFor = null;

function togglePairHelp(code) {
  pairHelpFor = pairHelpFor === code ? null : code;
  if (view) render(seq, view);
}

function pairing(p) {
  const c = p.live;
  let h = '<div class="pairing">';
  h += `<div><button class="tab pconnect${p.enabled ? '' : ' disabled'}" data-id="pair" data-box${attr('title', p.hint)}${off(p.enabled)}>${esc(p.button)}${OPEN_ARROW}</button></div>`;
  if (p.status) h += line(p.status);
  if (c) {
    const open = pairHelpFor === c.code;
    h += `<div>${esc(c.waiting)}</div>`;
    h += `<div class="small t-muted">${esc(c.check)} <b class="pcheck t-gold">${esc(c.code)}</b></div>`;
    h += `<div class="small"><button class="plink t-muted" data-pairhelp="${esc(c.code)}" data-box aria-expanded="${open}">${esc(c.help)}</button></div>`;
    if (open) {
      const copy = Date.now() - codeCopiedAt < CODE_FLASH ? c.copied : c.copy;
      h += `<div class="pcoderow"><div class="pcode t-gold">${esc(c.code)}</div>`
        + `<button class="tab pcopy" data-id="copycode" data-box${attr('title', c.copy_hint)}>${esc(copy)}</button></div>`;
      h += `<div class="small t-muted">${esc(c.prompt)} <button class="plink t-gold" data-id="pair" data-box title="Open in the browser">${esc(c.link)}</button></div>`;
      if (c.expires) h += `<div class="small t-muted">${esc(c.expires)}</div>`;
    }
  }
  return h + '</div>';
}

function reportDialog(r) {
  let h = `<div class="report" role="dialog"${attr('aria-label', r.title)}><div class="b">${esc(r.title)}</div>`;
  h += `<div class="small t-muted">${esc(r.intro)}</div>`;
  h += r.goes.map(g => `<div class="small rgoes">${esc(g)}</div>`).join('');
  h += r.note ? `<div class="rnote t-gold">${esc(r.note)}</div>` : `<div class="small t-muted">${esc(r.note_hint)}</div>`;
  h += '<div class="rbtns">' + r.buttons.map(b => `<button class="tab${b.enabled ? '' : ' disabled'}" data-id="${esc(b.id)}" data-box`
    + `${attr('title', b.hint)}${off(b.enabled)}>${esc(b.label)}</button>`).join('') + '</div>';
  return h + '</div>';
}

function updateNotice(u) {
  return `<div class="update" role="status"><span class="tz-title t-gold">${esc(u.title)}</span><div class="rbtns">`
    + u.buttons.map(b => `<button class="tab" data-id="${esc(b.id)}" data-box${attr('title', b.hint)}>${esc(b.label)}</button>`).join('')
    + '</div></div>';
}

const MOVABLE = ['item', 'wiki'];

function html(v) {
  if (v.mode === 'toast') return amped ? ampToast(v.toast) : toast(v.toast);
  if (amped) return amp(v) + (v.toast ? ampToast(v.toast) : '');
  let h = MOVABLE.includes(v.mode) ? '<div class="grip" data-hit="buttons" title="Drag to move the panel"></div>' : '';
  h += v.buttons.length ? cornerButtons(v.buttons) : '';
  let parts = null;
  switch (v.mode) {
    case 'loading': h += '<span class="spin"></span>Loading…<span class="skel"><i></i><i></i><i></i></span>'; break;
    case 'failed': h += `<div class="t-error">${esc(v.message || '')}</div>`; break;
    case 'item': parts = item(v.item); break;
    case 'wiki': parts = wiki(v.wiki); break;
  }
  if (parts) h += `${parts[0]}<div class="scroll"><div class="flow">${parts[1]}</div></div>`;
  if (v.status.length || v.pairing || v.report || v.update || v.footer || v.next_tz) h += '<div class="rule"></div>';
  const shareTz = v.next_tz && !v.footer && !v.pairing && !v.report && !v.update && v.status.length > 0;
  const rows = v.status.map(l => line(l));
  const last = shareTz ? rows.pop() : '';
  h += rows.join('');
  if (v.report) h += reportDialog(v.report);
  if (v.pairing) h += pairing(v.pairing);
  if (v.update) h += updateNotice(v.update);
  if (v.footer || v.next_tz) {
    h += `<div class="${shareTz ? 'stz' : 'foot'}">${last}`
      + `${v.footer ? `<span class="fhints">${esc(v.footer)}</span>` : ''}${nextTz(v.next_tz)}</div>`;
  }
  if (v.toast) h += '<div class="rule"></div>' + toast(v.toast);
  return h;
}

const nextTz = n => n ? `<span class="ntz"${attr('title', n.title)}>${esc(n.text)}</span>` : '';

function toast(t) {
  return `<div class="toast" role="status"><div class="tz-head"><span class="tz-title t-gold">${esc(t.title)}</span>`
    + `<span class="t-muted">${esc(t.when)}</span></div>`
    + t.zones.map(z => `<div class="tz-zone">${esc(z)}</div>`).join('') + '</div>';
}

const ampToast = t => ampBody({ status: [] }, { title: 'MOOAMP TERROR ZONE', gen: true, head: toast(t), lcd: t.when.toUpperCase() });

const titleBar = (label, end = '<span class="tbpad"></span>', start = '<span class="tbpad"></span>') =>
  `<div class="tb">${start}<span class="gr"></span><span class="tt">${esc(label)}</span><span class="gr"></span>${end}</div>`;

function ampBtn(b, cls) {
  if (!b) return '';
  const c = `btn ${cls}` + (b.latched ? ' on' : '') + (b.enabled ? '' : ' disabled');
  const expanded = b.id === 'more' ? attr('aria-expanded', menuOpen) : '';
  return `<button class="${c}" data-id="${esc(b.id)}"${attr('title', b.hint)}${off(b.enabled)}${expanded}>`
    + `${faceOf(b)}</button>`;
}

const COW = '<svg class="cow" viewBox="0 0 12 12" aria-hidden="true"><rect x="1" y="1" width="2" height="1" fill="#E8DCC0"/>'
  + '<rect x="9" y="1" width="2" height="1" fill="#E8DCC0"/><rect x="0" y="4" width="2" height="2" fill="#EDEDED"/>'
  + '<rect x="10" y="4" width="2" height="2" fill="#EDEDED"/><rect x="2" y="2" width="8" height="7" fill="#EDEDED"/>'
  + '<rect x="3" y="3" width="2" height="2" fill="#16161E"/><rect x="7" y="2" width="2" height="2" fill="#16161E"/>'
  + '<rect x="4" y="6" width="1" height="1" fill="#16161E"/><rect x="7" y="6" width="1" height="1" fill="#16161E"/>'
  + '<rect x="3" y="8" width="6" height="3" fill="#E8A0B0"/><rect x="4" y="9" width="1" height="1" fill="#6A3040"/>'
  + '<rect x="7" y="9" width="1" height="1" fill="#6A3040"/></svg>';

function ampMain(v, it, w) {
  const find = id => v.buttons.find(b => b.id === id);
  const rest = v.buttons.filter(b => !ROW.includes(b.id));
  if (!rest.length) menuOpen = false;
  const more = rest.length ? { id: 'more', enabled: true, latched: menuOpen, hint: 'More' } : null;
  let h = `<div class="win amain${it ? '' : ' slim'}" data-hit="buttons">`;
  h += titleBar('MOOAMP', ampBtn(find('close'), 'sil tbtn') || undefined, `<span class="tbpad">${COW}</span>`);
  h += '<div class="disp">';
  if (it) {
    const f = facts(it);
    h += lcd(it) + `<div class="acol">${marquee(it, f.basics)}<div class="facts">${f.html}</div>${eqRow(it)}</div>`;
  } else if (w) {
    h += `<div class="acol"><div class="inset marq"${attr('title', w.about)}><h1 class="name wiki-title">${esc(w.title)}</h1>`
      + `<div class="mline">${esc(w.about)}</div></div></div>`;
  }
  h += '</div>';
  if (it) h += '<div class="seek"></div>';
  h += `<div class="trans">${ampBtn(more, 'sil tr')}${['list', 'stata', 'minus', 'plus', 'book', 'pin'].map(id => ampBtn(find(id), 'sil tr')).join('')}`
    + `<span class="fill"></span>${rest.length ? menu(rest) : ''}</div>`;
  return h + '</div>';
}

function marquee(it, basicsShown) {
  const b = it.basics;
  const text = r => r.map(x => x.text).join('');
  const full = [...it.subtitle.map(r => r.text), b ? text(b.runs) : ''].filter(Boolean).join(' · ');
  let line = it.subtitle.map(r => run(r, r.part === 'tag' ? it.rarity : '')).join(run({ text: ' · ', part: 'sep' }));
  if (b && !basicsShown) line += run({ text: ' · ', part: 'sep' }) + runs(b.runs);
  return `<div class="inset marq"${attr('title', full)}>`
    + `<h1 class="name ${it.rarity}">${esc(it.name)}</h1><div class="mline">${line}</div></div>`;
}

function facts(it) {
  const b = it.basics;
  let h = '', basics = false;
  if (b) {
    const t = b.runs.map(r => r.text).join('');
    const def = /Defense (\d+)/.exec(t);
    if (def) {
      const n = b.runs.find(r => r.part === 'n');
      const cls = [];
      const { style } = n && n.text === def[1] ? rolled(b.roll, cls) : { style: '' };
      h += `<span class="inset fbox ${cls.join(' ')}"${attr('title', t)}${style}>${esc(def[1])}</span><span class="flab">def</span>`;
      basics = true;
    }
  }
  const title = it.market ? it.market.title : '';
  if (/\bSC\b/.test(title)) h += '<span class="lamp">SC</span>';
  if (/\bHC\b/.test(title)) h += '<span class="lamp">HC</span>';
  if (/Non-Ladder/i.test(title)) h += '<span class="lamp">NON-LADDER</span>';
  else if (/Ladder/.test(title)) h += '<span class="lamp">LADDER</span>';
  return { html: h, basics };
}

function eqRow(it) {
  const folded = it.folded || [];
  const lamp = (id, label, keys, what) => {
    const shown = keys.some(k => !folded.includes(k));
    const hint = !keys.length ? `No ${what}` : shown ? `Fold the ${what} rows` : `Show the ${what} rows`;
    return `<button class="sil tg${shown ? ' on' : ''}${keys.length ? '' : ' disabled'}" data-amp="${id}"${attr('title', hint)}`
      + `${off(keys.length)} aria-pressed="${shown}"><span class="tl"></span>${label}</button>`;
  };
  const m = it.market;
  const leds = [1, 2, 3, 4].map(n => `<i class="led${m && n <= m.level ? ' on' : ''}"></i>`).join('');
  const conf = m && m.confidence ? m.confidence : 'No market data';
  return `<div class="aconf spread">`
    + `<span${attr('title', conf)}><span class="lbl">CONF</span>${leds}</span>`
    + `<span class="lamps">`
    + lamp('eq', 'EQ', it.stats.length ? ['stats'] : [], 'stats')
    + lamp('pl', 'PL', ['open', 'sold'].filter(k => it[k]), 'trades')
    + '</span></div>';
}

const CELLS = { a: [2, 0, 5, 2], b: [7, 2, 2, 4], c: [7, 8, 2, 4], d: [2, 12, 5, 2], e: [0, 8, 2, 4], f: [0, 2, 2, 4], g: [2, 6, 5, 2] };
const SEG = { 0: 'abcdef', 1: 'bc', 2: 'abged', 3: 'abgcd', 4: 'fgbc', 5: 'afgcd', 6: 'afgedc', 7: 'abc', 8: 'abcdefg', 9: 'abcdfg',
  ' unlit': '' };

function glyph(ch) {
  const lit = SEG[ch];
  if (lit != null) {
    return '<svg class="sg" viewBox="0 0 9 14">' + Object.entries(CELLS).map(([k, [x, y, w, h]]) =>
      `<rect${lit && lit.includes(k) ? ' class="on"' : ''} x="${x}" y="${y}" width="${w}" height="${h}"/>`).join('') + '</svg>';
  }
  if (ch === '.' || ch === ',') return '<svg class="sgd" viewBox="0 0 4 14"><rect class="on" x="1" y="12" width="2" height="2"/></svg>';
  return '<svg class="sg" viewBox="0 0 9 14">' + [[0, 7], [2, 6], [4, 7], [6, 6]].map(([x, y]) =>
    `<rect class="on" x="${x}" y="${y}" width="2" height="2"/>`).join('') + '</svg>';
}

function price(l) {
  const bracket = list => {
    const at = list.findIndex(r => /^\s*\(/.test(r.text));
    return at < 0 ? list.length : at;
  };
  const dot = l.runs.findIndex(r => r.text === ' · ');
  const runes = l.two && dot >= 0 ? l.runs.slice(0, dot) : null;
  const at = bracket(l.runs);
  const main = runes ? l.runs.slice(dot + 1) : l.runs.slice(0, at);
  const aside = runes ? runes.slice(0, bracket(runes)) : l.runs.slice(at);
  const m = main.length ? /^\s*(~?\d[\d.,]*)\s*/.exec(main[0].text) : null;
  if (!m) return { amount: '', units: [], aside: [] };
  const left = main[0].text.slice(m[0].length);
  return { amount: m[1], units: (left ? [{ ...main[0], text: left }] : []).concat(main.slice(1)), aside };
}

const width = amount => [...amount].reduce((w, ch) => w + (ch === '.' || ch === ',' ? 14 : 24), 0);

function lcd(it) {
  const lines = it.market ? it.market.lines : [];
  const row = lines.find(l => l.kind === 'price');
  let h = '<div class="lcd">';
  if (row) {
    const p = price(row);
    const said = row.runs.map(r => r.text).join('').trim();
    h += `<div class="pg"><button class="time${width(p.amount) > 142 ? ' tight' : ''}"`
      + `${attr('title', said)}${attr('aria-label', said)}>${[...p.amount].map(glyph).join('')}</button>`
      + `<div class="ll">${runs(p.units)}</div><div class="ll">${runs(p.aside)}</div></div>`;
  }
  else h += `<div class="pg"><span class="time idle">${glyph(' unlit').repeat(3)}</span><div class="ll"></div><div class="ll"></div></div>`;
  return h + vis(it) + '</div>';
}

function vis(it) {
  const rolled = it.stats.filter(st => st.roll);
  const pitch = rolled.length ? Math.max(6, Math.min(28, Math.floor(132 / rolled.length / 2) * 2)) : 28;
  const width = Math.max(4, pitch - 8);
  const bars = rolled.map((st, i) => {
    const at = Math.min(1, Math.max(0, st.roll.at));
    const h = Math.max(2, Math.round(at * 10) * 2), x = 4 + i * pitch;
    return `<i class="vb" style="left:${x}px;width:${width}px;height:${h}px;background:${rollInk(at)}"></i>`
      + `<i class="vp" style="left:${x}px;width:${width}px;bottom:${Math.min(24, h + 2)}px"></i>`;
  }).join('');
  const label = rolled.length
    ? rolled.map(st => `${st.runs.filter(r => r.part !== 'rng').map(r => r.text).join('')}: ${Math.round(st.roll.at * 100)}%`).join('\n')
    : 'No rolled stats';
  return `<div class="vis"${attr('title', label)}>${bars}</div>`;
}

function ampBody(v, o) {
  let h = `<div class="win apl${o.gen ? ' gen' : ''}">${titleBar(o.title)}`;
  if (o.head) h += `<div class="ahead">${o.head}</div>`;
  if (o.body != null) {
    h += `<div class="arow"><div class="lcdp"><div class="scroll"><div class="flow">${o.body}</div></div></div>`
      + '<div class="asbw"><div class="asb idle" data-box><div class="athumb"></div></div></div></div>';
  }
  if (v.status.length || v.pairing || v.report || v.update) {
    h += `<div class="amsg">${v.status.map(l => line(l)).join('')}${v.report ? reportDialog(v.report) : ''}`
      + `${v.pairing ? pairing(v.pairing) : ''}${v.update ? updateNotice(v.update) : ''}</div>`;
  }
  const lcdText = o.lcd || v.footer;
  if (!lcdText && !v.next_tz) return h + '</div>';
  h += '<div class="plbot">';
  h += nextTz(v.next_tz);
  if (lcdText) h += `<span class="inset minilcd"${attr('title', o.hint || lcdText)}>${esc(lcdText)}</span>`;
  return h + '</div></div>';
}

function amp(v) {
  let h = MOVABLE.includes(v.mode) ? '<div class="grip" data-hit="buttons" title="Drag to move the panel"></div>' : '';
  switch (v.mode) {
    case 'loading':
      return '<div class="shade" role="status" aria-label="Loading"><span class="gr lead"></span><span class="tt">MOOAMP</span>'
        + '<span class="gr"></span><span class="inset minilcd">LOADING...</span><span class="miniseek"><span class="mthumb"></span></span></div>';
    case 'failed':
      return ampBody(v, { title: 'MOOAMP', gen: true, head: `<div class="t-error">${esc(v.message || '')}</div>` });
    case 'item': {
      const it = v.item;
      let rows = b => b && b.rows ? b.rows.length : 0;
      const openN = rows(it.open), soldN = rows(it.sold);
      const count = [openN ? `OPEN ${openN}` : '', soldN ? `SOLD ${soldN}` : ''].filter(Boolean).join('  ') || 'NO TRADES';
      const hint = it.sold && it.sold.paid ? it.sold.paid.runs.map(r => r.text).join('') : `${openN} listed now, ${soldN} confirmed trades`;
      return h + ampMain(v, it) + ampBody(v, { title: 'MOOAMP PLAYLIST', body: sections(it), lcd: count, hint });
    }
    case 'wiki': {
      const w = v.wiki;
      const page = `<div class="wpage">${blocks(w.blocks, w.picker)}</div>`;
      return h + ampMain(v, null, w) + ampBody(v, { title: 'MOOAMP WIKI', gen: true, head: wikiTabs(w), body: page });
    }
  }
  return h;
}

function ampFit() {
  const el = content.querySelector('.marq > .name');
  if (!el) return;
  el.classList.remove('small');
  measure ||= document.createElement('canvas').getContext('2d');
  const cs = getComputedStyle(el);
  measure.font = `${cs.fontSize} ${cs.fontFamily}`;
  const room = el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
  if (room > 0 && measure.measureText(el.textContent.trim().toUpperCase()).width > room) el.classList.add('small');
}

function ampThumb() {
  const sc = scroller(), bar = content.querySelector('.asb');
  if (!sc || !bar) return;
  const max = sc.scrollHeight - sc.clientHeight;
  const idle = max < 1 || sc.classList.contains('still');
  bar.classList.toggle('idle', idle);
  const t = bar.firstElementChild;
  const room = Math.max(0, bar.clientHeight - t.offsetHeight);
  t.style.top = Math.round(room * (idle ? 0 : Math.min(1, sc.scrollTop / max)) / 2) * 2 + 'px';
}

let thumbDrag = null;

function thumbDown(e) {
  const sc = scroller(), bar = content.querySelector('.asb');
  if (!sc || !bar || bar.classList.contains('idle')) return false;
  const t = bar.firstElementChild;
  if (e.target === t) {
    thumbDrag = { y: e.clientY, top: sc.scrollTop, span: Math.max(1, bar.clientHeight - t.offsetHeight) };
    try { content.setPointerCapture(e.pointerId); } catch {}
  } else {
    const above = e.clientY < t.getBoundingClientRect().top;
    sc.scrollTop += (above ? -1 : 1) * sc.clientHeight * .9;
  }
  busy();
  e.preventDefault();
  return true;
}

function thumbMove(e) {
  const sc = scroller();
  if (!sc) return;
  sc.scrollTop = thumbDrag.top + (e.clientY - thumbDrag.y) / thumbDrag.span * (sc.scrollHeight - sc.clientHeight);
}

function ampPress(what) {
  const it = view && view.item;
  if (!it || what !== 'eq') return;
  invoke('fold', { section: 'stats' });
}

const EGG_CLICKS = 8, EGG_MS = 4000;
let eggClicks = [];

function countEgg() {
  const now = performance.now();
  eggClicks = eggClicks.filter(t => now - t < EGG_MS);
  eggClicks.push(now);
  if (eggClicks.length < EGG_CLICKS) return;
  eggClicks = [];
  invoke('button', { id: 'egg' });
}

function placeTitle() {
  if (amped) { ampFit(); return; }
  const btns = content.querySelector('.btns');
  if (!btns) return;
  content.style.setProperty('--bw', btns.offsetWidth + 6 + 'px');
  const top = content.getBoundingClientRect().top + parseFloat(getComputedStyle(content).paddingTop);
  content.style.setProperty('--bh', Math.max(0, btns.getBoundingClientRect().bottom - top) + 'px');
  fitName();
}

let measure;
function fitName() {
  const el = content.querySelector('.panel > .name');
  if (!el) return;
  el.style.fontSize = '';
  const cs = getComputedStyle(el);
  const room = el.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
  const size = parseFloat(cs.fontSize);
  measure ||= document.createElement('canvas').getContext('2d');
  measure.font = `${cs.fontStyle} ${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
  let text = el.textContent.trim();
  if (cs.textTransform === 'uppercase') text = text.toUpperCase();
  if (room <= 0) return;
  const caret = .3 * size;
  const whole = measure.measureText(text).width + caret;
  if (whole <= room) return;
  const line = .98 * size * room / whole;
  if (line >= .65 * size) {
    el.style.fontSize = line + 'px';
    return;
  }
  const words = text.split(/\s+/);
  const widest = Math.max(...words.map((w, i) => measure.measureText(w).width + (i === words.length - 1 ? caret : 0)));
  el.style.fontSize = Math.max(.6 * size, Math.min(size, .98 * size * room / widest)) + 'px';
}

const raf = () => new Promise(resolve => requestAnimationFrame(resolve));

const scroller = () => content.querySelector('.scroll');

function reportSize() {
  if (!view || view.mode === 'hidden') return Promise.resolve();
  const r = content.getBoundingClientRect();
  const border = card.offsetWidth - card.clientWidth;
  let h = Math.max(r.height, content.scrollHeight);
  const sc = scroller();
  if (sc) {
    let bottom = content.lastElementChild.getBoundingClientRect().bottom;
    const last = content.lastElementChild;
    if (amped && last.lastElementChild) {
      bottom = Math.max(bottom, last.lastElementChild.getBoundingClientRect().bottom + parseFloat(getComputedStyle(last).borderBottomWidth));
    }
    bottom += parseFloat(getComputedStyle(content).paddingBottom);
    const hidden = sc.firstElementChild.getBoundingClientRect().height - sc.getBoundingClientRect().height;
    h = bottom - r.top + hidden;
    sc.classList.toggle('still', hidden < 1 && !sc.querySelector('.bases'));
    ampThumb();
  }
  return invoke('content_size', { seq, w: Math.ceil(r.width) + border, h: Math.ceil(h) + border });
}

function visible(e) {
  const r = e.getBoundingClientRect();
  const sc = e.closest('.scroll');
  if (!sc) return r;
  const v = sc.getBoundingClientRect();
  return { left: Math.max(r.left, v.left), top: Math.max(r.top, v.top), right: Math.min(r.right, v.right), bottom: Math.min(r.bottom, v.bottom) };
}

function around(rects) {
  rects = rects.filter(r => r.right > r.left && r.bottom > r.top);
  if (!rects.length) return null;
  const x = Math.max(0, Math.min(...rects.map(r => r.left))), y = Math.max(0, Math.min(...rects.map(r => r.top)));
  const right = Math.min(window.innerWidth, Math.max(...rects.map(r => r.right)));
  const bottom = Math.min(window.innerHeight, Math.max(...rects.map(r => r.bottom)));
  return right > x && bottom > y ? { x, y, w: right - x, h: bottom - y } : null;
}

function reportHits() {
  const group = name => around([...content.querySelectorAll(`[data-hit="${name}"], [data-hit="${name}"] :is(.bases, .menu)`)].map(visible));
  const hits = {
    buttons: group('buttons'),
    wiki: group('wiki'),
    picker: group('picker'),
  };
  hits.folds = [...content.querySelectorAll('[data-fold], [data-box]:not(.idle)')].map(e => around([visible(e)])).filter(Boolean);
  return invoke('hit_rects', { hits });
}

let closedAt = -1;

function closeHiddenBases() {
  const sc = scroller();
  const picker = sc && sc.querySelector('.picker');
  if (!picker || !sc.querySelector('.bases') || closedAt === seq) return;
  const p = picker.getBoundingClientRect(), v = sc.getBoundingClientRect();
  if (p.top >= v.top - 0.5 && p.bottom <= v.bottom + 0.5) return;
  closedAt = seq;
  invoke('wiki', { what: 'close', index: 0 });
}

async function reportPainted() {
  const shown = seq;
  await raf();
  await raf();
  await invoke('painted', { seq: shown });
}

let ticking = false, windowStart = 0, frames = 0, busyUntil = 0;

function busy() {
  busyUntil = performance.now() + 2000;
  if (!ticking) { ticking = true; requestAnimationFrame(tick); }
}

function tick(now) {
  if (now < busyUntil) {
    if (!windowStart) { windowStart = now; frames = 0; }
    frames++;
    if (now - windowStart >= 2000) flushFps(now);
    requestAnimationFrame(tick);
  } else {
    if (windowStart) flushFps(now);
    ticking = false;
  }
}

function flushFps(now) {
  const seconds = (now - windowStart) / 1000;
  if (frames >= 10 && seconds >= 0.5) invoke('fps', { frames, seconds });
  windowStart = 0; frames = 0;
}

async function render(n, v) {
  newest = n;
  const look = lookOf(v.skin);
  const fonts = warmFonts(look);
  if (fonts) {
    await fonts;
    if (n !== newest) return;
  }
  const fresh = !view || view.generation !== v.generation || view.mode !== v.mode;
  if (fresh) {
    menuOpen = false;
    subOpen = null;
  }
  view = v;
  seq = n;
  const root = document.documentElement;
  root.style.setProperty('--s', v.font_scale);
  root.style.setProperty('--w', v.width == null ? 'auto' : v.width + 'px');
  document.body.dataset.skin = look;
  document.body.dataset.mode = v.mode;
  folds = !!FOLDS[look];
  amped = look === 'mooamp';
  content.classList.toggle('compact', v.width == null);
  content.classList.toggle('mini', v.mode === 'loading');
  const old = scroller();
  const top = old ? old.scrollTop : 0;
  content.innerHTML = v.mode === 'hidden' ? '' : html(v);
  placeTitle();
  fitMenu();
  thinBars();
  apartNotes();
  const sc = scroller();
  if (sc) {
    if (fresh) sc.scrollTop = 0;
    else sc.scrollTop = top;
  }
  ampThumb();
  observeBody(sc);
  if (v.mode === 'hidden') return;
  await reportSize();
  await reportHits();
  await reportPainted();
}

const resized = new ResizeObserver(() => {
  thinBars();
  apartNotes();
  reportSize();
  reportHits();
});
resized.observe(content);
let observedBody = null;

function observeBody(sc) {
  const body = sc && sc.firstElementChild;
  if (body === observedBody) return;
  if (observedBody) resized.unobserve(observedBody);
  if (body) resized.observe(body);
  observedBody = body;
}

window.addEventListener('resize', () => { placeTitle(); fitMenu(); ampThumb(); reportHits(); });

content.addEventListener('scroll', () => { ampThumb(); reportHits(); closeHiddenBases(); }, { capture: true, passive: true });
card.addEventListener('wheel', e => {
  const sc = e.target.closest('.asb') && scroller();
  if (sc) sc.scrollTop += e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
  else if (!e.target.closest('.scroll')) return;
  busy();
}, { passive: true });
document.addEventListener('contextmenu', e => e.preventDefault());

let drag = null, dragTravel = null, dragFrame = false;

function sendTravel() {
  dragFrame = false;
  if (dragTravel) invoke('drag', { what: 'move', ...dragTravel });
  dragTravel = null;
}

content.addEventListener('pointerdown', e => {
  if (e.button === 0 && e.target.closest('.asb') && thumbDown(e)) return;
  const ampHead = e.target.closest('.amain > .tb') && !e.target.closest('button') && content.querySelector('.grip');
  if (e.button !== 0 || !(e.target.closest('.grip') || ampHead)) return;
  drag = { x: e.screenX, y: e.screenY };
  card.classList.add('dragging');
  try { content.setPointerCapture(e.pointerId); } catch {}
  invoke('drag', { what: 'start', dx: 0, dy: 0 });
  e.preventDefault();
});

content.addEventListener('pointermove', e => {
  if (thumbDrag) thumbMove(e);
  if (!drag) return;
  dragTravel = { dx: e.screenX - drag.x, dy: e.screenY - drag.y };
  if (!dragFrame) { dragFrame = true; requestAnimationFrame(sendTravel); }
});

function endDrag() {
  thumbDrag = null;
  if (!drag) return;
  drag = null;
  card.classList.remove('dragging');
  sendTravel();
  invoke('drag', { what: 'end', dx: 0, dy: 0 });
}

for (const name of ['pointerup', 'pointercancel', 'lostpointercapture']) content.addEventListener(name, endDrag);

document.addEventListener('click', e => {
  if (menuOpen && !e.target.closest('.menu, [data-id="more"]')) setMenu(false);
}, true);
document.addEventListener('keydown', e => { if (e.key === 'Escape') setMenu(false); });

content.addEventListener('click', e => {
  const fold = e.target.closest('[data-fold]');
  if (fold) { invoke('fold', { section: fold.dataset.fold }); return; }
  const b = e.target.closest('button');
  if (!b || b.getAttribute('aria-disabled') === 'true') return;
  const d = b.dataset;
  if (d.amp) ampPress(d.amp);
  else if (d.id === 'more') {
    setMenu(!menuOpen);
    countEgg();
  }
  else if (d.sub) setSub(d.sub);
  else if (d.pairhelp) togglePairHelp(d.pairhelp);
  else if (d.id) {
    if (d.id === 'copy') flashCopy();
    if (d.id === 'copycode') flashCodeCopy();
    invoke('button', { id: d.id });
    if (b.closest('.menu') && d.keep === undefined) setMenu(false);
  }
  else if (d.topic) invoke('wiki', { what: 'topic', index: +d.topic });
  else if (d.page) invoke('wiki', { what: 'page', index: +d.page });
  else if (d.class) invoke('wiki', { what: 'class', index: +d.class });
  else if (d.picker) invoke('wiki', { what: 'picker', index: 0 });
  else if (d.base) invoke('wiki', { what: 'base', index: +d.base });
  else if (d.band) invoke('wiki', { what: 'band', index: +d.band });
});

document.addEventListener('pointerdown', e => {
  const b = e.target.closest('button');
  invoke('clicked', { what: b?.dataset.id || b?.className || e.target.tagName.toLowerCase() });
}, true);

window.addEventListener('error', e => invoke('log', { msg: `${e.message} (${e.filename}:${e.lineno})` }));
window.addEventListener('unhandledrejection', e => invoke('log', { msg: `rejected: ${e.reason}` }));

const SKIN_FONTS = {
  horadric: ['400 20px Forum', '400 12px Literata', '600 12px Literata', 'italic 400 12px Literata'],
  obsidian: ['600 12px Manrope', '700 12px Manrope', '400 12px Inter', '600 12px Inter', 'italic 400 12px Inter',
    '400 12px "IBM Plex Mono"', '600 12px "IBM Plex Mono"'],
  ledger: ['700 20px "Playfair Display"', '400 12px "Source Sans 3"', '600 12px "Source Sans 3"',
    'italic 400 12px "Source Sans 3"'],
  ember: ['500 12px Oswald', '600 12px Oswald', '400 12px Rubik', '600 12px Rubik', 'italic 400 12px Rubik'],
  mono: ['400 12px "JetBrains Mono"', '800 12px "JetBrains Mono"', 'italic 400 12px "JetBrains Mono"'],
  islands: ['400 12px "Ubuntu Sans"', '600 12px "Ubuntu Sans"', 'italic 400 12px "Ubuntu Sans"',
    '500 12px "Ubuntu Sans Mono"', '600 12px "Ubuntu Sans Mono"'],
  palette: ['400 12px Geist', '600 12px Geist', 'italic 400 12px Geist', '400 12px "Geist Mono"', '500 12px "Geist Mono"'],
  mooamp: ['400 16px Tiny5'],
};
const warmed = {};
let newest = 0;

function warmFonts(skin) {
  if (warmed[skin] === true) return null;
  if (!warmed[skin]) {
    const faces = SKIN_FONTS[skin] || [];
    warmed[skin] = Promise.allSettled(faces.map(f => document.fonts.load(f, 'Ber 123'))).then(results => {
      const failed = faces.filter((f, i) => results[i].status === 'rejected');
      if (failed.length) invoke('log', { msg: `fonts: ${skin}: ${failed.join(', ')} failed to load` });
      warmed[skin] = true;
    });
  }
  return warmed[skin];
}

function lookOf(skin) {
  for (const sheet of document.styleSheets) {
    if (!sheet.href || !new URL(sheet.href).pathname.endsWith(`/skins/${skin}.css`)) continue;
    try { return sheet.cssRules.length ? skin : 'horadric'; } catch { return skin; }
  }
  return 'horadric';
}

(async () => {
  await listen('panel', e => { render(e.payload.seq, e.payload.view); });
  await listen('repaint', () => { if (view && view.mode !== 'hidden') reportPainted(); });
  const sent = await invoke('icons');
  for (const [name, data] of Object.entries(sent)) {
    try { icons[name] = URL.createObjectURL(await (await fetch(data)).blob()); } catch { icons[name] = data; }
  }
  await warmFonts('palette');
  await invoke('ready');
})();
