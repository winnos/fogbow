import {
    defaultTone,
    formatGreeting,
    LocalGreeter,
    type Greeter,
    type Greeting,
} from "./vision";

const greeter: Greeter = new LocalGreeter();
export const message: Greeting = greeter.greet("Tempest");
export const fallback = formatGreeting("friend");
export const tone = defaultTone;
