export function formatAlert(station: string, temperature: number): string {
    return `${station} reported ${temperature} °C`;
}

export const latestAlert = formatAlert("North ridge", 28);
