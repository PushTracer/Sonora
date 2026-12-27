import { useLayoutEffect, useRef, type ReactNode } from "react";
import { motion, type HTMLMotionProps } from "motion/react";

const active: HTMLElement[] = [];
const selectors = "button:not(:disabled),input:not(:disabled):not([type=hidden]),select:not(:disabled),textarea:not(:disabled),summary,a[href],[tabindex]";
function controls(panel:HTMLElement) {
  return [...panel.querySelectorAll<HTMLElement>(selectors)].filter(el =>
    el.tabIndex >= 0 && !el.closest("[hidden],[inert]") && !el.matches("details:not([open]) > :not(summary) *") &&
    (!el.checkVisibility || el.checkVisibility({visibilityProperty:true})));
}

export function Dialog({ label, ...props }: HTMLMotionProps<"div"> & {label:string}) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const panel=ref.current!;
    const prior=document.activeElement;
    active.push(panel);
    const top=()=>active.at(-1)===panel;
    const focus=()=> (controls(panel)[0]??panel).focus({preventScroll:true});
    if (!panel.contains(prior)) focus();
    const redirect=(e:FocusEvent)=>{
      if(top() && !panel.contains(e.target as Node))focus();
    };
    const keys=(e:KeyboardEvent)=>{
      if (!top() || e.isComposing) return;
      if (e.key==="Escape"){
        e.preventDefault();e.stopPropagation();panel.click();return;
      }
      if(e.key!=="Tab")return;
      const all=controls(panel);
      const first=all[0],last=all.at(-1);
      if (!first || !panel.contains(document.activeElement) || document.activeElement===panel ||
          document.activeElement===(e.shiftKey?first:last)) {
        e.preventDefault();
        ((e.shiftKey?last:first)??panel).focus();
      }
    };
    document.addEventListener("focusin",redirect);
    document.addEventListener("keydown",keys,true);
    return ()=>{
      const wasTop=top();
      active.splice(active.indexOf(panel),1);
      document.removeEventListener("focusin",redirect);
      document.removeEventListener("keydown",keys,true);
      if (wasTop && prior instanceof HTMLElement && prior.isConnected) prior.focus({preventScroll:true});
    };
  },[]);
  return <motion.div {...props} ref={ref} role="dialog" aria-modal="true" aria-label={label} tabIndex={-1}/>;
}

export function Feedback({kind,children,retry}:{kind:"loading"|"empty"|"error"; children:ReactNode; retry?:()=>void}) {
  return <div role={kind==="error"?"alert":"status"} className={"flex items-center justify-center gap-2 p-4 text-sm "+(kind==="error"?"text-rose-200":"text-white/85")}>
    {children}
    {retry && <button className="rounded-lg border border-current px-2 py-1" onClick={retry}>重试</button>}
  </div>;
}
