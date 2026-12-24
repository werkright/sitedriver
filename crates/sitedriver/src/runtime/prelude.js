lockdown({ errorTaming: 'unsafe', consoleTaming: 'unsafe', overrideTaming: 'severe', stackFiltering: 'verbose' });
const host = globalThis.__host;
delete globalThis.__host;
const unwrap = (raw) => {
  const r = JSON.parse(raw);
  if (r.error !== undefined) { const e = new Error(r.error); e.name = r.kind || 'HostError'; throw e; }
  return r.ok;
};
const json = (args) => JSON.stringify(args === undefined ? null : args);
const str = (s) => (s == null ? '' : String(s));
const call = async (name, args) => unwrap(await host.call(name, json(args)));
const callSync = (name, args) => unwrap(host.callSync(name, json(args)));
// `30`, `"30s"` or `"10m"`.
const seconds = (t) => (typeof t === 'string' ? parseInt(t, 10) * (t.endsWith('m') ? 60 : 1) : t);
const timed = (opts) => (opts && opts.timeout !== undefined ? Object.assign({}, opts, { timeout: seconds(opts.timeout) }) : opts || {});
const request = (name) => (req, rules) => call(name, { req: typeof req === 'string' ? { url: req } : req, rules: rules || {} });
const keep = (id) => { callSync('emit', { type: 'keep', record: { external_id: String(id) } }); };
// Ids this run already emitted, kept or skipped, so a listing that shows a job twice yields it once.
const seen = new Set();
const ctx = harden({
  http: request('http'),
  goto: (url, opts) => call('goto', { url, timeout: timed(opts).timeout }),
  page_fetch: request('page_fetch'),
  emit: (type, record) => { callSync('emit', { type, record }); },
  log: (...parts) => { callSync('log', parts.map(String).join(' ')); },
  now: () => call('now'),
  random: () => call('random'),
  sleep: (ms) => call('sleep', ms),
  html: (s) => callSync('html', str(s)),
  markdown: (s) => callSync('markdown', str(s)),
  iso: (s) => callSync('iso', str(s)),
  date: (v) => callSync('date', v),
  pay: (min, max, currency, period) => callSync('pay', { min, max, currency, period }),
  pay_text: (text, period) => callSync('pay_text', { text: str(text), period }),
  workplace: (remote, hybrid, onsite) => (typeof remote === 'string' ? callSync('workplace_text', remote) : callSync('workplace', { remote, hybrid, onsite })),
  month: (v) => callSync('month', v),
  known: (id) => callSync('known', String(id)),
  fresh: (id) => {
    id = String(id);
    if (seen.has(id)) return false;
    seen.add(id);
    if (callSync('known', id)) { keep(id); return false; }
    return true;
  },
  jsonld: (html, type) => {
    const want = type || 'JobPosting';
    const found = [];
    const walk = (v) => { if (Array.isArray(v)) v.forEach(walk); else if (v && typeof v === 'object') { const t = v['@type']; if (t === want || (Array.isArray(t) && t.includes(want))) found.push(v); if (v['@graph']) walk(v['@graph']); } };
    for (const s of callSync('select', { html: str(html), css: 'script[type="application/ld+json"]' })) {
      // Hand written JSON-LD often has raw line breaks inside strings, as whitespace they are harmless.
      for (const text of [s.raw, s.raw.replace(/[\n\r\t]+/g, ' ')]) { try { walk(JSON.parse(text)); break; } catch (e) {} }
    }
    return found[0];
  },
  script_json: (html, marker) => callSync('script_json', { html: str(html), marker }) ?? undefined,
  keep,
  select: (html, css) => callSync('select', { html: str(html), css }),
  list: (x) => (x == null ? [] : Array.isArray(x) ? x : [x]),
  gone: (message) => { const e = new Error(message || 'gone'); e.name = 'Gone'; throw e; },
  click: (target) => call('act', { do: 'click', target }),
  fill: (target, value) => call('act', { do: 'fill', target, value: String(value) }),
  choose: (target, value) => call('act', { do: 'choose', target, value: String(value) }),
  upload: (target, files) => call('act', { do: 'upload', target, files: [].concat(files) }),
  wait: (until) => call('act', Object.assign({}, timed(until), { do: 'wait' })),
  visible: (target) => call('act', { do: 'visible', target }),
  page: () => call('act', { do: 'read' }),
  eval: (code, opts) => call('act', { do: 'eval', code: String(code), world: (opts && opts.world) || 'isolated' }),
  screenshot: () => call('act', { do: 'screenshot' }),
  assert: async (cond) => {
    try { await call('act', Object.assign({ timeout: 10 }, timed(cond), { do: 'wait' })); }
    catch (e) { const err = new Error('assertion failed: ' + JSON.stringify(cond) + (/, the page said: .*$/s.exec(e.message) || [''])[0]); err.name = 'AssertFailed'; throw err; }
  },
  handoff: (opts) => call('handoff', timed(opts)),
  approve: (fields, opts) => call('approve', { fields, screenshot: opts && opts.screenshot }),
  final: async (token, action) => { await call('final', { token }); return action(); },
});
globalThis.__run = async (code, flow, arg) => {
  try {
    const compartment = new Compartment({ __options__: true, globals: { btoa: harden((s) => callSync('btoa', String(s))), atob: harden((s) => callSync('atob', String(s))) } });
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
