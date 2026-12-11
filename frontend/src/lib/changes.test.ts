import { unreviewedFirst } from "./changes";

it("puts unreviewed changes first and keeps order within groups", () => {
  const items = [
    { id: "a", reviewed_at: "x" },
    { id: "b", reviewed_at: null },
    { id: "c", reviewed_at: "y" },
    { id: "d", reviewed_at: null },
  ];
  expect(unreviewedFirst(items).map((i) => i.id)).toEqual(["b", "d", "a", "c"]);
});
