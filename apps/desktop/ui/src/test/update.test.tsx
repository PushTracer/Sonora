import {it,vi,expect} from "vitest";
import {render,screen,fireEvent,waitFor} from "@testing-library/react";
import {SignedUpdate} from "../components/SignedUpdate";
const invoke=vi.hoisted(()=>vi.fn());
vi.mock("@tauri-apps/api/core",()=>({invoke}));
it("only prepares on request and requires a separate install confirmation",async()=>{
 invoke.mockResolvedValueOnce(true).mockResolvedValueOnce(1048576).mockResolvedValueOnce(undefined);
 render(<SignedUpdate version="0.6.0"/>);
 const button=await screen.findByText("下载并验证签名");
 expect(invoke).toHaveBeenCalledTimes(1);
 fireEvent.click(button);
 await screen.findByText("确认安装并重启");
 expect(invoke).toHaveBeenCalledTimes(2);
 fireEvent.click(screen.getByText("放弃此包"));
 await waitFor(()=>expect(invoke).toHaveBeenLastCalledWith("update_finish",{version:"0.6.0",confirm:false}));
});
