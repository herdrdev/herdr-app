// A Dockerless run in a host folder (host_path) has no machine: its agent is a terminal of
// this computer (a bare address) and it gets a space of its own, never one of the person's.
import { describe, it } from 'node:test';
import assert from 'node:assert';
import path from 'node:path';

const model: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
const { isLocalRun, localRunSpaceOf, localInitTabToClose, INIT_TAB } = model;

describe('local runs (Dockerless in a host folder)', () => {
  it('a run with a bare terminal and no machine is local; container and host-clone runs are not', () => {
    assert.strictEqual(isLocalRun({ hc_terminal: 't3' }), true);
    assert.strictEqual(isLocalRun({ hc_terminal: 'bond-run-x/t1', hc_machine: 'bond-run-x' }), false);
    assert.strictEqual(isLocalRun({ hc_terminal: 'bond-run-x/t1' }), false);
    assert.strictEqual(isLocalRun({}), false);
  });

  const mine = { id: 's1', name: 'Mi trabajo', machine: null, active: true, tabs: [{ id: 'a', name: 'zsh' }] };
  const remote = { id: 'r1', name: 'Prueba', machine: 'bond-run-x', tabs: [{ id: 'r', name: 'gru' }] };

  it("never takes the person's own space: none shows the agent and none was made for it", () => {
    assert.strictEqual(localRunSpaceOf([mine, remote], [{ tab: 'a', terminal: 't1' }], ['t3'], 'Prueba'), null);
  });

  it('finds the space made for it (named as the run, only the init shell), then the one showing its agent', () => {
    const made = { id: 's2', name: 'Prueba', machine: null, tabs: [{ id: 'i', name: INIT_TAB }] };
    assert.deepStrictEqual(localRunSpaceOf([mine, made], [{ tab: 'i', terminal: 't9' }], ['t3'], 'Prueba'), { space: made, showsAgent: false });
    const shown = { ...made, tabs: [{ id: 'i', name: INIT_TAB }, { id: 'g', name: 'pi' }] };
    assert.deepStrictEqual(localRunSpaceOf([mine, shown], [{ tab: 'g', terminal: 't3' }], ['t3'], 'Otro nombre'), { space: shown, showsAgent: true });
    // A space of the person's with the same name but their own tabs is not taken.
    const same = { id: 's3', name: 'Prueba', machine: null, tabs: [{ id: 'z', name: 'zsh' }] };
    assert.strictEqual(localRunSpaceOf([same], [], ['t3'], 'Prueba'), null);
  });

  it('closes the init shell once the agent shows in another tab of that space, never a tab with the agent', () => {
    const sp = { id: 's2', machine: null, tabs: [{ id: 'i', name: INIT_TAB }, { id: 'g', name: 'pi' }] };
    assert.strictEqual(localInitTabToClose(sp, [{ tab: 'i', terminal: 't9' }], ['t3']), null);
    assert.strictEqual(localInitTabToClose(sp, [{ tab: 'i', terminal: 't9' }, { tab: 'g', terminal: 't3' }], ['t3']), 'i');
    assert.strictEqual(localInitTabToClose(sp, [{ tab: 'i', terminal: 't3' }], ['t3']), null);
    assert.strictEqual(localInitTabToClose({ ...sp, machine: 'm' }, [{ tab: 'g', terminal: 't3' }], ['t3']), null);
  });
});
