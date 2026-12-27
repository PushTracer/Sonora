import {expect,it} from "vitest";
import {parseLrcClient} from "../lib/lrc";

it("retains bilingual lines and word times, degrades malformed word order to lines",()=>{
  const lines=parseLrcClient("[00:01.1]<00:01.10>one <00:02.005>two\n[00:01.1]译文\n[00:03]<00:04>a<00:03>b\n[00:05]end");
  expect(lines[0].text).toBe("one two");
  expect(lines[0].translation).toBe("译文");
  expect(lines[0].words?.map(w=>w.start)).toEqual([1100,2005]);
  expect(lines[1].text).toBe("ab");
  expect(lines[1].words).toBeUndefined();
  expect(lines[2].words).toBeUndefined();
});
