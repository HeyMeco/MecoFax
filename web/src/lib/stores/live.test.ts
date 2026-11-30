import { describe, expect, it } from 'vitest';
import { emit, live, receivingVisible, type LiveReceiving } from './live.svelte';
import type { Fax, FaxReceiving } from '../api/types';

const rx = (call_id: string, caller_number: string): FaxReceiving => ({
  call_id,
  caller_number,
  caller_name: null,
  called_number: 'meco-fax',
  progress: { phase: 'connected' } as FaxReceiving['progress'],
});

const fax = (id: string, caller_number: string, status: Fax['status'], call_id?: string) =>
  ({
    id,
    caller_number,
    status,
    pages: status === 'failed' ? 0 : 1,
    failure: status === 'ok' ? null : { code: 'no_remote_fax', message: 'no remote fax' },
    call_id,
  }) as unknown as Fax & { call_id?: string };

describe('live receptions', () => {
  it('ends exactly the matching call and keeps it visible with its result', () => {
    live.receiving = {};
    emit({ type: 'fax_receiving', data: rx('A', '0418') });
    emit({ type: 'fax_receiving', data: rx('B', '0531') });
    emit({ type: 'fax_received', data: fax('fB', '0531', 'failed', 'B') });

    expect(live.activeReceiving.map((r) => r.call_id)).toEqual(['A']);
    const b = live.receiving.B;
    expect(b.ended).toMatchObject({ fax_id: 'fB', status: 'failed', pages: 0 });
    expect(live.receivingList).toHaveLength(2);
  });

  it('matches by call id, not by caller, when one number calls twice at once', () => {
    live.receiving = {};
    emit({ type: 'fax_receiving', data: rx('A1', '0531') });
    emit({ type: 'fax_receiving', data: rx('A2', '0531') });
    emit({ type: 'fax_received', data: fax('f2', '0531', 'ok', 'A2') });
    expect(live.activeReceiving.map((r) => r.call_id)).toEqual(['A1']);
  });

  it('falls back to the caller number for events without a call id', () => {
    live.receiving = {};
    emit({ type: 'fax_receiving', data: rx('A', '0418') });
    emit({ type: 'fax_received', data: fax('f', '0418', 'ok') });
    expect(live.receiving.A.ended?.fax_id).toBe('f');
  });

  it('ignores a late re-announcement of an ended reception', () => {
    live.receiving = {};
    emit({ type: 'fax_receiving', data: rx('A', '0418') });
    emit({ type: 'fax_received', data: fax('f', '0418', 'failed', 'A') });
    emit({ type: 'fax_receiving', data: rx('A', '0418') });
    expect(live.receiving.A.ended).toBeDefined();
    expect(live.activeReceiving).toHaveLength(0);
  });

  it('keeps running receptions for 60 s without updates and failed ones longer than ok ones', () => {
    const now = 1_000_000;
    const running: LiveReceiving = { ...rx('A', '1'), updated: now - 59_000 };
    expect(receivingVisible(running, now)).toBe(true);
    expect(receivingVisible({ ...running, updated: now - 61_000 }, now)).toBe(false);
    const ended = (status: Fax['status'], ago: number): LiveReceiving => ({
      ...running,
      ended: { at: now - ago, fax_id: 'f', status, pages: 0, failure: null },
    });
    expect(receivingVisible(ended('ok', 7_000), now)).toBe(true);
    expect(receivingVisible(ended('ok', 9_000), now)).toBe(false);
    expect(receivingVisible(ended('failed', 15_000), now)).toBe(true);
    expect(receivingVisible(ended('failed', 21_000), now)).toBe(false);
  });
});
