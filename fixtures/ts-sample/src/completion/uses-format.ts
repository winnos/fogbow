import { format } from "./format.js";

const value = "Tempest";
const options = { uppercase: true };
export const formatted = format(value, options);
export const lengths = { characters: value.length, words: 1 };
