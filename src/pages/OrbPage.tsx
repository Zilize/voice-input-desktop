import { useEffect, useRef, useState } from "react";
import { Check, Mic } from "lucide-react";
import {
  isTauriRuntime,
  listenOrbAudioLevel,
  listenOrbState,
  notifyOrbFadeOutDone,
} from "../lib/tauri";
import type { OrbUiEvent } from "../types/ipc";

type OrbVisualMode = "listening" | "polishing" | "done" | "fallback" | "error";

interface RippleRing {
  radius: number;
  maxRadius: number;
  alpha: number;
  speed: number;
  lineWidth: number;
}

const CANVAS_SIZE = 160;
const CENTER = CANVAS_SIZE / 2;
const CORE_RADIUS = 28; // 56px diameter core circle

export function OrbPage() {
  const [visible, setVisible] = useState(!isTauriRuntime());
  const [mode, setMode] = useState<OrbVisualMode>("listening");
  const [toast, setToast] = useState<string | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const targetLevelRef = useRef(0);
  const smoothLevelRef = useRef(0);
  const modeRef = useRef<OrbVisualMode>("listening");
  const visibleRef = useRef(!isTauriRuntime());
  const fadeOutTimerRef = useRef<number | null>(null);
  const fadeOutNotifiedRef = useRef(false);

  useEffect(() => {
    modeRef.current = mode;
  }, [mode]);

  useEffect(() => {
    visibleRef.current = visible;
  }, [visible]);

  useEffect(() => {
    document.documentElement.classList.add("orb-mode");
    return () => {
      document.documentElement.classList.remove("orb-mode");
    };
  }, []);

  // Subscribe to Tauri backend Orb state & audio amplitude events.
  useEffect(() => {
    let unlistenState: (() => void) | undefined;
    let unlistenLevel: (() => void) | undefined;
    let demoInterval: number | undefined;

    function clearFadeTimer() {
      if (fadeOutTimerRef.current !== null) {
        window.clearTimeout(fadeOutTimerRef.current);
        fadeOutTimerRef.current = null;
      }
    }

    function completeFadeOut() {
      clearFadeTimer();
      if (!fadeOutNotifiedRef.current) {
        fadeOutNotifiedRef.current = true;
        void notifyOrbFadeOutDone();
      }
    }

    function handleEvent(evt: OrbUiEvent) {
      switch (evt.kind) {
        case "show":
          clearFadeTimer();
          fadeOutNotifiedRef.current = false;
          setToast(null);
          setMode("listening");
          // Double RAF ensures initial opacity-0 frame paints before transitioning in.
          requestAnimationFrame(() => {
            requestAnimationFrame(() => {
              setVisible(true);
            });
          });
          break;
        case "listening":
          setToast(null);
          setMode("listening");
          break;
        case "polishing":
          targetLevelRef.current = 0;
          setMode("polishing");
          break;
        case "done":
          targetLevelRef.current = 0;
          setMode("done");
          break;
        case "fallback":
          targetLevelRef.current = 0;
          setMode("fallback");
          setToast(evt.message);
          break;
        case "error":
          targetLevelRef.current = 0;
          setMode("error");
          setToast(evt.message);
          break;
        case "hide":
          targetLevelRef.current = 0;
          fadeOutNotifiedRef.current = false;
          setVisible(false);
          clearFadeTimer();
          fadeOutTimerRef.current = window.setTimeout(completeFadeOut, 240);
          break;
        case "audio_level":
          targetLevelRef.current = Math.max(0, Math.min(1, evt.level));
          break;
      }
    }

    if (isTauriRuntime()) {
      (async () => {
        unlistenState = await listenOrbState(handleEvent);
        unlistenLevel = await listenOrbAudioLevel((level) => {
          targetLevelRef.current = Math.max(0, Math.min(1, level));
        });
      })();
    } else {
      // Browser preview mode: drive realistic speech-like amplitude bursts automatically.
      let tick = 0;
      demoInterval = window.setInterval(() => {
        tick += 1;
        const burst = Math.max(0, Math.sin(tick * 0.25) * 0.6 + Math.sin(tick * 0.67) * 0.4);
        targetLevelRef.current = burst * 0.92;
      }, 60);
    }

    return () => {
      clearFadeTimer();
      unlistenState?.();
      unlistenLevel?.();
      if (demoInterval !== undefined) {
        window.clearInterval(demoInterval);
      }
    };
  }, []);

  // Audio-reactive concentric ripple ring renderer on Retina-aware HTML5 Canvas.
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    canvas.width = CANVAS_SIZE * dpr;
    canvas.height = CANVAS_SIZE * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const rings: RippleRing[] = [];
    let lastSpawn = 0;
    let rafId = 0;
    let breathPhase = 0;

    const render = (now: number) => {
      rafId = requestAnimationFrame(render);
      ctx.clearRect(0, 0, CANVAS_SIZE, CANVAS_SIZE);

      const curMode = modeRef.current;
      const target = curMode === "listening" ? targetLevelRef.current : 0;
      const smooth = smoothLevelRef.current;
      // Fast attack, smooth organic decay.
      const factor = target > smooth ? 0.32 : 0.12;
      const level = smooth + (target - smooth) * factor;
      smoothLevelRef.current = level;

      if (curMode === "listening" && visibleRef.current) {
        breathPhase += 0.04;
        // Subtle ambient halo even during quiet pauses so user knows mic is live.
        const ambientRadius = CORE_RADIUS + 5 + Math.sin(breathPhase) * 2.5 + level * 9;
        ctx.beginPath();
        ctx.arc(CENTER, CENTER, ambientRadius, 0, Math.PI * 2);
        ctx.strokeStyle = `rgba(56, 189, 248, ${0.18 + level * 0.28})`;
        ctx.lineWidth = 1.5;
        ctx.stroke();

        // Emit concentric ripple rings paced by real-time audio amplitude.
        const minInterval = Math.max(130, 420 - level * 280);
        if (level > 0.07 && now - lastSpawn >= minInterval) {
          lastSpawn = now;
          rings.push({
            radius: CORE_RADIUS + 2,
            maxRadius: CORE_RADIUS + 18 + level * 30, // up to 76px inside 80px half-canvas (zero clipping)
            alpha: Math.min(0.75, 0.28 + level * 0.5),
            speed: 0.55 + level * 0.85,
            lineWidth: 1.4 + level * 1.4,
          });
        }
      }

      // Advance and draw expanding concentric rings.
      for (let i = rings.length - 1; i >= 0; i -= 1) {
        const ring = rings[i];
        ring.radius += ring.speed;
        const progress = (ring.radius - CORE_RADIUS) / (ring.maxRadius - CORE_RADIUS);
        if (progress >= 1) {
          rings.splice(i, 1);
          continue;
        }
        const easedAlpha = ring.alpha * (1 - progress) * (1 - progress);
        ctx.beginPath();
        ctx.arc(CENTER, CENTER, ring.radius, 0, Math.PI * 2);
        ctx.strokeStyle = `rgba(56, 189, 248, ${easedAlpha.toFixed(3)})`;
        ctx.lineWidth = Math.max(0.6, ring.lineWidth * (1 - progress * 0.45));
        ctx.stroke();
      }
    };

    rafId = requestAnimationFrame(render);
    return () => cancelAnimationFrame(rafId);
  }, []);

  function handleTransitionEnd(e: React.TransitionEvent<HTMLDivElement>) {
    if (e.propertyName === "opacity" && !visible && !fadeOutNotifiedRef.current) {
      fadeOutNotifiedRef.current = true;
      if (fadeOutTimerRef.current !== null) {
        window.clearTimeout(fadeOutTimerRef.current);
        fadeOutTimerRef.current = null;
      }
      void notifyOrbFadeOutDone();
    }
  }

  const coreBorderClass =
    mode === "done"
      ? "ring-emerald-400/80 shadow-[0_8px_24px_rgba(16,185,129,0.32)]"
      : mode === "error"
        ? "ring-rose-400/80 shadow-[0_8px_24px_rgba(244,63,94,0.30)]"
        : mode === "fallback"
          ? "ring-amber-400/80 shadow-[0_8px_24px_rgba(245,158,11,0.28)]"
          : "ring-sky-400/45 shadow-[0_10px_28px_rgba(15,23,42,0.42)]";

  return (
    <div
      data-testid="orb-root"
      data-visible={visible ? "true" : "false"}
      data-mode={mode}
      onTransitionEnd={handleTransitionEnd}
      className={`relative flex h-[160px] w-[160px] items-center justify-center transition-all ${
        visible
          ? "opacity-100 scale-100 duration-220 ease-[cubic-bezier(0.16,1,0.3,1)]"
          : "opacity-0 scale-[0.9] duration-200 ease-in"
      }`}
    >
      {/* Concentric audio-reactive ripples */}
      <canvas
        data-testid="orb-canvas"
        ref={canvasRef}
        className="pointer-events-none absolute inset-0 h-[160px] w-[160px]"
      />

      {/* Optional ultra-light toast bubble only for clipboard fallback or errors */}
      {toast && (
        <div className="pointer-events-none absolute top-2 left-1/2 -translate-x-1/2 max-w-[152px] truncate rounded-full bg-slate-900/92 px-2.5 py-1 text-[10px] font-medium text-slate-100 shadow-md ring-1 ring-white/10">
          {toast}
        </div>
      )}

      {/* Core 56px circular microphone button */}
      <div
        className={`relative flex h-[56px] w-[56px] items-center justify-center rounded-full bg-slate-900/95 ring-1 backdrop-blur-md transition-all duration-200 ${coreBorderClass}`}
      >
        {/* Subtle rotating light arc while polishing written expression */}
        {mode === "polishing" && (
          <svg
            className="orb-spinner pointer-events-none absolute -inset-[3px] h-[62px] w-[62px]"
            viewBox="0 0 62 62"
          >
            <circle
              cx="31"
              cy="31"
              r="29"
              fill="none"
              stroke="rgba(56,189,248,0.85)"
              strokeWidth="2.2"
              strokeLinecap="round"
              strokeDasharray="48 136"
            />
          </svg>
        )}

        {mode === "done" ? (
          <Check className="h-5 w-5 text-emerald-400" strokeWidth={2.4} />
        ) : (
          <Mic
            className={`h-5 w-5 transition-colors duration-200 ${
              mode === "error"
                ? "text-rose-400"
                : mode === "fallback"
                  ? "text-amber-300"
                  : mode === "polishing"
                    ? "text-sky-300"
                    : "text-white"
            }`}
            strokeWidth={2}
          />
        )}
      </div>
    </div>
  );
}
