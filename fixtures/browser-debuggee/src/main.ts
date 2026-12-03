interface Counter {
  value: number;
}

const counter: Counter = { value: 41 };
document.body.textContent = String(counter.value + 1);
