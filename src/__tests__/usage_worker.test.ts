// @vitest-environment node
import { describe, expect, it } from 'vitest';
import worker, {
  countryName,
  parsePing,
  renderStats,
  type Env,
} from '../../usage-worker/src/index';

const NOW = new Date('2027-01-15T12:00:00Z');

function fakeEnv(allowed = true) {
  const binds: unknown[][] = [];
  const statement = {
    bind(...values: unknown[]) {
      binds.push(values);
      return statement;
    },
    run: async () => undefined,
    all: async () => ({ results: [] }),
  };
  const env = {
    DB: { prepare: () => statement },
    PING_LIMITER: { limit: async () => ({ success: allowed }) },
    STATS_PASSWORD: 'geheim-ä',
  } as unknown as Env;
  return { env, binds };
}

function ping(body: unknown, country?: string) {
  const request = new Request('https://usage.test/ping', {
    method: 'POST',
    body: JSON.stringify(body),
    headers: { 'cf-connecting-ip': '203.0.113.7' },
  });
  return Object.assign(request, { cf: { country } });
}

const thisMonth = () => new Date().toISOString().slice(0, 7);

describe('usage worker', () => {
  it('accepts only the current and neighbouring months', () => {
    const body = (month: string) => JSON.stringify({ month, new: false });
    expect(parsePing(body('2027-01'), NOW)).toEqual({ month: '2027-01', isNew: false });
    expect(parsePing(body('2026-12'), NOW)).not.toBeNull();
    expect(parsePing(body('2026-11'), NOW)).toBeNull();
    expect(parsePing('{"month":"2027-01"}', NOW)).toBeNull();
    expect(parsePing('null', NOW)).toBeNull();
    expect(parsePing('kaputt', NOW)).toBeNull();
  });

  it('stores month, country and count, never the address', async () => {
    const { env, binds } = fakeEnv();
    const res = await worker.fetch(ping({ month: thisMonth(), new: true }, 'DE'), env);
    expect(res.status).toBe(204);
    await worker.fetch(ping({ month: thisMonth(), new: false }, '<b>'), env);
    expect(binds).toEqual([
      [thisMonth(), 'DE', 1],
      [thisMonth(), 'XX', 0],
    ]);
  });

  it('rejects floods without writing', async () => {
    const { env, binds } = fakeEnv(false);
    const res = await worker.fetch(ping({ month: thisMonth(), new: true }, 'DE'), env);
    expect(res.status).toBe(429);
    expect(binds).toEqual([]);
  });

  it('protects the stats page and stays closed without a password', async () => {
    const { env } = fakeEnv();
    const get = (password?: string) =>
      new Request('https://usage.test/', {
        headers: password
          ? { authorization: `Basic ${btoa(String.fromCharCode(...new TextEncoder().encode(`luka:${password}`)))}` }
          : {},
      });
    expect((await worker.fetch(get(), env)).status).toBe(401);
    expect((await worker.fetch(get('falsch'), env)).status).toBe(401);
    expect((await worker.fetch(get('geheim-ä'), env)).status).toBe(200);
    expect(
      (await worker.fetch(get('geheim-ä'), { ...env, STATS_PASSWORD: undefined })).status,
    ).toBe(401);
  });

  it('sums active users of this month and all installs per country', () => {
    const html = renderStats(
      [
        { month: '2026-12', country: 'DE', active: 4, new: 4 },
        { month: '2027-01', country: 'DE', active: 5, new: 2 },
        { month: '2027-01', country: 'AT', active: 1, new: 1 },
      ],
      NOW,
    );
    expect(html).toContain('<td>Deutschland</td><td>5</td><td>6</td>');
    expect(html).toContain('<td>Österreich</td><td>1</td><td>1</td>');
    expect(html).toContain('<td>Alle</td><td>6</td><td>7</td>');
    expect(countryName('XX')).toBe('Unbekannt');
  });
});
