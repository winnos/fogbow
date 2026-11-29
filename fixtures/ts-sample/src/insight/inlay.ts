export enum RetryMode {
  Immediate,
  Backoff,
}

function retryDelays(timeoutMs: number, attempts: number) {
  return Array.from({ length: attempts }, () => timeoutMs);
}

export const defaultDelays = retryDelays(500, 3);

export const retrySchedule = retryDelays(250, 2)
  .map((delay) => delay * 2)
  .join(", ");
