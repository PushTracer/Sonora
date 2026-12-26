import { useEffect, useRef } from "react";
import { latestSpectrum } from "../lib/liveBus";
import { hexToRgbNorm, MESH_FRAG_SHADER, MESH_VERT_SHADER } from "../shaders/meshBackdrop";

const DEFAULT_MESH = ["#4B6BFF", "#2C3357", "#1B2038", "#6F52E6", "#284A73"];

interface MeshBackdropProps {
  colors: string[] | null;
  active: boolean;
}

/**
 * Lightweight WebGL2 fluid mesh gradient background.
 * Features 1.2s palette crossfade, subtle low-frequency bass breathing, film dithering,
 * and automatic `rAF` suspension when hidden or outside the active stage.
 */
export function MeshBackdrop({ colors, active }: MeshBackdropProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const targetColorsRef = useRef<Float32Array>(new Float32Array(15));
  const currentColorsRef = useRef<Float32Array>(new Float32Array(15));

  useEffect(() => {
    const palette = colors && colors.length >= 5 ? colors : DEFAULT_MESH;
    for (let i = 0; i < 5; i++) {
      const [r, g, b] = hexToRgbNorm(palette[i]);
      targetColorsRef.current[i * 3] = r;
      targetColorsRef.current[i * 3 + 1] = g;
      targetColorsRef.current[i * 3 + 2] = b;
    }
  }, [colors]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !active) return;

    const gl = canvas.getContext("webgl2", { antialias: false, powerPreference: "low-power" });
    if (!gl) return;

    // Seed current colors immediately on mount.
    currentColorsRef.current.set(targetColorsRef.current);

    const compile = (type: number, source: string) => {
      const shader = gl.createShader(type)!;
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      return shader;
    };

    const vs = compile(gl.VERTEX_SHADER, MESH_VERT_SHADER);
    const fs = compile(gl.FRAGMENT_SHADER, MESH_FRAG_SHADER);
    const program = gl.createProgram()!;
    gl.attachShader(program, vs);
    gl.attachShader(program, fs);
    gl.linkProgram(program);
    gl.useProgram(program);

    const quad = new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, quad, gl.STATIC_DRAW);

    const posLoc = gl.getAttribLocation(program, "a_pos");
    gl.enableVertexAttribArray(posLoc);
    gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 0, 0);

    const uTime = gl.getUniformLocation(program, "u_time");
    const uBass = gl.getUniformLocation(program, "u_bass");
    const uRes = gl.getUniformLocation(program, "u_resolution");
    const uColors = gl.getUniformLocation(program, "u_colors");

    const resize = () => {
      const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
      const w = Math.max(1, Math.floor(canvas.clientWidth * dpr));
      const h = Math.max(1, Math.floor(canvas.clientHeight * dpr));
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
        gl.viewport(0, 0, w, h);
      }
    };
    resize();
    window.addEventListener("resize", resize);

    let rafId = 0;
    let lastTs = performance.now();
    let elapsed = 0;
    let smoothedBass = 0;
    let running = !document.hidden;

    const frame = (ts: number) => {
      if (!running) return;
      const dt = Math.min(0.05, (ts - lastTs) / 1000);
      lastTs = ts;
      elapsed += dt;

      // 1.2s smooth palette crossfade.
      const blend = 1 - Math.exp(-dt * 2.5);
      for (let i = 0; i < 15; i++) {
        currentColorsRef.current[i] +=
          (targetColorsRef.current[i] - currentColorsRef.current[i]) * blend;
      }

      // Low-pass smoothed lowest 3 FFT bands.
      const bassRaw = (latestSpectrum[0] + latestSpectrum[1] + latestSpectrum[2]) / 3;
      smoothedBass += (bassRaw - smoothedBass) * 0.12;

      gl.uniform1f(uTime, elapsed);
      gl.uniform1f(uBass, smoothedBass);
      gl.uniform2f(uRes, canvas.width, canvas.height);
      gl.uniform3fv(uColors, currentColorsRef.current);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

      rafId = requestAnimationFrame(frame);
    };

    const onVisibility = () => {
      running = !document.hidden && active;
      if (running) {
        lastTs = performance.now();
        rafId = requestAnimationFrame(frame);
      } else {
        cancelAnimationFrame(rafId);
      }
    };
    document.addEventListener("visibilitychange", onVisibility);

    if (running) {
      rafId = requestAnimationFrame(frame);
    }

    return () => {
      running = false;
      cancelAnimationFrame(rafId);
      window.removeEventListener("resize", resize);
      document.removeEventListener("visibilitychange", onVisibility);
      gl.deleteBuffer(buf);
      gl.deleteProgram(program);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      gl.getExtension("WEBGL_lose_context")?.loseContext();
      canvas.width = 1;
      canvas.height = 1;
    };
  }, [active]);

  const fallbackGrad = `radial-gradient(circle at 20% 20%, ${(colors?.[0] ?? DEFAULT_MESH[0])}55, transparent 60%), radial-gradient(circle at 80% 80%, ${(colors?.[3] ?? DEFAULT_MESH[3])}44, transparent 60%), #0e1018`;

  return (
    <canvas
      ref={canvasRef}
      className="pointer-events-none fixed inset-0 -z-10 h-full w-full"
      style={{ background: fallbackGrad }}
    />
  );
}
