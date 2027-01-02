import type { Language } from '../types';
import type { SettingsTab } from '../views/SettingsView';

export interface SettingsTarget {
  tab: SettingsTab;
  /** Selectors by preference; later ones cover controls that are only shown conditionally. */
  targets: string[];
}

export interface SettingsSearchEntry extends SettingsTarget {
  label: Record<Language, string>;
  /** Extra search words (either language) that do not appear in the label. */
  keywords: string;
}

export const SETTINGS_TAB_LABELS: Record<SettingsTab, Record<Language, string>> = {
  ai: { de: 'KI & Zugänge', en: 'AI & Access' },
  local: { de: 'Spracherkennung', en: 'Transcription' },
  shortcuts: { de: 'Diktieren & Shortcuts', en: 'Voice & Shortcuts' },
  styles: { de: 'Stile & Wörterbuch', en: 'Styles & Dictionary' },
  meetings: { de: 'Meetings & Kalender', en: 'Meetings & Calendar' },
  tasks: { de: 'Aufgaben & Kontext', en: 'Tasks & Context' },
  privacy: { de: 'Privacy Shield', en: 'Privacy Shield' },
  mcp: { de: 'MCP-Server', en: 'MCP Server' },
  system: { de: 'System & Updates', en: 'System & Updates' },
};

const entry = (
  tab: SettingsTab,
  de: string,
  en: string,
  keywords: string,
  ...targets: string[]
): SettingsSearchEntry => ({ tab, label: { de, en }, keywords, targets });

/** Everything the settings search finds, in page order. New settings need a line here. */
export const SETTINGS_SEARCH_INDEX: SettingsSearchEntry[] = [
  entry('ai', 'LLM-Provider', 'LLM provider', 'ki sprachmodell anbieter openai anthropic claude gemini openrouter router deepseek mistral xai grok groq cohere moonshot kimi alibaba qwen zai glm minimax together fireworks cerebras', '#llm-provider-select'),
  entry('ai', 'LLM-Modell', 'LLM model', 'ki sprachmodell gpt claude sonnet opus', '#llm-model-input', '#llm-provider-select'),
  entry('ai', 'Thinking-Effort', 'Thinking effort', 'denkaufwand reasoning', '#llm-reasoning-effort-picker', '#llm-provider-select'),
  entry('ai', 'Suche nach Bedeutung', 'Search by meaning', 'semantische embeddings semantic vektor search', '#embedding-provider-select'),
  entry('ai', 'API-Schlüssel', 'API keys', 'key token zugang openai anthropic gemini openrouter deepseek mistral xai grok groq cohere moonshot kimi alibaba qwen zai glm minimax together fireworks cerebras', '#add-apikey-input', '#configured-apikeys-list'),
  entry('ai', 'Abo-Modelle (CLI-Login)', 'Subscription models (CLI login)', 'claude code codex chatgpt antigravity abonnement', '#subscription-cli-card'),
  entry('ai', 'Ollama (lokale LLMs)', 'Ollama (local LLMs)', 'offline endpoint url', '#ollama-card'),
  entry('ai', 'Eigene LLM-Endpunkte', 'Custom LLM endpoints', 'api lm studio url server azure bedrock aws', '#custom-llm-endpoints-card'),

  entry('local', 'Transkriptions-Engine', 'Transcription engine', 'stt nemotron whisper spracherkennung speech', '#stt-provider-select'),
  entry('local', 'Transkriptions-Sprache', 'Transcription language', 'deutsch englisch language', '#stt-language-select'),
  entry('local', 'Live-Segment-Fenster', 'Live chunk window', 'meetings sekunden länge', '#stt-live-segment-row'),
  entry('local', 'KI-Transkript-Korrektur nach Meeting-Ende', 'AI transcript polish after meeting', 'feinschliff fachbegriffe', '#llm-transcript-polish-card'),
  entry('local', 'Lokale Sprachmodelle', 'Local speech models', 'download herunterladen stt nemotron katalog', '#settings-nemotron-local-card'),
  entry('local', 'Eigenes GGUF-Modell hinzufügen', 'Add custom GGUF model', 'hugging face stt', '#toggle-add-custom-gguf-btn'),

  entry('shortcuts', 'Diktat-Shortcut', 'Dictation shortcut', 'voice typing taste hotkey tastenkürzel fn auslöser trigger', '#vt-shortcut-picker'),
  entry('shortcuts', 'Auslöse-Verhalten beim Diktat', 'Dictation trigger behavior', 'halten hold toggle tippen modus', '#vt-trigger-mode-control'),
  entry('shortcuts', 'Diktat-Pop-up', 'Dictation pop-up', 'hud radial minimal detailliert anzeige', '#vt-hud-detail-control'),
  entry('shortcuts', 'Musik & Medien beim Diktat', 'Music & media while dictating', 'leiser stumm duck mute lautstärke', '#vt-media-behavior-control'),
  entry('shortcuts', 'Im Meeting stummschalten beim Diktat', 'Mute meeting while dictating', 'mikrofon teams zoom mute', '#vt-meeting-mute-control'),
  entry('shortcuts', 'Shortcut für Diktat mit Bildschirm-Kontext', 'Screen-context dictation shortcut', 'ocr vision taste hotkey tastenkürzel', '#vt-context-shortcut-section'),
  entry('shortcuts', 'Markierten Text per Sprache ändern', 'Change selected text by voice', 'auswahl bearbeiten umschreiben kürzen übersetzen edit selection rewrite', '#voice-edit-selection-toggle'),
  entry('shortcuts', 'Shortcut für den Hover-Assistenten', 'Hover assistant shortcut', 'kontext chat overlay taste hotkey tastenkürzel', '#hover-shortcut-picker'),
  entry('shortcuts', 'KI-Feinschliff für Diktate', 'AI polish for dictations', 'füllwörter grammatik engine ollama', '#voice-typing-polish-controls'),
  entry('shortcuts', 'KI-Modell für Diktate', 'AI model for dictations', 'llm provider feinschliff polish', '#vt-llm-override-section', '#voice-typing-polish-controls'),
  entry('shortcuts', 'Feinschliff-Templates', 'Polish templates', 'vorlagen prompt', '#vt-polish-templates-link-row'),
  entry('shortcuts', 'Letzte Diktate', 'Recent dictations', 'verlauf history', '#recent-dictations-card'),
  entry('shortcuts', 'Tastaturkürzel in der App', 'In-app keyboard shortcuts', 'übersicht hilfe help', '#open-shortcut-help-btn'),

  entry('styles', 'Smart Context', 'Smart Context', 'app erkennung diktat', '#vt-smart-context-toggle'),
  entry('styles', 'Wörter automatisch lernen', 'Learn words automatically', 'wörterbuch auto add korrektur dictionary', '#vt-auto-add-words-toggle'),
  entry('styles', 'Diktat-Stile je App', 'Dictation styles per app', 'formell locker e-mail chat slack tonfall formal casual', '#vt-app-styles-card'),
  entry('styles', 'Wörterbuch', 'Dictionary', 'vokabular glossar fachbegriffe namen schreibweise vocabulary', '#vt-dictionary-card'),
  entry('styles', 'Textbausteine', 'Text replacements', 'ersetzungen snippets kürzel', '#vt-replacements-card'),

  entry('meetings', 'Meetings automatisch starten & beenden', 'Start & stop meetings automatically', 'aufnahme teams zoom meet facetime recording', '#auto-record-meetings-toggle'),
  entry('meetings', 'Einwilligungs-Erinnerung', 'Consent reminder', 'zustimmung aufnahme datenschutz', '#consent-reminder-toggle'),
  entry('meetings', 'Breite der Meeting-Seite', 'Meeting page width', 'layout standard breit füllen wide', '#settings-width-control'),
  entry('meetings', 'Antworthilfe im Termin', 'Live answer help', 'overlay frage kunde antwort ki tastenkürzel shortcut hotkey', '#live-assist-card'),
  entry('meetings', 'Spickzettel-Tastenkürzel', 'Cheat sheet shortcut', 'overlay shortcut hotkey notizen', '#cheat-sheet-shortcut-row'),
  entry('meetings', 'Overlays bei Bildschirmfreigabe ausblenden', 'Hide overlays while sharing', 'teilen freigabe screen share privat', '#live-assist-hide-toggle', '#live-assist-card'),
  entry('meetings', 'Modell der Antworthilfe', 'Answer help model', 'provider anbieter schnell llm', '#live-assist-provider-select', '#live-assist-card'),
  entry('meetings', 'Kalender (EventKit & ICS)', 'Calendar (EventKit & ICS)', 'google outlook feed abonnieren sync termine', '#calendar-card'),
  entry('meetings', 'Granola importieren', 'Import from Granola', 'export csv zip', '#settings-open-granola-import-btn'),

  entry('tasks', 'Automatische Aufgabenerkennung', 'Automatic task detection', 'kontext todo vorschläge', '#context-tasks-enabled-toggle'),
  entry('tasks', 'Erkennungs-Modus für Aufgaben', 'Task detection mode', 'hybrid lokal offline', '#context-tasks-mode-select'),
  entry('tasks', 'Benachrichtigungen bei Aufgaben', 'Task notifications', 'mitteilungen macos hinweise', '#context-tasks-notify-toggle'),
  entry('tasks', 'Sichere Aufgaben direkt übernehmen', 'Auto-accept confident tasks', 'vorschlag konfidenz 94', '#context-tasks-auto-accept-toggle'),
  entry('tasks', 'Aufgaben automatisch als erledigt markieren', 'Mark tasks complete automatically', 'abschluss abhaken', '#settings-context-tasks-auto-complete-toggle'),

  entry('privacy', 'Welche Apps backtext sieht', 'Which apps backtext sees', 'erfassung ausnahmen datenschutz capture modus', '#privacy-capture-mode-select'),
  entry('privacy', 'Passwörter & Kartendaten verbergen', 'Hide passwords & card numbers', 'scrubber geheimnisse secrets datenschutz', '#privacy-scrub-secrets-toggle'),
  entry('privacy', 'Apps ausschließen', 'Exclude apps', 'ausnahme blockieren datenschutz', '#privacy-section-apps'),
  entry('privacy', 'Websites ausschließen', 'Exclude websites', 'ausnahme blockieren domain browser datenschutz', '#privacy-section-websites'),
  entry('privacy', 'Fenstertitel-Regeln', 'Window title rules', 'muster blockieren pattern datenschutz', '#privacy-section-windows'),
  entry('privacy', 'Kontext aufbewahren', 'Keep context for', 'aufbewahrung löschen frist tage retention automatisch datenschutz', '#retention-days-select'),
  entry('privacy', 'Firmenlogos laden', 'Load company logos', 'favicon internet datenschutz bilder', '#company-logos-toggle'),

  entry('mcp', 'MCP-Server aktivieren', 'Enable MCP server', 'agenten stdio http', '#mcp-policy-enabled'),
  entry('mcp', 'Live-Arbeitskontext für Agenten', 'Live context for agents', 'freigeben zugriff get_live_context', '#mcp-policy-allow_live_context'),
  entry('mcp', 'Volltranskripte für Agenten', 'Full transcripts for agents', 'freigeben zugriff', '#mcp-policy-allow_raw_transcripts'),
  entry('mcp', 'Screen-Captures & OCR für Agenten', 'Screen captures & OCR for agents', 'freigeben zugriff screenshots', '#mcp-policy-allow_screenshare_ocr'),
  entry('mcp', 'Zwischenablage für Agenten', 'Clipboard for agents', 'freigeben zugriff', '#mcp-policy-allow_clipboard'),
  entry('mcp', 'Agenten-Erkenntnisse speichern', 'Save agent insights', 'writeback zurückspeichern', '#mcp-policy-allow_agent_writeback'),
  entry('mcp', 'Agenten anbinden', 'Connect agents', 'claude desktop cursor windsurf codex antigravity client einrichtung snippet setup', '#mcp-clients-section'),
  entry('mcp', 'Remote-Sync', 'Remote sync', 'cloud server replik hermes self-hosted', '#cloud-sync-section'),
  entry('mcp', 'MCP-Audit-Log', 'MCP audit log', 'protokoll zugriffe', '#mcp-audit-log-section'),

  entry('system', 'Autostart beim Login', 'Launch at login', 'starten startup', '#autostart-toggle'),
  entry('system', 'Aus dem Dock ausblenden', 'Hide Dock icon', 'menüleiste menubar symbol', '#hide-dock-icon-toggle'),
  entry('system', 'Bei neuen Versionen benachrichtigen', 'Notify about new versions', 'update mitteilung', '#notify-updates-toggle'),
  entry('system', 'Anonyme Nutzerzahlen', 'Anonymous user count', 'statistik nutzungsstatistik telemetrie tracking datenschutz analytics', '#usage-stats-toggle', '#autostart-toggle'),
  entry('system', 'Nach Updates suchen', 'Check for updates', 'version installieren aktualisieren', '#in-app-updater-card'),
  entry('system', 'Papierkorb', 'Trash', 'gelöscht wiederherstellen rückgängig meetings kontakte restore undo', '#trash-card'),
  entry('system', 'Backup', 'Backup', 'sicherung sichern export wiederherstellen einspielen datenbank restore', '#backup-card', '#trash-card'),
  entry('system', 'Setup-Guide', 'Setup guide', 'einrichtung tour anleitung', '#settings-setup-guide-card', '#updates-card'),
  entry('system', 'Berechtigung: Bedienungshilfen', 'Permission: Accessibility', 'macos rechte freigabe', '#permission-accessibility'),
  entry('system', 'Berechtigung: Bildschirmaufnahme', 'Permission: Screen recording', 'macos rechte freigabe system-audio', '#permission-screen'),
  entry('system', 'Berechtigung: Mikrofon', 'Permission: Microphone', 'macos rechte freigabe', '#permission-microphone'),
  entry('system', 'Berechtigung: Kalender', 'Permission: Calendar', 'macos rechte freigabe eventkit', '#permission-calendar'),
];

const normalize = (text: string) =>
  text.toLowerCase().normalize('NFD').replace(/\p{Diacritic}/gu, '').replace(/ß/g, 'ss');

/** Every word must match somewhere; hits in the visible label rank above keyword hits. */
export function searchSettings(query: string, lang: Language): SettingsSearchEntry[] {
  const words = normalize(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) return SETTINGS_SEARCH_INDEX;
  const scored: Array<{ item: SettingsSearchEntry; score: number }> = [];
  for (const item of SETTINGS_SEARCH_INDEX) {
    const label = normalize(item.label[lang]);
    const rest = normalize(
      [item.label.de, item.label.en, ...Object.values(SETTINGS_TAB_LABELS[item.tab]), item.keywords].join(' '),
    );
    let score = 0;
    for (const word of words) {
      if (label.startsWith(word)) score += 4;
      else if (label.split(/[^\p{L}\p{N}]+/u).some((part) => part.startsWith(word))) score += 3;
      else if (label.includes(word)) score += 2;
      else if (rest.includes(word)) score += 1;
      else {
        score = -1;
        break;
      }
    }
    if (score > 0) scored.push({ item, score });
  }
  return scored.sort((a, b) => b.score - a.score).map((s) => s.item);
}

/** Scrolls to a setting, focuses its control and highlights it briefly. */
export function revealSetting(targets: string[]): void {
  const found = targets
    .map((selector) => document.querySelector<HTMLElement>(selector))
    .find((el) => el !== null);
  if (!found) return;
  const row = found.closest<HTMLElement>('.settings-toggle-row, .privacy-setting-card') ?? found;
  row.scrollIntoView?.({ block: 'center' });
  const focusable = 'input, select, textarea, button';
  const control = found.matches(focusable) ? found : found.querySelector<HTMLElement>(focusable);
  control?.focus({ preventScroll: true });
  row.classList.add('settings-search-hit');
  window.setTimeout(() => row.classList.remove('settings-search-hit'), 1800);
}
