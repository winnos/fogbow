import { ledgerTotal } from "./outline.js";

export function weeklyLedgerTotal(): number {
  return ledgerTotal(7);
}

export function monthlyLedgerTotal(): number {
  return ledgerTotal(30);
}
