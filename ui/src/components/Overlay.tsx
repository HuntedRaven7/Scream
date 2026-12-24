import { useEffect, useRef } from "react";

interface Props {
  /** Whether the microphone is live (visible privacy indicator). */
  recording: boolean;
  /** Greyed streaming preview text. */
  partial: string;
  /** Latest committed final text. */
  finalText: string;
  /** Catching-up indicator when ASR RTF is high. */
  catchingUp?: boolean;
}

/**
 * Smooth 60 fps overlay. Audio levels are read from a ref inside a single
 * `requestAnimationFrame` loop, so React never re-renders per audio frame.
 */
export function Overlay({
  recording,
  partial,
  finalText,
  catchingUp = false,
}: Props) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const frameRef = useRef(0);

  useEffect(() => {
    const reducedMotion =
      window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    let raf = 0;
    const draw = () => {
      frameRef.current += 1;
      const width = canvas.width;
      const height = canvas.height;
      ctx.clearRect(0, 0, width, height);
      ctx.fillStyle = recording ? "#2dd4bf" : "#64748b";
      const bars = 16;
      const barWidth = width / bars;
      for (let i = 0; i < bars; i++) {
        const phase = reducedMotion
          ? 0.5
          : (Math.sin(frameRef.current * 0.08 + i * 0.7) + 1) / 2;
        const amp = recording ? (0.2 + currentLevel * 0.8) * phase : 0.08;
        const barHeight = Math.max(2, amp * (height - 6));
        ctx.fillRect(
          i * barWidth + 2,
          (height - barHeight) / 2,
          barWidth - 4,
          barHeight,
        );
      }
      raf = requestAnimationFrame(draw);
    };
    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, [recording]);

  return (
    <output
      className="overlay"
      aria-live="polite"
      aria-label={
        recording ? "Microphone live, recording dictation" : "Dictation idle"
      }
    >
      <canvas ref={canvasRef} width={96} height={28} />
      <span className="mic-indicator">{recording ? "● Live" : "Idle"}</span>
      {catchingUp && <span className="badge">catching up</span>}
      <p className="overlay-final">{finalText}</p>
      <p className="overlay-partial">{partial}</p>
    </output>
  );
}

/** Update the waveform level from a throttled (<= 60 Hz) audio meter. */
export function setOverlayLevel(rms: number): void {
  currentLevel = Math.min(1, Math.max(0, rms));
}

let currentLevel = 0;
