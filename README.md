# sitedriver

Turn a website into a reliable, testable API. A site is a small manifest (`site.yml`) plus TypeScript flows written against a host SDK. Flows run in a QuickJS sandbox hardened with SES, where every effect goes through `ctx`: HTTP, a real browser that gets past Cloudflare interstitials, requests from inside a page, records. Because the engine owns every effect, it records each run as a journal, replays it offline as a test, paces requests and skips work for items you already have.

sitedriver ships no site knowledge. You bring the sites.

```ts
export async function collect(ctx: Ctx, tenant: Tenant) {
  const res = await ctx.http({ url: `/v1/boards/${tenant.slug}/jobs?content=true` }, { gone: [404, 410] });
  for (const j of res.json.jobs) {
    ctx.emit("job", { external_id: String(j.id), url: j.absolute_url, title: j.title, description: ctx.html(j.content) });
  }
}
```

## Use

```sh
cargo install sitedriver

sitedriver check sites/*/site.yml                          # validate manifests and their flow files
sitedriver schema > manifest.json                          # JSON Schema of the manifest for editors and CI
sitedriver run examples/greenhouse/site.yml --out jobs.ndjson --journal journals/
sitedriver run examples/greenhouse/site.yml --replay journals/gitlab.journal.json   # offline, must match
sitedriver run sites/x/site.yml --known jobs.ndjson        # repeat run, ctx.known skips stored items
```

Flows are TypeScript, sitedriver strips the types itself (oxc), no JS toolchain needed. `sitedriver js <file>` prints what the sandbox runs.

## What works

- The manifest format, its JSON Schema and checks.
- The sandbox: SES lockdown, `ctx` the only global, time and memory limits per run.
- `ctx.http` with status rules, retries, 429 backoff, charset decoding, JSON and XML decoding, and auth blocks (basic, bearer, API key) whose secrets come from `SITEDRIVER_SECRET_<NAME>`.
- `ctx.goto` and `ctx.page_fetch` in a real Chrome (feature `chrome`, on by default).
- Records with app defined rules, `ctx.known` and `ctx.keep`, snapshot and delta sources.
- Page input with real mouse and key events (`click`, `fill`, `choose`, `upload`, `wait`), handoff to a person, approval tokens and `final` for irreversible steps, `--dry-run`.
- Helpers for HTML text and Markdown, CSS selection, dates, countries, currencies and pay.
- Journals and strict offline replay, including emitted records.

Planned: health checks, OAuth client credentials and login flows as auth, `cookies()` and `storage()`, `jq` and `xpath`. The full format is in [docs/spec.md](docs/spec.md).

## Browser

`ctx.goto` and `ctx.page_fetch` run in a real Chrome (crate `sitedriver-browser`), started on the first browser call of a run. It needs an X display (Xvfb works, headless runs fail Cloudflare) and reads pages only through isolated worlds. Configuration comes from the environment:

| Variable | Default |
|---|---|
| `SITEDRIVER_CHROME` | first of google-chrome-stable, google-chrome, chromium, chromium-browser, brave on PATH |
| `SITEDRIVER_PROFILE` | `~/.cache/sitedriver/browser-profile`, or `browser-profile-<proxy>` per proxy |
| `SITEDRIVER_PROXY` | none |
| `SITEDRIVER_DISPLAY` | `:99` |
| `SITEDRIVER_LANG` | `de-DE` |
| `SITEDRIVER_CHROME_ARGS` | none, extra flags separated by spaces (`--no-sandbox` inside a container) |
| `SITEDRIVER_DEBUG_PORT` | none, opens DevTools on that port so a person can sign in once. Without it Chrome is driven over a pipe and no port is open |
| `SITEDRIVER_CDP_URL` | none, connect to a running browser instead of launching one |

For servers there is a browser image, `ghcr.io/werkright/sitedriver-chrome` (`docker/chrome`): headed Chrome on Xvfb, the profile on the `/profile` volume, DevTools on port 9223 of the container network. Point `SITEDRIVER_CDP_URL=http://<container>:9223` at it and the app container needs no browser.

## Embedding

```rust
let summary = sitedriver::runner::run(&opts, Rc::new(MyRecords), Some(Rc::new(sitedriver::chrome::Chrome::default()))).await?;
```

Your `Records` implementation shapes each emitted record kind, your `Browser` implementation can replace the launched Chrome (for example a bridge into a user's own browser).

## License

MIT. Bundles [SES](https://github.com/endojs/endo/tree/master/packages/ses) 2.4.1 under Apache-2.0 (`crates/sitedriver/vendor/ses-LICENSE`).
