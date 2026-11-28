let total = 1;
total += 2;
console.log('total', total);
// Allow js-debug to deliver console events before the process exits.
setTimeout(() => console.log('program finished'), 500);
