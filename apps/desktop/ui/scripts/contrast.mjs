// WCAG 2 contrast of built-in glass dialog text over the worst solid backdrop.
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";

const src=readFileSync(new URL("../../../../crates/sonora-shared/src/theme.rs",import.meta.url),"utf8");
const values=[...src.matchAll(/surface_modal: "(rgba\([^)]+\))".*\r?\n\s*text_primary: "(rgba\([^)]+\))".*\r?\n\s*text_secondary: "(rgba\([^)]+\))"/g)];
assert.equal(values.length,5);
function rgb(s){return s.slice(5,-1).split(",").map(Number);}
function over(fg,bg){return fg.slice(0,3).map((v,i)=>fg[3]*v+(1-fg[3])*bg[i]);}
function luminance(rgb){
  const [r,g,b]=rgb.map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4);
  return .2126*r+.7152*g+.0722*b;
}
for(const [,surface,...colors] of values){
  const bg=over(rgb(surface),rgb(surface)[0]>128?[0,0,0]:[255,255,255]);
  const ratios=colors.map(color=>{
    const a=luminance(over(rgb(color),bg)),b=luminance(bg);
    return (Math.max(a,b)+.05)/(Math.min(a,b)+.05);
  });
  console.log(surface,ratios.map(v=>v.toFixed(2)));
  assert.ok(ratios.every(v=>v>=4.5));
}
