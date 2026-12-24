import { expect, it } from "vitest";
import { vectorPayloadPoint } from "./vector-payload.js";

it("recognizes WGS84 payload points without swapping axes or losing zeros", () => {
  expect(vectorPayloadPoint({ lon: -120, lat: 40 })).toBe("POINT(-120 40)");
  expect(vectorPayloadPoint({ location: { longitude: 10, latitude: 0 } })).toBe("POINT(10 0)");
  expect(vectorPayloadPoint({ geo: { type: "Point", coordinates: [30, 20] } })).toBe("POINT(30 20)");
  expect(vectorPayloadPoint({ wkt: "SRID=4326;POINT(1.5e2 -30.4)" })).toBe("POINT(150 -30.4)");
  expect(vectorPayloadPoint({ geometry: "SRID=3857;POINT(1 2)" })).toBeUndefined();
  expect(vectorPayloadPoint({ lng: 0, lat: 100 })).toBeUndefined();
});
