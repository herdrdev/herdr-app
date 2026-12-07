import { describe, expect, setDefaultTimeout, test } from "bun:test";

// Full-bundle TypeScript compatibility checks can take >5 s on busy CI runners
// when a test runs two checks; give every test generous headroom.
setDefaultTimeout(60_000);
import { readFileSync } from "node:fs";
import {
  checkApiCompatibility,
  checkKitchenSinkCoverage,
  checkKitchenSinkCoverageSource,
  loadRepoApi,
} from "./api-lock";

const { releasedKit, releasedHerdr, currentKit, currentHerdr } = loadRepoApi();

/**
 * Explicit allowlist for symbols intentionally not exercised in the headless
 * kitchen-sink fixture (`tests/fixtures/kitchen-sink/main.js`). Every entry
 * must exist in the API baseline (stale entries fail CI).
 */
const KITCHEN_SINK_ALLOWLIST = new Map<string, string>([
  // GPUI's headless TestWindow leaves these two OS window manager actions unimplemented!().
  ["gpui-kit::Window.minimize_window", "unimplemented in GPUI TestWindow; needs a real OS window"],
  ["gpui-kit::Window.zoom_window", "unimplemented in GPUI TestWindow; needs a real OS window"],
  // Named slot for custom host-registered components; no built-in component declares a footer slot.
  ["gpui-kit::NativeElement.footer", "slot for custom registered components; no built-in component accepts footer"],
  // Process spawning/termination and external I/O covered by dedicated herdr-shell test suites.
  ["process::run", "spawns a real child process; covered by herdr-shell process tests"],
  ["process::exit", "requests host process termination"],
  ["net::connect", "opens a real TCP socket; covered by herdr-shell network tests"],
  ["net::default", "default export wrapping net.connect; covered by herdr-shell network tests"],
  ["net::Socket.read", "TCP socket instance method; covered by herdr-shell network tests"],
  ["net::Socket.write", "TCP socket instance method; covered by herdr-shell network tests"],
  ["net::Socket.close", "TCP socket instance method; covered by herdr-shell network tests"],
  ["http::listen", "opens a local HTTP listener; covered by herdr-shell http_listener tests"],
  ["http::HttpServer.port", "actual bound port; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpServer.nextRequest", "receives real HTTP requests; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpServer.close", "releases a real listening port; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.method", "request method; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.path", "request path and query; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.remoteIp", "peer client IP; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.headers", "request headers; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.body", "request body; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.waitDisconnect", "client disconnect notification; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.respond", "writes a real HTTP response; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpRequest.stream", "opens a chunked streaming HTTP response; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpResponseStream.write", "writes a response stream chunk; covered by http_listener_round_trip_and_explicit_close"],
  ["http::HttpResponseStream.close", "closes a response stream; covered by http_listener_round_trip_and_explicit_close"],
  ["websocket::WebSocket", "opens a real WebSocket; covered by herdr-shell network tests"],
  ["websocket::WebSocket.connect", "opens a real WebSocket; covered by herdr-shell network tests"],
  ["websocket::WebSocketSocket.read", "WebSocket instance method; covered by herdr-shell network tests"],
  ["websocket::WebSocketSocket.write", "WebSocket instance method; covered by herdr-shell network tests"],
  ["websocket::WebSocketSocket.close", "WebSocket instance method; covered by herdr-shell network tests"],
  ["global::fetch", "performs a real HTTP request; covered by herdr-shell http_request tests"],
  ["global::ShellFetchResponse.status", "fetch response property; covered by herdr-shell http_request tests"],
  ["global::ShellFetchResponse.ok", "fetch response property; covered by herdr-shell http_request tests"],
  ["global::ShellFetchResponse.url", "fetch response property; covered by herdr-shell http_request tests"],
  ["global::ShellFetchResponse.text", "fetch response method; covered by herdr-shell http_request tests"],
  ["global::ShellFetchResponse.json", "fetch response method; covered by herdr-shell http_request tests"],
  ["fs/promises::readFile", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::writeFile", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::readdir", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::exists", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::unlink", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::rmdir", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::mkdir", "touches the filesystem; covered by herdr-shell fs tests"],
  ["fs/promises::Dirent.name", "readdir({ withFileTypes: true }) entry; covered by herdr-shell fs tests"],
  ["fs/promises::Dirent.isDirectory", "readdir({ withFileTypes: true }) entry; covered by herdr-shell fs tests"],
]);

describe("mod API lock (Gate 2: TypeScript compiler assignability)", () => {
  test("current api/ is backwards compatible with api/released/", () => {
    const report = checkApiCompatibility(releasedKit, releasedHerdr, currentKit, currentHerdr);
    if (!report.ok) {
      const details = report.failures
        .map((f) => `  - ${f.target}: ${f.message}`)
        .join("\n");
      throw new Error(
        `BREAKING mod API change(s) detected against api/released/:\n${details}\n\n` +
          `This breaks users' mods. Keep the old declaration/signature working for backwards\n` +
          `compatibility, or — only with Can's explicit OK — advance the floor with:\n` +
          `  just api-bless\n`,
      );
    }
    expect(report.ok).toBe(true);
  });

  // --- Breaking changes (method bivariance, narrowing, removals) ---

  test("fails on renamed method", () => {
    const mutatedKit = releasedKit.replace(
      "on_click<Self extends Element>(this: Self, handler: (event: ClickEvent, cx: Context) => void): Self;",
      "on_press<Self extends Element>(this: Self, handler: (event: ClickEvent, cx: Context) => void): Self;",
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.message.includes("on_click"))).toBe(true);
  });

  test("fails on removed member", () => {
    const mutatedKit = releasedKit.replace("    notify(target?: Entity): void;", "");
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.message.includes("notify"))).toBe(true);
  });

  for (const [label, from, to] of [
    [
      "Context.open_url narrowed",
      "    open_url(url: string): void;",
      '    open_url(url: "https://only"): void;',
    ],
    [
      "Context.notify optional->required",
      "    notify(target?: Entity): void;",
      "    notify(target: Entity): void;",
    ],
    [
      "InputState.set_value narrowed",
      "    set_value(next: string | InputContent): void;",
      "    set_value(next: InputContent): void;",
    ],
    [
      "NativeElement.gap narrowed",
      "    gap<Self extends Element>(this: Self, value: DefiniteLength): Self;",
      '    gap<Self extends Element>(this: Self, value: "1px"): Self;',
    ],
    [
      "NativeElement.id narrowed",
      "    id<Self extends Element>(this: Self, name: string): Self;",
      '    id<Self extends Element>(this: Self, name: "x"): Self;',
    ],
    [
      "NativeElement.child narrowed",
      "    child<Self extends Element>(this: Self, child: Element | Entity | string | number | boolean): Self;",
      "    child<Self extends Element>(this: Self, child: Element | Entity | string): Self;",
    ],
    [
      "DefiniteLength narrowed",
      '  export type DefiniteLength = number | import("gpui-shell").LengthString;',
      "  export type DefiniteLength = number;",
    ],
    [
      "removed overload on fs/promises.readFile",
      '  export function readFile(path: string, encoding: "utf8" | { encoding: "utf8" }): Promise<string>;',
      "",
    ],
  ] as const) {
    test(`fails on strict method check: ${label}`, () => {
      const mutatedKit = releasedKit.replace(from, to);
      expect(mutatedKit).not.toBe(releasedKit);
      const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
      expect(report.ok, `expected breaking failure for: ${label}`).toBe(false);
    });
  }

  test("fails when div() omits a NativeElement member (Omit<NativeElement, 'child'>)", () => {
    const mutatedKit = releasedKit.replace(
      "  export function div(): NativeElement;",
      '  export function div(): Omit<NativeElement, "child">;',
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
    expect(
      report.failures.some((f) => f.target.includes("div") && f.message.includes("child")),
    ).toBe(true);
  });

  test("fails on new required field in an input interface (OverlaySpec)", () => {
    const mutatedHerdr = releasedHerdr.replace(
      "export interface OverlaySpec {",
      "export interface OverlaySpec {\n  requiredTitle: string;",
    );
    const report = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, mutatedHerdr);
    expect(report.ok).toBe(false);
    expect(
      report.failures.some(
        (f) => f.target.includes("openOverlay") && f.message.includes("requiredTitle"),
      ),
    ).toBe(true);
  });

  test("fails on new required field via merged interface declaration", () => {
    const mergedHerdr = `${releasedHerdr}\nexport interface OverlaySpec {\n  mergedRequired: string;\n}\n`;
    const mergedReport = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, mergedHerdr);
    expect(mergedReport.ok).toBe(false);
    expect(
      mergedReport.failures.some(
        (f) => f.target.includes("openOverlay") && f.message.includes("mergedRequired"),
      ),
    ).toBe(true);
  });

  test("fails when an optional property is removed from an input object/interface", () => {
    // Inline options object on real `exec`
    const removedExecOpt = releasedHerdr.replace(
      "options?: { cwd?: string; on?: string | null; timeout?: number }",
      "options?: { cwd?: string; timeout?: number }",
    );
    expect(removedExecOpt).not.toBe(releasedHerdr);
    const execReport = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, removedExecOpt);
    expect(execReport.ok).toBe(false);
    expect(
      execReport.failures.some((f) => f.target.includes("exec") && f.message.includes("`on`")),
    ).toBe(true);

    // Named input interface
    const oldNamed = `export interface O { a?: string; b?: string; }\nexport function f(o: O): void;`;
    const newNamed = `export interface O { b?: string; }\nexport function f(o: O): void;`;
    const namedReport = checkApiCompatibility("", oldNamed, "", newNamed);
    expect(namedReport.ok).toBe(false);
    expect(namedReport.failures.some((f) => f.message.includes("`a`"))).toBe(true);
  });

  test("fails on string -> string | null in an output interface (PaneInfo.cwd / PaneInfo.pane)", () => {
    const oldMini = `export interface PaneInfo { pane: string; cwd: string; }\nexport function panes(): PaneInfo[];`;
    const newMini = `export interface PaneInfo { pane: string; cwd: string | null; }\nexport function panes(): PaneInfo[];`;
    const miniReport = checkApiCompatibility("", oldMini, "", newMini);
    expect(miniReport.ok).toBe(false);
    expect(
      miniReport.failures.some(
        (f) => f.target.includes("panes") && f.message.includes("string | null"),
      ),
    ).toBe(true);

    const mutatedReal = releasedHerdr.replace(
      "export interface PaneInfo {\n  pane: string;",
      "export interface PaneInfo {\n  pane: string | null;",
    );
    expect(mutatedReal).not.toBe(releasedHerdr);
    const realReport = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, mutatedReal);
    expect(realReport.ok).toBe(false);
    expect(
      realReport.failures.some(
        (f) => f.target.includes("panes") && f.message.includes("string | null"),
      ),
    ).toBe(true);
  });

  test("fails when an output union type alias widens (Status)", () => {
    const mutatedHerdr = releasedHerdr.replace(
      'export type Status = "working" | "blocked" | "done" | "idle";',
      'export type Status = "working" | "blocked" | "done" | "idle" | "paused";',
    );
    expect(mutatedHerdr).not.toBe(releasedHerdr);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, mutatedHerdr);
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.message.includes("paused"))).toBe(true);
  });

  test("fails on overload reordering (functions, class methods, and generic overloads)", () => {
    // Free function overloads
    const oldFn = `export function classify(x: string): string;\nexport function classify(x: "a" | "b"): number;`;
    const newFn = `export function classify(x: "a" | "b"): number;\nexport function classify(x: string): string;`;
    expect(checkApiCompatibility("", oldFn, "", newFn).ok).toBe(false);

    // Class instance method overloads
    const oldCls = `export class X {\n  f(x: string): string;\n  f(x: "a" | "b"): number;\n}`;
    const newCls = `export class X {\n  f(x: "a" | "b"): number;\n  f(x: string): string;\n}`;
    expect(checkApiCompatibility("", oldCls, "", newCls).ok).toBe(false);

    // Generic function overloads
    const oldGen = `export function f<T extends string>(x: T): string;\nexport function f<T extends "a" | "b">(x: T): number;`;
    const newGen = `export function f<T extends "a" | "b">(x: T): number;\nexport function f<T extends string>(x: T): string;`;
    expect(checkApiCompatibility("", oldGen, "", newGen).ok).toBe(false);
  });

  test("fails on tightened generic constraints or changed generic defaults", () => {
    const oldConstraint = `export interface Box<T> { value: T; }`;
    const tightenedConstraint = `export interface Box<T extends string> { value: T; }`;
    expect(checkApiCompatibility("", oldConstraint, "", tightenedConstraint).ok).toBe(false);

    const oldDefault = `export interface Box<T = string> { value: T; }`;
    const changedDefault = `export interface Box<T = number> { value: T; }`;
    expect(checkApiCompatibility("", oldDefault, "", changedDefault).ok).toBe(false);
  });

  test("fails when a nested namespace type export is removed", () => {
    const oldNs = `export namespace Helpers { export interface X { a: string; } }`;
    const newNs = `export namespace Helpers { export interface Y { a: string; } }`;
    const report = checkApiCompatibility("", oldNs, "", newNs);
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.target.includes("Helpers") && f.target.includes("X"))).toBe(true);
  });

  test("fails when a public member is made private, and passes for unchanged private fields", () => {
    // Public Buffer.toString made private
    const mutatedKit = releasedKit.replace(
      "    toString(encoding?: string): string;",
      "    private toString(encoding?: string): string;",
    );
    const bufReport = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(bufReport.ok).toBe(false);
    expect(bufReport.failures.some((f) => f.message.includes("private"))).toBe(true);

    // Public standalone class method made private
    const oldCls = `export class Widget { show(): void; }`;
    const newCls = `export class Widget { private show(): void; }`;
    const clsReport = checkApiCompatibility("", oldCls, "", newCls);
    expect(clsReport.ok).toBe(false);
    expect(clsReport.failures.some((f) => f.message.includes("private"))).toBe(true);

    // Unchanged class with private field MUST pass (no nominal collision)
    const privateCls = `export class Secret { private p: string; f(): void; }`;
    expect(checkApiCompatibility("", privateCls, "", privateCls).ok).toBe(true);
  });

  test("handles getters cleanly (added getter passes, removed getter fails)", () => {
    const oldApi = `export class Box { get label(): string; }`;
    const addedGetter = `export class Box { get label(): string; get extra(): number; }`;
    const removedGetter = `export class Box {}`;
    expect(checkApiCompatibility("", oldApi, "", addedGetter).ok).toBe(true);
    const removed = checkApiCompatibility("", oldApi, "", removedGetter);
    expect(removed.ok).toBe(false);
    expect(removed.failures.some((f) => f.message.includes("label"))).toBe(true);
  });

  test("fails when a required module import is deleted", () => {
    const mutatedKit = releasedKit.replace(
      '  import { Anchor, Element, NativeElement } from "gpui-kit";',
      "",
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
    expect(report.failures.some((f) => f.message.includes("Cannot find name"))).toBe(true);
  });

  // --- Pure additions (MUST PASS without api-bless) ---

  test("passes when adding a method to Context", () => {
    const addedContextMethod = releasedKit.replace(
      "    notify(target?: Entity): void;",
      "    notify(target?: Entity): void;\n    extra_helper(): boolean;",
    );
    expect(addedContextMethod).not.toBe(releasedKit);
    const ctxReport = checkApiCompatibility(releasedKit, releasedHerdr, addedContextMethod, releasedHerdr);
    expect(ctxReport.ok, JSON.stringify(ctxReport.failures)).toBe(true);
  });

  test("passes when adding a method to InputState", () => {
    const addedInputMethod = releasedKit.replace(
      "    value(): string;",
      "    value(): string;\n    clear_all(): void;",
    );
    expect(addedInputMethod).not.toBe(releasedKit);
    const inputReport = checkApiCompatibility(releasedKit, releasedHerdr, addedInputMethod, releasedHerdr);
    expect(inputReport.ok, JSON.stringify(inputReport.failures)).toBe(true);
  });

  test("passes when widening true input-only unions (Role, Anchor, input-only Placement, nested Mode)", () => {
    // Role and Anchor are true input-only unions in gpui-kit.d.ts.
    // (Note: `gpui-base::Placement` also appears in output `DockDrop.placement`,
    // so widening it in real gpui-base genuinely breaks `drop_indicator` callbacks.)
    const widenedInputUnions = releasedKit
      .replace('    | "unknown"', '    | "unknown"\n    | "custom_role"')
      .replace('    | "top_left"', '    | "top_left"\n    | "custom_anchor"');
    expect(widenedInputUnions).not.toBe(releasedKit);
    const unionReport = checkApiCompatibility(releasedKit, releasedHerdr, widenedInputUnions, releasedHerdr);
    expect(unionReport.ok, JSON.stringify(unionReport.failures)).toBe(true);

    // Input-only Placement widening passes when not also an output.
    const oldPlace = `export type Placement = "top" | "bottom" | "left" | "right";\nexport function open_sheet_at(p: Placement): void;`;
    const newPlace = `export type Placement = "top" | "bottom" | "left" | "right" | "center";\nexport function open_sheet_at(p: Placement): void;`;
    expect(checkApiCompatibility("", oldPlace, "", newPlace).ok).toBe(true);

    // Safe widening of nested input type alias (`Mode` inside `Opts` passed to `f`).
    const oldNested = `export type Mode = "a";\nexport interface Opts { mode: Mode; }\nexport function f(o: Opts): void;`;
    const newNested = `export type Mode = "a" | "b";\nexport interface Opts { mode: Mode; }\nexport function f(o: Opts): void;`;
    const nestedReport = checkApiCompatibility("", oldNested, "", newNested);
    expect(nestedReport.ok, JSON.stringify(nestedReport.failures)).toBe(true);
  });

  test("passes when an optional field is added inside Promise<{...}> and {...}[]", () => {
    const mutatedHerdr = releasedHerdr
      .replace(
        "export interface ExecResult {\n  code: number;\n  stdout: string;\n  stderr: string;\n}",
        "export interface ExecResult {\n  code: number;\n  stdout: string;\n  stderr: string;\n  signal?: string;\n}",
      )
      .replace(
        "export function keys(): { section: string; keys: string; action: string }[];",
        "export function keys(): { section: string; keys: string; action: string; source?: string }[];",
      );
    expect(mutatedHerdr).not.toBe(releasedHerdr);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, mutatedHerdr);
    expect(report.ok, JSON.stringify(report.failures)).toBe(true);
  });

  test("fails when View.init widens cx to AsyncContext | null", () => {
    const target = 'init?(props: import("gpui-shell").Props | undefined, cx: AsyncContext): void;';
    const mutatedKit = releasedKit.replace(
      target,
      'init?(props: import("gpui-shell").Props | undefined, cx: AsyncContext | null): void;',
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when View.init downgrades cx from AsyncContext to Context", () => {
    const target = 'init?(props: import("gpui-shell").Props | undefined, cx: AsyncContext): void;';
    const mutatedKit = releasedKit.replace(
      target,
      'init?(props: import("gpui-shell").Props | undefined, cx: Context): void;',
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when View.render widens cx to Context | undefined", () => {
    const target = "abstract render(cx: Context): Element | Entity | string;";
    const mutatedKit = releasedKit.replace(
      target,
      "abstract render(cx: Context | undefined): Element | Entity | string;",
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when View constructor makes props required", () => {
    const target = 'constructor(props?: import("gpui-shell").Props);';
    const mutatedKit = releasedKit.replace(
      target,
      'constructor(props: import("gpui-shell").Props);',
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("passes when View.render widens return type or View gains an optional hook", () => {
    const mutatedKit = releasedKit.replace(
      "abstract render(cx: Context): Element | Entity | string;",
      "abstract render(cx: Context): Element | Entity | string | null;\n    resize?(cx: Context): void;",
    );
    expect(mutatedKit).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, releasedHerdr);
    expect(report.ok, JSON.stringify(report.failures)).toBe(true);
  });

  test("fails when a function drops a parameter (exec options, process.exit code)", () => {
    const execDropped = releasedHerdr.replace(
      "export function exec(command: string, args?: string[], options?: { cwd?: string; on?: string | null; timeout?: number }): Promise<ExecResult>;",
      "export function exec(command: string, args?: string[]): Promise<ExecResult>;",
    );
    expect(execDropped).not.toBe(releasedHerdr);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, execDropped).ok).toBe(false);

    const exitDropped = releasedKit.replace(
      "export function exit(code?: number): void;",
      "export function exit(): void;",
    );
    expect(exitDropped).not.toBe(releasedKit);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, exitDropped, releasedHerdr).ok).toBe(false);
  });

  test("fails when a handle method drops an optional parameter (Context.notify)", () => {
    const target = "    notify(target?: Entity): void;";
    const notifyDropped = releasedKit.split(target).join("    notify(): void;");
    expect(notifyDropped).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, notifyDropped, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when a : this method flattens to its base interface (NativeElement.on_token_click)", () => {
    const target = '    on_token_click(listener: (event: import("gpui-base").InlineTokenClickEvent, cx: Context) => void): this;';
    const flattened = releasedKit.replace(
      target,
      '    on_token_click(listener: (event: import("gpui-base").InlineTokenClickEvent, cx: Context) => void): NativeElement;',
    );
    expect(flattened).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, flattened, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when an optional property is removed from a global input options type (fetch headers?)", () => {
    const removedHeaders = releasedKit.replace("  headers?: Record<string, string>;", "");
    expect(removedHeaders).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, removedHeaders, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when an optional property is removed from an output interface (PaneInfo.scroll?)", () => {
    const removedScroll = releasedHerdr.replace("  scroll?: PaneScroll | null;", "");
    expect(removedScroll).not.toBe(releasedHerdr);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, removedScroll);
    expect(report.ok).toBe(false);
  });

  test("checks generic handle defaults/arity and supports unchanged named generic constraints", () => {
    const oldHandle = `export interface Box<T = string> { get(): T; }`;
    const changedDefault = `export interface Box<T = number> { get(): T; }`;
    const droppedDefault = `export interface Box<T> { get(): T; }`;
    const addedMethod = `export interface Box<T = string> { get(): T; peek(): T; }`;
    expect(checkApiCompatibility("", oldHandle, "", changedDefault).ok).toBe(false);
    expect(checkApiCompatibility("", oldHandle, "", droppedDefault).ok).toBe(false);
    const addedReport = checkApiCompatibility("", oldHandle, "", addedMethod);
    expect(addedReport.ok, JSON.stringify(addedReport.failures)).toBe(true);

    // Astra P3: named generic constraints resolve cleanly when unchanged.
    const namedConstraint = `export interface Base { x: string; }\nexport interface Box<T extends Base> { value: T; }`;
    const namedReport = checkApiCompatibility("", namedConstraint, "", namedConstraint);
    expect(namedReport.ok, JSON.stringify(namedReport.failures)).toBe(true);
  });

  test("fails when a rest parameter is dropped, bounded, or narrowed (path.join, console.log, process.nextTick)", () => {
    const joinBounded = releasedKit.replace(
      "export function join(...parts: string[]): string;",
      "export function join(a: string, b: string): string;",
    );
    expect(joinBounded).not.toBe(releasedKit);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, joinBounded, releasedHerdr).ok).toBe(false);

    const joinMinIncreased = releasedKit.replace(
      "export function join(...parts: string[]): string;",
      "export function join(a: string, ...parts: string[]): string;",
    );
    expect(joinMinIncreased).not.toBe(releasedKit);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, joinMinIncreased, releasedHerdr).ok).toBe(false);

    const joinNarrowed = releasedKit.replace(
      "export function join(...parts: string[]): string;",
      'export function join(...parts: "a"[]): string;',
    );
    expect(joinNarrowed).not.toBe(releasedKit);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, joinNarrowed, releasedHerdr).ok).toBe(false);

    const consoleDropped = releasedKit.replace(
      "log(...values: unknown[]): void;",
      "log(): void;",
    );
    expect(consoleDropped).not.toBe(releasedKit);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, consoleDropped, releasedHerdr).ok).toBe(false);

    const nextTickDropped = releasedKit.replace(
      "export function nextTick(callback: (...args: unknown[]) => void, ...args: unknown[]): void;",
      "export function nextTick(callback: () => void): void;",
    );
    expect(nextTickDropped).not.toBe(releasedKit);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, nextTickDropped, releasedHerdr).ok).toBe(false);
  });

  test("fails when a runtime re-export becomes type-only (gpui export type *)", () => {
    const typeOnlyGpui = releasedKit.replace(
      'export * from "gpui-kit";',
      'export type * from "gpui-kit";',
    );
    expect(typeOnlyGpui).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, typeOnlyGpui, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("fails when an optional field is removed from a union member (LinkClick.link.line) and allows adding one", () => {
    const removedLine = releasedHerdr.replace("        line?: number;", "");
    expect(removedLine).not.toBe(releasedHerdr);
    expect(checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, removedLine).ok).toBe(false);

    const addedField = releasedHerdr.replace(
      "        line?: number;",
      "        line?: number;\n        end_line?: number;",
    );
    expect(addedField).not.toBe(releasedHerdr);
    const addReport = checkApiCompatibility(releasedKit, releasedHerdr, releasedKit, addedField);
    expect(addReport.ok, JSON.stringify(addReport.failures)).toBe(true);
  });

  test("fails when a writable property becomes readonly (InputRange.start)", () => {
    const readonlyStart = releasedKit.replace(
      "export interface InputRange { start: number; end: number }",
      "export interface InputRange { readonly start: number; end: number }",
    );
    expect(readonlyStart).not.toBe(releasedKit);
    const report = checkApiCompatibility(releasedKit, releasedHerdr, readonlyStart, releasedHerdr);
    expect(report.ok).toBe(false);
  });

  test("passes on doc-comment-only changes", () => {
    const mutatedHerdr = releasedHerdr.replace(
      "/** The user's home directory. */",
      "/** The user's home directory (rewritten doc comment). */",
    );
    const mutatedKit = releasedKit.replace(
      "/** An element with no layout of its own. */",
      "/** An element with no layout of its own (rewritten doc comment). */",
    );
    const report = checkApiCompatibility(releasedKit, releasedHerdr, mutatedKit, mutatedHerdr);
    expect(report.ok, JSON.stringify(report.failures)).toBe(true);
  });
});

describe("kitchen-sink API coverage guard (TypeScript receiver-accurate)", () => {
  const fixturePath = "tests/fixtures/kitchen-sink/main.js";

  test("kitchen-sink fixture type-checks and covers the entire API baseline", () => {
    const report = checkKitchenSinkCoverage(
      currentKit,
      currentHerdr,
      fixturePath,
      KITCHEN_SINK_ALLOWLIST,
    );
    if (report.typeErrors.length > 0) {
      throw new Error(
        `TypeScript errors in ${fixturePath}:\n  - ${report.typeErrors.join("\n  - ")}`,
      );
    }
    if (report.staleAllowlist.length > 0) {
      throw new Error(
        `Stale entries in KITCHEN_SINK_ALLOWLIST:\n  - ${report.staleAllowlist.join("\n  - ")}`,
      );
    }
    if (report.uncovered.length > 0) {
      throw new Error(
        `API baseline symbols not exercised by ${fixturePath} (${report.uncovered.length} missing):\n` +
          `  - ${report.uncovered.join("\n  - ")}\n\n` +
          `Exercise each new API in ${fixturePath} or add an explained entry to KITCHEN_SINK_ALLOWLIST.`,
      );
    }
    expect(report.total).toBeGreaterThan(500);
    expect(report.uncovered).toEqual([]);
  });

  test("enforces receiver identity (a call on one interface cannot satisfy another)", () => {
    const source = readFileSync(fixturePath, "utf8");
    const mutated = source
      .replace("    this.input.tokens();\n", "")
      .replace("    this.dock.release();\n", "")
      .replace("    repeatingTimer.cancel();\n", "")
      .replace("    this.asyncTask.cancel();\n", "    void this.asyncTask.cancel;\n");
    expect(mutated).not.toBe(source);

    const report = checkKitchenSinkCoverageSource(
      currentKit,
      currentHerdr,
      mutated,
      KITCHEN_SINK_ALLOWLIST,
    );
    expect(report.uncovered).toContain("gpui-base::InputState.tokens");
    expect(report.uncovered).toContain("gpui-base::DockArea.release");
    expect(report.uncovered).toContain("gpui-kit::Task.cancel");
  });

  test("automatically catches new herdr functions, non-style NativeElement methods, interfaces, default exports, object type aliases, and View methods", () => {
    const source = readFileSync(fixturePath, "utf8");
    const extraHerdr = `${currentHerdr}\nexport function experimentalPing(): boolean;\n`;
    const extraKit = `${currentKit
      .replace(
        "    // Style methods that take an argument.",
        "    experimental_slot<Self extends Element>(this: Self): Self;\n\n    // Style methods that take an argument.",
      )
      .replace(
        'declare module "gpui-base" {',
        'declare module "gpui-base" {\n  export interface ExperimentalState { ping(): void; }\n  export type AliasState = { pong(): void };',
      )
      .replace(
        "    abstract render(cx: Context): Element | Entity | string;",
        "    abstract render(cx: Context): Element | Entity | string;\n    experimental(): void;",
      )}\ndeclare module "newmodule" {\n  export default function ping(): void;\n}\n`;
    const report = checkKitchenSinkCoverageSource(
      extraKit,
      extraHerdr,
      source,
      KITCHEN_SINK_ALLOWLIST,
    );
    expect(report.uncovered).toContain("herdr::experimentalPing");
    expect(report.uncovered).toContain("gpui-kit::NativeElement.experimental_slot");
    expect(report.uncovered).toContain("gpui-base::ExperimentalState.ping");
    expect(report.uncovered).toContain("gpui-base::AliasState.pong");
    expect(report.uncovered).toContain("gpui-kit::View.experimental");
    expect(report.uncovered).toContain("newmodule::default");
  });
});
