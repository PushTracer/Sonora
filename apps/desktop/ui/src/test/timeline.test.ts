import { expect, it } from "vitest";
import { timeline } from "../lib/timeline";

it("maps boundaries, holes and skips in both directions", () => {
  const t = timeline(15000, [{start_ms: 1000, end_ms:4000},{start_ms:8000,end_ms:18000}]);
  expect(t.length).toBe(10000);
  expect(t.elapsed(5500)).toBe(3000);
  expect(t.original(3000)).toBe(8000);
  expect(t.skip(3000,2000)).toBe(9000);
  expect(t.skip(9000,-2000)).toBe(3000);
  expect(t.skip(9000,-20000)).toBe(1000);
  expect(t.valid(4000)).toBe(false);
  expect(t.original(30000)).toBe(15000);
  expect(timeline(0).original(0)).toBe(0);
  expect(timeline(1000).elapsed(500)).toBe(500);
});
