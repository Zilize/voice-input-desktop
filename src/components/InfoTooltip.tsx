import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { HelpCircle } from "lucide-react";

interface InfoTooltipProps {
  label: string;
  content: ReactNode;
  align?: "left" | "center" | "right";
  placement?: "top" | "bottom";
  widthClass?: string;
  trigger?: ReactNode;
  triggerClassName?: string;
}

export function InfoTooltip({
  label,
  content,
  align = "center",
  placement = "bottom",
  widthClass = "w-64",
  trigger,
  triggerClassName,
}: InfoTooltipProps) {
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number } | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const tooltipRef = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (!open || !triggerRef.current || !tooltipRef.current) {
      return;
    }

    const updatePosition = () => {
      const btn = triggerRef.current;
      const tip = tooltipRef.current;
      if (!btn || !tip) return;

      const btnRect = btn.getBoundingClientRect();
      const tipRect = tip.getBoundingClientRect();
      const margin = 14;
      const gap = 8;

      let left =
        align === "left"
          ? btnRect.left
          : align === "right"
            ? btnRect.right - tipRect.width
            : btnRect.left + btnRect.width / 2 - tipRect.width / 2;

      left = Math.max(margin, Math.min(left, window.innerWidth - tipRect.width - margin));

      let top =
        placement === "top"
          ? btnRect.top - tipRect.height - gap
          : btnRect.bottom + gap;

      // Flip automatically if overflowing viewport vertically
      if (placement === "bottom" && top + tipRect.height > window.innerHeight - margin) {
        top = Math.max(margin, btnRect.top - tipRect.height - gap);
      } else if (placement === "top" && top < margin) {
        top = Math.min(window.innerHeight - tipRect.height - margin, btnRect.bottom + gap);
      }

      setCoords({ top, left });
    };

    updatePosition();
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", updatePosition, true);
    return () => {
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", updatePosition, true);
    };
  }, [open, align, placement]);

  const handleClose = () => {
    setOpen(false);
    setCoords(null);
  };

  return (
    <span
      className="relative inline-flex items-center"
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={handleClose}
    >
      <button
        ref={triggerRef}
        type="button"
        aria-label={label}
        onFocus={() => setOpen(true)}
        onBlur={handleClose}
        className={
          triggerClassName ??
          "inline-flex h-4 w-4 items-center justify-center rounded-full text-slate-400 hover:bg-slate-100 hover:text-slate-600 focus:outline-none focus-visible:ring-2 focus-visible:ring-sky-400/50 transition"
        }
      >
        {trigger ?? <HelpCircle className="h-3.5 w-3.5" />}
      </button>

      {open &&
        createPortal(
          <div
            ref={tooltipRef}
            role="tooltip"
            style={
              coords
                ? { top: `${coords.top}px`, left: `${coords.left}px`, opacity: 1 }
                : { top: "-9999px", left: "-9999px", opacity: 0 }
            }
            className={`pointer-events-none fixed z-[9999] ${widthClass} rounded-xl border border-white/10 bg-slate-900/95 px-3.5 py-2.5 text-[11.5px] leading-relaxed font-normal text-slate-100 shadow-[0_14px_34px_-8px_rgba(15,23,42,0.55)] backdrop-blur-md transition-opacity duration-100`}
          >
            {content}
          </div>,
          document.body,
        )}
    </span>
  );
}
