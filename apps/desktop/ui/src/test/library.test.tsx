import { expect, it, vi } from "vitest";
import { render, fireEvent, screen } from "@testing-library/react";
import { TrackMenu } from "../components/TrackMenu";
import { draggedTracks, selectRows } from "../lib/selection";

it("selects only visible stable IDs in either direction after filtering", () => {
  const all = ["first","hidden","part2","part3","last"];
  const keys = all.filter(id => id !== "hidden");
  const selected = selectRows(keys,new Set(["part3"]),"part3",0,true);
  expect([...selected].sort()).toEqual(["first","part2","part3"]);
  expect(selectRows(keys,selected,null,1,false).has("part2")).toBe(false);
  expect(selectRows(keys,new Set(),"hidden",3,true)).toEqual(new Set(["last"]));
});

it("opens a keyboard-navigable menu, closes on Escape and invokes one action", () => {
  const run = vi.fn(), close = vi.fn();
  const page = render(<TrackMenu x={5000} y={5000} close={close} actions={[{label:"播放",run},{label:"加入",run}]} />);
  const items = screen.getAllByRole("menuitem");
  expect(document.activeElement).toBe(items[0]);
  fireEvent.keyDown(items[0], {key:"ArrowUp"});
  expect(document.activeElement).toBe(items[1]);
  fireEvent.keyDown(items[1],{key:"Escape"});
  expect(close).toHaveBeenCalledOnce();
  expect(run).not.toHaveBeenCalled();
  fireEvent.click(items[0]);
  expect(run).toHaveBeenCalledOnce();
  page.unmount();
});

it("drags only selected visible parts with their own CID", () => {
  const entries = [3,9,2].map(cid => ({track:{bvid:"BV1",title:"song"},cid}));
  const selection = new Set(["a","b","hidden"]);
  expect(draggedTracks(entries,["b","c","a"],2,selection).map(t=>t.cid)).toEqual([3,2]);
  expect(draggedTracks(entries,["b","c","a"],1,selection).map(t=>t.cid)).toEqual([9]);
});
