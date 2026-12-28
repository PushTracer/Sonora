import {expect,it} from "vitest";
import {lyricIndexAt, parseLrcClient} from "../lib/lrc";

it("retains bilingual lines and word times, degrades malformed word order to lines",()=>{
  const lines=parseLrcClient("[00:01.1]<00:01.10>one <00:02.005>two\n[00:01.1]译文\n[00:03]<00:04>a<00:03>b\n[00:05]end");
  expect(lines[0].text).toBe("one two");
  expect(lines[0].translation).toBe("译文");
  expect(lines[0].words?.map(w=>w.start)).toEqual([1100,2005]);
  expect(lines[1].text).toBe("ab");
  expect(lines[1].words).toBeUndefined();
  expect(lines[2].words).toBeUndefined();
});

it("aligns line, translation and repeated word clocks with file and user offsets", () => {
  const lines = parseLrcClient("[offset:+250]\n[00:01.5][00:04.500]<00:01.500>hi<00:02>!\n[00:01.5]译");
  expect(lines.map(l=>l.timeMs)).toEqual([1250,4250]);
  expect(lines[1].words?.map(w=>w.start)).toEqual([4250,4750]);
  expect(lines[0].translation).toBe("译");
  expect([1149,1150,1150,4150,0,1149].map(t => lyricIndexAt(lines,t+100))).toEqual([-1,0,0,1,-1,-1]);
  expect(parseLrcClient("[offset:-120]\n[00:00.03]a")[0].timeMs).toBe(150);
  expect(lyricIndexAt([], 1000)).toBe(-1);
});
