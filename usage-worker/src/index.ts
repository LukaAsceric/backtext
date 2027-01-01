/**
 * Counts backtext installations per month and country. Stores nothing but
 * (month, country, active, new): no IP address, no identifier, no timestamp.
 */

interface D1Statement {
  bind(...values: unknown[]): D1Statement;
  all<T>(): Promise<{ results: T[] }>;
  run(): Promise<unknown>;
}

export interface Env {
  DB: { prepare(sql: string): D1Statement };
  PING_LIMITER: { limit(options: { key: string }): Promise<{ success: boolean }> };
  STATS_PASSWORD?: string;
}

export interface CountRow {
  month: string;
  country: string;
  active: number;
  new: number;
}

const MAX_BODY_BYTES = 256;
const UNKNOWN_COUNTRY = 'XX';

const CREATE_TABLE = `CREATE TABLE IF NOT EXISTS usage_counts (
  month TEXT NOT NULL,
  country TEXT NOT NULL,
  active INTEGER NOT NULL DEFAULT 0,
  new INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (month, country)
)`;

/** The app's clock may be slightly off around midnight, so neighbouring months are accepted. */
export function isPlausibleMonth(month: unknown, now: Date): month is string {
  if (typeof month !== 'string') return false;
  return [-1, 0, 1].some((offset) => {
    const d = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + offset, 1));
    return d.toISOString().slice(0, 7) === month;
  });
}

export function parsePing(body: string, now: Date): { month: string; isNew: boolean } | null {
  if (body.length > MAX_BODY_BYTES) return null;
  try {
    const data = JSON.parse(body) as { month?: unknown; new?: unknown } | null;
    if (!data || !isPlausibleMonth(data.month, now) || typeof data.new !== 'boolean') return null;
    return { month: data.month, isNew: data.new };
  } catch {
    return null;
  }
}

async function handlePing(request: Request, env: Env): Promise<Response> {
  // The address is only the in-memory key of the rate limiter and is never written anywhere.
  const key = request.headers.get('cf-connecting-ip') ?? 'unknown';
  if (!(await env.PING_LIMITER.limit({ key })).success) {
    return new Response(null, { status: 429 });
  }
  if (Number(request.headers.get('content-length') ?? 0) > MAX_BODY_BYTES) {
    return new Response(null, { status: 413 });
  }
  const ping = parsePing(await request.text(), new Date());
  if (!ping) return new Response(null, { status: 400 });

  const rawCountry = (request as Request & { cf?: { country?: unknown } }).cf?.country;
  const country =
    typeof rawCountry === 'string' && /^[A-Z][A-Z0-9]$/.test(rawCountry)
      ? rawCountry
      : UNKNOWN_COUNTRY;

  await env.DB.prepare(CREATE_TABLE).run();
  await env.DB.prepare(
    `INSERT INTO usage_counts (month, country, active, new) VALUES (?1, ?2, 1, ?3)
     ON CONFLICT (month, country) DO UPDATE SET active = active + 1, new = new + excluded.new`,
  )
    .bind(ping.month, country, ping.isNew ? 1 : 0)
    .run();
  return new Response(null, { status: 204 });
}

async function sha256(text: string): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)));
}

export async function isAuthorized(request: Request, password: string | undefined): Promise<boolean> {
  if (!password) return false;
  const [scheme, encoded] = (request.headers.get('authorization') ?? '').split(' ');
  if (scheme !== 'Basic' || !encoded) return false;
  let given: string;
  try {
    const bytes = Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0));
    const credentials = new TextDecoder().decode(bytes);
    given = credentials.slice(credentials.indexOf(':') + 1);
  } catch {
    return false;
  }
  const [a, b] = await Promise.all([sha256(given), sha256(password)]);
  return a.reduce((diff, byte, i) => diff | (byte ^ b[i]), 0) === 0;
}

const regionNames = new Intl.DisplayNames(['de'], { type: 'region', fallback: 'none' });

export function countryName(code: string): string {
  if (code === UNKNOWN_COUNTRY) return 'Unbekannt';
  if (code === 'T1') return 'Tor-Netzwerk';
  return regionNames.of(code) ?? code;
}

export function renderStats(rows: CountRow[], now: Date): string {
  const month = now.toISOString().slice(0, 7);
  const byCountry = new Map<string, { active: number; total: number }>();
  const byMonth = new Map<string, { active: number; new: number }>();
  for (const row of rows) {
    const c = byCountry.get(row.country) ?? { active: 0, total: 0 };
    if (row.month === month) c.active += row.active;
    c.total += row.new;
    byCountry.set(row.country, c);
    const m = byMonth.get(row.month) ?? { active: 0, new: 0 };
    m.active += row.active;
    m.new += row.new;
    byMonth.set(row.month, m);
  }
  const countries = [...byCountry].sort(
    ([, a], [, b]) => b.active - a.active || b.total - a.total,
  );
  const months = [...byMonth].sort(([a], [b]) => b.localeCompare(a)).slice(0, 12);
  const sum = (pick: (c: { active: number; total: number }) => number) =>
    countries.reduce((acc, [, c]) => acc + pick(c), 0);
  // Every value below is a number, a validated month or a name derived from a validated code.
  const tr = (cells: Array<string | number>) =>
    `<tr>${cells.map((cell) => `<td>${cell}</td>`).join('')}</tr>`;

  return `<!doctype html>
<html lang="de"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width">
<title>backtext Nutzerzahlen</title>
<style>
:root{color-scheme:light dark}
body{font:15px/1.5 -apple-system,system-ui,sans-serif;max-width:640px;margin:48px auto;padding:0 20px}
table{width:100%;border-collapse:collapse;margin:8px 0 36px}
th,td{text-align:right;padding:7px 0;border-bottom:1px solid #8884;font-variant-numeric:tabular-nums}
th:first-child,td:first-child{text-align:left}
tfoot td{font-weight:600}
</style></head><body>
<h1>backtext Nutzerzahlen</h1>
<h2>Nach Land</h2>
<table><thead><tr><th>Land</th><th>Aktiv im Monat ${month}</th><th>Insgesamt</th></tr></thead>
<tbody>${countries.map(([code, c]) => tr([countryName(code), c.active, c.total])).join('')}</tbody>
<tfoot>${tr(['Alle', sum((c) => c.active), sum((c) => c.total)])}</tfoot></table>
<h2>Nach Monat</h2>
<table><thead><tr><th>Monat</th><th>Aktiv</th><th>Neu</th></tr></thead>
<tbody>${months.map(([m, c]) => tr([m, c.active, c.new])).join('')}</tbody></table>
<p>Gezählt werden Installationen, bei denen die Zählung nicht abgeschaltet ist.</p>
</body></html>`;
}

async function handleStats(request: Request, env: Env): Promise<Response> {
  if (!(await isAuthorized(request, env.STATS_PASSWORD))) {
    return new Response('Passwort erforderlich', {
      status: 401,
      headers: { 'www-authenticate': 'Basic realm="backtext", charset="UTF-8"' },
    });
  }
  await env.DB.prepare(CREATE_TABLE).run();
  const { results } = await env.DB.prepare(
    'SELECT month, country, active, new FROM usage_counts',
  ).all<CountRow>();
  return new Response(renderStats(results, new Date()), {
    headers: {
      'content-type': 'text/html; charset=utf-8',
      'cache-control': 'no-store',
      'content-security-policy': "default-src 'none'; style-src 'unsafe-inline'",
    },
  });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (pathname === '/ping' && request.method === 'POST') return handlePing(request, env);
    if (pathname === '/' && request.method === 'GET') return handleStats(request, env);
    return new Response(null, { status: 404 });
  },
};
