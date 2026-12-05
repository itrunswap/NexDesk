import assert from "node:assert/strict";
import test from "node:test";
import {
  constrainView,
  TouchInput,
  videoBounds,
} from "../../apps/web/src/touch.ts";

const point = (x, y) => ({ x, y });
const size = point(400, 300);

function gesture() {
  const events = [];
  const touch = new TouchInput({
    move: (target) => events.push(["move", target]),
    button: (target, button, down) =>
      Boolean(events.push(["button", target, button, down])),
    scroll: (delta) => events.push(["scroll", delta]),
    view: (view) => events.push(["view", view]),
    release: () => events.push(["release"]),
  });
  return { touch, events };
}

test("touch points use the letterboxed frame and zoomed bounds stay visible", () => {
  assert.deepEqual(
    videoBounds(
      { left: 10, top: 10, width: 400, height: 300 },
      { width: 1920, height: 1080 },
    ),
    { x: 10, y: 47.5, width: 400, height: 225 },
  );
  assert.deepEqual(constrainView({ zoom: 5, x: 999, y: -999 }, size), {
    zoom: 4,
    x: 600,
    y: -450,
  });
});

test("direct tap and long press send a complete click with matching coordinates", () => {
  const { touch, events } = gesture();
  const screen = point(6000, 9000);
  for (const duration of [110, 530]) {
    touch.down(1, point(10, 20), 100);
    touch.up(1, point(10, 21), 100 + duration, "direct", () => screen, true);
  }
  assert.deepEqual(
    events.filter(([kind]) => kind === "button"),
    [
      ["button", screen, 1, true],
      ["button", screen, 1, false],
      ["button", screen, 2, true],
      ["button", screen, 2, false],
    ],
  );
});

test("two-finger scrolling and read-only zoom never produce a remote click", () => {
  const { touch, events } = gesture();
  touch.down(1, point(30, 40), 0);
  touch.down(2, point(110, 40), 50);
  touch.move(1, point(30, 47), size, "trackpad", () => undefined, true);
  touch.move(2, point(110, 47), size, "trackpad", () => undefined, true);
  assert.equal(events.filter(([kind]) => kind === "scroll").length, 2);
  touch.move(2, point(158, 47), size, "trackpad", () => undefined, false);
  assert.equal(events.at(-1)[0], "view");
  assert.ok(events.at(-1)[1].zoom > 1);
  touch.up(2, point(158, 47), 200, "trackpad", () => undefined, true);
  touch.up(1, point(30, 47), 220, "trackpad", () => undefined, true);
  assert.equal(
    events.some(([kind]) => kind === "button"),
    false,
  );
});

test("cancelling a gesture releases a held drag and clears its pending tap", () => {
  const { touch, events } = gesture();
  assert.equal(touch.toggleDrag(), true);
  touch.down(1, point(0, 0), 0);
  touch.move(1, point(35, 40), size, "trackpad", () => undefined, true);
  touch.cancel();
  touch.up(1, point(35, 40), 100, "trackpad", () => undefined, true);
  assert.deepEqual(
    events.map(([event]) => event),
    ["button", "move", "release"],
  );
  assert.equal(touch.toggleDrag(), true);
});
