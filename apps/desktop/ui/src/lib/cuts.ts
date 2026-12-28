import type {TrackClipSegment} from "./ipc";
import {parseLrcClient} from "./lrc";

export interface Cut extends TrackClipSegment {cid:number; title:string}
export function markCuts(raw:string,cid:number,duration:number):Cut[]{
  const lines=parseLrcClient(raw).filter(l=>l.timeMs<duration);
  return lines.map((l,i)=>({title:l.text,cid,start_ms:l.timeMs,end_ms:lines[i+1]?.timeMs??duration}));
}
export function readShare(raw:string,bvid:string,cid:number,duration:number):TrackClipSegment[]{
  if(raw.length>131072)throw Error("分享内容超过 128 KiB");
  const data=JSON.parse(raw);
  if(!data || data.version!==1 || Object.keys(data).sort().join()!=="bvid,cid,duration_ms,segments,version" ||
    data.bvid!==bvid || !/^BV[a-zA-Z0-9]+$/.test(bvid) || cid<=0 || data.cid!==cid ||
    data.duration_ms!==duration || !Number.isSafeInteger(duration) || duration<=0 ||
    !Array.isArray(data.segments) || !data.segments.length || data.segments.length>500)
    throw Error("请核对分享格式、版本、视频、分 P 和总时长");
  let last=-101;
  for(const s of data.segments){
    if(!s || Object.keys(s).sort().join()!=="end_ms,start_ms" || !Number.isSafeInteger(s.start_ms) ||
      !Number.isSafeInteger(s.end_ms) || s.start_ms<=last+100 || s.end_ms-s.start_ms<500 || s.end_ms>duration)
      throw Error("片段越界、过短或重叠。请按时间排序，片段间隔须大于 100 毫秒");
    last=s.end_ms;
  }
  return data.segments;
}
