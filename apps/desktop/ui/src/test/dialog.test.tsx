import {it,expect,vi} from "vitest";
import {render,fireEvent,screen} from "@testing-library/react";
import {Dialog} from "../components/Dialog";

it("keeps keyboard focus in the top dialog and restores it on exit",()=>{
  const trigger=document.createElement("button");
  document.body.append(trigger); trigger.focus();
  const close=vi.fn();
  const page=render(<Dialog label="选择" onClick={close}><button>第一项</button><button>末项</button></Dialog>);
  const first=screen.getByText("第一项"),last=screen.getByText("末项");
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first,{key:"Tab",shiftKey:true});
  expect(document.activeElement).toBe(last);
  fireEvent.keyDown(last,{key:"Tab"});
  expect(document.activeElement).toBe(first);
  trigger.focus();
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first,{key:"Escape"});
  expect(close).toHaveBeenCalledOnce();
  page.unmount();
  expect(document.activeElement).toBe(trigger);
  trigger.remove();
});
