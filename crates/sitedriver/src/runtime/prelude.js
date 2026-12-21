lockdown({ errorTaming: 'unsafe', consoleTaming: 'unsafe', overrideTaming: 'severe', stackFiltering: 'verbose' });
const host = globalThis.__host;
delete globalThis.__host;
const unwrap = (raw) => {
  const r = JSON.parse(raw);
  if (r.error !== undefined) { const e = new Error(r.error); e.name = r.kind || 'HostError'; throw e; }
  return r.ok;
};
const call = async (name, args) => unwrap(await host[name](JSON.stringify(args === undefined ? null : args)));
const callSync = (name, args) => unwrap(host[name](JSON.stringify(args === undefined ? null : args)));
// Ids this run already emitted, kept or skipped, so a listing that shows a job twice yields it once.
const seen = new Set();
const ctx = harden({
  http: (req, rules) => call('http', { req: typeof req === 'string' ? { url: req } : req, rules: rules || {} }),
  goto: (url, opts) => call('goto', { url, timeout: opts && opts.timeout }),
  page_fetch: (req, rules) => call('page_fetch', { req: typeof req === 'string' ? { url: req } : req, rules: rules || {} }),
  emit: (type, record) => { callSync('emit', { type, record }); },
  log: (...parts) => { callSync('log', parts.map(String).join(' ')); },
  now: () => call('now'),
  random: () => call('random'),
  sleep: (ms) => call('sleep', ms),
  html: (s) => callSync('html', s == null ? '' : String(s)),
  markdown: (s) => callSync('markdown', s == null ? '' : String(s)),
  iso: (s) => callSync('iso', s == null ? '' : String(s)),
  date: (v) => callSync('date', v === undefined ? null : v),
  pay: (min, max, currency, period) => callSync('pay', { min, max, currency, period }),
  pay_text: (text, period) => callSync('pay_text', { text: text == null ? '' : String(text), period }),
  workplace: (remote, hybrid, onsite) => (typeof remote === 'string' ? callSync('workplace_text', remote) : callSync('workplace', { remote, hybrid, onsite })),
  month: (v) => callSync('month', v === undefined ? null : v),
  known: (id) => callSync('known', String(id)),
  fresh: (id) => {
    id = String(id);
    if (seen.has(id)) return false;
    seen.add(id);
    if (callSync('known', id)) { callSync('emit', { type: 'keep', record: { external_id: id } }); return false; }
    return true;
  },
  jsonld: (html, type) => {
    const want = type || 'JobPosting';
    const found = [];
    const walk = (v) => { if (Array.isArray(v)) v.forEach(walk); else if (v && typeof v === 'object') { const t = v['@type']; if (t === want || (Array.isArray(t) && t.includes(want))) found.push(v); if (v['@graph']) walk(v['@graph']); } };
    for (const s of callSync('select', { html: html == null ? '' : String(html), css: 'script[type="application/ld+json"]' })) {
      // Hand written JSON-LD often has raw line breaks inside strings, as whitespace they are harmless.
      for (const text of [s.raw, s.raw.replace(/[\n\r\t]+/g, ' ')]) { try { walk(JSON.parse(text)); break; } catch (e) {} }
    }
    return found[0];
  },
  script_json: (html, marker) => callSync('script_json', { html: html == null ? '' : String(html), marker }) ?? undefined,
  keep: (id) => { callSync('emit', { type: 'keep', record: { external_id: String(id) } }); },
  select: (html, css) => { const r = callSync('select', { html: html == null ? '' : String(html), css }); if (!Array.isArray(r)) throw new TypeError(r.error); return r; },
  list: (x) => (x == null ? [] : Array.isArray(x) ? x : [x]),
  gone: (message) => { const e = new Error(message || 'gone'); e.name = 'Gone'; throw e; },
  click: (target) => call('act', { do: 'click', target }),
  fill: (target, value) => call('act', { do: 'fill', target, value: String(value) }),
  choose: (target, value) => call('act', { do: 'choose', target, value: String(value) }),
  upload: (target, files) => call('act', { do: 'upload', target, files: [].concat(files) }),
  wait: (until) => call('act', Object.assign({}, until, { do: 'wait' })),
  visible: (target) => call('act', { do: 'visible', target }),
  page: () => call('act', { do: 'read' }),
  eval: (code, opts) => call('act', { do: 'eval', code: String(code), world: (opts && opts.world) || 'isolated' }),
  screenshot: () => call('act', { do: 'screenshot' }),
  assert: async (cond) => {
    const t = cond && cond.timeout;
    const secs = typeof t === 'string' ? parseInt(t, 10) * (t.endsWith('m') ? 60 : 1) : t;
    try { await call('act', Object.assign({}, cond, { do: 'wait', timeout: secs || 10 })); }
    catch (e) { const err = new Error('assertion failed: ' + JSON.stringify(cond)); err.name = 'AssertFailed'; throw err; }
  },
  handoff: (opts) => call('handoff', opts || {}),
  approve: (fields, opts) => call('approve', { fields, screenshot: opts && opts.screenshot }),
  final: async (token, action) => { await call('final', { token }); return action(); },
});
globalThis.__run = async (code, flow, arg) => {
  try {
    const compartment = new Compartment({ __options__: true, globals: {} });
    const factory = compartment.evaluate('(function (module, exports) {\n' + code + '\n})');
    const module = { exports: {} };
    factory(module, module.exports);
    const fn = module.exports[flow];
    if (typeof fn !== 'function') throw new Error('the flow file exports no function named ' + flow);
    const out = await fn(ctx, JSON.parse(arg));
    return JSON.stringify({ ok: out === undefined ? null : out });
  } catch (e) {
    return JSON.stringify({ error: String((e && e.message) || e), kind: (e && e.name) || 'Error', stack: (e && e.stack) || '' });
  }
};
