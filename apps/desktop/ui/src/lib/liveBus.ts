/**
 * Zero-React-re-render pub/sub bus for high-frequency binary IPC telemetry:
 * - 20Hz `PlaybackTickChannel` (positionMs, bufferedMs, state)
 * - 60Hz `SpectrumChannel` (32 normalized float32 bands)
 *
 * Components subscribe via `useRef` + direct DOM / Canvas / WebGL uniform writes.
 */

export interface LiveTickFrame {
  positionMs: number;
  bufferedMs: number;
  state: number;
}

type TickListener = (frame: LiveTickFrame) => void;
type SpectrumListener = (bands: Float32Array) => void;

const tickListeners = new Set<TickListener>();
const spectrumListeners = new Set<SpectrumListener>();

export const latestTick: LiveTickFrame = {
  positionMs: 0,
  bufferedMs: 0,
  state: 0,
};

export const latestSpectrum = new Float32Array(32);

export function publishTick(positionMs: number, bufferedMs: number, state: number): void {
  latestTick.positionMs = positionMs;
  latestTick.bufferedMs = bufferedMs;
  latestTick.state = state;
  for (const fn of tickListeners) {
    fn(latestTick);
  }
}

export function subscribeLiveTick(fn: TickListener): () => void {
  tickListeners.add(fn);
  return () => {
    tickListeners.delete(fn);
  };
}

export function publishSpectrum(bands: Float32Array): void {
  const len = Math.min(32, bands.length);
  for (let i = 0; i < len; i++) {
    latestSpectrum[i] = bands[i];
  }
  for (const fn of spectrumListeners) {
    fn(latestSpectrum);
  }
}

export function subscribeLiveSpectrum(fn: SpectrumListener): () => void {
  spectrumListeners.add(fn);
  return () => {
    spectrumListeners.delete(fn);
  };
}
