import {
    defaultTone,
    formatGreeting,
    LocalGreeter,
    type Greeter,
    type Greeting,
} from "./vision";

const greeter: Greeter = new LocalGreeter();
export const message: Greeting = greeter.greet("Fogbow");
export const fallback = formatGreeting("friend");
export const tone = defaultTone;
