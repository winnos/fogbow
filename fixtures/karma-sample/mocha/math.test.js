context('math', () => {
  specify('adds two numbers', () => {
    if (1 + 2 !== 3) throw new Error('expected 3');
  });

  specify('fails on purpose', () => {
    if (1 + 2 !== 4) throw new Error('deliberate failure');
  });
});
