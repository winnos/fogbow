export function formatTotal(amount: number): string {
  // TODO Accept the currency from the caller.
  return new Intl.NumberFormat("en", { style: "currency", currency: "USD" }).format(amount);
}
