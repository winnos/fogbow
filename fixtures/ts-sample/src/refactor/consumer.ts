import defaultExample, { repeatLabel, score } from "./library/operations.js";

export function namedExample() {
  return "named";
}

export const summary = [defaultExample(), namedExample(), repeatLabel("go", 2), score(3)];
