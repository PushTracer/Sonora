import { useEffect, useState, type ComponentType } from "react";

// Load on first use. Keep the component mounted afterwards so its close
// transitions, draft state and cleanup effects still run.
export function deferred<P extends object>(load: () => Promise<ComponentType<P>>) {
  let ready: ComponentType<P> | undefined;
  let pending: Promise<ComponentType<P>> | undefined;
  return function Deferred({ enabled, ...props }: P & { enabled: boolean }) {
    const [View, setView] = useState(() => ready);
    const [failed, setFailed] = useState(false);
    const [attempt, setAttempt] = useState(0);
    useEffect(() => {
      if (!enabled || View) return;
      let active = true;
      setFailed(false);
      pending ??= load().then((value) => (ready = value)).finally(() => { pending = undefined; });
      pending.then(
        (value) => { if (active) setView(() => value); },
        () => { if (active) setFailed(true); },
      );
      return () => { active = false; };
    }, [enabled, attempt, View]);
    if (View) return <View {...props as P} />;
    if (!enabled) return null;
    return (
      <div role="status" className="fixed inset-x-0 top-12 z-[200] mx-auto w-fit rounded-xl bg-slate-900 px-4 py-3 text-sm text-white shadow-lg">
        {failed ? <>模块加载失败
          <button className="ml-3 text-sky-200" onClick={() => setAttempt((n) => n + 1)}>重试</button>
          <button className="ml-3 text-sky-200" onClick={() => location.reload()}>重新加载窗口</button>
        </> : "加载中…"}
      </div>
    );
  };
}
