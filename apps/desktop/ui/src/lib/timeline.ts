import type { TrackClipSegment } from "./ipc";

export function timeline(duration: number, clips: TrackClipSegment[] = []) {
  const intervals: TrackClipSegment[] = [];
  for (const { start_ms, end_ms } of [...clips].sort((a,b) => a.start_ms-b.start_ms)) {
    const start = Math.max(0, start_ms), end = Math.min(duration, end_ms);
    if (end <= start) continue;
    const last = intervals.at(-1);
    if (last && last.end_ms >= start) last.end_ms = Math.max(last.end_ms, end);
    else intervals.push({start_ms: start, end_ms: end});
  }
  if (!intervals.length) intervals.push({ start_ms: 0, end_ms: Math.max(0, duration) });
  const length = intervals.reduce((n,s) => n + s.end_ms - s.start_ms, 0);
  const elapsed = (raw: number) => intervals.reduce((n,s) =>
    n + Math.max(0, Math.min(raw, s.end_ms) - s.start_ms), 0);
  function original(ms: number) {
    let left = Math.max(0,ms);
    for (const s of intervals) {
      const size = s.end_ms - s.start_ms;
      if (left < size) return s.start_ms + left;
      left -= size;
    }
    return intervals[intervals.length - 1].end_ms;
  }
  const valid = (ms: number) => intervals.some(s => ms >= s.start_ms && ms < s.end_ms);
  return { length, elapsed, original, valid, skip: (ms: number, delta: number) => original(elapsed(ms) + delta) };
}
