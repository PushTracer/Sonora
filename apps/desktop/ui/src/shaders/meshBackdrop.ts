export const MESH_VERT_SHADER = `#version 300 es
precision highp float;
in vec2 a_pos;
out vec2 v_uv;
void main() {
  v_uv = a_pos * 0.5 + 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

export const MESH_FRAG_SHADER = `#version 300 es
precision highp float;

in vec2 v_uv;
out vec4 fragColor;

uniform float u_time;
uniform float u_bass;
uniform vec2 u_resolution;
uniform vec3 u_colors[5];

// Subtle blue-noise-like hash dithering to eliminate 8-bit dark gradient banding (~1.5/255).
float dither(vec2 coord) {
  return (fract(sin(dot(coord, vec2(12.9898, 78.233))) * 43758.5453) - 0.5) * (1.5 / 255.0);
}

void main() {
  vec2 uv = v_uv;
  float aspect = u_resolution.x / max(1.0, u_resolution.y);
  vec2 p = (uv - 0.5) * vec2(aspect, 1.0);

  float t = u_time * 0.14;
  float breath = 1.0 + u_bass * 0.06;

  vec2 centers[5];
  centers[0] = vec2(sin(t * 0.85) * 0.42, cos(t * 0.65) * 0.30) * breath;
  centers[1] = vec2(cos(t * 0.72 + 1.4) * 0.48, sin(t * 0.90 + 0.8) * 0.34) * breath;
  centers[2] = vec2(sin(t * 0.60 + 2.8) * 0.45, sin(t * 0.75 + 2.1) * 0.36) * breath;
  centers[3] = vec2(cos(t * 0.95 + 4.2) * 0.38, cos(t * 0.62 + 3.5) * 0.42) * breath;
  centers[4] = vec2(sin(t * 0.50 + 5.1) * 0.22, cos(t * 0.55 + 4.8) * 0.18);

  vec3 col = vec3(0.0);
  float totalWeight = 0.001;

  for (int i = 0; i < 5; i++) {
    float d = length(p - centers[i]);
    float w = exp(-d * d * (2.6 - u_bass * 0.35));
    col += u_colors[i] * w;
    totalWeight += w;
  }

  col /= totalWeight;
  // Dark luxury vignette keeping Apple Music legibility.
  float vig = 1.0 - smoothstep(0.35, 1.15, length(p));
  col *= mix(0.28, 0.58, vig) * (1.0 + u_bass * 0.04);
  col += dither(gl_FragCoord.xy);

  fragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
}
`;

export function hexToRgbNorm(hex: string): [number, number, number] {
  const clean = hex.replace("#", "");
  if (clean.length !== 6) return [0.18, 0.22, 0.36];
  const r = parseInt(clean.slice(0, 2), 16) / 255;
  const g = parseInt(clean.slice(2, 4), 16) / 255;
  const b = parseInt(clean.slice(4, 6), 16) / 255;
  return [r, g, b];
}
