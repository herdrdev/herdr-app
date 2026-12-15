import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import ts from "typescript";

export interface CompatFailure {
  target: string;
  message: string;
}

export interface CompatReport {
  ok: boolean;
  failures: CompatFailure[];
}

// Match `typings.rs`'s `EDITOR_CONFIG` lib (`ES2022`, not DOM, because DOM
// collides with `gpui-kit.d.ts`'s `console`/`localStorage`/`sessionStorage`),
// while keeping `strictNullChecks: true` and `strictFunctionTypes: true`.
const COMPILER_OPTIONS: ts.CompilerOptions = {
  target: ts.ScriptTarget.ES2022,
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  lib: ["lib.es2022.d.ts"],
  strict: true,
  noEmit: true,
  skipLibCheck: true,
};

// Minimal ambient declarations for web globals referenced by `url` / `crypto`
// without pulling in all of `lib.dom.d.ts` (which collides with `gpui-kit.d.ts`).
const RUNTIME_BUILTINS_DTS = `
declare interface Crypto { getRandomValues<T extends ArrayBufferView>(array: T): T; randomUUID(): string; }
declare class URL { constructor(url: string, base?: string); href: string; search: string; }
declare class URLSearchParams { constructor(init?: string); get(name: string): string | null; }
`;

const TS_LIB_DIR = dirname(require.resolve("typescript/lib/lib.es2022.d.ts"));
const libCache = new Map<string, ts.SourceFile>();

function getLibSourceFile(fileName: string): ts.SourceFile | undefined {
  const cached = libCache.get(fileName);
  if (cached) return cached;
  const fullPath = fileName.startsWith("/") ? fileName : join(TS_LIB_DIR, fileName);
  try {
    const content = readFileSync(fullPath, "utf8");
    const sf = ts.createSourceFile(fileName, content, ts.ScriptTarget.ES2022, true);
    libCache.set(fileName, sf);
    return sf;
  } catch {
    return undefined;
  }
}

const virtualSfCache = new Map<string, { text: string; sf: ts.SourceFile }>();

function getOrParseVirtualSourceFile(name: string, text: string): ts.SourceFile {
  const cached = virtualSfCache.get(name);
  if (cached && cached.text === text) {
    return cached.sf;
  }
  const sf = ts.createSourceFile(name, text, ts.ScriptTarget.ES2022, true);
  virtualSfCache.set(name, { text, sf });
  return sf;
}

function createVirtualHost(files: Map<string, string>): ts.CompilerHost {
  const sourceFiles = new Map<string, ts.SourceFile>();
  for (const [name, text] of files) {
    sourceFiles.set(name, getOrParseVirtualSourceFile(name, text));
  }

  return {
    getSourceFile(fileName) {
      return sourceFiles.get(fileName) ?? getLibSourceFile(fileName);
    },
    writeFile() {},
    getDefaultLibFileName: () => "lib.es2022.d.ts",
    getDefaultLibLocation: () => TS_LIB_DIR,
    useCaseSensitiveFileNames: () => true,
    getCanonicalFileName: (f) => f,
    getCurrentDirectory: () => "/",
    getNewLine: () => "\n",
    fileExists(fileName) {
      if (sourceFiles.has(fileName)) return true;
      return getLibSourceFile(fileName) !== undefined;
    },
    readFile(fileName) {
      return files.get(fileName);
    },
    getDirectories: () => [],
  };
}

function wrapHerdrModule(herdrDts: string): string {
  const body = herdrDts
    .replace(/\r\n/g, "\n")
    .split("\n")
    .map((line) => (line.length > 0 ? `  ${line}` : ""))
    .join("\n");
  return `declare module "herdr" {\n${body}\n}\n`;
}

function formatDiagnostic(d: ts.Diagnostic): string {
  return ts.flattenDiagnosticMessageText(d.messageText, "\n  ");
}

function createStandaloneProgram(
  kitDts: string,
  herdrDts: string,
  oldProgram?: ts.Program,
): ts.Program {
  const files = new Map<string, string>([
    ["/runtime-builtins.d.ts", RUNTIME_BUILTINS_DTS],
    ["/gpui-kit.d.ts", kitDts.replace(/\r\n/g, "\n")],
    ["/herdr.d.ts", wrapHerdrModule(herdrDts)],
  ]);
  return ts.createProgram(
    [...files.keys()],
    { ...COMPILER_OPTIONS, skipLibCheck: false },
    createVirtualHost(files),
    oldProgram,
  );
}

let cachedOldKey: { kit: string; herdr: string; prog: ts.Program; diags: Set<string> } | null = null;
let cachedOldPrep: {
  kit: string;
  herdr: string;
  handlesSig: string;
  polarities: Map<string, PolarityInfo>;
  oldNs: NamespacedApi;
} | null = null;

function getOrCreateOldCache(kit: string, herdr: string) {
  if (cachedOldKey && cachedOldKey.kit === kit && cachedOldKey.herdr === herdr) {
    return cachedOldKey;
  }
  const prog = createStandaloneProgram(kit, herdr);
  const diags = collectBundleDiagnostics(prog);
  cachedOldKey = { kit, herdr, prog, diags };
  return cachedOldKey;
}

function collectBundleDiagnostics(prog: ts.Program): Set<string> {
  const out = new Set<string>();
  for (const fileName of ["/gpui-kit.d.ts", "/herdr.d.ts"]) {
    const sf = prog.getSourceFile(fileName);
    if (!sf) continue;
    for (const d of ts.getPreEmitDiagnostics(prog, sf)) {
      out.add(`${fileName.slice(1)}: TS${d.code}: ${formatDiagnostic(d)}`);
    }
  }
  return out;
}

function moduleSymbol(checker: ts.TypeChecker, specifier: string): ts.Symbol | undefined {
  return checker.getAmbientModules().find((m) => {
    const name = m.getName();
    return name === `"${specifier}"` || name === `'${specifier}'` || name === specifier;
  });
}

function resolveAliased(checker: ts.TypeChecker, sym: ts.Symbol): ts.Symbol {
  return sym.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(sym) : sym;
}

function hasModifier(node: ts.Node, kind: ts.SyntaxKind): boolean {
  if (!ts.canHaveModifiers(node)) return false;
  return ts.getModifiers(node)?.some((m) => m.kind === kind) ?? false;
}

function memberVisibility(node: ts.Node): "private" | "protected" | "public" {
  if (hasModifier(node, ts.SyntaxKind.PrivateKeyword)) return "private";
  if (hasModifier(node, ts.SyntaxKind.ProtectedKeyword)) return "protected";
  return "public";
}

function identSafe(raw: string): string {
  return raw.replace(/[^A-Za-z0-9_]/g, "_");
}

/**
 * Identifies "handle" interfaces in OLD: interfaces that represent host-created
 * runtime objects (interfaces with methods, or empty opaque handle interfaces
 * like `Path` / `BackgroundStop`), excluding pure factory helper types
 * (`ComponentType`, `PartType`, `WebSocketType`) and `OtpEvent`.
 *
 * A mod never constructs a handle from an object literal; Herdr creates the
 * NEW handle and hands it to the mod, which calls methods on it and passes it
 * back to Herdr APIs (`Input.new(state)`, `dock_area(area)`, etc.). Therefore
 * handle compatibility is always output-directional (`New.H <: Old.H`), so
 * adding a method to `Context`, `InputState`, or `NativeElement` is a pure
 * addition rather than a contravariant break.
 */
interface HandleSets {
  handles: Map<string, Set<string>>;
  emptyHandles: Map<string, Set<string>>;
}

function collectHandleInterfaces(
  oldProg: ts.Program,
  newProg: ts.Program,
): HandleSets {
  const oldChecker = oldProg.getTypeChecker();
  const newChecker = newProg.getTypeChecker();
  const handles = new Map<string, Set<string>>();
  const emptyHandles = new Map<string, Set<string>>();

  const nonHandleNames = new Set([
    "ComponentType",
    "PartType",
    "WebSocketType",
    "OtpEvent",
  ]);

  for (const oldMod of oldChecker.getAmbientModules()) {
    const modName = oldMod.getName().replace(/^["']|["']$/g, "");
    const newMod = moduleSymbol(newChecker, modName);
    if (!newMod) continue;
    const newExports = new Map(
      newChecker.getExportsOfModule(newMod).map((s) => [s.getName(), s]),
    );

    for (const exp of oldChecker.getExportsOfModule(oldMod)) {
      const name = exp.getName();
      if (nonHandleNames.has(name)) continue;
      const oldSym = resolveAliased(oldChecker, exp);
      if (!(oldSym.flags & ts.SymbolFlags.Interface) || (oldSym.flags & ts.SymbolFlags.Class)) {
        continue;
      }
      // Must also exist as a type in NEW so aliasing `Old.H = New.H` resolves cleanly.
      const newExp = newExports.get(name);
      if (!newExp) continue;
      const newSym = resolveAliased(newChecker, newExp);
      if (!(newSym.flags & ts.SymbolFlags.Type)) continue;

      const declType = oldChecker.getDeclaredTypeOfSymbol(oldSym);
      const props = declType.getProperties();
      const hasMethod = props.some(
        (p) => oldChecker.getTypeOfSymbol(p).getCallSignatures().length > 0,
      );
      const isEmptyOpaque = props.length === 0 && declType.getNumberIndexType() === undefined && declType.getStringIndexType() === undefined;
      if (hasMethod || isEmptyOpaque) {
        let set = handles.get(modName);
        if (!set) {
          set = new Set();
          handles.set(modName, set);
        }
        set.add(name);

        // Empty-body handle interfaces (e.g. `AsyncContext extends Context {}`,
        // `Path {}`, `BackgroundStop {}`) carry runtime-distinct identities
        // despite having no own structural members. Tag them with a nominal
        // brand during probe compilation so `AsyncContext -> Context` fails.
        const ifaceDecls = (oldSym.getDeclarations() ?? []).filter(ts.isInterfaceDeclaration);
        if (ifaceDecls.length > 0 && ifaceDecls.every((d) => d.members.length === 0)) {
          let emptySet = emptyHandles.get(modName);
          if (!emptySet) {
            emptySet = new Set();
            emptyHandles.set(modName, emptySet);
          }
          emptySet.add(name);
        }
      }
    }
  }

  return { handles, emptyHandles };
}

interface TextEdit {
  start: number;
  end: number;
  text: string;
}

interface NamespacedApi {
  source: string;
  modules: string[];
  hasGlobals: boolean;
}

/**
 * Rewrites a `.d.ts` bundle into a prefixed namespace (`__old__/` or `__new__/`)
 * for TypeScript assignability probing:
 * - Rewrites all method signatures on interfaces, object type literals, and
 *   non-`View` classes into call-signature properties (`m: { (a): R; (b): S }`)
 *   so TypeScript enforces `strictFunctionTypes` contravariance instead of
 *   method bivariance. Replaces polymorphic `: this` return types with the
 *   enclosing type name so nested call-signature properties bind `this` to the
 *   enclosing interface/class.
 * - Strips `private` (and non-`View` `protected`) class members after visibility
 *   regressions have been checked directly against the unrewritten AST, so
 *   unchanged classes with private fields do not fail with nominal-identity errors.
 * - In `OLD`, splits every handle interface `H` into:
 *     `export type H = import("__new__/M").H;`
 *     `export interface __OldHandle_H { ... }`
 *   so handle parameters receive the runtime's `New.H` (preventing false
 *   failures when `Context`/`InputState`/`NativeElement` gains a method AND
 *   preventing O(N^2) recursive instantiation on 3,300+ fluent methods), while
 *   keeping `New.NativeElement` 100% real (so `Omit<NativeElement, "child">`
 *   still fails) and checking every member of `__OldHandle_H` strictly once.
 */
function namespaceDeclarations(
  kitDts: string,
  herdrDts: string,
  prefix: "__old__/" | "__new__/",
  handles: Map<string, Set<string>>,
  emptyHandles: Map<string, Set<string>>,
): NamespacedApi {
  const combined = `${kitDts.replace(/\r\n/g, "\n")}\n${wrapHerdrModule(herdrDts)}`;
  const sf = ts.createSourceFile("input.d.ts", combined, ts.ScriptTarget.ES2022, true);

  const declaredModules = new Set<string>();
  for (const stmt of sf.statements) {
    if (ts.isModuleDeclaration(stmt) && ts.isStringLiteral(stmt.name)) {
      declaredModules.add(stmt.name.text);
    }
  }

  const rewriteSpecifiersInSlice = (node: ts.Node, sliceStart: number, sliceEnd: number): string => {
    const localEdits: TextEdit[] = [];
    const walk = (n: ts.Node) => {
      if (ts.isModuleDeclaration(n) && ts.isStringLiteral(n.name) && declaredModules.has(n.name.text)) {
        localEdits.push({
          start: n.name.getStart(sf),
          end: n.name.getEnd(),
          text: JSON.stringify(`${prefix}${n.name.text}`),
        });
      } else if (
        (ts.isImportDeclaration(n) || ts.isExportDeclaration(n)) &&
        n.moduleSpecifier &&
        ts.isStringLiteral(n.moduleSpecifier) &&
        declaredModules.has(n.moduleSpecifier.text)
      ) {
        localEdits.push({
          start: n.moduleSpecifier.getStart(sf),
          end: n.moduleSpecifier.getEnd(),
          text: JSON.stringify(`${prefix}${n.moduleSpecifier.text}`),
        });
      } else if (
        ts.isImportTypeNode(n) &&
        ts.isLiteralTypeNode(n.argument) &&
        ts.isStringLiteral(n.argument.literal) &&
        declaredModules.has(n.argument.literal.text)
      ) {
        localEdits.push({
          start: n.argument.literal.getStart(sf),
          end: n.argument.literal.getEnd(),
          text: JSON.stringify(`${prefix}${n.argument.literal.text}`),
        });
      }
      ts.forEachChild(n, walk);
    };
    walk(node);
    localEdits.sort((a, b) => b.start - a.start);
    let text = combined.slice(sliceStart, sliceEnd);
    for (const e of localEdits) {
      if (e.start >= sliceStart && e.end <= sliceEnd) {
        text = text.slice(0, e.start - sliceStart) + e.text + text.slice(e.end - sliceStart);
      }
    }
    return text;
  };

  const rewriteSignatureBody = (
    member: ts.MethodSignature | ts.MethodDeclaration,
    enclosingTypeExpr: string | null,
  ): string => {
    const start = member.name.getEnd();
    const end = member.getEnd();
    const hasExplicitThisParam = member.parameters.some(
      (p) => ts.isIdentifier(p.name) && p.name.text === "this",
    );
    let hasThisType = false;
    const thisNodes: ts.ThisTypeNode[] = [];
    const localEdits: TextEdit[] = [];
    const walk = (n: ts.Node) => {
      if (
        ts.isImportTypeNode(n) &&
        ts.isLiteralTypeNode(n.argument) &&
        ts.isStringLiteral(n.argument.literal) &&
        declaredModules.has(n.argument.literal.text)
      ) {
        localEdits.push({
          start: n.argument.literal.getStart(sf),
          end: n.argument.literal.getEnd(),
          text: JSON.stringify(`${prefix}${n.argument.literal.text}`),
        });
      } else if (ts.isThisTypeNode(n)) {
        hasThisType = true;
        thisNodes.push(n);
      }
      ts.forEachChild(n, walk);
    };
    walk(member);

    // Preserve polymorphic `: this` chaining on sub-interfaces (e.g.
    // `TextViewElement` inheriting `NativeElement.on_token_click(): this`)
    // by rewriting to `<__Self extends Enclosing>(this: __Self, ...): __Self`
    // instead of flattening `this` to `Enclosing`.
    const polymorphicThis = hasThisType && enclosingTypeExpr !== null && !hasExplicitThisParam;
    for (const tn of thisNodes) {
      if (polymorphicThis) {
        localEdits.push({ start: tn.getStart(sf), end: tn.getEnd(), text: "__Self" });
      } else if (enclosingTypeExpr) {
        localEdits.push({ start: tn.getStart(sf), end: tn.getEnd(), text: enclosingTypeExpr });
      }
    }
    if (polymorphicThis) {
      const searchFrom =
        member.typeParameters && member.typeParameters.length > 0
          ? member.typeParameters.end
          : start;
      const parenPos = combined.indexOf("(", searchFrom);
      if (parenPos >= start && parenPos < end) {
        if (member.typeParameters && member.typeParameters.length > 0) {
          const firstTpStart = member.typeParameters[0].getStart(sf);
          localEdits.push({
            start: firstTpStart,
            end: firstTpStart,
            text: `__Self extends ${enclosingTypeExpr}, `,
          });
        } else {
          localEdits.push({
            start: parenPos,
            end: parenPos,
            text: `<__Self extends ${enclosingTypeExpr}>`,
          });
        }
        localEdits.push({
          start: parenPos + 1,
          end: parenPos + 1,
          text: member.parameters.length > 0 ? "this: __Self, " : "this: __Self",
        });
      }
    }

    localEdits.sort((a, b) => b.start - a.start || b.end - a.end);
    let raw = combined.slice(start, end);
    for (const e of localEdits) {
      if (e.start >= start && e.end <= end) {
        raw = raw.slice(0, e.start - start) + e.text + raw.slice(e.end - start);
      }
    }
    return raw.trim().replace(/;$/, "").replace(/^\?/, "");
  };

  const enclosingTypeString = (decl: ts.InterfaceDeclaration | ts.ClassDeclaration): string | null => {
    const name = decl.name?.text;
    if (!name) return null;
    if (decl.typeParameters && decl.typeParameters.length > 0) {
      return `${name}<${decl.typeParameters.map((tp) => tp.name.text).join(", ")}>`;
    }
    return name;
  };

  const edits: TextEdit[] = [];
  const emittedHandleAlias = new Set<string>();
  const emittedNominalBrand = new Set<string>();

  const rewriteContainerMembers = (
    members: ts.NodeArray<ts.TypeElement | ts.ClassElement>,
    enclosingTypeExpr: string | null,
    isClass: boolean,
    isViewClass: boolean,
  ) => {
    // Rewrite methods in interfaces, object type literals, and all classes
    // (including `View` hooks) into strict function-typed properties so
    // `strictFunctionTypes` applies everywhere instead of method bivariance.
    const grouped = new Map<
      string,
      {
        nameText: string;
        isStatic: boolean;
        isAbstract: boolean;
        isProtected: boolean;
        members: (ts.MethodSignature | ts.MethodDeclaration)[];
      }
    >();

    for (const m of members) {
      if (isClass) {
        const vis = memberVisibility(m);
        if (vis === "private" || (!isViewClass && vis === "protected")) {
          edits.push({ start: m.getStart(sf), end: m.getEnd(), text: "" });
          continue;
        }
      }
      if ((ts.isMethodSignature(m) || ts.isMethodDeclaration(m)) && m.name) {
        const nameText = m.name.getText(sf);
        const isStatic = hasModifier(m, ts.SyntaxKind.StaticKeyword);
        const isAbstract = hasModifier(m, ts.SyntaxKind.AbstractKeyword);
        const isProtected = isViewClass && memberVisibility(m) === "protected";
        const key = `${isStatic ? "static:" : ""}${nameText}`;
        let entry = grouped.get(key);
        if (!entry) {
          entry = { nameText, isStatic, isAbstract, isProtected, members: [] };
          grouped.set(key, entry);
        }
        entry.members.push(m);
      }
    }

    for (const entry of grouped.values()) {
      const first = entry.members[0];
      const opt = entry.members.some((m) => Boolean(m.questionToken)) ? "?" : "";
      const modPrefix =
        (entry.isProtected ? "protected " : "") +
        (entry.isStatic ? "static " : "") +
        (entry.isAbstract ? "abstract " : "");
      const sigs = entry.members.map((m) => rewriteSignatureBody(m, enclosingTypeExpr));
      edits.push({
        start: first.getStart(sf),
        end: first.getEnd(),
        text: `${modPrefix}${entry.nameText}${opt}: { ${sigs.join("; ")} };`,
      });
      for (let i = 1; i < entry.members.length; i++) {
        edits.push({
          start: entry.members[i].getStart(sf),
          end: entry.members[i].getEnd(),
          text: "",
        });
      }
    }
  };

  let currentModule: string | null = null;
  const visit = (node: ts.Node) => {
    if (ts.isModuleDeclaration(node) && ts.isStringLiteral(node.name)) {
      const prev = currentModule;
      currentModule = node.name.text;
      if (declaredModules.has(currentModule)) {
        edits.push({
          start: node.name.getStart(sf),
          end: node.name.getEnd(),
          text: JSON.stringify(`${prefix}${currentModule}`),
        });
      }
      if (node.body) visit(node.body);
      currentModule = prev;
      return;
    }

    if (
      (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) &&
      node.moduleSpecifier &&
      ts.isStringLiteral(node.moduleSpecifier) &&
      declaredModules.has(node.moduleSpecifier.text)
    ) {
      edits.push({
        start: node.moduleSpecifier.getStart(sf),
        end: node.moduleSpecifier.getEnd(),
        text: JSON.stringify(`${prefix}${node.moduleSpecifier.text}`),
      });
      return;
    }

    if (
      ts.isImportTypeNode(node) &&
      ts.isLiteralTypeNode(node.argument) &&
      ts.isStringLiteral(node.argument.literal) &&
      declaredModules.has(node.argument.literal.text)
    ) {
      edits.push({
        start: node.argument.literal.getStart(sf),
        end: node.argument.literal.getEnd(),
        text: JSON.stringify(`${prefix}${node.argument.literal.text}`),
      });
    }

    if (ts.isInterfaceDeclaration(node)) {
      const name = node.name.text;
      const isHandle =
        prefix === "__old__/" &&
        currentModule !== null &&
        Boolean(handles.get(currentModule)?.has(name));
      if (isHandle) {
        const key = `${currentModule}::${name}`;
        const alreadyAliased = emittedHandleAlias.has(key);
        emittedHandleAlias.add(key);
        const typeParamDecl =
          node.typeParameters && node.typeParameters.length > 0
            ? `<${node.typeParameters.map((tp) => rewriteSpecifiersInSlice(tp, tp.getStart(sf), tp.getEnd())).join(", ")}>`
            : "";
        const typeParamArgs =
          node.typeParameters && node.typeParameters.length > 0
            ? `<${node.typeParameters.map((tp) => tp.name.text).join(", ")}>`
            : "";
        // Alias `Old.H` -> `New.H` (once), and rename the interface body to `__OldHandle_H`.
        const aliasDecl = alreadyAliased
          ? ""
          : `export type ${name}${typeParamDecl} = import(${JSON.stringify(`__new__/${currentModule}`)}).${name}${typeParamArgs};\n  `;
        const exportPrefix = hasModifier(node, ts.SyntaxKind.ExportKeyword) ? "export " : "";
        edits.push({
          start: node.getStart(sf),
          end: node.name.getEnd(),
          text: `${aliasDecl}${exportPrefix}interface __OldHandle_${name}`,
        });
      }
      if (currentModule !== null && emptyHandles.get(currentModule)?.has(name)) {
        const brandKey = `${prefix}${currentModule}::${name}`;
        if (!emittedNominalBrand.has(brandKey)) {
          emittedNominalBrand.add(brandKey);
          const braceIdx = combined.indexOf("{", node.name.getEnd());
          if (braceIdx >= 0 && braceIdx < node.getEnd()) {
            edits.push({
              start: braceIdx + 1,
              end: braceIdx + 1,
              text: ` readonly __nominal_${identSafe(name)}: ${JSON.stringify(`${currentModule}::${name}`)}; `,
            });
          }
        }
      }
      rewriteContainerMembers(node.members, enclosingTypeString(node), false, false);
      // Still visit inside non-method members (e.g. nested object type literals and import() types).
      for (const m of node.members) {
        if (!ts.isMethodSignature(m)) visit(m);
      }
      return;
    }

    if (ts.isClassDeclaration(node)) {
      const isViewClass = currentModule === "gpui-kit" && node.name?.text === "View";
      rewriteContainerMembers(node.members, enclosingTypeString(node), true, isViewClass);
      for (const m of node.members) {
        if (memberVisibility(m) === "private") continue;
        if (!isViewClass && memberVisibility(m) === "protected") continue;
        if (ts.isMethodDeclaration(m)) continue;
        visit(m);
      }
      return;
    }

    if (ts.isTypeLiteralNode(node)) {
      rewriteContainerMembers(node.members, null, false, false);
      for (const m of node.members) {
        if (!ts.isMethodSignature(m)) visit(m);
      }
      return;
    }

    ts.forEachChild(node, visit);
  };
  visit(sf);

  // Deduplicate & apply edits back-to-front within each top-level statement.
  edits.sort((a, b) => b.start - a.start || b.end - a.end);
  const applyEdits = (start: number, end: number): string => {
    // Join once: rebuilding a whole module per method copies gigabytes of text.
    const parts: string[] = [];
    let lastStart = end;
    for (const edit of edits) {
      if (edit.start >= start && edit.end <= lastStart) {
        parts.push(combined.slice(edit.end, lastStart), edit.text);
        lastStart = edit.start; // Skip nested edits subsumed by this edit.
      }
    }
    parts.push(combined.slice(start, lastStart));
    return parts.reverse().join("");
  };

  const moduleBlocks: string[] = [];
  const globalStatements: string[] = [];

  for (const stmt of sf.statements) {
    const text = applyEdits(stmt.getStart(sf), stmt.getEnd());
    if (ts.isModuleDeclaration(stmt) && ts.isStringLiteral(stmt.name)) {
      moduleBlocks.push(text);
    } else {
      const promoted = text
        .replace(/^declare\s+(const|let|var|function|class|abstract\s+class|enum|namespace)\b/, "export $1")
        .replace(/^(interface|type)\b/, "export $1");
      globalStatements.push(`  ${promoted.replace(/\n/g, "\n  ")}`);
    }
  }

  let source = moduleBlocks.join("\n\n") + "\n";
  const hasGlobals = globalStatements.length > 0;
  if (hasGlobals) {
    source += `\ndeclare module ${JSON.stringify(`${prefix}__globals__`)} {\n${globalStatements.join("\n")}\n}\n`;
  }

  return {
    source,
    modules: [...declaredModules].sort(),
    hasGlobals,
  };
}

/**
 * Checks that no public class member (instance or static) in OLD became
 * `private` or `protected` in NEW. Checked on the unrewritten ASTs before
 * private members are stripped for structural assignability comparison.
 */
function checkClassVisibilityRegressions(
  oldProg: ts.Program,
  newProg: ts.Program,
  failures: CompatFailure[],
) {
  const collectClassMembers = (
    prog: ts.Program,
  ): Map<string, Map<string, "public" | "protected" | "private">> => {
    const map = new Map<string, Map<string, "public" | "protected" | "private">>();
    for (const fileName of ["/gpui-kit.d.ts", "/herdr.d.ts"]) {
      const sf = prog.getSourceFile(fileName);
      if (!sf) continue;
      const walk = (node: ts.Node, scope: string) => {
        if (ts.isModuleDeclaration(node) && ts.isStringLiteral(node.name)) {
          const next = `module "${node.name.text}"`;
          if (node.body) walk(node.body, next);
          return;
        }
        if (ts.isModuleDeclaration(node) && ts.isIdentifier(node.name)) {
          const next = `${scope} > ${node.name.text}`;
          if (node.body) walk(node.body, next);
          return;
        }
        if (ts.isClassDeclaration(node) && node.name) {
          const clsKey = `${scope} > ${node.name.text}`;
          let members = map.get(clsKey);
          if (!members) {
            members = new Map();
            map.set(clsKey, members);
          }
          for (const m of node.members) {
            if (!m.name) continue;
            const isStatic = hasModifier(m, ts.SyntaxKind.StaticKeyword);
            const mKey = `${isStatic ? "static " : ""}${m.name.getText(sf)}`;
            members.set(mKey, memberVisibility(m));
          }
          return;
        }
        ts.forEachChild(node, (child) => walk(child, scope));
      };
      walk(sf, "globals");
    }
    return map;
  };

  const oldClasses = collectClassMembers(oldProg);
  const newClasses = collectClassMembers(newProg);
  for (const [clsKey, oldMembers] of oldClasses) {
    const newMembers = newClasses.get(clsKey);
    if (!newMembers) continue;
    for (const [mKey, oldVis] of oldMembers) {
      if (oldVis !== "public") continue;
      const newVis = newMembers.get(mKey);
      if (newVis === "private" || newVis === "protected") {
        failures.push({
          target: `${clsKey}.${mKey}`,
          message: `public member \`${mKey}\` became \`${newVis}\``,
        });
      }
    }
  }
}

/**
 * Checks that removing an optional (or required) property from any input
 * object/interface parameter is reported as breaking, even though TypeScript
 * structural assignability allows dropping optional properties (while object-
 * literal callers fail excess-property checks).
 *
 * Known limit: when a callable has multiple overloads of matching arity,
 * per-parameter property matching is skipped to avoid pairing distinct
 * overloads; those overloads remain covered by `emitOverloadProbes`.
 */
function checkInputPropertyPreservation(
  oldProg: ts.Program,
  newProg: ts.Program,
  handles: Map<string, Set<string>>,
  failures: CompatFailure[],
) {
  const oldChecker = oldProg.getTypeChecker();
  const newChecker = newProg.getTypeChecker();

  const isHandleType = (checker: ts.TypeChecker, t: ts.Type): boolean => {
    const sym = t.getSymbol();
    if (!sym) return false;
    const name = sym.getName();
    for (const set of handles.values()) {
      if (set.has(name)) return true;
    }
    return false;
  };

  const unwrapNullish = (t: ts.Type): ts.Type => {
    if (t.isUnion()) {
      const nonNullish = t.types.filter(
        (sub) => !(sub.flags & (ts.TypeFlags.Undefined | ts.TypeFlags.Null)),
      );
      if (nonNullish.length === 1) return nonNullish[0];
    }
    return t;
  };

  const isPlainDataObject = (checker: ts.TypeChecker, t: ts.Type): boolean => {
    if (!(t.flags & ts.TypeFlags.Object)) return false;
    if (t.getCallSignatures().length > 0 || t.getConstructSignatures().length > 0) return false;
    if (checker.isArrayType(t) || checker.isTupleType(t)) return false;
    if (isHandleType(checker, t)) return false;
    const sym = t.getSymbol();
    if (sym) {
      const name = sym.getName();
      if (
        name === "Promise" ||
        name === "Uint8Array" ||
        name === "ArrayBuffer" ||
        name === "Iterable" ||
        name === "ReadonlyArray" ||
        name === "Buffer" ||
        name === "View"
      ) {
        return false;
      }
      // Skip external lib types
      const decls = sym.getDeclarations();
      if (decls && decls.length > 0 && decls.every((d) => !d.getSourceFile().fileName.startsWith("/"))) {
        return false;
      }
    }
    return t.getProperties().length > 0;
  };

  const reported = new Set<string>();

  const hasRestParam = (sig: ts.Signature): boolean =>
    sig.getParameters().some((p) =>
      p.getDeclarations()?.some((d) => ts.isParameter(d) && Boolean(d.dotDotDotToken)),
    );

  const minRequiredArgs = (sig: ts.Signature): number => {
    const params = sig.getParameters().filter((p) => p.getName() !== "this");
    let count = 0;
    for (const p of params) {
      const decl = p.getDeclarations()?.find(ts.isParameter);
      if (decl && (decl.questionToken || decl.initializer || decl.dotDotDotToken)) {
        break;
      }
      count++;
    }
    return count;
  };

  const isPromiseType = (t: ts.Type): boolean => t.getSymbol()?.getName() === "Promise";

  const isPrivateOrProtectedProp = (prop: ts.Symbol, isViewClass: boolean): boolean => {
    for (const d of prop.getDeclarations() ?? []) {
      const vis = memberVisibility(d);
      if (vis === "private") return true;
      if (!isViewClass && vis === "protected") return true;
    }
    return false;
  };

  const isReadonlyProperty = (prop: ts.Symbol): boolean => {
    const decls = prop.getDeclarations() ?? [];
    if (decls.length === 0) return false;
    return decls.every(
      (d) =>
        (ts.isPropertySignature(d) || ts.isPropertyDeclaration(d)) &&
        hasModifier(d, ts.SyntaxKind.ReadonlyKeyword),
    );
  };

  const isPlainPropertyDecl = (prop: ts.Symbol): boolean => {
    const decls = prop.getDeclarations() ?? [];
    return (
      decls.length > 0 &&
      decls.every((d) => ts.isPropertySignature(d) || ts.isPropertyDeclaration(d))
    );
  };

  const getDiscriminantEntries = (checker: ts.TypeChecker, t: ts.Type): [string, string][] => {
    const out: [string, string][] = [];
    for (const p of t.getProperties()) {
      const pName = p.getName();
      if (pName.startsWith("__@")) continue;
      const pt = checker.getTypeOfSymbol(p);
      if (pt.isStringLiteral() || pt.isNumberLiteral()) {
        out.push([pName, JSON.stringify(pt.value)]);
      } else if (pt.flags & ts.TypeFlags.BooleanLiteral) {
        out.push([pName, checker.typeToString(pt)]);
      }
    }
    return out;
  };

  const checkObjectPair = (
    target: string,
    oldT: ts.Type,
    newT: ts.Type,
    role: "input" | "output",
    seen: Set<string>,
  ) => {
    const o = unwrapNullish(oldT);
    const n = unwrapNullish(newT);
    const pairKey = `${role}:${oldChecker.typeToString(o)}=>${newChecker.typeToString(n)}`;
    if (seen.has(pairKey)) return;
    seen.add(pairKey);

    if (
      (oldChecker.isArrayType(o) && newChecker.isArrayType(n)) ||
      (isPromiseType(o) && isPromiseType(n))
    ) {
      const oElem = (o as ts.TypeReference).typeArguments?.[0];
      const nElem = (n as ts.TypeReference).typeArguments?.[0];
      if (oElem && nElem) checkObjectPair(target, oElem, nElem, role, seen);
      return;
    }

    // Traverse discriminated-union object branches (e.g. `LinkClick.link`
    // `{ kind: "file"; line?: number; column?: number }`) so removed
    // optional members inside existing union branches are caught.
    if (o.isUnion()) {
      const oldObjBranches = o.types
        .map(unwrapNullish)
        .filter((b) => isPlainDataObject(oldChecker, b));
      const newObjBranches = (n.isUnion() ? n.types : [n])
        .map(unwrapNullish)
        .filter((b) => isPlainDataObject(newChecker, b));
      if (oldObjBranches.length > 0 && newObjBranches.length > 0) {
        for (const oBranch of oldObjBranches) {
          const oDisc = getDiscriminantEntries(oldChecker, oBranch);
          let matched: ts.Type | undefined;
          if (oDisc.length > 0) {
            matched = newObjBranches.find((nb) => {
              const nDisc = new Map(getDiscriminantEntries(newChecker, nb));
              return oDisc.every(([k, v]) => nDisc.get(k) === v);
            });
          } else if (oldObjBranches.length === 1 && newObjBranches.length === 1) {
            matched = newObjBranches[0];
          }
          if (matched) {
            const tag = oDisc.length > 0 ? ` (${oDisc.map(([k, v]) => `${k}=${v}`).join(", ")})` : "";
            checkObjectPair(`${target}${tag}`, oBranch, matched, role, seen);
          }
        }
      }
      return;
    }

    if (!isPlainDataObject(oldChecker, o)) return;
    if (n.flags & (ts.TypeFlags.Any | ts.TypeFlags.Unknown)) return;
    // If NEW became a union containing an object branch, check whether any branch keeps the prop.
    const newBranches = n.isUnion() ? n.types.map(unwrapNullish) : [n];

    for (const oldProp of o.getProperties()) {
      const propName = oldProp.getName();
      if (propName.startsWith("__@")) continue;
      const matchingNewProp = newBranches
        .map((b) => b.getProperty(propName))
        .find((p): p is ts.Symbol => p !== undefined);
      if (!matchingNewProp) {
        const key = `${target}:${propName}`;
        if (!reported.has(key)) {
          reported.add(key);
          failures.push({
            target,
            message:
              role === "input"
                ? `input property \`${propName}\` was removed (breaks callers passing \`{ ${propName}: ... }\`)`
                : `output property \`${propName}\` was removed (breaks readers accessing \`.${propName}\`)`,
          });
        }
      } else {
        checkObjectPair(
          `${target}.${propName}`,
          oldChecker.getTypeOfSymbol(oldProp),
          newChecker.getTypeOfSymbol(matchingNewProp),
          role,
          seen,
        );
      }
    }
  };

  const checkSignatures = (
    target: string,
    oldSigs: readonly ts.Signature[],
    newSigs: readonly ts.Signature[],
  ) => {
    for (const os of oldSigs) {
      const oParams = os.getParameters().filter((p) => p.getName() !== "this");
      const oHasRest = hasRestParam(os);
      const oMinReq = minRequiredArgs(os);

      if (oHasRest) {
        const restMatches = newSigs.filter((ns) => hasRestParam(ns));
        if (restMatches.length === 0 && newSigs.length > 0) {
          const restName = oParams[oParams.length - 1]?.getName() ?? "args";
          const key = `${target}:dropped-rest:${restName}`;
          if (!reported.has(key)) {
            reported.add(key);
            failures.push({
              target,
              message: `rest parameter \`...${restName}\` was removed (old signature accepted unbounded arguments)`,
            });
          }
          continue;
        }
        if (restMatches.length > 0) {
          const minNewReq = Math.min(...restMatches.map(minRequiredArgs));
          if (minNewReq > oMinReq) {
            const key = `${target}:min-args:${oMinReq}:${minNewReq}`;
            if (!reported.has(key)) {
              reported.add(key);
              failures.push({
                target,
                message: `minimum required arguments increased from ${oMinReq} to ${minNewReq}`,
              });
            }
          }
        }
        if (restMatches.length !== 1) continue;
        const ns = restMatches[0];
        const nParams = ns.getParameters().filter((p) => p.getName() !== "this");
        for (let i = 0; i < oParams.length - 1 && i < nParams.length - 1; i++) {
          checkObjectPair(
            `${target} (param \`${oParams[i].getName()}\`)`,
            oldChecker.getTypeOfSymbol(oParams[i]),
            newChecker.getTypeOfSymbol(nParams[i]),
            "input",
            new Set(),
          );
        }
        checkObjectPair(
          `${target} (return)`,
          os.getReturnType(),
          ns.getReturnType(),
          "output",
          new Set(),
        );
        continue;
      }

      // Match NEW signature accepting at least as many arguments (or a rest parameter).
      const matchingNew = newSigs.filter((ns) => {
        if (hasRestParam(ns)) return true;
        const nParams = ns.getParameters().filter((p) => p.getName() !== "this");
        return nParams.length >= oParams.length;
      });
      if (matchingNew.length === 0 && newSigs.length > 0) {
        const dropped = oParams[oParams.length - 1]?.getName() ?? "arg";
        const key = `${target}:dropped-param:${oParams.length}`;
        if (!reported.has(key)) {
          reported.add(key);
          failures.push({
            target,
            message: `parameter \`${dropped}\` was removed (old signature accepted ${oParams.length} argument(s), new accepts fewer)`,
          });
        }
        continue;
      }
      if (matchingNew.length !== 1) continue;
      const ns = matchingNew[0];
      const nParams = ns.getParameters().filter((p) => p.getName() !== "this");
      for (let i = 0; i < oParams.length && i < nParams.length; i++) {
        checkObjectPair(
          `${target} (param \`${oParams[i].getName()}\`)`,
          oldChecker.getTypeOfSymbol(oParams[i]),
          newChecker.getTypeOfSymbol(nParams[i]),
          "input",
          new Set(),
        );
      }
      checkObjectPair(
        `${target} (return)`,
        os.getReturnType(),
        ns.getReturnType(),
        "output",
        new Set(),
      );
    }
  };

  const walkModule = (
    oldExports: readonly ts.Symbol[],
    newExportsMap: Map<string, ts.Symbol>,
    prefix: string,
  ) => {
    for (const oldExp of oldExports) {
      const name = oldExp.getName();
      const newExp = newExportsMap.get(name);
      if (!newExp) continue;
      const oldSym = resolveAliased(oldChecker, oldExp);
      const newSym = resolveAliased(newChecker, newExp);
      const target = `${prefix} > ${name}`;
      const isViewClass = oldSym.getName() === "View" && Boolean(oldSym.flags & ts.SymbolFlags.Class);

      if (oldSym.flags & ts.SymbolFlags.Value) {
        const oType = oldChecker.getTypeOfSymbol(oldSym);
        const nType = newChecker.getTypeOfSymbol(newSym);
        checkSignatures(target, oType.getCallSignatures(), nType.getCallSignatures());
        checkSignatures(target, oType.getConstructSignatures(), nType.getConstructSignatures());
        // Static methods on user-declared const objects (e.g., `InputState.new(options)`),
        // skipping primitive prototypes (`string`, `number`) and external lib properties.
        if (!(oType.flags & (ts.TypeFlags.StringLike | ts.TypeFlags.NumberLike | ts.TypeFlags.BooleanLike))) {
          for (const prop of oType.getProperties()) {
            if (prop.getName().startsWith("__@")) continue;
            if (!prop.getDeclarations()?.some((d) => d.getSourceFile().fileName.startsWith("/"))) {
              continue;
            }
            const nProp = nType.getProperty(prop.getName());
            if (!nProp) continue;
            checkSignatures(
              `${target}.${prop.getName()}`,
              oldChecker.getTypeOfSymbol(prop).getCallSignatures(),
              newChecker.getTypeOfSymbol(nProp).getCallSignatures(),
            );
          }
        }
      }

      if (oldSym.flags & (ts.SymbolFlags.Interface | ts.SymbolFlags.Class)) {
        const oDecl = oldChecker.getDeclaredTypeOfSymbol(oldSym);
        const nDecl = newChecker.getDeclaredTypeOfSymbol(newSym);
        for (const prop of oDecl.getProperties()) {
          if (isPrivateOrProtectedProp(prop, isViewClass)) continue;
          const propName = prop.getName();
          if (propName.startsWith("__@")) continue;
          const nProp = nDecl.getProperty(propName);
          if (!nProp) {
            const key = `${target}:${propName}`;
            if (!reported.has(key)) {
              reported.add(key);
              failures.push({
                target,
                message: `property \`${propName}\` was removed (breaks callers/readers using \`.${propName}\`)`,
              });
            }
            continue;
          }
          const oPropType = oldChecker.getTypeOfSymbol(prop);
          const nPropType = newChecker.getTypeOfSymbol(nProp);
          const oSigs = oPropType.getCallSignatures();
          const nSigs = nPropType.getCallSignatures();
          if (oSigs.length > 0 && nSigs.length > 0) {
            checkSignatures(`${target}.${propName}`, oSigs, nSigs);
          } else {
            if (
              isPlainPropertyDecl(prop) &&
              isPlainPropertyDecl(nProp) &&
              !isReadonlyProperty(prop) &&
              isReadonlyProperty(nProp)
            ) {
              const key = `${target}:readonly:${propName}`;
              if (!reported.has(key)) {
                reported.add(key);
                failures.push({
                  target,
                  message: `property \`${propName}\` became readonly (breaks mods mutating \`.${propName}\`)`,
                });
              }
            }
            checkObjectPair(`${target}.${propName}`, oPropType, nPropType, "output", new Set());
          }
        }
      } else if (oldSym.flags & ts.SymbolFlags.TypeAlias) {
        const oAlias = oldChecker.getDeclaredTypeOfSymbol(oldSym);
        const nAlias = newChecker.getDeclaredTypeOfSymbol(newSym);
        checkObjectPair(target, oAlias, nAlias, "output", new Set());
      }

      if (oldSym.flags & (ts.SymbolFlags.ValueModule | ts.SymbolFlags.NamespaceModule)) {
        const oSub = oldChecker.getExportsOfModule(oldSym);
        const nSub = new Map(newChecker.getExportsOfModule(newSym).map((s) => [s.getName(), s]));
        walkModule(oSub, nSub, target);
      }
    }
  };

  for (const oldMod of oldChecker.getAmbientModules()) {
    const modName = oldMod.getName().replace(/^["']|["']$/g, "");
    const newMod = moduleSymbol(newChecker, modName);
    if (!newMod) continue;
    walkModule(
      oldChecker.getExportsOfModule(oldMod),
      new Map(newChecker.getExportsOfModule(newMod).map((s) => [s.getName(), s])),
      `module "${modName}"`,
    );
  }

  // Also walk top-level ambient globals (`fetch`, `ShellFetchOptions`,
  // `ShellFetchResponse`, `window`, `localStorage`, etc.).
  const collectGlobalSymbols = (prog: ts.Program, checker: ts.TypeChecker): Map<string, ts.Symbol> => {
    const globals = new Map<string, ts.Symbol>();
    for (const fileName of ["/gpui-kit.d.ts", "/herdr.d.ts"]) {
      const sf = prog.getSourceFile(fileName);
      if (!sf) continue;
      for (const stmt of sf.statements) {
        if (ts.isModuleDeclaration(stmt)) continue;
        if (ts.isVariableStatement(stmt)) {
          for (const decl of stmt.declarationList.declarations) {
            if (ts.isIdentifier(decl.name)) {
              const sym = checker.getSymbolAtLocation(decl.name);
              if (sym) globals.set(decl.name.text, sym);
            }
          }
        } else if (
          (ts.isFunctionDeclaration(stmt) ||
            ts.isClassDeclaration(stmt) ||
            ts.isInterfaceDeclaration(stmt) ||
            ts.isTypeAliasDeclaration(stmt)) &&
          stmt.name
        ) {
          const sym = checker.getSymbolAtLocation(stmt.name);
          if (sym) globals.set(stmt.name.text, sym);
        }
      }
    }
    return globals;
  };
  const oldGlobals = collectGlobalSymbols(oldProg, oldChecker);
  const newGlobals = collectGlobalSymbols(newProg, newChecker);
  walkModule([...oldGlobals.values()], newGlobals, "globals");
}

interface PolarityInfo {
  input: boolean;
  output: boolean;
}

/**
 * Recursively walks every exported value's type in OLD (through parameters,
 * returns, properties, array/Promise/generic type args, and union/intersection
 * branches) to classify every referenced named type as input-only (`Role`,
 * `Anchor`, `Mode`, `OverlaySpec`), output-only (`PaneInfo`, `Status`), or
 * bidirectional (`InputRange`, `CalendarDate`, `Placement` — which is both a
 * `DockArea` input and returned in `DockDrop.placement`).
 *
 * Known limit: polarity is derived from types reachable from value exports and
 * globals in `OLD`; an exported type never referenced by any value export or
 * global defaults to output checking (or input checking when callable, e.g.
 * `HandleLink`).
 */
function collectTypePolarities(
  oldProg: ts.Program,
  handles: Map<string, Set<string>>,
): Map<string, PolarityInfo> {
  const checker = oldProg.getTypeChecker();
  const result = new Map<string, PolarityInfo>();

  const isHandleName = (name: string): boolean => {
    for (const set of handles.values()) {
      if (set.has(name)) return true;
    }
    return false;
  };

  const record = (sym: ts.Symbol | undefined, polarity: 1 | -1) => {
    if (!sym) return;
    const decls = sym.getDeclarations();
    if (!decls || decls.every((d) => !d.getSourceFile().fileName.startsWith("/"))) return;
    const name = sym.getName();
    let entry = result.get(name);
    if (!entry) {
      entry = { input: false, output: false };
      result.set(name, entry);
    }
    if (polarity === -1) entry.input = true;
    else entry.output = true;
  };

  const visited = new Set<string>();
  let typeIdCounter = 0;
  const typeIds = new WeakMap<ts.Type, number>();
  const getTypeId = (t: ts.Type): number => {
    let id = typeIds.get(t);
    if (id === undefined) {
      id = ++typeIdCounter;
      typeIds.set(t, id);
    }
    return id;
  };

  const visitedSymbols = new Set<string>();
  const walkType = (t: ts.Type, polarity: 1 | -1, depth = 0) => {
    if (depth > 20) return;
    const key = `${getTypeId(t)}:${polarity}`;
    if (visited.has(key)) return;
    visited.add(key);

    const aliasSym = t.aliasSymbol;
    const sym = t.getSymbol();
    if (aliasSym) record(aliasSym, polarity);
    if (sym) record(sym, polarity);

    // For handle interfaces, even if referenced in parameter position, their own
    // methods are invoked by mods on handles Herdr provides (output polarity = +1).
    const effectivePolarity: 1 | -1 =
      sym && isHandleName(sym.getName()) ? 1 : polarity;

    if (t.isUnionOrIntersection()) {
      for (const sub of t.types) walkType(sub, effectivePolarity);
      return;
    }

    if (t.aliasTypeArguments) {
      for (const arg of t.aliasTypeArguments) walkType(arg, effectivePolarity);
    }
    const ref = t as ts.TypeReference;
    if (ref.typeArguments) {
      for (const arg of ref.typeArguments) walkType(arg, effectivePolarity);
    }

    const flip = (p: 1 | -1): 1 | -1 => (p === 1 ? -1 : 1);

    // Record type aliases referenced syntactically in a declaration's TypeNode
    // (TypeScript eagerly inlines single-literal aliases like `type Mode = "a"`,
    // erasing `aliasSymbol` on the resolved `ts.Type`).
    const visitedTypeNodeAliases = new Set<string>();
    const walkTypeNode = (node: ts.TypeNode | undefined, pol: 1 | -1) => {
      if (!node) return;
      if (ts.isTypeReferenceNode(node)) {
        const refSym = checker.getSymbolAtLocation(node.typeName);
        if (refSym) {
          const resolvedRef = resolveAliased(checker, refSym);
          record(resolvedRef, pol);
          const aliasKey = `${resolvedRef.getName()}:${pol}`;
          if ((resolvedRef.flags & ts.SymbolFlags.TypeAlias) && !visitedTypeNodeAliases.has(aliasKey)) {
            visitedTypeNodeAliases.add(aliasKey);
            for (const d of resolvedRef.getDeclarations() ?? []) {
              if (ts.isTypeAliasDeclaration(d)) walkTypeNode(d.type, pol);
            }
          }
        }
        if (node.typeArguments) {
          for (const arg of node.typeArguments) walkTypeNode(arg, pol);
        }
      } else if (ts.isFunctionTypeNode(node)) {
        for (const p of node.parameters) walkTypeNode(p.type, flip(pol));
        walkTypeNode(node.type, pol);
      } else {
        ts.forEachChild(node, (child) => {
          if (ts.isTypeNode(child)) walkTypeNode(child, pol);
        });
      }
    };

    const walkSig = (sig: ts.Signature) => {
      for (const p of sig.getParameters()) {
        if (p.getName() === "this") continue;
        for (const d of p.getDeclarations() ?? []) {
          if (ts.isParameter(d)) walkTypeNode(d.type, flip(effectivePolarity));
        }
        walkType(checker.getTypeOfSymbol(p), flip(effectivePolarity), depth + 1);
      }
      if (sig.declaration && "type" in sig.declaration && sig.declaration.type) {
        walkTypeNode(sig.declaration.type as ts.TypeNode, effectivePolarity);
      }
      walkType(sig.getReturnType(), effectivePolarity, depth + 1);
    };

    // Asking for signatures on each `Self extends Element` instantiates all
    // of NativeElement's thousands of members for each distinct Self. A type
    // parameter can't gain call or construct signatures its interface lacks.
    if (t.isTypeParameter()) {
      const base = checker.getBaseConstraintOfType(t);
      if (base?.isClassOrInterface() && !base.getCallSignatures().length && !base.getConstructSignatures().length) {
        return;
      }
    }
    for (const sig of t.getCallSignatures()) walkSig(sig);
    for (const sig of t.getConstructSignatures()) walkSig(sig);

    // Walk object/interface properties once per symbol+polarity (skipping built-in lib types).
    if (
      t.flags & ts.TypeFlags.Object &&
      sym &&
      sym.getDeclarations()?.some((d) => d.getSourceFile().fileName.startsWith("/"))
    ) {
      const symKey = `${sym.getName()}:${effectivePolarity}`;
      if (sym.getName() !== "__type") {
        if (visitedSymbols.has(symKey)) return;
        visitedSymbols.add(symKey);
      }
      const targetType =
        sym.flags & ts.SymbolFlags.Interface ? checker.getDeclaredTypeOfSymbol(sym) : t;
      for (const prop of targetType.getProperties()) {
        for (const d of prop.getDeclarations() ?? []) {
          if (ts.isPropertySignature(d) || ts.isPropertyDeclaration(d)) {
            walkTypeNode(d.type, effectivePolarity);
          }
        }
        walkType(checker.getTypeOfSymbol(prop), effectivePolarity, depth + 1);
      }
    }
  };

  for (const modSym of checker.getAmbientModules()) {
    for (const exp of checker.getExportsOfModule(modSym)) {
      const sym = resolveAliased(checker, exp);
      if (sym.flags & ts.SymbolFlags.Value) {
        walkType(checker.getTypeOfSymbol(sym), 1);
      }
    }
  }
  // Also walk top-level ambient globals (`window`, `fetch`, `console`, `localStorage`, ...).
  const kitSf = oldProg.getSourceFile("/gpui-kit.d.ts");
  if (kitSf) {
    for (const stmt of kitSf.statements) {
      if (ts.isModuleDeclaration(stmt)) continue;
      if (ts.isFunctionDeclaration(stmt) && stmt.name) {
        const s = checker.getSymbolAtLocation(stmt.name);
        if (s) walkType(checker.getTypeOfSymbol(s), 1);
      } else if (ts.isVariableStatement(stmt)) {
        for (const decl of stmt.declarationList.declarations) {
          if (ts.isIdentifier(decl.name)) {
            const s = checker.getSymbolAtLocation(decl.name);
            if (s) walkType(checker.getTypeOfSymbol(s), 1);
          }
        }
      }
    }
  }

  return result;
}

interface TypeParamMeta {
  name: string;
  constraintText: string | null;
  hasDefault: boolean;
}

function qualifyConstraintNode(
  node: ts.TypeNode,
  sf: ts.SourceFile,
  scopePrefix: string,
  scopeExports: ReadonlySet<string>,
  ownTypeParamNames: ReadonlySet<string>,
): string {
  const start = node.getStart(sf);
  const end = node.getEnd();
  const localEdits: TextEdit[] = [];
  const walk = (n: ts.Node) => {
    if (ts.isTypeReferenceNode(n) && ts.isIdentifier(n.typeName)) {
      const id = n.typeName.text;
      if (scopeExports.has(id) && !ownTypeParamNames.has(id)) {
        localEdits.push({
          start: n.typeName.getStart(sf),
          end: n.typeName.getEnd(),
          text: `${scopePrefix}.${id}`,
        });
      }
    }
    ts.forEachChild(n, walk);
  };
  walk(node);
  if (localEdits.length === 0) return node.getText(sf);
  localEdits.sort((a, b) => b.start - a.start);
  let text = sf.text.slice(start, end);
  for (const e of localEdits) {
    text = text.slice(0, e.start - start) + e.text + text.slice(e.end - start);
  }
  return text;
}

function getTypeParamsMeta(
  sym: ts.Symbol,
  _prog: ts.Program,
  scopePrefix?: string,
  scopeExports?: ReadonlySet<string>,
): TypeParamMeta[] {
  for (const decl of sym.getDeclarations() ?? []) {
    if (
      (ts.isInterfaceDeclaration(decl) ||
        ts.isTypeAliasDeclaration(decl) ||
        ts.isClassDeclaration(decl)) &&
      decl.typeParameters &&
      decl.typeParameters.length > 0
    ) {
      const sf = decl.getSourceFile();
      const ownNames = new Set(decl.typeParameters.map((tp) => tp.name.text));
      return decl.typeParameters.map((tp) => ({
        name: tp.name.text,
        constraintText: tp.constraint
          ? scopePrefix && scopeExports
            ? qualifyConstraintNode(tp.constraint, sf, scopePrefix, scopeExports, ownNames)
            : tp.constraint.getText(sf)
          : null,
        hasDefault: tp.default !== undefined,
      }));
    }
  }
  return [];
}

/**
 * Checks that `newKit` + `newHerdr` is valid TypeScript and backwards
 * compatible with `oldKit` + `oldHerdr` for every module, nested namespace,
 * global, export, handle/interface/class/View member, overload order (including
 * class and generic overloads), visibility modifier, generic constraints and
 * defaults (including handles), parameter count, optional input/output
 * properties, polymorphic `: this` chaining, and directional input/output types.
 *
 * Known gaps (by design of the TypeScript assignability check):
 * - `any` hides narrowing in both directions (`Props = Record<string, any>` ->
 *   `Record<string, unknown>`, `DockArea.load(state: any)` -> `string`,
 *   `herdr.props(): any` -> `unknown`).
 * - Adding a concrete (non-optional) method to `View` fails `_view_sub_` and
 *   cascades through `ViewClass` (optional hooks like `resize?()` pass); adding
 *   a concrete base method can collide with existing mod subclasses, so blessing
 *   is intentional, though the error message cascades.
 * - Multi-overload callables with multiple same-arity overloads skip per-param
 *   object-property pairing in `checkInputPropertyPreservation` (remaining
 *   covered by `emitOverloadProbes`).
 * - Complex self-referential or conditional-type generic overloads fall back to
 *   the main structural assignability probe.
 * - Standalone exported types never referenced by any value export or global
 *   default to output checking (or input checking when the type is callable,
 *   e.g. `HandleLink`).
 */
export function checkApiCompatibility(
  oldKit: string,
  oldHerdr: string,
  newKit: string,
  newHerdr: string,
): CompatReport {
  const failures: CompatFailure[] = [];

  // Step 1: Compile standalone OLD and NEW bundles (caching OLD across repeated
  // checks against the same baseline). Fail on any NEW TypeScript diagnostic
  // not already in OLD (catches deleted imports, bad syntax, etc.).
  const oldCached = getOrCreateOldCache(oldKit, oldHerdr);
  const oldProg = oldCached.prog;
  const oldDiags = oldCached.diags;
  const newProg = createStandaloneProgram(newKit, newHerdr, oldProg);
  const newDiags = collectBundleDiagnostics(newProg);
  for (const diag of newDiags) {
    if (!oldDiags.has(diag)) {
      failures.push({ target: "declaration validity", message: diag });
    }
  }
  if (failures.length > 0) {
    return { ok: false, failures };
  }

  // Step 2: Check class visibility regressions (public -> private/protected),
  // dropped parameters, and input/output/global optional-property preservation.
  const { handles, emptyHandles } = collectHandleInterfaces(oldProg, newProg);
  checkClassVisibilityRegressions(oldProg, newProg, failures);
  checkInputPropertyPreservation(oldProg, newProg, handles, failures);

  // Step 3 & 4: Collect deep type polarities and namespace OLD/NEW bundles
  // (caching OLD polarities & namespaced source when OLD and handle sets match).
  const handlesSig =
    [...handles.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([m, s]) => `${m}:${[...s].sort().join(",")}`)
      .join("|") +
    "::" +
    [...emptyHandles.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([m, s]) => `${m}:${[...s].sort().join(",")}`)
      .join("|");

  let polarities: Map<string, PolarityInfo>;
  let oldNs: NamespacedApi;
  if (
    cachedOldPrep &&
    cachedOldPrep.kit === oldKit &&
    cachedOldPrep.herdr === oldHerdr &&
    cachedOldPrep.handlesSig === handlesSig
  ) {
    polarities = cachedOldPrep.polarities;
    oldNs = cachedOldPrep.oldNs;
  } else {
    polarities = collectTypePolarities(oldProg, handles);
    oldNs = namespaceDeclarations(oldKit, oldHerdr, "__old__/", handles, emptyHandles);
    cachedOldPrep = { kit: oldKit, herdr: oldHerdr, handlesSig, polarities, oldNs };
  }
  const newNs = namespaceDeclarations(newKit, newHerdr, "__new__/", handles, emptyHandles);

  const inspectFiles = new Map<string, string>([
    ["/runtime-builtins.d.ts", RUNTIME_BUILTINS_DTS],
    ["/old.d.ts", oldNs.source],
    ["/new.d.ts", newNs.source],
  ]);
  const inspectProgram = ts.createProgram(
    ["/runtime-builtins.d.ts", "/old.d.ts", "/new.d.ts"],
    COMPILER_OPTIONS,
    createVirtualHost(inspectFiles),
  );
  const checker = inspectProgram.getTypeChecker();

  const modulesToCheck = [...oldNs.modules];
  if (oldNs.hasGlobals) modulesToCheck.push("__globals__");

  const probeLines: string[] = [];
  const lineTargets = new Map<number, string>();
  const addLine = (line: string, target?: string) => {
    probeLines.push(line);
    if (target) lineTargets.set(probeLines.length, target);
  };
  addLine(`type __CtorParams<T> = T extends abstract new (...args: infer P) => any ? P : never;`);

  let aliasCounter = 0;

  const checkScope = (
    modName: string,
    oldExports: readonly ts.Symbol[],
    newExportsMap: Map<string, ts.Symbol>,
    oldExprPrefix: string,
    newExprPrefix: string,
    displayPrefix: string,
    scopeId: string,
    isModuleRoot: boolean,
  ) => {
    const scopeExportNames = new Set(
      oldExports.map((e) => e.getName()).filter((n) => !n.startsWith("__OldHandle_")),
    );
    for (const oldExp of oldExports) {
      const expName = oldExp.getName();
      if (expName.startsWith("__OldHandle_")) {
        // Synthetic handle interface body generated for `OLD`; probed directly below.
        const handleName = expName.slice("__OldHandle_".length);
        const target = `${displayPrefix} > ${handleName}`;
        const safe = `${scopeId}_h_${identSafe(handleName)}`;
        const oldSym = resolveAliased(checker, oldExp);
        const newHandleExp = newExportsMap.get(handleName);
        if (!newHandleExp) continue;
        const newHandleSym = resolveAliased(checker, newHandleExp);
        const oldTp = getTypeParamsMeta(oldSym, inspectProgram, oldExprPrefix, scopeExportNames);
        const newTp = getTypeParamsMeta(newHandleSym, inspectProgram, newExprPrefix, scopeExportNames);
        if (oldTp.length === 0 && newTp.length === 0) {
          addLine(
            `const _h_${safe}: ${oldExprPrefix}.${expName} = null as unknown as ${newExprPrefix}.${handleName}; void _h_${safe};`,
            target,
          );
        } else {
          checkGenericTypeParams(
            target,
            oldTp,
            newTp,
            oldExprPrefix,
            newExprPrefix,
            expName,
            handleName,
            safe,
            "output",
            failures,
            addLine,
          );
        }
        continue;
      }

      const target = `${displayPrefix} > ${expName}`;
      const newExp = newExportsMap.get(expName);
      if (!newExp) {
        failures.push({ target, message: `export \`${expName}\` was removed or renamed` });
        continue;
      }

      const oldResolved = resolveAliased(checker, oldExp);
      const newResolved = resolveAliased(checker, newExp);
      const oldIsValue = Boolean(oldResolved.flags & ts.SymbolFlags.Value);
      const newIsValue = Boolean(newResolved.flags & ts.SymbolFlags.Value);
      const oldIsType = Boolean(oldResolved.flags & ts.SymbolFlags.Type);
      const newIsType = Boolean(newResolved.flags & ts.SymbolFlags.Type);
      const oldIsNamespace = Boolean(
        oldResolved.flags & (ts.SymbolFlags.ValueModule | ts.SymbolFlags.NamespaceModule),
      );
      const newIsNamespace = Boolean(
        newResolved.flags & (ts.SymbolFlags.ValueModule | ts.SymbolFlags.NamespaceModule),
      );

      if (oldIsValue && !newIsValue) {
        failures.push({ target, message: `value export \`${expName}\` is no longer a runtime value` });
        continue;
      }
      if (oldIsType && !newIsType) {
        failures.push({ target, message: `type export \`${expName}\` is no longer a type` });
        continue;
      }

      const safeExp = `${scopeId}_${identSafe(expName)}`;
      const isViewClass = oldResolved.getName() === "View" && Boolean(oldResolved.flags & ts.SymbolFlags.Class);

      // 1. Value exports (functions, consts, classes, vars, default)
      if (oldIsValue) {
        const oldValType = checker.getTypeOfSymbol(oldResolved);
        const newValType = checker.getTypeOfSymbol(newResolved);
        const oldIsTypeOnlyExport = (oldExp.getDeclarations() ?? []).some(
          (d) =>
            (ts.isExportSpecifier(d) && (d.isTypeOnly || d.parent.parent.isTypeOnly)) ||
            (ts.isExportDeclaration(d) && d.isTypeOnly),
        );

        if (expName === "default" && isModuleRoot) {
          addLine(`import OldDef_${scopeId} from ${JSON.stringify(`__old__/${modName}`)};`);
          addLine(`import NewDef_${scopeId} from ${JSON.stringify(`__new__/${modName}`)};`);
          addLine(
            `const _def_${scopeId}: typeof OldDef_${scopeId} = ${oldIsTypeOnlyExport ? `null as unknown as typeof NewDef_${scopeId}` : `NewDef_${scopeId}`}; void _def_${scopeId};`,
            target,
          );
        } else if (!isViewClass) {
          // Use value-position reference (`New.X`) when OLD exported a runtime
          // value so changing `export *` -> `export type *` fails with TS2339.
          addLine(
            `const _val_${safeExp}: typeof ${oldExprPrefix}.${expName} = ${oldIsTypeOnlyExport ? `null as unknown as typeof ${newExprPrefix}.${expName}` : `${newExprPrefix}.${expName}`}; void _val_${safeExp};`,
            target,
          );
        } else if (!oldIsTypeOnlyExport) {
          addLine(`void ${newExprPrefix}.${expName};`, target);
        }

        // Classes: check instance contract + constructors + instance/static overloads.
        if (oldResolved.flags & ts.SymbolFlags.Class) {
          const oldTp = getTypeParamsMeta(oldResolved, inspectProgram, oldExprPrefix, scopeExportNames);
          const newTp = getTypeParamsMeta(newResolved, inspectProgram, newExprPrefix, scopeExportNames);
          checkGenericTypeParams(target, oldTp, newTp, oldExprPrefix, newExprPrefix, expName, expName, safeExp, "output", failures, addLine);

          if (isViewClass) {
            // Mods subclass `View`: hooks are rewritten to strict function-typed
            // properties so `_view_sub_` checks hook parameters as outputs Herdr
            // hands to mods (`New.Param <: Old.Param`) and hook returns as inputs
            // mods hand back (`Old.Return <: New.Return`). `_view_api_` checks
            // non-hook members only so widening `render` return stays valid.
            addLine(
              `const _view_sub_${safeExp}: ${newExprPrefix}.View = null as unknown as ${oldExprPrefix}.View; void _view_sub_${safeExp};`,
              target,
            );
            addLine(
              `const _view_api_${safeExp}: Omit<${oldExprPrefix}.View, "init" | "update" | "close" | "render"> = null as unknown as Omit<${newExprPrefix}.View, "init" | "update" | "close" | "render">; void _view_api_${safeExp};`,
              target,
            );
            addLine(
              `const _view_ctor_${safeExp}: (...args: __CtorParams<typeof ${oldExprPrefix}.View>) => void = null as unknown as (...args: __CtorParams<typeof ${newExprPrefix}.View>) => void; void _view_ctor_${safeExp};`,
              `${target} (constructor)`,
            );
          } else if (oldTp.length === 0) {
            addLine(
              `const _inst_${safeExp}: ${oldExprPrefix}.${expName} = null as unknown as ${newExprPrefix}.${expName}; void _inst_${safeExp};`,
              target,
            );
          }

          // Constructor overloads
          emitOverloadProbes(
            checker,
            oldValType.getConstructSignatures(),
            newValType.getConstructSignatures(),
            `new (null as unknown as typeof ${oldExprPrefix}.${expName})`,
            `new (null as unknown as typeof ${newExprPrefix}.${expName})`,
            `${safeExp}_ctor`,
            `${target} (constructor)`,
            addLine,
            true,
          );

          // Static method overloads on class
          for (const prop of oldValType.getProperties()) {
            const pName = prop.getName();
            if (pName === "prototype") continue;
            const nProp = newValType.getProperty(pName);
            if (!nProp) continue;
            emitOverloadProbes(
              checker,
              checker.getTypeOfSymbol(prop).getCallSignatures(),
              checker.getTypeOfSymbol(nProp).getCallSignatures(),
              `(null as unknown as typeof ${oldExprPrefix}.${expName}).${pName}`,
              `(null as unknown as typeof ${newExprPrefix}.${expName}).${pName}`,
              `${safeExp}_static_${identSafe(pName)}`,
              `${target}.${pName}`,
              addLine,
            );
          }

          // Instance method overloads on class
          const oldInstType = checker.getDeclaredTypeOfSymbol(oldResolved);
          const newInstType = checker.getDeclaredTypeOfSymbol(newResolved);
          const instArgs = oldTp.length > 0 ? `<${oldTp.map((tp) => tp.constraintText ?? "unknown").join(", ")}>` : "";
          for (const prop of oldInstType.getProperties()) {
            const mName = prop.getName();
            const nProp = newInstType.getProperty(mName);
            if (!nProp) continue;
            emitOverloadProbes(
              checker,
              checker.getTypeOfSymbol(prop).getCallSignatures(),
              checker.getTypeOfSymbol(nProp).getCallSignatures(),
              `(null as unknown as ${oldExprPrefix}.${expName}${instArgs}).${mName}`,
              `(null as unknown as ${newExprPrefix}.${expName}${instArgs}).${mName}`,
              `${safeExp}_inst_${identSafe(mName)}`,
              `${target}.${mName}`,
              addLine,
            );
          }
        } else if (expName !== "default") {
          // Function overloads
          emitOverloadProbes(
            checker,
            oldValType.getCallSignatures(),
            newValType.getCallSignatures(),
            `${oldExprPrefix}.${expName}`,
            `${newExprPrefix}.${expName}`,
            safeExp,
            target,
            addLine,
          );
        }
      }

      // 2. Recursively check nested namespaces (including type-only namespaces!)
      if (oldIsNamespace) {
        if (!newIsNamespace) {
          failures.push({ target, message: `namespace \`${expName}\` was removed` });
        } else {
          const oldSub = checker.getExportsOfModule(oldResolved);
          const newSub = new Map(
            checker.getExportsOfModule(newResolved).map((s) => [s.getName(), s]),
          );
          checkScope(
            modName,
            oldSub,
            newSub,
            `${oldExprPrefix}.${expName}`,
            `${newExprPrefix}.${expName}`,
            target,
            `${safeExp}_ns`,
            false,
          );
        }
      }

      // 3. Exported non-class types & interfaces (generics, overloads, directional polarity)
      if (oldIsType && !(oldResolved.flags & ts.SymbolFlags.Class) && expName !== "default") {
        const isHandle = Boolean(handles.get(modName)?.has(expName));
        const oldDeclType = checker.getDeclaredTypeOfSymbol(oldResolved);
        const newDeclType = checker.getDeclaredTypeOfSymbol(newResolved);

        // Method overload-order probes on interfaces (including handle interfaces)
        const oldMethodOwner = isHandle
          ? `${oldExprPrefix}.__OldHandle_${expName}`
          : `${oldExprPrefix}.${expName}`;
        const oldTp = getTypeParamsMeta(oldResolved, inspectProgram, oldExprPrefix, scopeExportNames);
        const newTp = getTypeParamsMeta(newResolved, inspectProgram, newExprPrefix, scopeExportNames);
        const instArgs =
          oldTp.length > 0
            ? `<${oldTp.map((tp) => tp.constraintText ?? "unknown").join(", ")}>`
            : "";

        const oldCheckSym = isHandle
          ? oldExports.find((e) => e.getName() === `__OldHandle_${expName}`)
          : oldExp;
        const oldInterfaceType = oldCheckSym
          ? checker.getDeclaredTypeOfSymbol(resolveAliased(checker, oldCheckSym))
          : oldDeclType;
        for (const prop of oldInterfaceType.getProperties()) {
          const mName = prop.getName();
          const nProp = newDeclType.getProperty(mName);
          if (!nProp) continue;
          emitOverloadProbes(
            checker,
            checker.getTypeOfSymbol(prop).getCallSignatures(),
            checker.getTypeOfSymbol(nProp).getCallSignatures(),
            `(null as unknown as ${oldMethodOwner}${instArgs}).${mName}`,
            `(null as unknown as ${newExprPrefix}.${expName}${instArgs}).${mName}`,
            `${safeExp}_m_${identSafe(mName)}`,
            `${target}.${mName}`,
            addLine,
          );
        }

        if (isHandle) {
          // Handle body already probed via `__OldHandle_<name>` above.
          continue;
        }

        const pol = polarities.get(expName);
        const isCallableType = oldDeclType.getCallSignatures().length > 0;
        let direction: "input" | "output" | "both";
        if (pol) {
          if (pol.input && pol.output) direction = "both";
          else if (pol.input) direction = "input";
          else direction = "output";
        } else {
          // Standalone exported type not referenced by any value export:
          // callable contracts (e.g. `HandleLink`) are implemented by mods (input),
          // standalone data types default to output.
          direction = isCallableType ? "input" : "output";
        }

        if (oldTp.length > 0 || newTp.length > 0) {
          checkGenericTypeParams(
            target,
            oldTp,
            newTp,
            oldExprPrefix,
            newExprPrefix,
            expName,
            expName,
            safeExp,
            direction,
            failures,
            addLine,
          );
        } else {
          if (direction === "input" || direction === "both") {
            addLine(
              `const _in_${safeExp}: ${newExprPrefix}.${expName} = null as unknown as ${oldExprPrefix}.${expName}; void _in_${safeExp};`,
              target,
            );
          }
          if (direction === "output" || direction === "both") {
            addLine(
              `const _out_${safeExp}: ${oldExprPrefix}.${expName} = null as unknown as ${newExprPrefix}.${expName}; void _out_${safeExp};`,
              target,
            );
          }
        }
      }
    }
  };

  for (const modName of modulesToCheck) {
    const displayMod = modName === "__globals__" ? "globals" : `module "${modName}"`;
    const oldSym = moduleSymbol(checker, `__old__/${modName}`);
    const newSym = moduleSymbol(checker, `__new__/${modName}`);

    if (!oldSym) continue;
    if (!newSym) {
      failures.push({ target: displayMod, message: `${displayMod} was removed` });
      continue;
    }

    const oldExports = checker.getExportsOfModule(oldSym);
    const newExportsMap = new Map(
      checker.getExportsOfModule(newSym).map((s) => [s.getName(), s]),
    );

    const id = `${identSafe(modName)}_${aliasCounter++}`;
    const oldAlias = `Old_${id}`;
    const newAlias = `New_${id}`;
    addLine(`import * as ${oldAlias} from ${JSON.stringify(`__old__/${modName}`)};`);
    addLine(`import * as ${newAlias} from ${JSON.stringify(`__new__/${modName}`)};`);

    checkScope(modName, oldExports, newExportsMap, oldAlias, newAlias, displayMod, id, true);
  }

  // Step 5: Compile `probe.ts` alongside `old.d.ts` and `new.d.ts` (reusing
  // `inspectProgram` so TypeScript skips re-parsing unchanged `.d.ts` files).
  const probeSource = probeLines.join("\n") + "\n";
  const checkFiles = new Map<string, string>([
    ["/runtime-builtins.d.ts", RUNTIME_BUILTINS_DTS],
    ["/old.d.ts", oldNs.source],
    ["/new.d.ts", newNs.source],
    ["/probe.ts", probeSource],
  ]);
  const checkProgram = ts.createProgram(
    ["/runtime-builtins.d.ts", "/old.d.ts", "/new.d.ts", "/probe.ts"],
    COMPILER_OPTIONS,
    createVirtualHost(checkFiles),
    inspectProgram,
  );
  const probeSf = checkProgram.getSourceFile("/probe.ts")!;
  for (const diag of ts.getPreEmitDiagnostics(checkProgram, probeSf)) {
    const line =
      diag.start !== undefined
        ? probeSf.getLineAndCharacterOfPosition(diag.start).line + 1
        : 0;
    const target = lineTargets.get(line) ?? `probe.ts:${line}`;
    failures.push({
      target,
      message: formatDiagnostic(diag),
    });
  }

  return { ok: failures.length === 0, failures };
}

function checkGenericTypeParams(
  target: string,
  oldTp: TypeParamMeta[],
  newTp: TypeParamMeta[],
  oldExprPrefix: string,
  newExprPrefix: string,
  oldTypeName: string,
  newTypeName: string,
  safeExp: string,
  direction: "input" | "output" | "both",
  failures: CompatFailure[],
  addLine: (line: string, target?: string) => void,
) {
  if (oldTp.length === 0 && newTp.length === 0) return;

  const oldMinReq = oldTp.filter((p) => !p.hasDefault).length;
  const newMinReq = newTp.filter((p) => !p.hasDefault).length;
  if (newMinReq > oldMinReq) {
    failures.push({
      target,
      message: `generic \`${newTypeName}\` now requires ${newMinReq} type argument(s) (was ${oldMinReq})`,
    });
    return;
  }
  if (newTp.length < oldTp.length) {
    failures.push({
      target,
      message: `generic \`${newTypeName}\` now accepts at most ${newTp.length} type argument(s) (was ${oldTp.length})`,
    });
    return;
  }

  // Generic body + constraint check using OLD's own type parameters (no `any`!).
  // If NEW tightened a constraint (`<T>` -> `<T extends string>`), instantiating
  // `New.X<T>` inside `<T>(...)` fails immediately with TS2344.
  const tpDecls = oldTp
    .map((tp) => (tp.constraintText ? `${tp.name} extends ${tp.constraintText}` : tp.name))
    .join(", ");
  const tpArgs = oldTp.map((tp) => tp.name).join(", ");
  const oldRef = oldTp.length > 0 ? `${oldExprPrefix}.${oldTypeName}<${tpArgs}>` : `${oldExprPrefix}.${oldTypeName}`;
  const newRef = oldTp.length > 0 ? `${newExprPrefix}.${newTypeName}<${tpArgs}>` : `${newExprPrefix}.${newTypeName}`;

  if (direction === "input" || direction === "both") {
    addLine(
      `const _gen_in_${safeExp}: <${tpDecls}>(x: ${oldRef}) => ${newRef} = (x) => x; void _gen_in_${safeExp};`,
      target,
    );
  }
  if (direction === "output" || direction === "both") {
    addLine(
      `const _gen_out_${safeExp}: <${tpDecls}>(x: ${newRef}) => ${oldRef} = (x) => x; void _gen_out_${safeExp};`,
      target,
    );
  }

  // Default type-argument checks: for every omitted-argument arity valid in OLD,
  // verify OLD and NEW remain compatible when callers omit defaulted type args.
  for (let k = oldMinReq; k < oldTp.length; k++) {
    const partialDecls = oldTp
      .slice(0, k)
      .map((tp) => (tp.constraintText ? `${tp.name} extends ${tp.constraintText}` : tp.name))
      .join(", ");
    const partialArgs = k > 0 ? `<${oldTp.slice(0, k).map((tp) => tp.name).join(", ")}>` : "";
    const genPrefix = k > 0 ? `<${partialDecls}>` : "";
    if (direction === "input" || direction === "both") {
      addLine(
        `const _gendef_in_${safeExp}_${k}: ${genPrefix}(x: ${oldExprPrefix}.${oldTypeName}${partialArgs}) => ${newExprPrefix}.${newTypeName}${partialArgs} = (x) => x; void _gendef_in_${safeExp}_${k};`,
        `${target} (default type args)`,
      );
    }
    if (direction === "output" || direction === "both") {
      addLine(
        `const _gendef_out_${safeExp}_${k}: ${genPrefix}(x: ${newExprPrefix}.${newTypeName}${partialArgs}) => ${oldExprPrefix}.${oldTypeName}${partialArgs} = (x) => x; void _gendef_out_${safeExp}_${k};`,
        `${target} (default type args)`,
      );
    }
  }
}

/**
 * Emits per-overload probes for functions, class methods (instance/static), and
 * constructors so reordering or removing an overload fails.
 *
 * Known limit: generic overloads substitute type parameters with their
 * constraint (or `unknown` if unconstrained); complex self-referential or
 * conditional-type overloads fall back to the main assignability probe.
 */
function emitOverloadProbes(
  checker: ts.TypeChecker,
  oldSigs: readonly ts.Signature[],
  newSigs: readonly ts.Signature[],
  oldExpr: string,
  newExpr: string,
  safeBase: string,
  target: string,
  addLine: (line: string, target?: string) => void,
  isConstructor = false,
) {
  if (oldSigs.length < 2 && newSigs.length < 2) return;

  const candidateSigs: readonly ts.Signature[] = [...oldSigs, ...newSigs];
  const seenArgLists = new Set<string>();

  const instantiateParamType = (sig: ts.Signature, pType: ts.Type): string => {
    let typeStr = checker.typeToString(
      pType,
      undefined,
      ts.TypeFormatFlags.NoTruncation | ts.TypeFormatFlags.UseFullyQualifiedType,
    );
    // Substitute generic overload type parameters with their constraints (or `unknown`)
    // so generic overload reordering (e.g. `<T extends string>` vs `<T extends "a" | "b">`)
    // is probed with concrete argument types.
    if (sig.typeParameters && sig.typeParameters.length > 0) {
      for (const tp of sig.typeParameters) {
        const tpName = tp.getSymbol()?.getName();
        if (!tpName) continue;
        const constraint = tp.getConstraint();
        const replacement = constraint
          ? checker.typeToString(
              constraint,
              undefined,
              ts.TypeFormatFlags.NoTruncation | ts.TypeFormatFlags.UseFullyQualifiedType,
            )
          : "unknown";
        typeStr = typeStr.replace(new RegExp(`\\b${tpName}\\b`, "g"), `(${replacement})`);
      }
    }
    return typeStr.replaceAll("__new__/", "__old__/");
  };

  candidateSigs.forEach((sig, idx) => {
    const params = sig.getParameters().filter((p) => p.getName() !== "this");
    const argExprs: string[] = [];
    for (const p of params) {
      const pDecl = p.valueDeclaration;
      if (pDecl && ts.isParameter(pDecl) && pDecl.dotDotDotToken) {
        return;
      }
      const pType = checker.getTypeOfSymbol(p);
      const concrete = instantiateParamType(sig, pType);
      argExprs.push(`(null as unknown as ${concrete})`);
    }
    const callArgs = argExprs.join(", ");
    if (seenArgLists.has(callArgs)) return;
    seenArgLists.add(callArgs);

    // For signatures coming from NEW, only probe if OLD also accepts that arity
    // and argument shape (skip genuinely new overloads that OLD never accepted).
    if (idx >= oldSigs.length) {
      const oldMatches = oldSigs.some((os) => {
        const op = os.getParameters().filter((p) => p.getName() !== "this");
        const minReq = op.filter(
          (p) =>
            !(
              p.valueDeclaration &&
              ts.isParameter(p.valueDeclaration) &&
              (p.valueDeclaration.questionToken || p.valueDeclaration.dotDotDotToken)
            ),
        ).length;
        if (params.length < minReq || params.length > op.length) return false;
        return params.every((p, i) => {
          const pType = checker.getTypeOfSymbol(p);
          const oType = checker.getTypeOfSymbol(op[i]);
          const pConc = pType.isTypeParameter() ? (pType.getConstraint() ?? pType) : pType;
          const oConc = oType.isTypeParameter() ? (oType.getConstraint() ?? oType) : oType;
          return checker.isTypeAssignableTo(pConc, oConc);
        });
      });
      if (!oldMatches) return;
    }

    if (isConstructor) {
      addLine(`const _ov_old_${safeBase}_${idx} = ${oldExpr}(${callArgs});`);
      addLine(
        `const _ov_new_${safeBase}_${idx}: typeof _ov_old_${safeBase}_${idx} = ${newExpr}(${callArgs}); void _ov_new_${safeBase}_${idx};`,
        `${target} (overload #${idx + 1})`,
      );
    } else {
      const oldCallee = oldExpr.startsWith("(") ? oldExpr : `(null as unknown as typeof ${oldExpr})`;
      const newCallee = newExpr.startsWith("(") ? newExpr : `(null as unknown as typeof ${newExpr})`;
      addLine(`const _ov_old_${safeBase}_${idx} = ${oldCallee}(${callArgs});`);
      addLine(
        `const _ov_new_${safeBase}_${idx}: typeof _ov_old_${safeBase}_${idx} = ${newCallee}(${callArgs}); void _ov_new_${safeBase}_${idx};`,
        `${target} (overload #${idx + 1})`,
      );
    }
  });
}

// ---------------------------------------------------------------------------
// Kitchen-sink TypeScript-resolved coverage guard
// ---------------------------------------------------------------------------

/**
 * Rule for automatic API inventory:
 * - Every exported runtime value (`function`, `const`, `class`, `var`, plus
 *   `export default` values) in every declared module of `api/gpui-kit.d.ts`
 *   (except the `"gpui"` alias) and `api/herdr.d.ts`, plus every global runtime
 *   declaration (`window`, `console`, `fetch`, `localStorage`, `sessionStorage`,
 *   `process`).
 * - Every static method or constructor on exported classes and object-typed
 *   `const` exports (including `.new` on `ComponentType`/`PartType`).
 * - Every method (and readonly value property like `Storage.length`) on EVERY
 *   exported interface, class, or object type alias that has methods, EXCEPT:
 *   1. CSS/Tailwind style methods on `NativeElement` (everything after the
 *      `// Style methods that take an argument.` marker comment in `gpui-kit.d.ts`).
 *      All non-style methods on `NativeElement` ARE required.
 *   2. The four subclass-overridden lifecycle hooks on abstract `gpui-kit::View`
 *      (`init`, `update`, `close`, `render`); any other method added to `View`
 *      IS required.
 *
 * Note: This guard checks statically resolved calls/reads via the TypeScript
 * compiler (receiver-accurate), which ensures new APIs cannot land unreferenced
 * or type-broken. Runtime execution of the fixture (render, events, async herdr
 * chain, close) is verified separately by `tests/kitchen_sink.rs`.
 */
export interface CoverageReport {
  total: number;
  covered: number;
  allowlisted: number;
  uncovered: string[];
  staleAllowlist: string[];
  typeErrors: string[];
}

const VIEW_LIFECYCLE_HOOKS = new Set(["init", "update", "close", "render"]);

export function checkKitchenSinkCoverage(
  kitDts: string,
  herdrDts: string,
  fixturePath: string,
  allowlist: ReadonlyMap<string, string>,
): CoverageReport {
  return checkKitchenSinkCoverageSource(
    kitDts,
    herdrDts,
    readFileSync(fixturePath, "utf8"),
    allowlist,
  );
}

/**
 * Static, receiver-accurate API coverage guard via the TypeScript compiler.
 * Verifies the kitchen-sink fixture type-checks (`checkJs: true`) and references
 * every non-style API symbol on its actual declaring receiver. Runtime execution
 * (zero shell warnings, real event payloads, async completion, all 49 `herdr`
 * functions) is enforced separately in `tests/kitchen_sink.rs`.
 */
export function checkKitchenSinkCoverageSource(
  kitDts: string,
  herdrDts: string,
  fixtureSource: string,
  allowlist: ReadonlyMap<string, string>,
): CoverageReport {
  const normalizedKit = kitDts.replace(/\r\n/g, "\n");
  const styleMarkerOffset = normalizedKit.indexOf("// Style methods that take an argument.");
  if (styleMarkerOffset < 0) {
    throw new Error("Could not find style-methods marker comment in api/gpui-kit.d.ts");
  }

  const files = new Map<string, string>([
    ["/runtime-builtins.d.ts", RUNTIME_BUILTINS_DTS],
    ["/gpui-kit.d.ts", normalizedKit],
    ["/herdr.d.ts", wrapHerdrModule(herdrDts)],
    ["/fixture.js", fixtureSource],
  ]);

  // Match `typings.rs`'s `EDITOR_CONFIG` (`checkJs: true`, `strict: true`,
  // `strictNullChecks: false`) so `main.js` is checked the same way a mod is.
  const program = ts.createProgram(
    ["/runtime-builtins.d.ts", "/gpui-kit.d.ts", "/herdr.d.ts", "/fixture.js"],
    {
      ...COMPILER_OPTIONS,
      allowJs: true,
      checkJs: true,
      strictNullChecks: false,
    },
    createVirtualHost(files),
  );
  const checker = program.getTypeChecker();
  const kitSf = program.getSourceFile("/gpui-kit.d.ts")!;
  const fixtureSf = program.getSourceFile("/fixture.js")!;

  const typeErrors = ts.getPreEmitDiagnostics(program, fixtureSf).map((d) => {
    const pos = d.start !== undefined ? fixtureSf.getLineAndCharacterOfPosition(d.start) : null;
    const loc = pos ? `main.js:${pos.line + 1}:${pos.character + 1}` : "main.js";
    return `${loc}: ${formatDiagnostic(d)}`;
  });

  const required = new Set<string>();
  const symbolToKeys = new Map<ts.Symbol, Set<string>>();
  const register = (key: string, sym?: ts.Symbol) => {
    required.add(key);
    if (!sym) return;
    let set = symbolToKeys.get(sym);
    if (!set) {
      set = new Set();
      symbolToKeys.set(sym, set);
    }
    set.add(key);
  };

  // Globals declared at top level of gpui-kit.d.ts
  for (const stmt of kitSf.statements) {
    if (ts.isModuleDeclaration(stmt)) continue;
    if (ts.isFunctionDeclaration(stmt) && stmt.name) {
      register(`global::${stmt.name.text}`, checker.getSymbolAtLocation(stmt.name));
    } else if (ts.isVariableStatement(stmt)) {
      for (const decl of stmt.declarationList.declarations) {
        if (ts.isIdentifier(decl.name)) {
          register(`global::${decl.name.text}`, checker.getSymbolAtLocation(decl.name));
        }
      }
    } else if (ts.isInterfaceDeclaration(stmt)) {
      const ifaceName = stmt.name.text;
      const ifaceSym = checker.getSymbolAtLocation(stmt.name);
      if (!ifaceSym) continue;
      const ifaceType = checker.getDeclaredTypeOfSymbol(ifaceSym);
      const hasMethods = ifaceType
        .getProperties()
        .some((p) => checker.getTypeOfSymbol(p).getCallSignatures().length > 0);
      if (hasMethods) {
        for (const prop of ifaceType.getProperties()) {
          const declaredOnThis = prop.getDeclarations()?.some((d) => d.parent === stmt);
          if (declaredOnThis) {
            register(`global::${ifaceName}.${prop.getName()}`, prop);
          }
        }
      }
    }
  }

  // Declared modules (gpui-kit, gpui-base, gpui-fps, herdr, buffer, path, ...)
  for (const modSym of checker.getAmbientModules()) {
    const rawName = modSym.getName();
    const modName = rawName.replace(/^["']|["']$/g, "");
    if (modName === "gpui") continue; // Compatibility alias for gpui-kit.

    for (const exp of checker.getExportsOfModule(modSym)) {
      const expName = exp.getName();
      const resolved = resolveAliased(checker, exp);

      // Default exports (including `export default function ping(): void` and `export default net`)
      if (expName === "default") {
        register(`${modName}::default`, exp);
        if (resolved !== exp) register(`${modName}::default`, resolved);
        continue;
      }

      // Exported runtime values
      if (resolved.flags & ts.SymbolFlags.Value) {
        register(`${modName}::${expName}`, resolved);
        if (resolved !== exp) register(`${modName}::${expName}`, exp);

        const valType = checker.getTypeOfSymbol(resolved);
        if (resolved.flags & ts.SymbolFlags.Class) {
          for (const prop of valType.getProperties()) {
            const pName = prop.getName();
            if (pName === "prototype") continue;
            const declaredOnThis = prop.getDeclarations()?.some(
              (d) =>
                d.getSourceFile().fileName.startsWith("/") &&
                ts.isClassDeclaration(d.parent) &&
                d.parent.name?.text === expName,
            );
            if (declaredOnThis) {
              register(`${modName}::${expName}.${pName}`, prop);
            }
          }
        } else if (
          valType.getCallSignatures().length === 0 &&
          valType.getProperties().length > 0 &&
          !(valType.flags & ts.TypeFlags.StringLike) &&
          !(valType.flags & ts.TypeFlags.NumberLike) &&
          !(valType.flags & ts.TypeFlags.BooleanLike)
        ) {
          for (const prop of valType.getProperties()) {
            const pName = prop.getName();
            if (prop.getDeclarations()?.some((d) => d.getSourceFile().fileName.startsWith("/"))) {
              register(`${modName}::${expName}.${pName}`);
            }
          }
        }
      }

      // Interfaces, classes, and object type aliases with methods (automatic collection!)
      const isFactoryHelper =
        (modName === "gpui-base" && (expName === "ComponentType" || expName === "PartType")) ||
        (modName === "websocket" && expName === "WebSocketType");
      if (isFactoryHelper) continue;

      if (resolved.flags & (ts.SymbolFlags.Interface | ts.SymbolFlags.Class)) {
        const declType = checker.getDeclaredTypeOfSymbol(resolved);
        const ownProps = declType.getProperties().filter((p) =>
          p.getDeclarations()?.some((d) => {
            const sf = d.getSourceFile();
            if (!sf.fileName.startsWith("/")) return false;
            if (modName === "gpui-kit" && expName === "NativeElement" && sf === kitSf) {
              return d.getStart(kitSf) < styleMarkerOffset;
            }
            return true;
          }),
        );
        const hasMethods = ownProps.some(
          (p) => checker.getTypeOfSymbol(p).getCallSignatures().length > 0,
        );
        if (hasMethods) {
          for (const prop of ownProps) {
            const pName = prop.getName();
            // On abstract `View`, exempt only the four subclass-overridden lifecycle hooks;
            // any new method added to `View` is tracked and required.
            if (modName === "gpui-kit" && expName === "View" && VIEW_LIFECYCLE_HOOKS.has(pName)) {
              continue;
            }
            const declaredOnThis = prop.getDeclarations()?.some((d) => {
              const parent = d.parent;
              return (
                (ts.isInterfaceDeclaration(parent) || ts.isClassDeclaration(parent)) &&
                parent.name?.text === expName
              );
            });
            if (!declaredOnThis) continue;
            register(`${modName}::${expName}.${pName}`, prop);
          }
        }
      } else if (resolved.flags & ts.SymbolFlags.TypeAlias) {
        // Anonymous object type aliases with methods (e.g. `export type NewState = { ping(): void }`),
        // skipping pure re-aliases to already-tracked interfaces like `export type Element = NativeElement`.
        const aliasType = checker.getDeclaredTypeOfSymbol(resolved);
        if (
          aliasType.flags & ts.TypeFlags.Object &&
          aliasType.getSymbol()?.getName() === "__type"
        ) {
          const ownProps = aliasType.getProperties().filter((p) =>
            p.getDeclarations()?.some((d) => d.getSourceFile().fileName.startsWith("/")),
          );
          const hasMethods = ownProps.some(
            (p) => checker.getTypeOfSymbol(p).getCallSignatures().length > 0,
          );
          if (hasMethods) {
            for (const prop of ownProps) {
              register(`${modName}::${expName}.${prop.getName()}`, prop);
            }
          }
        }
      }
    }
  }

  // Walk `fixture.js` AST and record resolved calls/reads by receiver symbol.
  const covered = new Set<string>();
  // Map local default-import identifier -> module name so `path.join(...)` or
  // `ping()` on a default import marks `<mod>::default` as covered.
  const defaultImportModules = new Map<ts.Symbol, string>();
  for (const stmt of fixtureSf.statements) {
    if (
      ts.isImportDeclaration(stmt) &&
      ts.isStringLiteral(stmt.moduleSpecifier) &&
      stmt.importClause?.name
    ) {
      const localSym = checker.getSymbolAtLocation(stmt.importClause.name);
      if (localSym) {
        defaultImportModules.set(localSym, stmt.moduleSpecifier.text);
      }
    }
  }

  const markSymbol = (sym: ts.Symbol | undefined) => {
    if (!sym) return;
    const defaultMod = defaultImportModules.get(sym);
    if (defaultMod && required.has(`${defaultMod}::default`)) {
      covered.add(`${defaultMod}::default`);
    }
    const resolved = resolveAliased(checker, sym);
    for (const s of [sym, resolved]) {
      const keys = symbolToKeys.get(s);
      if (keys) {
        for (const k of keys) covered.add(k);
      }
    }
  };

  const markStaticOwnerMember = (expr: ts.PropertyAccessExpression) => {
    let target: ts.Expression = expr.expression;
    while (ts.isParenthesizedExpression(target)) target = target.expression;
    const ownerSym = checker.getSymbolAtLocation(target);
    if (!ownerSym) return;
    const resolvedOwner = resolveAliased(checker, ownerSym);
    const ownerKeys = symbolToKeys.get(resolvedOwner) ?? symbolToKeys.get(ownerSym);
    if (!ownerKeys) return;
    const memberName = expr.name.text;
    for (const ownerKey of ownerKeys) {
      const candidate = `${ownerKey}.${memberName}`;
      if (required.has(candidate)) {
        covered.add(candidate);
      }
    }
  };

  const visitFixture = (node: ts.Node) => {
    if (ts.isImportDeclaration(node)) return;

    if (ts.isCallExpression(node)) {
      const callee = node.expression;
      if (ts.isPropertyAccessExpression(callee)) {
        markSymbol(checker.getSymbolAtLocation(callee.name));
        markStaticOwnerMember(callee);
        let target: ts.Expression = callee.expression;
        while (ts.isParenthesizedExpression(target)) target = target.expression;
        if (ts.isIdentifier(target)) {
          markSymbol(checker.getSymbolAtLocation(target));
        }
      } else if (ts.isIdentifier(callee)) {
        markSymbol(checker.getSymbolAtLocation(callee));
      }
    } else if (ts.isNewExpression(node)) {
      if (ts.isIdentifier(node.expression)) {
        markSymbol(checker.getSymbolAtLocation(node.expression));
      }
    } else if (ts.isExpressionWithTypeArguments(node)) {
      if (ts.isIdentifier(node.expression)) {
        markSymbol(checker.getSymbolAtLocation(node.expression));
      }
    } else if (ts.isPropertyAccessExpression(node)) {
      const propSym = checker.getSymbolAtLocation(node.name);
      if (propSym) {
        const propType = checker.getTypeOfSymbol(propSym);
        if (propType.getCallSignatures().length === 0) {
          markSymbol(propSym);
          markStaticOwnerMember(node);
          if (ts.isIdentifier(node.expression)) {
            markSymbol(checker.getSymbolAtLocation(node.expression));
          }
        }
      }
    } else if (ts.isIdentifier(node)) {
      const parent = node.parent;
      const isPropertyName =
        (ts.isPropertyAccessExpression(parent) && parent.name === node) ||
        (ts.isPropertyAssignment(parent) && parent.name === node) ||
        (ts.isMethodDeclaration(parent) && parent.name === node) ||
        (ts.isParameter(parent) && parent.name === node) ||
        (ts.isVariableDeclaration(parent) && parent.name === node) ||
        (ts.isClassDeclaration(parent) && parent.name === node);
      if (!isPropertyName) {
        const sym = checker.getSymbolAtLocation(node);
        if (sym) {
          const resolved = resolveAliased(checker, sym);
          const symType = checker.getTypeOfSymbol(resolved);
          if (
            symType.getCallSignatures().length === 0 &&
            symType.getConstructSignatures().length === 0
          ) {
            markSymbol(sym);
          }
        }
      }
    }

    ts.forEachChild(node, visitFixture);
  };
  visitFixture(fixtureSf);

  const staleAllowlist = [...allowlist.keys()].filter((k) => !required.has(k)).sort();
  const uncovered = [...required]
    .filter((k) => !covered.has(k) && !allowlist.has(k))
    .sort();

  return {
    total: required.size,
    covered: covered.size,
    allowlisted: allowlist.size - staleAllowlist.length,
    uncovered,
    staleAllowlist,
    typeErrors,
  };
}

export function loadRepoApi(root = resolve(".")): {
  releasedKit: string;
  releasedHerdr: string;
  currentKit: string;
  currentHerdr: string;
} {
  return {
    releasedKit: readFileSync(join(root, "api/released/gpui-kit.d.ts"), "utf8"),
    releasedHerdr: readFileSync(join(root, "api/released/herdr.d.ts"), "utf8"),
    currentKit: readFileSync(join(root, "api/gpui-kit.d.ts"), "utf8"),
    currentHerdr: readFileSync(join(root, "api/herdr.d.ts"), "utf8"),
  };
}
