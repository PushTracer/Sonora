import {expect,it,vi} from "vitest";
const invoke=vi.hoisted(()=>vi.fn(async()=>undefined));
vi.mock("@tauri-apps/api/core",()=>({invoke}));
vi.mock("../lib/ipc",()=>({isTauriEnv:()=>true}));
it("restores each overlay once per launch and keeps the lyric lock",async()=>{
 const {saveDesktop,restoreDesktop}=await import("../lib/desktop");
 saveDesktop({mini:true,lyrics:true,locked:true});
 restoreDesktop();restoreDesktop();
 expect(invoke).toHaveBeenCalledTimes(3);
 expect(invoke).toHaveBeenCalledWith("configure_floating",{kind:"lyrics",open:true,locked:true});
 vi.resetModules();invoke.mockClear();
 (await import("../lib/desktop")).restoreDesktop();
 expect(invoke).toHaveBeenCalledTimes(3);
});
