import { it, expect } from "vitest";
import {readRules,resolveRule} from "../lib/themeRules";

it("supports midnight-spanning schedules, system and library overrides",()=>{
  const rules=readRules();
  Object.assign(rules,{day:"a",night:"b",mode:"clock",start:"22:00",end:"06:00",library:{list:"c"}});
  expect(resolveRule(rules,null,false,"22:00")).toBe("a");
  expect(resolveRule(rules,null,false,"06:00")).toBe("b");
  expect(resolveRule(rules,"list",true,"01:10")).toBe("c");
  rules.mode="system";
  expect(resolveRule(rules,null,true,"01:10")).toBe("b");
});
