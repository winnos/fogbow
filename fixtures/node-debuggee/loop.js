let ticks = 0;
setInterval(() => {
  ticks += 1;
}, 20);
setTimeout(() => process.exit(0), 30000);
