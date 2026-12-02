import { total } from "./pricing";

const tuple: [number, number] = [8, 5];
export const retail = total(12, 3);
export const wholesale = total(5, 24);
export const fromTuple = total(...tuple);
export const withReceiver = total.call(null, 10, 2);
