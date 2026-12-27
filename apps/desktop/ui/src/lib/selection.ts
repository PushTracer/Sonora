export const dragType = "application/x-sonora-index";
export function selectRows(keys: string[], selected: Set<string>, anchor: string | null, index: number, shift: boolean) {
  const next = new Set(selected);
  const first = anchor ? keys.indexOf(anchor) : -1;
  if (!keys[index]) return next;
  if (shift && first >= 0) {
    for (const id of keys.slice(Math.min(first,index), Math.max(first,index)+1)) if (id) next.add(id);
  } else if (next.has(keys[index])) next.delete(keys[index]);
  else next.add(keys[index]);
  return next;
}

export function draggedTracks(entries: {track:{bvid:string;title:string};cid:number}[], keys: string[], index: number, selected: Set<string>) {
  const batch = selected.has(keys[index]);
  return entries.flatMap(({track,cid},i) =>
    (batch ? selected.has(keys[i]) : i === index) ? [{ bvid:track.bvid, cid, custom_title:track.title }] : []);
}
