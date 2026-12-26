import { expect, test } from "vitest";
import onboarding from "./onboarding.css?raw";
import styles from "./styles.css?raw";

// A size without it would ignore the text size that the user chose in iOS.
test("every font size grows with the user's text size", () => {
  const sizes = `${styles}${onboarding}`.match(/font(-size)?:[^;]*px[^;]*;/g)!;
  expect(sizes.length).toBeGreaterThan(150);
  expect(sizes.filter((size) => !size.includes("var(--larger"))).toEqual([
    "font-size: 14px;", // The page itself, which this is measured from.
    "font: 10px inherit;", // Not valid, so it does nothing.
    "font: 11px/1.5 inherit;",
  ]);
});
