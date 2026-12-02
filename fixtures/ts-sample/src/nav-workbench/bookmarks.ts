export function formatLabel(value: string) {
  const trimmed = value.trim();
  return trimmed.toUpperCase();
}

export function greeting(name: string) {
  const label = formatLabel(name);
  return `Hello, ${label}!`;
}

export const sample = greeting("Tempest");
