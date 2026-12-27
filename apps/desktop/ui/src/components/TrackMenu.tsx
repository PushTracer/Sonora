import { useEffect, useRef } from "react";
import { createPortal } from "react-dom";

export interface MenuAction {
  label: string;
  run: () => void;
  danger?: boolean;
}

export function TrackMenu({ x, y, actions, close }: {
  x: number; y: number; actions: MenuAction[]; close: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const dismiss = useRef(close);
  dismiss.current = close;
  useEffect(() => {
    const previous = document.activeElement;
    const outside = (e: Event) => { if (!menu.current?.contains(e.target as Node)) dismiss.current(); };
    const leave = () => dismiss.current();
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", leave);
    window.addEventListener("scroll", outside, true);
    menu.current?.querySelector("button")?.focus({preventScroll:true});
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", leave);
      window.removeEventListener("scroll", outside, true);
      if (previous instanceof HTMLElement && document.activeElement === document.body) previous.focus({preventScroll:true});
    };
  }, []);
  return createPortal(<div role="menu" aria-label="曲目操作" ref={menu}
    className="sonora-stage-dark glass-dock fixed z-[160] flex w-44 flex-col rounded-xl border border-white/15 bg-slate-950/95 p-1.5 text-xs text-white shadow-2xl"
    style={{left: Math.max(4,Math.min(x,innerWidth-184)), top: Math.max(4,Math.min(y,innerHeight-actions.length*34-20))}}
    onKeyDown={e => {
      e.stopPropagation();
      if (e.key === "Escape" || e.key === "Tab") { close(); return; }
      const items = [...e.currentTarget.querySelectorAll("button")];
      const idx = items.indexOf(document.activeElement as HTMLButtonElement);
      if (e.key === "ArrowUp" || e.key === "ArrowDown") {
        e.preventDefault();
        items[(idx + (e.key === "ArrowUp" ? -1 : 1)+items.length)%items.length]?.focus();
      }
    }}>
    {actions.map(a => <button key={a.label} role="menuitem" type="button"
      className={"h-8 rounded-lg px-3 text-left hover:bg-white/10 focus:bg-white/15 " + (a.danger ? "text-rose-300" : "")}
      onClick={() => {close();a.run();}}>{a.label}</button>)}
  </div>,document.body);
}
