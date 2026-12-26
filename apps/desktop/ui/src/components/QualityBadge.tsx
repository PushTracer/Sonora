import { useState } from "react";
import type { AudioQualityInfo } from "../lib/ipc";

interface QualityBadgeProps {
  quality: AudioQualityInfo | null;
}

export function QualityBadge({ quality }: QualityBadgeProps) {
  const [hovered, setHovered] = useState(false);

  if (!quality) {
    return null;
  }

  const isHiRes = quality.codec_id === 30251;
  const isLossless = quality.codec_label.toLowerCase().includes("flac");
  const badgeClass = isHiRes
    ? "badge-hires"
    : isLossless
      ? "badge-lossless"
      : "badge-hq";

  const label = isHiRes ? "Hi-Res Lossless" : isLossless ? "Lossless" : quality.codec_label;

  return (
    <div
      className="relative inline-flex items-center"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
    >
      <span
        className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11px] font-medium tracking-tight tabular-nums ${badgeClass}`}
      >
        {isHiRes && (
          <svg width="11" height="10" viewBox="0 0 12 10" fill="none" aria-hidden="true">
            <path
              d="M1 5H2.5L4 1.5L6 8.5L8 3L9.5 5H11"
              stroke="currentColor"
              strokeWidth="1.4"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        )}
        <span>{label}</span>
        {quality.is_fallback && (
          <span
            className="inline-block h-1.5 w-1.5 rounded-full bg-amber-400"
            title="已回退至 HQ AAC"
          />
        )}
      </span>

      {hovered && (
        <div className="glass-dock absolute bottom-full left-1/2 z-50 mb-2 w-56 -translate-x-1/2 rounded-xl p-3 text-xs shadow-2xl">
          <div className="mb-1.5 flex items-center justify-between font-medium text-white/95">
            <span>{quality.codec_label}</span>
            <span className="tabular-nums text-white/60">ID {quality.codec_id}</span>
          </div>
          <div className="space-y-1 text-[11px] text-white/70 tabular-nums">
            <div className="flex justify-between">
              <span>采样率 / 位深</span>
              <span className="text-white/90">
                {(quality.sample_rate / 1000).toFixed(1)} kHz
                {quality.bit_depth ? ` / ${quality.bit_depth}-bit` : ""}
              </span>
            </div>
            <div className="flex justify-between">
              <span>码率</span>
              <span className="text-white/90">{quality.bitrate_kbps} kbps</span>
            </div>
            {quality.cdn_host && (
              <div className="flex justify-between gap-2">
                <span>节点</span>
                <span className="truncate text-white/85">{quality.cdn_host}</span>
              </div>
            )}
            {quality.is_fallback && (
              <div className="mt-1 rounded-md bg-amber-400/15 px-2 py-1 text-amber-200">
                当前稿件无 FLAC，已回退至 HQ AAC
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
