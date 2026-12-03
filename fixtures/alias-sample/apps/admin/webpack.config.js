module.exports = {
  resolve: {
    alias: {
      "Utils$": "../../src/lib/format.ts",
      runtime: () => process.env.ADMIN_ROOT,
    },
  },
};
