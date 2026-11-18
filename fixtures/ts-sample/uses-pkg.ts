import { createSourceFile, ScriptTarget } from "typescript";
export const source = createSourceFile("a.ts", "const x = 1", ScriptTarget.Latest);
