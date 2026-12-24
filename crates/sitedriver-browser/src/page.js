(() => {
  const shown = (el) => {
    const r = el.getBoundingClientRect();
    const s = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && s.visibility !== 'hidden' && s.display !== 'none';
  };
  const label = (el) => (el.value && el.tagName === 'INPUT' ? el.value : el.innerText || '').trim().toLowerCase();
  const byText = (text) => {
    const want = text.trim().toLowerCase();
    const all = [...document.querySelectorAll('a, button, label, summary, option, li, [role], input[type=submit], input[type=button], span, div, p, h1, h2, h3')].filter(shown);
    return all.find((el) => label(el) === want) || all.filter((el) => label(el).includes(want)).sort((a, b) => label(a).length - label(b).length)[0];
  };
  // `a >>> b` finds b anywhere below a, also through open shadow roots.
  const deep = (root, css) => [...root.querySelectorAll(css), ...[root, ...root.querySelectorAll('*')].flatMap((el) => (el.shadowRoot ? deep(el.shadowRoot, css) : []))];
  const all = (css) => css.split('>>>').reduce((roots, part, i) => roots.flatMap((root) => (i ? deep(root, part) : [...root.querySelectorAll(part)])), [document]);
  const locate = (target, select) => {
    for (const t of [].concat(target)) {
      const el = typeof t !== 'string' ? null : t.startsWith('text=') ? byText(t.slice(5)) : all(t).find(shown);
      if (!el) continue;
      el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      if (select) { el.focus(); if (el.select) el.select(); else if (el.isContentEditable) getSelection().selectAllChildren(el); }
      return el;
    }
    return null;
  };
  return {
    first: (css) => all(css)[0],
    read: () => ({ url: location.href, title: document.title, html: document.documentElement ? document.documentElement.outerHTML : '' }),
    center: (target, select) => {
      const el = locate(target, select);
      if (!el) return null;
      const r = el.getBoundingClientRect();
      return [r.left + r.width / 2, r.top + r.height / 2];
    },
    // Fields with a picker take a value only as a whole. The others are typed, `lines` marks those with line breaks.
    place: (target, value) => {
      const el = locate(target);
      if (!el) return 'none';
      if (el.tagName !== 'INPUT' || !['date', 'month', 'week', 'time', 'datetime-local', 'range', 'color'].includes(el.type)) return el.tagName === 'TEXTAREA' || el.isContentEditable ? 'lines' : 'line';
      el.value = value;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return el.value === value ? 'set' : 'the ' + el.type + ' field does not take the value';
    },
    choose: (target, want) => {
      const el = locate(target);
      if (!el) return 'no element';
      if (el.tagName !== 'SELECT') return 'not a select';
      const o = [...el.options].find((o) => o.value === want) || [...el.options].find((o) => o.textContent.trim() === want);
      if (!o) return 'no option with this text or value';
      el.value = o.value;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return { chosen: o.textContent.trim() };
    },
    reached: (w) =>
      (!w.css || !!locate(w.css)) &&
      (!w.text || [].concat(w.text).some((t) => document.body.innerText.includes(t))) &&
      (!w.url || [].concat(w.url).some((u) => location.href.includes(u))) &&
      (!w.gone || !locate(w.gone)),
    fetch: async (url, init) => {
      const r = await fetch(url, init);
      return { status: r.status, headers: Object.fromEntries(r.headers.entries()), text: await r.text() };
    },
  };
})()
