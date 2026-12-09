// A Dockerless run in a host folder (host_path) has no machine: its agent is a terminal of
// this computer (a bare address) and it gets a space of its own, never one of the person's.
import { describe, it } from 'node:test';
import assert from 'node:assert';
import path from 'node:path';
import fs from 'node:fs';

const model: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
const { isLocalRun, localRunSpaceOf, localRunSpaceArgs, localInitTabToClose, INIT_TAB } = model;
const board: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-board', 'model.js'));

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

  it("makes its space on this computer, not on the shown space's machine (a container run's)", () => {
    const args = localRunSpaceArgs('Prueba');
    assert.strictEqual(args.machine, '');
    assert.strictEqual(args.name, 'Prueba');
    assert.strictEqual(args.tab, INIT_TAB);
  });

  it('every space.new of the Bond mods names its machine (a mod\'s default is the shown space\'s)', () => {
    const mods = path.join(import.meta.dirname, '..', '..', 'defaults', 'mods');
    for (const mod of ['bond-agents', 'bond-board', 'bond-settings', 'bond-status']) {
      const src = fs.readFileSync(path.join(mods, mod, 'main.js'), 'utf8');
      for (const m of src.matchAll(/run\("space\.new",\s*([^)]*)\)/g)) {
        assert.match(m[1], /machine|localRunSpaceArgs/, `${mod}: space.new without machine: ${m[0]}`);
      }
    }
  });

  it('closes the init shell once the agent shows in another tab of that space, never a tab with the agent', () => {
    const sp = { id: 's2', machine: null, tabs: [{ id: 'i', name: INIT_TAB }, { id: 'g', name: 'pi' }] };
    assert.strictEqual(localInitTabToClose(sp, [{ tab: 'i', terminal: 't9' }], ['t3']), null);
    assert.strictEqual(localInitTabToClose(sp, [{ tab: 'i', terminal: 't9' }, { tab: 'g', terminal: 't3' }], ['t3']), 'i');
    assert.strictEqual(localInitTabToClose(sp, [{ tab: 'i', terminal: 't3' }], ['t3']), null);
    assert.strictEqual(localInitTabToClose({ ...sp, machine: 'm' }, [{ tab: 'g', terminal: 't3' }], ['t3']), null);
  });

  describe('the shared record of each local run\'s space (never one space per refresh)', () => {
    const { localRunSpacePlan: plan, readLocalSpaces, rememberLocalSpace, LOCAL_SPACE_RETRY_MS } = model;
    const now = 1_000_000_000;
    const made = { id: 's2', name: 'Prueba', machine: null, tabs: [{ id: 'i', name: INIT_TAB }] };
    const mine = { id: 's1', name: 'Mi trabajo', machine: null, tabs: [{ id: 'a', name: 'zsh' }] };
    const remote = { id: 'm/s9', name: 'Prueba', machine: 'bond-run-x', tabs: [{ id: 'm/i', name: INIT_TAB }] };

    it('makes it when there is none and none was made', () => {
      assert.strictEqual(plan(undefined, [mine], [], ['t3'], 'Prueba', now), 'make');
    });

    it('waits while a space it made is not seen yet, then makes it again (at most one a minute)', () => {
      // The bug that filled a window: made on another machine, never found, made again.
      assert.strictEqual(plan({ at: now - 3000 }, [mine, remote], [], ['t3'], 'Prueba', now), 'wait');
      assert.strictEqual(plan({ at: now - LOCAL_SPACE_RETRY_MS }, [mine, remote], [], ['t3'], 'Prueba', now), 'make');
    });

    it('knows its space by id once seen: renamed or with tabs of the person\'s, it is still its own', () => {
      const changed = { ...made, name: 'Otro nombre', tabs: [{ id: 'i', name: INIT_TAB }, { id: 'z', name: 'zsh' }] };
      assert.deepStrictEqual(plan({ id: 's2', at: now }, [mine, changed], [], ['t3'], 'Prueba', now), { space: changed, showsAgent: false });
      assert.deepStrictEqual(plan({ id: 's2', at: now }, [changed], [{ tab: 'z', terminal: 't3' }], ['t3'], 'Prueba', now), { space: changed, showsAgent: true });
    });

    it('a recorded id on another machine is not its space; a closed one is made again', () => {
      assert.strictEqual(plan({ id: 'm/s9', at: now }, [remote], [], ['t3'], 'Prueba', now), 'make');
      assert.strictEqual(plan({ id: 'gone', at: now }, [mine], [], ['t3'], 'Prueba', now), 'make');
    });

    it('before an id is recorded it finds the space made for it as before', () => {
      assert.deepStrictEqual(plan({ at: now }, [mine, made], [], ['t3'], 'Prueba', now), { space: made, showsAgent: false });
    });

    it('reads only well-formed entries and forgets those older than a week', () => {
      assert.deepStrictEqual(readLocalSpaces({ a: { at: 1, id: 's' }, b: { id: 's' }, c: null, d: { at: 2, id: '' } }), { a: { at: 1, id: 's' }, d: { at: 2 } });
      assert.deepStrictEqual(readLocalSpaces([1]), {});
      const week = 7 * 24 * 3600_000;
      assert.deepStrictEqual(rememberLocalSpace({ old: { at: now - week }, kept: { at: now - 1 } }, 'r', { at: now }, now), { kept: { at: now - 1 }, r: { at: now } });
    });

    it("bond-board's copy decides like bond-agents' (same key, same plan)", () => {
      assert.strictEqual(board.LOCAL_SPACES_KEY, model.LOCAL_SPACES_KEY);
      assert.strictEqual(board.LOCAL_SPACE_RETRY_MS, model.LOCAL_SPACE_RETRY_MS);
      const shown = { ...made, tabs: [{ id: 'i', name: INIT_TAB }, { id: 'g', name: 'pi' }] };
      const cases: any[] = [
        [undefined, [mine], [], ['t3'], 'Prueba'],
        [{ at: now - 3000 }, [mine, remote], [], ['t3'], 'Prueba'],
        [{ at: now - LOCAL_SPACE_RETRY_MS }, [remote], [], ['t3'], 'Prueba'],
        [{ id: 's2', at: now }, [{ ...made, name: 'x' }], [], ['t3'], 'Prueba'],
        [{ id: 'm/s9', at: now }, [remote], [], ['t3'], 'Prueba'],
        [{ at: now }, [mine, made], [], ['t3'], 'Prueba'],
        [undefined, [mine, shown], [{ tab: 'g', terminal: 't3' }], ['t3'], 'Otro'],
        [undefined, [{ id: 's3', name: 'Prueba', machine: null, tabs: [{ id: 'z', name: 'zsh' }] }], [], ['t3'], 'Prueba'],
      ];
      for (const c of cases) assert.deepStrictEqual(board.localRunSpacePlan(...c, now), model.localRunSpacePlan(...c, now), JSON.stringify(c));
      const recs = { a: { at: now - 1, id: 's' }, b: { at: 1 } };
      assert.deepStrictEqual(board.readLocalSpaces(recs), model.readLocalSpaces(recs));
      assert.deepStrictEqual(board.rememberLocalSpace(recs, 'r', { at: now }, now), model.rememberLocalSpace(recs, 'r', { at: now }, now));
    });
  });
});
