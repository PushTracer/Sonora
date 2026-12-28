export interface ParsedLyricLine {
  timeMs: number;
  text: string;
  translation?: string;
  words?: {start:number; text:string}[];
}

const TIME_TAG_RE = /\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]/g;

/** A positive LRC offset advances the lyric, as does the per-track adjustment. */
export function embeddedOffset(raw: string): number {
  const match = /^\s*\[offset:\s*([+-]?\d+)\s*\]\s*$/im.exec(raw);
  const offset = Number(match?.[1]);
  return Number.isSafeInteger(offset) ? offset : 0;
}

/** Last line at or before the playback clock. No active line during the intro. */
export function lyricIndexAt(lines: readonly ParsedLyricLine[], time: number): number {
  let lo = 0, hi = lines.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (lines[mid].timeMs <= time) lo = mid + 1;
    else hi = mid;
  }
  return lo - 1;
}

export function parseLrcClient(raw: string): ParsedLyricLine[] {
  const offset = embeddedOffset(raw);
  const map = new Map<number, ParsedLyricLine>();
  for (const rawLine of raw.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    TIME_TAG_RE.lastIndex = 0;
    const times: number[] = [];
    let lastEnd = 0;
    let match: RegExpExecArray | null;
    while ((match = TIME_TAG_RE.exec(line)) !== null) {
      if (match.index !== lastEnd) break;
      lastEnd = match.index + match[0].length;
      const mins = Number(match[1]);
      const secs = Number(match[2]);
      const fracStr = match[3] ?? "";
      const fracMs =
        fracStr.length === 1
          ? Number(fracStr) * 100
          : fracStr.length === 2
            ? Number(fracStr) * 10
            : fracStr.length >= 3
              ? Number(fracStr.slice(0, 3))
              : 0;
      times.push(mins * 60_000 + secs * 1000 + fracMs);
    }
    if (times.length === 0) continue;
    const rest = line.slice(lastEnd).trim();
    const wordTag = /<(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?>/g;
    const tags = Array.from(rest.matchAll(wordTag));
    const text = rest.replace(wordTag, "");
    const words = tags.map((tag,i) => ({
      start: Number(tag[1])*60000+Number(tag[2])*1000+Number((tag[3]??"").padEnd(3,"0")),
      text: rest.slice(tag.index!+tag[0].length, tags[i+1]?.index)
    })).filter(w=>w.text.length>0);
    const timed = words.length>0 && tags[0].index===0 && words.every((w,i)=>i===0 || w.start>=words[i-1].start);
    if (!text) continue;
    for (const rawTime of times) {
      const ts = rawTime - offset;
      const existing = map.get(ts);
      if (existing) {
        if (!existing.translation && existing.text !== text) {
          existing.translation = text;
        }
      } else {
        map.set(ts, { timeMs: ts, text, words: timed ? words.map(w => ({...w, start:w.start + ts - times[0]})) : undefined });
      }
    }
  }
  return Array.from(map.values()).sort((a, b) => a.timeMs - b.timeMs);
}
