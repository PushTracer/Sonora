export type Listen = [number,string,number,string,string,number];
export function summary(rows:Listen[],offset?:number){
 const months=Array<number>(12).fill(0),hours=Array<number>(24).fill(0);
 const tracks=new Map<string,{title:string;us:number}>(),artists=new Map<string,number>();
 let total=0;
 for(const [ts,bv,cid,title,artist,us] of rows){
   const date=new Date(ts*1000);
   const time=new Date(date.getTime()+(offset??-date.getTimezoneOffset())*60000);
   total+=us; months[time.getUTCMonth()]+=us;hours[time.getUTCHours()]+=us;
   const key=bv+":"+cid;
   tracks.set(key,{title,us:us+(tracks.get(key)?.us??0)});
   artists.set(artist,(artists.get(artist)??0)+us);
 }
 return {total,months,hours,tracks:[...tracks.values()].sort((a,b)=>b.us-a.us),artists:[...artists].sort((a,b)=>b[1]-a[1])};
}
