# sitedriver/v1

A site is a declarative manifest (`site.yml`) plus TypeScript flows. sitedriver runs the flows in a QuickJS sandbox hardened with SES, where the only way to reach anything is the `ctx` object. Because every effect is a host call, the engine records each run as a journal, replays it offline, paces requests and enforces approval before irreversible steps, whatever the flow code does.

Status markers: **done** works today, **planned** is part of the format but not implemented yet.

## Files per site

```
sites/<id>/
  site.yml      the manifest, schema checked
  collect.ts    flows that emit records
  flows.ts      interactive flows (sign in checks, form submits)
  tenants.json  optional, one entry per tenant for platform sites
  notes.md      free text, never read by the engine
```

## The manifest

`sitedriver schema` prints the JSON Schema, generated from the Rust types. `sitedriver check` validates manifests and that every declared flow is exported by its file.

```yaml
spec: sitedriver/v1
version: 3                    # bump on every change
sdk: 2026-12                  # the dated ctx API the flows are written against

site:                         # free form identity
  name: Example Jobs
  kind: job-board
urls:
  home: https://jobs.example.com     # relative request urls resolve against it

auth:                         # ctx.http({ auth: "api" }) adds it, secrets come from SITEDRIVER_SECRET_<NAME>
  api: { type: bearer, token: "{{ secrets.api_token }}" }   # done: basic, bearer, api_key (header or query). planned: oauth2_client_credentials, login_flow

network:                      # optional
  exit: uk                    # every request through the proxy in SITEDRIVER_EXIT_UK, for sites that answer only from some countries; the run fails when it is missing

source:                       # for collection flows
  legal: low                  # low, medium, high, your own classification
  interval_minutes: 360
  max_drop: 0.5               # an app can quarantine instead of closing records when a run loses more than this share
  mode: snapshot              # snapshot: a run lists everything open. delta: runs list what is new since input.since
  expire_days: 30             # delta only, required: records close this many days after they were last seen
tenants:                      # run the flow once per tenant
  file: tenants.json          # { "companies": [ { "slug": ..., "name": ... } ] } or a bare array
  filter: { ats: example }

limits:
  requests_per_minute: 40     # done: every live request and page load of all runs waits its turn
  run_seconds: 600            # done: wall clock budget of one run, 120 when missing, stands still while a person is asked
  memory_mb: 256              # done: sandbox memory of one run, 256 when missing

flows:
  collect:
    file: collect.ts
    emits: job                # the record kind, shaped by the app's Records rules
    inputs:
      max_pages: { type: number, optional: true }
      since: { type: string, optional: true }
  apply:                      # a user flow
    file: flows.ts
    inputs: { job_url: { type: string }, cover_text: { type: string } }
    approve: [cover_text]     # what a person sees before the submit
    final: true               # one irreversible step, dry runs stop there
    main_world: false

tests:
  replay:
    - { flow: collect, journal: fixtures/collect.journal, expect: { records_min: 5 } }
health:
  schedule: daily
```

A manifest without flows is allowed (a site you only keep notes on), `check` warns.

## Flows

A flow is an exported async function. The engine calls it with `ctx` and the tenant or the inputs. The sandbox is standard JavaScript minus what would make a replay differ: no `fetch`, no timers, no `Math.random`, and `Date.now()` and `new Date()` without arguments throw. `Date.parse`, `new Date(value)`, `Date.UTC` and `toISOString` work, the current time is `await ctx.now()` (epoch ms, journaled). `Intl` is not available. `btoa` and `atob` are there. sitedriver strips the types with oxc and turns top level `export`s into CommonJS. A flow may import functions and constants by name from other TypeScript files through a relative path (`import { tidy } from "../../lib/text"`), `sitedriver js` bundles them into one file that runs alone. `types/ctx.d.ts` declares `ctx` for the editor and `tsc`.

```ts
export async function collect(ctx: Ctx, tenant: Tenant) {
  const res = await ctx.http({ url: `https://boards-api.greenhouse.io/v1/boards/${tenant.slug}/jobs?content=true` }, { gone: [404, 410] });
  if (!Array.isArray(res.json?.jobs)) ctx.gone(`${tenant.slug} has no board`);
  for (const j of res.json.jobs) {
    ctx.emit("job", {
      external_id: String(j.id),
      url: j.absolute_url,
      title: j.title,
      posted_at: ctx.date(j.first_published ?? j.updated_at),
      description: ctx.markdown(j.content),
    });
  }
}
```

## ctx, the host SDK (`sdk: 2026-12`)

Requests (done)

- `http(request, rules?)`. Request fields: `method`, `url` (relative to `urls.home`), `headers`, `query`, `json`, `form`, `body`, `auth` (a manifest auth block, its secrets never reach the journal), `decode` (`json`, `xml`, `rss`, `html`, `text`). Returns `{ status, headers, text, json?, xml? }`, XML as a JSON tree (attributes as `@name`, text next to children as `#text`, repeated children as arrays). Rules: `gone: [404, 410]` ends the run as gone, `ignore: [...]` returns those statuses, `retry` and `rate_limited` retry with backoff, 429 is always treated as rate limited (honouring `retry-after`). Any other status of 400 or more fails the run. Network errors are retried. Responses are decoded by their declared charset.
- `page_fetch(request, rules?)`. The same request and rules, sent with `fetch` from inside the browser tab's current origin (isolated world), so the page's cookies, clearance and CSRF apply. Needs a `goto` on that site first.

Browser (done)

- `goto(url, { timeout })` opens the page in the app's browser and returns `{ url, title, html, gate }`. With the `chrome` feature that is a real Chrome on an X display, one tab shared by all runs of a manifest, which waits out Cloudflare and Akamai interstitials and clicks the Turnstile checkbox like a person. It reads pages only through an isolated world, so page scripts cannot observe the reads. A challenge it cannot pass fails the run as `Blocked`.
- `click(target)`, `fill(target, value)`, `choose(target, value)` (a `<select>` by option value or text), `upload(target, files)`, `wait({ css, text, url, gone, ms, timeout })`, `visible(target)`, `page()` (the current `{ url, title, html }`) and `screenshot()` (base64 PNG). `fill` types line breaks only into fields with several lines, any other control character as a space, and sets date and time fields as a whole (`2027-02-01`). Clicks and typing are real mouse and key events, reads go through an isolated world. A target is one selector, `text=` plus visible text, or a ranked list of both, the first visible match wins. `a >>> b` finds `b` anywhere below `a`, also inside open shadow roots. A `fill` value written as `{{ secrets.name }}` comes from `SITEDRIVER_SECRET_NAME` and the journal keeps the template.
- `eval(code, { world: "isolated" | "main" })`. The main world needs `main_world: true` in the flow's declaration and is refused while a bot challenge is on the page. Planned: `cookies()`, `storage(kind, key)`.

Human and safety (done)

- Every `timeout` is a number of seconds or a text like `"30s"` and `"10m"`.
- `handoff({ kind: "sign_in" | "password" | "otp" | "captcha" | "consent", message, timeout })` pauses for a person (the app's `Human`, the CLI asks on the terminal).
- `approve(fields, { screenshot: true })` shows the exact values with a screenshot and returns a token. Before it asks, every file of the input's `files` (one path per line) has to be there and hold something. `final(token, action)` runs the irreversible step only with an unused token from `approve`, once. `--dry-run` stops there, the approved values are in the journal. The flow author puts the irreversible click inside `final`.
- `assert({ css, text, url, gone, timeout })` fails the run as `AssertFailed` when the page does not get there in time.

Records (done)

- `emit(kind, record)` outputs a record. The embedding app's `Records` rules shape it per kind (the CLI's default trims strings and drops empty values), a rejected record is dropped with its reason in the log.
- `fresh(id)` is the usual way: false when this run already saw the id, or when the app already stores it (then it is kept open without fetching anything), true for a new item. `if (!ctx.fresh(id)) continue;` before a detail request means repeat runs only pay for new items and a listing that shows an item twice yields it once. `known(id)` and `keep(id)` are the two halves for flows that need them apart. The answers are journaled.
- `gone(message)` ends the run as gone, like a `gone` status rule.

Clock and randomness (done)

- `now()`, `random()`, `sleep(ms)`, recorded in the journal.

Pure helpers (done)

- `html(s)` parsed with an html5 parser: block elements to line breaks, list items to bullets, entities decoded (also markup sent entity encoded), whitespace tidied, line breaks of plain text mixed into markup kept.
- `markdown(s)` html to CommonMark (htmd): `## ` headings, `- ` and `1. ` lists, `**bold**`, paragraphs, links as their text, scripts, styles and images dropped. Entity encoded markup is decoded first. For descriptions, `html` stays the plain text for titles and fields.
- `select(html, css)` every match of a CSS selector as `{ text, raw, html, attrs }` (`text` whitespace collapsed, `raw` as is).
- `date(v)` rfc3339, rfc2822, epoch seconds or milliseconds, a leading `yyyy-mm-dd` or a German `dd.mm.yyyy` (or `dd-mm-yyyy`), to rfc3339 UTC.
- `month(v)` a start like `01.03.2027`, `03/2027`, `01/27`, `März 2027`, `Februar/März 2027` (the first) or `Mar 2027` to `yyyy-mm`.
- `jsonld(html, type = "JobPosting")` the first JSON-LD object of that type, `@graph` and arrays searched, raw line breaks in strings tolerated, broken blocks skipped.
- `script_json(html, marker)` the JSON value a page script assigns after `marker` (for example `window.__STATE__=`), cut by matching brackets.
- `iso(country)` ISO 3166 alpha 2 from a code (dotted forms like `U.S.` too), the ISO and unofficial names and the names in English, German, Dutch, French, Italian, Spanish and Polish (country data from keshvar). For a place like `Munich, Bavaria, Germany` it reads the last part.
- `pay(min, max, currency, period)` to `{ min, max, currency, period }`, currency from ISO codes, symbols or names, period from words in English, German, Dutch and French.
- `pay_text(text, period?)` the same from what a source writes: `65,00 EUR/h`, `80 - 95 €/Stunde`, `bis 4.500 EUR brutto monatlich`, `$120k – $150k`, `EUR 60.000 - EUR 70.000 per annum`, `ab 600 € pro Tag`. `period` is used when the text names none, a text without a currency is not pay.
- `workplace(remote, hybrid, onsite)` from flags, or `workplace(text)` from what a source writes (`60 % remote`, `Remote (30 %)`, `50% vor Ort`, `Hybrid`, `Fully remote`, `München/Remote` is hybrid; in a text over 120 characters only a stated share counts), and `list(x)` (always an array).
- Planned: `jq(value, expr)`, `xpath(xml, expr)`.

## Journal and testing

Every `ctx` call with an effect appends an entry `{ seq, call, args, result, ms }`. A journal file is `{ flow, arg, entries }`, so it replays alone.

- **Test server** (done). `sitedriver run --server 127.0.0.1:8443` sends every `ctx.http` request to that address whatever its host, takes any certificate and does not pace. With a Chrome started with `--host-resolver-rules="MAP * 127.0.0.1:8443" --ignore-certificate-errors` and named in `SITEDRIVER_CDP_URL`, a whole flow runs against a local copy of the site, without the internet and without a change to the flow.
- **Replay** (done) runs the flow against a journal without network or browser. Each call must match the next entry including its arguments, a call with no entry is refused. Emitted records are compared too, as stored after the app's `Records` rules, so a parser change that alters output fails the replay while a cleanup that only drops coercions the rules already do passes.
- **Dry run** (`--dry-run`) runs live and stops at `final`.
- **Health checks** (planned) run the manifest's `health` flows on a schedule, retry only network errors, and tell flaky from broken.

## Embedding

`sitedriver::runner::run(&RunOptions, records, browser)` runs a manifest from files. `records` is the app's `Records` implementation (`Tidy` for none), `browser` an optional `Browser` implementation: `sitedriver::chrome::Chrome` launches Chrome (feature `chrome`, on by default), an app without a browser passes `None` and `goto` fails with a clear error. `sitedriver::runtime::run` runs one flow with a prepared `Host` for apps that load specs from elsewhere.
