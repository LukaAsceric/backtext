import type { ActionItem, Language, MeetingDetail } from '../types';
import { formatDurationMs } from './i18n';
import { isSafeRasterImageSrc } from './mediaSafety';

export interface ExportDocument {
  title: string;
  markdown: string;
}

function header(detail: MeetingDetail, lang: Language): string {
  const { meeting } = detail;
  // With the weekday in front: a line starting with "1. Januar" would be a Markdown list
  const date = new Date(meeting.started_at).toLocaleString(lang === 'de' ? 'de-DE' : 'en-GB', {
    dateStyle: 'full',
    timeStyle: 'short',
  });
  const names = meeting.participants.map((p) => p.display_name).join(', ');
  return [`# ${meeting.title}`, '', names ? `${date} · ${names}` : date].join('\n');
}

function taskList(items: ActionItem[]): string {
  return items
    .map((a) => {
      const due = a.due_hint ? ` (${a.due_hint})` : '';
      return `- [${a.completed ? 'x' : ' '}] **${a.owner}:** ${a.task}${due}`;
    })
    .join('\n');
}

/** [MM:SS] and [Notiz] only mean something inside backtext. */
function stripAppMarkers(markdown: string): string {
  return markdown
    .replace(/[ \t]*\[(?:(?:\d+:)?\d{1,2}:\d{2}|Notiz|Note)\]/gi, '')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

export function buildNotesExport(detail: MeetingDetail, lang: Language): ExportDocument {
  const { meeting } = detail;
  const notes = stripAppMarkers(
    meeting.enhanced_markdown || meeting.executive_summary || meeting.raw_user_notes,
  );
  const parts = [header(detail, lang), notes];
  const listsTasks = /^#+\s*(action items|aufgaben|nächste schritte|next steps)/im.test(notes);
  if (meeting.action_items.length > 0 && !listsTasks) {
    parts.push(`## ${lang === 'de' ? 'Aufgaben' : 'Action items'}\n\n${taskList(meeting.action_items)}`);
  }
  return { title: meeting.title, markdown: `${parts.filter(Boolean).join('\n\n')}\n` };
}

export function buildTranscriptExport(detail: MeetingDetail, lang: Language): ExportDocument {
  const turns: string[] = [];
  let speaker = '';
  for (const seg of detail.transcript) {
    if (seg.speaker_name !== speaker) {
      speaker = seg.speaker_name;
      turns.push(`**${speaker}** [${formatDurationMs(seg.start_ms)}]\n${seg.text.trim()}`);
    } else {
      turns[turns.length - 1] += ` ${seg.text.trim()}`;
    }
  }
  const suffix = lang === 'de' ? 'Transkript' : 'Transcript';
  return {
    title: `${detail.meeting.title} (${suffix})`,
    markdown: `${[header(detail, lang), ...turns].join('\n\n')}\n`,
  };
}

const escapeHtml = (s: string) =>
  s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

function inlineHtml(text: string): string {
  return escapeHtml(text.replace(/\\([*_[\]`])/g, '$1'))
    .split(/(`[^`]+`)/)
    .map((part) =>
      part.length > 2 && part.startsWith('`') && part.endsWith('`')
        ? `<code>${part.slice(1, -1)}</code>`
        : part
            .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
            .replace(/\*([^*\s][^*]*)\*/g, '<em>$1</em>'),
    )
    .join('');
}

/**
 * Real headings and lists, so pasting into mail, Word or Notion keeps the structure.
 * Everything is escaped first, only the tags written here end up in the result.
 */
export function markdownToHtml(markdown: string): string {
  const out: string[] = [];
  const openLists: Array<{ tag: 'ul' | 'ol'; indent: number }> = [];
  const closeLists = (downTo = -1) => {
    while (openLists.length > 0 && openLists[openLists.length - 1].indent > downTo) {
      out.push(`</li></${openLists.pop()!.tag}>`);
    }
  };
  let paragraph: string[] = [];
  const closeParagraph = () => {
    if (paragraph.length > 0) out.push(`<p>${paragraph.join('<br>')}</p>`);
    paragraph = [];
  };

  for (const raw of markdown.split('\n')) {
    const line = raw.trim();
    const item = /^(\s*)([-*•]|\d+\.)\s+(.+)$/.exec(raw);
    if (item) {
      closeParagraph();
      const indent = item[1].replace(/\t/g, '  ').length;
      const tag = /\d/.test(item[2]) ? 'ol' : 'ul';
      closeLists(indent);
      const current = openLists[openLists.length - 1];
      if (current?.indent === indent && current.tag === tag) {
        out.push('</li>');
      } else {
        if (current?.indent === indent) closeLists(indent - 1);
        out.push(`<${tag}>`);
        openLists.push({ tag, indent });
      }
      const task = /^\[([ xX✓])\]\s+(.+)$/.exec(item[3]);
      out.push(
        task
          ? `<li>${task[1] === ' ' ? '☐' : '☑'} ${inlineHtml(task[2])}`
          : `<li>${inlineHtml(item[3])}`,
      );
      continue;
    }
    closeLists();
    const heading = /^(#{1,6})\s+(.+)$/.exec(line);
    const image = /^!\[([^\]]*)\]\(([^)]+)\)$/.exec(line);
    if (!line) {
      closeParagraph();
    } else if (heading) {
      closeParagraph();
      const level = heading[1].length;
      out.push(`<h${level}>${inlineHtml(heading[2])}</h${level}>`);
    } else if (image) {
      closeParagraph();
      if (isSafeRasterImageSrc(image[2])) {
        out.push(`<p><img src="${escapeHtml(image[2].trim())}" alt="${escapeHtml(image[1])}"></p>`);
      }
    } else if (line === '---' || line === '***') {
      closeParagraph();
      out.push('<hr>');
    } else if (line.startsWith('> ')) {
      closeParagraph();
      out.push(`<blockquote>${inlineHtml(line.slice(2))}</blockquote>`);
    } else {
      paragraph.push(inlineHtml(line));
    }
  }
  closeParagraph();
  closeLists();
  return out.join('\n');
}

/** Copies formatted text plus Markdown for plain-text targets. */
export async function copyDocument(doc: ExportDocument): Promise<void> {
  if (typeof ClipboardItem !== 'undefined' && navigator.clipboard.write) {
    try {
      await navigator.clipboard.write([
        new ClipboardItem({
          'text/html': new Blob([markdownToHtml(doc.markdown)], { type: 'text/html' }),
          'text/plain': new Blob([doc.markdown], { type: 'text/plain' }),
        }),
      ]);
      return;
    } catch {
      // Fall back to plain text below
    }
  }
  await navigator.clipboard.writeText(doc.markdown);
}

const PRINT_ROOT_ID = 'print-root';

/** Fills the element that replaces the app in print. It stays until the next print job. */
export function preparePrint(doc: ExportDocument): void {
  let root = document.getElementById(PRINT_ROOT_ID);
  if (!root) {
    root = document.createElement('article');
    root.id = PRINT_ROOT_ID;
    document.body.appendChild(root);
  }
  root.innerHTML = markdownToHtml(doc.markdown);
}
