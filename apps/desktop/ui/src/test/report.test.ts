import {it,expect} from "vitest";
import {summary,type Listen} from "../lib/report";
it("counts replay, separates parts and handles timezone changes across New Year",()=>{
 const a:Listen=[Date.UTC(2026,11,31,23,30)/1000,"BV1",1,"A","B",1000000];
 const b:Listen=[a[0],"BV1",2,"A","B",250000];
 const r=summary([a,b,a],480);
 expect(r.months[0]).toBe(2250000);
 expect(r.hours[7]).toBe(r.total);
 expect(r.artists).toEqual([["B",2250000]]);
 expect(r.tracks.map(t=>t.us)).toEqual([2000000,250000]);
 expect(summary([a],-300).months[11]).toBe(1000000);
});
