// Ticket 4ba169ec: per-ticket container memory in the board model — «Memoria GiB» in the
// new-ticket form (memory_gib, whole GiB, 2–64, empty = inherit) and the card's memoryGib
// for the «Memoria del contenedor…» menu. Moved from bond-orchestrator's tests/ui with the mods.
import { describe, it } from 'node:test';
import assert from 'node:assert';
import path from 'node:path';
import { enT } from './i18n-en.ts';

const mods = path.join(import.meta.dirname, '..', '..', 'defaults', 'mods');
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const board: any = await import(path.join(mods, 'bond-board', 'model.js'));
board.setTranslator(enT); // bond-board's texts in English

const base = { title: 't', agent: 'pi' };
const repoForm = { ...base, mode: 'repo', repo: 'https://github.com/org/api', budget: '1' };
const MEM_ERROR = enT('bond-board.create.error.memory', { min: 2, max: 64 });

describe('Ticket 4ba169ec: board model — memory_gib', () => {
  it('an empty «Memoria GiB» sends nothing (the ticket inherits the orchestrator\'s)', () => {
    const r = board.validateNewTicket(repoForm);
    assert.ok(r.ok, JSON.stringify(r.errors));
    assert.strictEqual(r.body.memory_gib, undefined);
    const empty = board.validateNewTicket({ ...repoForm, memory_gib: '   ' });
    assert.strictEqual(empty.body.memory_gib, undefined);
  });

  it('sends whole GiB when typed', () => {
    const r = board.validateNewTicket({ ...repoForm, memory_gib: '4' });
    assert.ok(r.ok, JSON.stringify(r.errors));
    assert.strictEqual(r.body.memory_gib, 4);
  });

  it('rejects under the 2 GiB floor, above the 64 ceiling, and non-integers', () => {
    for (const bad of ['1', '0', '65', '3,5', 'ocho']) {
      const r = board.validateNewTicket({ ...repoForm, memory_gib: bad });
      assert.ok(!r.ok && r.errors.memory_gib, `«${bad}» must be rejected`);
      assert.strictEqual(r.errors.memory_gib, MEM_ERROR);
    }
    assert.strictEqual(board.validateNewTicket({ ...repoForm, memory_gib: '2' }).body.memory_gib, 2);
    assert.strictEqual(board.validateNewTicket({ ...repoForm, memory_gib: '64' }).body.memory_gib, 64);
  });

  it('the card carries memoryGib (number, or null when the ticket has none)', () => {
    const ticket = (over = {}) => ({
      id: 't1', title: 'US', repo_url: 'https://github.com/o/r.git', mode: 'single',
      repos: [], target_branch: 'feat/t1', status: 'ready', agent: 'pi', budget_usd: 1, timeout_minutes: 0, ...over,
    });
    assert.strictEqual(board.buildCards([ticket()], [])[0].memoryGib, null);
    assert.strictEqual(board.buildCards([ticket({ memory_gib: 8 })], [])[0].memoryGib, 8);
    // Junk in the API response never reaches the dialog as a number.
    assert.strictEqual(board.buildCards([ticket({ memory_gib: 'ocho' })], [])[0].memoryGib, null);
  });
});