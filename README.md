# sitedriver

Turn any website into a reliable, testable API. A site is a small manifest (`site.yml`) plus TypeScript flows written against a host SDK. Every effect goes through `ctx`: HTTP with any auth, requests from inside a signed in page, real browser input, JS evaluated in the page, human handoffs, approval before an irreversible submit, records. Because the engine owns every effect, it records each run as a journal, replays it offline as a test, stops dry runs before the submit, and enforces approval and rate limits whatever the flow code does.

sitedriver ships no site knowledge. You bring the sites.

```sh
sitedriver check sites/*/site.yml     # validate manifests and their flow files
sitedriver schema > manifest.json     # JSON Schema of the manifest for editors and CI
```

Status: manifest format, SDK argument types and checks. Next is the runtime (QuickJS sandbox, HTTP, journal, replay), then the browser host calls over CDP. See `examples/`.

MIT licensed.
