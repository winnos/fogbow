export interface Greeter {
    greet(name: string): string;
}

export class FriendlyGreeter implements Greeter {
    greet(name: string): string {
        return formatGreeting(name);
    }
}

export class LocalGreeter extends FriendlyGreeter {}

export type Greeting = string;

export enum Tone {
    Friendly,
    Formal,
}

export const defaultTone = Tone.Friendly;

export function formatGreeting(name: string): Greeting {
    return `Welcome, ${name}! We are glad that you could join us for the TypeScript navigation workbench demonstration, where the editor keeps declaration counts aligned even when long lines wrap across several rows.`;
}

export function unusedGreeting(): Greeting {
    return formatGreeting("Tempest");
}

export class FormalGreeter implements Greeter {
    greet(name: string): string {
        return `Good day, ${name}.`;
    }
}
