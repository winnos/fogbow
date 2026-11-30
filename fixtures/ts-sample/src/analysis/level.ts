export function formatReading(value: number, unit: string): string {
    return `${value.toFixed(1)} ${unit}`;
}

export const summary = formatReading(18, "°C");
