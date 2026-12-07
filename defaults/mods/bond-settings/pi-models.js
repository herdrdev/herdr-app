// bond-settings: builder de la config de pi (W-P3). El paso 2 del wizard pregunta
// cuatro campos de un endpoint «modelo local / OpenAI-compatible» —nombre del provider,
// base URL, API key opcional y modelos (ids, uno por línea)— y aquí se construye la
// entrada `providers.<nombre>` de `models.json`, que es lo que guarda
// PUT /settings/credentials/pi (runner/setup.sh la hornea en ~/.pi/agent/models.json).
//
// Puro JavaScript, sin imports de herdr ni gpui, para que Node pueda importarlo en
// tests (tests/unit/pi-models-builder.test.ts). Los mensajes salen de `tr(key, vars)`, claves
// del espacio bond-settings (main.js le pasa su `tr`); sin él, las claves tal cual.
//
// El esquema es el mínimo estable documentado por pi (docs de models.json): un provider
// nuevo necesita `baseUrl` y `api`; cada modelo, el mínimo con lo que pi exige o fija
// mal por defecto: `cost` a 0 (los cuatro campos), `input` texto+imagen, ventana de
// contexto y salida máxima. Todo lo demás (headers, compat, sampling…) se cubre
// pegando el JSON completo en el modo avanzado del diálogo.

const keyOnly = (key) => key;

/** Ventana de contexto con la que se emite cada modelo (plan W-P3). */
export const PI_CONTEXT_WINDOW = 131072;
/** Máximo de tokens de salida con el que se emite cada modelo (plan W-P3). */
export const PI_MAX_TOKENS = 8192;

/** Los ids de `models.json` suelen ir en minúsculas; se conservan tal cual los escribe. */
const URL_RE = /^(https?:\/\/)([^\s/]+)(\/[^\s]*)?$/i;

/** Texto del textarea de modelos → ids únicos, en orden, sin líneas vacías. */
export function parseModelIds(text) {
  const seen = new Set();
  for (const line of String(text ?? "").split(/\r?\n/)) {
    const id = line.trim();
    if (id) seen.add(id);
  }
  return [...seen];
}

/**
 * Valida y normaliza la base URL. Devuelve null si no es http(s) con host.
 * Sin ruta (o ruta "/") se añade "/v1", que es donde sirven Ollama, LM Studio, vLLM
 * y compañía; con ruta se respeta tal cual, solo se quita la barra final.
 */
export function normalizeBaseUrl(raw) {
  const url = String(raw ?? "").trim();
  const m = URL_RE.exec(url);
  if (!m) return null;
  const [, scheme, host, path] = m;
  if (!host) return null;
  if (!path || path === "/") return `${scheme}${host}/v1`;
  return url.endsWith("/") ? url.slice(0, -1) : url;
}

/**
 * Construye el documento `models.json` para un provider OpenAI-compatible.
 * Devuelve { error } si algo no valida, o { name, configJson } con el documento ya
 * serializado (lo que se envía como config_json a PUT /settings/credentials/pi).
 */
export function buildPiModelsDoc({ name, baseUrl, apiKey, modelsText } = {}, tr = keyOnly) {
  const pname = String(name ?? "").trim();
  if (!pname) return { error: tr("pi.error.name_required") };
  if (/\s/.test(pname)) return { error: tr("pi.error.name_spaces") };
  const url = normalizeBaseUrl(baseUrl);
  if (!url) return { error: tr("pi.error.base_url") };
  const models = parseModelIds(modelsText);
  if (models.length === 0) return { error: tr("pi.error.no_models") };
  const entry = { baseUrl: url, api: "openai-completions" };
  const key = String(apiKey ?? "").trim();
  if (key) entry.apiKey = key; // vacía → campo ausente, no vacío (criterio 2)
  entry.models = models.map((id) => ({
    id,
    input: ["text", "image"],
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    contextWindow: PI_CONTEXT_WINDOW,
    maxTokens: PI_MAX_TOKENS,
  }));
  const doc = {
    $schema: "https://pi.dev/schemas/models.schema.json",
    providers: { [pname]: entry },
  };
  return { error: null, name: pname, configJson: JSON.stringify(doc, null, 2) };
}

/** null si `text` es JSON válido; si no, el mensaje de error para el diálogo. */
export function validateConfigJson(text, tr = keyOnly) {
  try {
    JSON.parse(String(text ?? ""));
    return null;
  } catch (e) {
    return tr("pi.error.json_invalid", { error: String(e?.message ?? e) });
  }
}

// --- W-P4: multiselector de modelos y modelo de sugerencias ------------------------------

/** Marcas de nombre que delatan un modelo barato/ligero (heurística estilo bond setup). */
const CHEAP_MODEL_RE = /flash|mini|small|nano|lite|haiku|express|0[.-]6b|1[.-]5b/i;

/**
 * Heurística para proponer «el modelo de sugerencias» (supi) entre los marcados, como
 * hace bond setup: primero uno gratis (OpenRouter los marca con «:free»), luego uno de
 * nombre barato/ligero (flash, mini, small, nano, 0.6b…), y si no, el primero.
 * Devuelve null con la lista vacía («sin sugerencias»).
 */
export function suggestSuggestionModel(ids) {
  const list = (Array.isArray(ids) ? ids : []).map((id) => String(id ?? "").trim()).filter(Boolean);
  if (list.length === 0) return null;
  return (
    list.find((id) => /free/i.test(id)) ||
    list.find((id) => CHEAP_MODEL_RE.test(id)) ||
    list[0]
  );
}

/** Marcas que delatan modelos diminutos habitualmente sin soporte de tools/function calling. */
const NO_TOOLS_RE = /(?:^|[-_/])(?:0\.[0-9]+|[1-3](?:\.[0-9]+)?)b\b|nano|tiny/i;
/** Indicios de soporte de herramientas / código / instrucciones. */
const TOOL_HINT_RE = /tool|func|coder|code|instruct|agent/i;

/**
 * Heurística para proponer «el modelo de trabajo por defecto» para pi entre los marcados:
 * primero uno con indicios de tools sin ser enano, si no el primero que no sea enano
 * (sin tools como 2b), y si todos son enanos, el primero de la lista.
 * Devuelve null con la lista vacía.
 */
export function suggestDefaultModel(ids) {
  const list = (Array.isArray(ids) ? ids : []).map((id) => String(id ?? "").trim()).filter(Boolean);
  if (list.length === 0) return null;
  const withTool = list.find((id) => TOOL_HINT_RE.test(id) && !NO_TOOLS_RE.test(id));
  if (withTool) return withTool;
  const nonTiny = list.find((id) => !NO_TOOLS_RE.test(id));
  if (nonTiny) return nonTiny;
  return list[0];
}

/**
 * El textarea de modelos es la fuente de verdad de los ids marcados; el multiselector
 * cargado del provider añade y quita líneas aquí (criterio 2: en el models.json solo
 * entran los modelos marcados). Devuelve el texto nuevo, un id por línea.
 */
export function toggleModelLine(text, id) {
  const ids = parseModelIds(text);
  const wanted = String(id ?? "").trim();
  if (!wanted) return ids.join("\n");
  const i = ids.indexOf(wanted);
  if (i >= 0) ids.splice(i, 1);
  else ids.push(wanted);
  return ids.join("\n");
}
