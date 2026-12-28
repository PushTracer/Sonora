import {expect,it} from "vitest";
import {readShare,markCuts} from "../lib/cuts";
it("preserves exact boundaries, rejects incompatible or unsafe payloads",()=>{
 const s={bvid:"BV123",version:1,cid:22,duration_ms:8000,segments:[{start_ms:1,end_ms:2501}]};
 const verify=(x:unknown)=>readShare(JSON.stringify(x),s.bvid,22,8000);
 expect(verify(s)).toEqual(s.segments);
 for(const bad of [{version:2},{cid:23},{duration_ms:7999},{bvid:"BV321"},{extra:"x"},{segments:[...s.segments,...s.segments]},{segments:[{start_ms:-1,end_ms:8001}]}])
 expect(()=>verify({...s,...bad})).toThrow();
});
it("cuts timed captions at the next mark within this part",()=>{
 expect(markCuts("[00:01.25]A\n[00:04]B",2,6000)).toEqual([{start_ms:1250,end_ms:4000,title:"A",cid:2},{start_ms:4000,end_ms:6000,title:"B",cid:2}]);
});
