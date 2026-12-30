import React, { useEffect, useState } from 'react';
import type { MeetingCompanyInfo } from '../lib/peopleMatching';

interface CompanyLogoBadgeProps {
  company: MeetingCompanyInfo;
  iconDataUrl?: string | null;
  size?: number;
  showName?: boolean;
  className?: string;
}

// Editorial Warm Linen / Graphite Slate deterministic monogram palette (zero violet/neon)
const MONOGRAM_SWATCHES: ReadonlyArray<{ bg: string; fg: string; border: string }> = [
  { bg: 'rgba(47, 107, 83, 0.14)', fg: '#235340', border: 'rgba(47, 107, 83, 0.28)' },
  { bg: 'rgba(184, 124, 46, 0.15)', fg: '#8A5B1D', border: 'rgba(184, 124, 46, 0.30)' },
  { bg: 'rgba(184, 88, 56, 0.14)', fg: '#924026', border: 'rgba(184, 88, 56, 0.28)' },
  { bg: 'rgba(79, 109, 138, 0.15)', fg: '#39526A', border: 'rgba(79, 109, 138, 0.30)' },
  { bg: 'rgba(98, 108, 92, 0.15)', fg: '#465041', border: 'rgba(98, 108, 92, 0.30)' },
  { bg: 'rgba(138, 106, 74, 0.15)', fg: '#684E34', border: 'rgba(138, 106, 74, 0.30)' },
];

function hashString(input: string): number {
  let h = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return Math.abs(h);
}

function companyInitials(name: string): string {
  const words = name
    .trim()
    .split(/[\s\-_/.&]+/)
    .filter((w) => w.length > 0);
  if (words.length === 0) return '?';
  if (words.length === 1) {
    return words[0].slice(0, 2).toUpperCase();
  }
  return `${words[0][0]}${words[1][0]}`.toUpperCase();
}

function isSafeRasterDataUrl(url: string | null | undefined): url is string {
  if (!url) return false;
  const trimmed = url.trim();
  return /^data:image\/(png|jpeg|jpg|webp|gif|x-icon|vnd\.microsoft\.icon);base64,[A-Za-z0-9+/=]+$/i.test(
    trimmed,
  );
}

export const CompanyLogoBadge: React.FC<CompanyLogoBadgeProps> = ({
  company,
  iconDataUrl,
  size = 16,
  showName = false,
  className = '',
}) => {
  const [imgFailed, setImgFailed] = useState(false);

  useEffect(() => {
    setImgFailed(false);
  }, [iconDataUrl]);

  const swatch = MONOGRAM_SWATCHES[hashString(company.key || company.name) % MONOGRAM_SWATCHES.length];
  const hasRealIcon = !imgFailed && isSafeRasterDataUrl(iconDataUrl);
  const tooltip = company.domain ? `${company.name} (${company.domain})` : company.name;

  return (
    <span
      className={`company-logo-chip ${showName ? 'with-name' : 'icon-only'} ${className}`.trim()}
      title={tooltip}
      aria-label={company.name}
      data-company-key={company.key}
    >
      {hasRealIcon ? (
        <span
          className="company-logo-frame has-favicon"
          style={{ width: size, height: size }}
        >
          <img
            src={iconDataUrl}
            alt=""
            width={size - 2}
            height={size - 2}
            className="company-logo-img"
            onError={() => setImgFailed(true)}
          />
        </span>
      ) : (
        <span
          className="company-logo-frame is-monogram"
          aria-hidden="true"
          style={{
            width: size,
            height: size,
            fontSize: Math.max(8, Math.round(size * 0.52)),
            backgroundColor: swatch.bg,
            color: swatch.fg,
            borderColor: swatch.border,
          }}
        >
          {companyInitials(company.name)}
        </span>
      )}
      {showName && <span className="company-logo-name">{company.name}</span>}
    </span>
  );
};
