/** What a flow gets from sitedriver, for the editor and `tsc`. The sandbox has standard JavaScript, `btoa`, `atob` and
 * this, no fetch, no timers, no `Math.random` and no clock besides `ctx.now()`. Every call is described in docs/spec.md. */

declare function btoa(text: string): string;
declare function atob(base64: string): string;

/** One selector, `text=` plus visible text, or several of both, the first visible match wins. */
type Target = string | string[];
/** Seconds, or a text like `"30s"` and `"10m"`. */
type Timeout = number | string;

type Until = { css?: Target; text?: string; url?: Target; gone?: Target; ms?: number; timeout?: Timeout };

type HttpRequest = {
  method?: string;
  /** Absolute, or relative to `urls.home`. */
  url: string;
  headers?: Record<string, string>;
  query?: Record<string, string>;
  json?: unknown;
  form?: Record<string, string>;
  body?: string;
  /** The name of an auth block of the manifest. */
  auth?: string;
  /** What the answer is read as, `json` when missing. */
  decode?: "json" | "xml" | "rss" | "html" | "text";
};

/** What the engine does with a status. Any other status from 400 fails the run. */
type HttpRules = { gone?: number[]; retry?: number[]; rate_limited?: number[]; ignore?: number[] };

/** `json` and `xml` are whatever the site sent. */
type HttpResponse = { status: number; headers: Record<string, string>; text: string; json?: any; xml?: any };

type Page = { url: string; title: string; html: string };
type Selected = { text: string; raw: string; html: string; attrs: Record<string, string> };
type Pay = { min?: number; max?: number; currency?: string; period?: string };

/** One entry of `tenants.json`. */
type Tenant = { slug: string; name: string; [field: string]: any };

interface Ctx {
  http(request: string | HttpRequest, rules?: HttpRules): Promise<HttpResponse>;
  /** The same from inside the page the browser shows, with its cookies. */
  page_fetch(request: string | HttpRequest, rules?: HttpRules): Promise<HttpResponse>;

  goto(url: string, options?: { timeout?: Timeout }): Promise<Page & { gate: { kind: string }; secs: number }>;
  page(): Promise<Page>;
  click(target: Target): Promise<null>;
  fill(target: Target, value: string | number): Promise<null>;
  /** Picks an option of a `<select>` by its value or text and returns the value. */
  choose(target: Target, value: string | number): Promise<string>;
  upload(css: string, files: string | string[]): Promise<null>;
  wait(until: Until): Promise<null>;
  visible(target: Target): Promise<boolean>;
  /** The value of an expression in the page, null when it throws. */
  eval(code: string, options?: { world?: "isolated" | "main" }): Promise<any>;
  /** A PNG as base64. */
  screenshot(): Promise<string>;
  assert(until: Until): Promise<void>;

  handoff(options: { kind: "sign_in" | "password" | "otp" | "captcha" | "consent"; message: string; timeout?: Timeout }): Promise<null>;
  /** Shows the exact values to the person and returns the token `final` takes. */
  approve(fields: Record<string, unknown>, options?: { screenshot?: boolean | string }): Promise<string>;
  final<T>(token: string, action: () => T): Promise<Awaited<T>>;

  emit(type: string, record: Record<string, unknown>): void;
  /** True for an item this run has not seen and the app does not store. A stored one is kept open. */
  fresh(id: string | number): boolean;
  known(id: string | number): boolean;
  keep(id: string | number): void;
  /** Ends the run as gone, which closes everything the source has open. */
  gone(message?: string): never;
  log(...parts: unknown[]): void;

  now(): Promise<number>;
  random(): Promise<number>;
  sleep(ms: number): Promise<null>;

  html(html: string | null | undefined): string;
  markdown(html: string | null | undefined): string;
  select(html: string | null | undefined, css: string): Selected[];
  jsonld(html: string | null | undefined, type?: string): any;
  script_json(html: string | null | undefined, marker: string): any;
  date(value: unknown): string | null;
  month(value: unknown): string | null;
  iso(country: string | null | undefined): string | null;
  pay(min: unknown, max: unknown, currency: unknown, period: unknown): Pay | null;
  pay_text(text: string | null | undefined, period?: string): Pay | null;
  workplace(text: string): string | null;
  workplace(remote?: boolean | null, hybrid?: boolean | null, onsite?: boolean | null): string | null;
  list<T>(value: T | T[] | null | undefined): T[];
}
