import React from 'react';
import type { Language, UsageStatsInfo } from '../types';

const TEXT = {
  title: { de: 'Anonyme Nutzerzahlen', en: 'Anonymous user count' },
  body: {
    de: 'backtext zählt einmal im Monat mit, wie viele Installationen es pro Land gibt. Ohne Kennung und ohne Inhalte. Das Land ergibt sich aus der IP-Adresse, die nicht gespeichert wird.',
    en: 'Once a month, backtext counts how many installations there are per country. No identifier and no content. The country is derived from the IP address, which is not stored.',
  },
} satisfies Record<string, Record<Language, string>>;

interface UsageStatsToggleProps {
  id: string;
  lang: Language;
  stats: UsageStatsInfo;
  onChange: (enabled: boolean) => void;
}

/** Same explanation and switch in the setup guide, the one-time notice and the settings. */
export const UsageStatsToggle: React.FC<UsageStatsToggleProps> = ({ id, lang, stats, onChange }) => (
  <label className="settings-toggle-row">
    <span className="usage-stats-copy">
      <strong>{TEXT.title[lang]}</strong>
      <span>{TEXT.body[lang]}</span>
    </span>
    <input
      id={id}
      type="checkbox"
      checked={stats.enabled}
      onChange={(e) => onChange(e.target.checked)}
    />
  </label>
);

interface UsageStatsNoticeProps {
  lang: Language;
  stats: UsageStatsInfo;
  /** Saves the choice, which also confirms the notice. */
  onDecide: (enabled: boolean) => void;
}

/** Shown once to everyone who finished the setup guide before counting existed. */
export const UsageStatsNotice: React.FC<UsageStatsNoticeProps> = ({ lang, stats, onDecide }) => (
  <aside
    id="usage-stats-notice"
    className="usage-stats-notice"
    aria-label={TEXT.title[lang]}
  >
    <strong>{TEXT.title[lang]}</strong>
    <p>{TEXT.body[lang]}</p>
    <div className="usage-stats-notice-actions">
      <button type="button" className="mini-btn" onClick={() => onDecide(false)}>
        {lang === 'de' ? 'Abschalten' : 'Turn off'}
      </button>
      <button
        type="button"
        className="mini-btn active-choice"
        onClick={() => onDecide(stats.enabled)}
      >
        {lang === 'de' ? 'Verstanden' : 'Got it'}
      </button>
    </div>
  </aside>
);
