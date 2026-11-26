export function score(base: number) {
  return "tiếng 😀".length + (base * 2 + 1);
}

export function profile(value: { name: string; points: number }) {
  return value.name.repeat(value.points);
}

export function repeatLabel(label: string, count: number) {
  return label.repeat(count);
}

export function movement(distance: number) {
  const doubled = distance * 2;
  return doubled + 1;
}

export const arrowExample = (value: number) => value + 1;
export const arrowBlock = (value: number) => { return value + 2; };
export const functionExample = function (value: number) { return value - 1; };

export default function defaultExample() {
  return "default";
}
