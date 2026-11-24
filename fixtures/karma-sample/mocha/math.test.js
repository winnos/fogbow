context('math', () => {
  specify('adds two numbers', () => {
    const { args, mocha } = window.__karma__.config;
    const grep = args.indexOf('--grep');
    if (grep >= 0 && mocha.grep !== args[grep + 1]) {
      throw new Error('the wrapper did not pass the selection to client.mocha.grep');
    }
    if (add(1, 2) !== 3) throw new Error('expected 3');
  });

  specify('fails on purpose', () => {
    if (add(1, 2) !== 4) throw new Error('deliberate failure');
  });
});
