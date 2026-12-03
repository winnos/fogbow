import { fileURLToPath } from "node:url";

export default {
  resolve: {
    alias: [
      { find: "@", replacement: fileURLToPath(new URL("./src", import.meta.url)) },
      { find: "~assets", replacement: "./src/assets" },
      { find: /^virtual:/, replacement: "./src/lib" },
    ],
  },
};
