export interface ParsedEmailContact {
  firstName: string;
  lastName: string;
  fullName: string;
  company: string;
}

const PERSONAL_EMAIL_DOMAINS = new Set([
  'gmail.com',
  'googlemail.com',
  'outlook.com',
  'outlook.de',
  'hotmail.com',
  'hotmail.de',
  'live.com',
  'live.de',
  'msn.com',
  'icloud.com',
  'me.com',
  'mac.com',
  'gmx.de',
  'gmx.net',
  'gmx.at',
  'gmx.ch',
  'gmx.com',
  'web.de',
  't-online.de',
  'magenta.de',
  'yahoo.com',
  'yahoo.de',
  'proton.me',
  'protonmail.com',
  'pm.me',
  'posteo.de',
  'posteo.net',
  'mailbox.org',
  'freenet.de',
  'aol.com',
  'hey.com',
  'fastmail.com',
  'zoho.com',
]);

const GENERIC_LOCAL_PARTS = new Set([
  'info',
  'kontakt',
  'contact',
  'hello',
  'hallo',
  'hi',
  'support',
  'help',
  'sales',
  'team',
  'office',
  'admin',
  'service',
  'billing',
  'hr',
  'jobs',
  'press',
  'noreply',
  'no-reply',
  'mail',
]);

const SECOND_LEVEL_TLDS = new Set(['co', 'com', 'org', 'net', 'ac', 'gov', 'edu']);
const IGNORED_SUBDOMAINS = new Set(['mail', 'email', 'mx', 'smtp', 'www', 'app', 'de', 'en', 'eu', 'us']);

function titleCaseToken(token: string): string {
  if (!token) return '';
  return token
    .split('-')
    .filter(Boolean)
    .map((part) => {
      const lower = part.toLocaleLowerCase('de-DE');
      return lower.charAt(0).toLocaleUpperCase('de-DE') + lower.slice(1);
    })
    .join('-');
}

function formatCompanySlug(slug: string): string {
  const parts = slug
    .split(/[-_]+/)
    .map((p) => p.trim())
    .filter(Boolean);
  if (parts.length === 0) return '';
  return parts
    .map((p) => {
      // Preserve common short uppercase acronyms like "ai", "io", "it", "ag", "gmbh"
      const low = p.toLowerCase();
      if (low === 'ai' || low === 'it' || low === 'ag' || low === 'se' || low === 'hq') {
        return low.toUpperCase();
      }
      if (low === 'gmbh') return 'GmbH';
      if (low === 'ug') return 'UG';
      return titleCaseToken(p);
    })
    .join(' ');
}

/**
 * Derives First Name, Last Name, Full Name, and Company from an email address
 * (e.g. `anna-lena.schmidt@velox-labs.io` -> `Anna-Lena`, `Schmidt`, `Anna-Lena Schmidt`, `Velox Labs`).
 * Consumer webmail providers (`gmail.com`, `gmx.de`, `icloud.com`, etc.) yield an empty company.
 */
export function parseContactFromEmail(rawEmail: string): ParsedEmailContact {
  const trimmed = rawEmail.trim();
  const atIdx = trimmed.indexOf('@');
  if (atIdx <= 0 || atIdx >= trimmed.length - 1) {
    return { firstName: '', lastName: '', fullName: '', company: '' };
  }

  const localRaw = trimmed.slice(0, atIdx);
  const domainRaw = trimmed.slice(atIdx + 1).toLowerCase();
  if (!domainRaw.includes('.') || domainRaw.endsWith('.')) {
    return { firstName: '', lastName: '', fullName: '', company: '' };
  }

  // Strip +alias tags and trailing digits (e.g. max.mustermann2+work -> max.mustermann)
  const localBase = localRaw.split('+')[0].trim();
  const localClean = localBase.replace(/\d+$/g, '').trim();

  let firstName = '';
  let lastName = '';
  if (localClean && !GENERIC_LOCAL_PARTS.has(localClean.toLowerCase())) {
    // Prefer explicit dot / underscore separators first so hyphenated first names stay intact
    const primaryParts = localClean
      .split(/[._]+/)
      .map((s) => s.replace(/[^a-zA-ZÀ-ÿß-]/g, '').trim())
      .filter(Boolean);

    if (primaryParts.length >= 2) {
      firstName = titleCaseToken(primaryParts[0]);
      lastName = primaryParts.slice(1).map(titleCaseToken).join(' ');
    } else if (primaryParts.length === 1) {
      // Fallback: if single token has a hyphen like `max-mustermann`, split into first & last
      const hyphenParts = primaryParts[0].split('-').filter(Boolean);
      if (hyphenParts.length === 2 && hyphenParts[0].length >= 2 && hyphenParts[1].length >= 2) {
        firstName = titleCaseToken(hyphenParts[0]);
        lastName = titleCaseToken(hyphenParts[1]);
      } else {
        firstName = titleCaseToken(primaryParts[0]);
      }
    }
  }

  const fullName = [firstName, lastName].filter(Boolean).join(' ');

  let company = '';
  if (!PERSONAL_EMAIL_DOMAINS.has(domainRaw)) {
    const labels = domainRaw.split('.').filter(Boolean);
    if (labels.length >= 2) {
      // Drop TLD (and optional second-level TLD like .co.uk)
      let coreIdx = labels.length - 2;
      if (labels.length >= 3 && SECOND_LEVEL_TLDS.has(labels[labels.length - 2])) {
        coreIdx = labels.length - 3;
      }
      // If core label is a generic mail subdomain, try fallback
      let coreLabel = labels[coreIdx];
      if (IGNORED_SUBDOMAINS.has(coreLabel) && coreIdx + 1 < labels.length - 1) {
        coreLabel = labels[coreIdx + 1];
      }
      if (coreLabel && !IGNORED_SUBDOMAINS.has(coreLabel)) {
        company = formatCompanySlug(coreLabel);
      }
    }
  }

  return { firstName, lastName, fullName, company };
}
