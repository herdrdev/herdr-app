/**
 * W-P3 (plan bond-app-wizard-configuracion): the pi provider builder the wizard's step 2
 * uses. The user rejected making people hand-write models.json; the dialog asks four
 * fields and app/mods/bond-settings/pi-models.js builds the document PUT
 * /settings/credentials/pi stores. These tests parse the very document that would be
 * sent and check it against pi's documented models.json schema: a new provider needs
 * baseUrl + api; each model needs id and may set input, cost (input/output/cacheRead/
 * cacheWrite all required together), contextWindow and maxTokens.
 */
import { describe, it } from 'node:test';
import assert from 'node:assert';
// @ts-expect-error plain JS mod
import { buildPiModelsDoc, normalizeBaseUrl, parseModelIds, validateConfigJson, suggestSuggestionModel, suggestDefaultModel, toggleModelLine } from '../../defaults/mods/bond-settings/pi-models.js';

/** Fields pi's schema requires of a non-builtin provider and its models; throws otherwise. */
function assertMatchesPiSchema(doc: any, name: string) {
  assert.strictEqual(typeof doc.providers[name].baseUrl, 'string');
  assert.match(doc.providers[name].baseUrl, /^https?:\/\//);
  assert.strictEqual(doc.providers[name].api, 'openai-completions');
  assert.ok(Array.isArray(doc.providers[name].models) && doc.providers[name].models.length > 0);
  for (const m of doc.providers[name].models) {
    assert.strictEqual(typeof m.id, 'string');
    for (const k of ['input', 'output', 'cacheRead', 'cacheWrite']) assert.strictEqual(typeof m.cost[k], 'number');
    for (const i of m.input) assert.ok(i === 'text' || i === 'image');
    assert.strictEqual(typeof m.contextWindow, 'number');
    assert.strictEqual(typeof m.maxTokens, 'number');
  }
}

describe('pi provider builder (W-P3)', () => {
  it('criterio 1: nombre + URL + un modelo → un models.json parseable cuyo provider coincide con el esquema de pi', () => {
    const built = buildPiModelsDoc({ name: 'lan', baseUrl: 'http://192.168.1.20:11434', apiKey: '', modelsText: 'qwen2.5-coder:7b' });
    assert.strictEqual(built.error, null);
    assert.strictEqual(built.name, 'lan');
    const doc = JSON.parse(built.configJson); // el documento tal y como se enviaría
    assertMatchesPiSchema(doc, 'lan');
    const provider = doc.providers.lan;
    assert.strictEqual(provider.baseUrl, 'http://192.168.1.20:11434/v1', 'sin ruta se sugiere /v1');
    assert.strictEqual(provider.api, 'openai-completions');
    assert.deepStrictEqual(provider.models, [
      {
        id: 'qwen2.5-coder:7b',
        input: ['text', 'image'],
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
        contextWindow: 131072,
        maxTokens: 8192,
      },
    ]);
  });

  it('criterio 2: API key vacía → campo apiKey ausente (no vacío); con clave → literal tal cual', () => {
    const base = { name: 'lan', baseUrl: 'https://api.example.com/v1', modelsText: 'm-1' };
    for (const empty of ['', '   ', undefined]) {
      const doc = JSON.parse(buildPiModelsDoc({ ...base, apiKey: empty }).configJson);
      assert.ok(!('apiKey' in doc.providers.lan), `apiKey ausente con ${JSON.stringify(empty)}`);
    }
    const doc = JSON.parse(buildPiModelsDoc({ ...base, apiKey: ' sk-literal ' }).configJson);
    assert.strictEqual(doc.providers.lan.apiKey, 'sk-literal');
  });

  it('criterio 3: varios modelos → todos en models[]; líneas vacías fuera, duplicados una vez', () => {
    const built = buildPiModelsDoc({ name: 'lan', baseUrl: 'http://h:1/v1', apiKey: '', modelsText: ' alpha \n\nbeta\nalpha\n\n  \n' });
    assert.strictEqual(built.error, null);
    const doc = JSON.parse(built.configJson);
    assert.deepStrictEqual(doc.providers.lan.models.map((m: { id: string }) => m.id), ['alpha', 'beta']);
  });

  it('validación en vivo: nombre con espacios o vacío, URL que no es http(s), cero modelos', () => {
    const ok = { name: 'lan', baseUrl: 'http://h:1/v1', apiKey: '', modelsText: 'm' };
    assert.match(buildPiModelsDoc({ ...ok, name: '  ' }).error, /pi\.error\.name_required/);
    assert.match(buildPiModelsDoc({ ...ok, name: 'mi proveedor' }).error, /pi\.error\.name_spaces/);
    assert.match(buildPiModelsDoc({ ...ok, baseUrl: 'ftp://h:1' }).error, /pi\.error\.base_url/);
    assert.match(buildPiModelsDoc({ ...ok, baseUrl: 'localhost:11434' }).error, /pi\.error\.base_url/);
    assert.match(buildPiModelsDoc({ ...ok, modelsText: '\n \n' }).error, /pi\.error\.no_models/);
  });

  it('normalizeBaseUrl: /v1 solo si falta la ruta; rutas propias respetadas', () => {
    assert.strictEqual(normalizeBaseUrl('http://h:11434'), 'http://h:11434/v1');
    assert.strictEqual(normalizeBaseUrl('https://h/'), 'https://h/v1');
    assert.strictEqual(normalizeBaseUrl(' http://h/v1 '), 'http://h/v1');
    assert.strictEqual(normalizeBaseUrl('http://h/openai'), 'http://h/openai');
    assert.strictEqual(normalizeBaseUrl('http://h/v1/'), 'http://h/v1');
    assert.strictEqual(normalizeBaseUrl('http://h/v1/chat'), 'http://h/v1/chat');
    for (const bad of ['', 'http://', 'https:// /v1', 'ssh://h', 'http://h space/x']) {
      assert.strictEqual(normalizeBaseUrl(bad), null, bad);
    }
  });

  it('parseModelIds: recorta, quita vacías, conserva el orden y deduplica', () => {
    assert.deepStrictEqual(parseModelIds('a\nb\n\n a \n'), ['a', 'b']);
    assert.deepStrictEqual(parseModelIds(null), []);
  });

  it('criterio 4: validateConfigJson acepta JSON completo y rechaza el inválido', () => {
    assert.strictEqual(validateConfigJson('{"providers": {}}'), null);
    assert.strictEqual(validateConfigJson('[1, 2]'), null);
    assert.strictEqual(validateConfigJson('{no es json'), 'pi.error.json_invalid', 'without a translator: the key');
    assert.match(validateConfigJson('', (key: string, vars: Record<string, string>) => `${key}: ${vars.error}`), /^pi\.error\.json_invalid: /, 'the parser error travels as {error}');
  });
});

// W-P4: la heurística de sugerencias (estilo bond setup) y el marcado de la lista
// cargada del provider, puros como el resto del builder.
describe('suggestions heuristic and model checkboxes (W-P4)', () => {
  it('criterio 3: gratis primero, luego nombre barato, si no el primero; vacía → null', () => {
    // «free» gana aunque haya un barato más adelante (OpenRouter marca los gratis con :free).
    assert.strictEqual(suggestSuggestionModel(['gpt-4o', 'llama-3b:free', 'qwen-flash']), 'llama-3b:free');
    // sin gratis: el primero cuyo nombre delate un modelo ligero (flash/mini/small/nano/0.6b…).
    assert.strictEqual(suggestSuggestionModel(['gpt-4o', 'qwen-flash', 'llama-mini']), 'qwen-flash');
    assert.strictEqual(suggestSuggestionModel(['gpt-4o', 'phi-3-mini', 'zephyr']), 'phi-3-mini');
    // sin gratis ni barato: el primero, tal cual.
    assert.strictEqual(suggestSuggestionModel(['gpt-4o', 'mistral-large']), 'gpt-4o');
    assert.strictEqual(suggestSuggestionModel([]), null);
    assert.strictEqual(suggestSuggestionModel(null), null);
  });

  it('toggleModelLine: marcar añade la línea, desmarcar la quita; el textarea sigue siendo la fuente de verdad', () => {
    assert.strictEqual(toggleModelLine('a\nb', 'c'), 'a\nb\nc');
    assert.strictEqual(toggleModelLine('a\nb', 'a'), 'b');
    assert.strictEqual(toggleModelLine('', 'a'), 'a');
    assert.strictEqual(toggleModelLine('a', 'a'), '');
    assert.strictEqual(toggleModelLine('a\nb\nb', 'c'), 'a\nb\nc'); // deduplica al pasar por parseModelIds
    assert.strictEqual(toggleModelLine('a', '  '), 'a'); // id vacío no hace nada
  });

  it('D-M1: suggestDefaultModel prioriza modelos con tools/grandes sobre enanos sin tools', () => {
    // Si hay un modelo de código/tools, se prefiere sobre un 2b sin tools
    assert.strictEqual(suggestDefaultModel(['qwen3.5-2b', 'qwen2.5-coder:7b']), 'qwen2.5-coder:7b');
    // flash-halogen no es enano, se prefiere sobre qwen3.5-2b
    assert.strictEqual(suggestDefaultModel(['halogen-npu/qwen3.5-2b', 'halogen-npu/flash-halogen']), 'halogen-npu/flash-halogen');
    // gpt-4o vs modelo enano
    assert.strictEqual(suggestDefaultModel(['llama-3b:free', 'gpt-4o']), 'gpt-4o');
    // Si todos son enanos, se queda con el primero
    assert.strictEqual(suggestDefaultModel(['qwen3.5-2b', 'llama-3b']), 'qwen3.5-2b');
    // Lista vacía o nula
    assert.strictEqual(suggestDefaultModel([]), null);
    assert.strictEqual(suggestDefaultModel(null), null);
  });
});
