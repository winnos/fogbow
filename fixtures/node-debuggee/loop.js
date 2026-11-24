globalThis.ticks = 0;
setInterval(() => {
  globalThis.ticks += 1;
}, 20);
console.log("looping");
setTimeout(() => process.exit(0), 30000);
