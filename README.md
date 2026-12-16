# sitedriver

Site flows defined as data. A spec is YAML: HTTP requests with any auth, requests sent from inside a signed in page, browser steps with real input events, JS evaluated in the page, captures, asserts, paging, records, human handoffs and approval gates. The same spec runs headless on a server or in a user's own browser, and every flow is end to end testable through fixtures, dry runs that stop before the final submit, and scheduled health checks.

sitedriver ships no site knowledge. You bring the specs.

```sh
sitedriver check site/collect.yml     # validate specs
sitedriver schema > sitedriver.json   # JSON Schema for editors and CI
```

Status: the spec format and its checks. The runtime (HTTP, browser through Chromium over CDP, fixtures) comes next. See `examples/`.

MIT licensed.
