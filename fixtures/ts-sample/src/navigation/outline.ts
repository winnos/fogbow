export class NavigationLedger {
  ledgerBalance = ledgerStart;

  creditLedger(receipt: NavigationReceipt): void {
    this.ledgerBalance += receipt.receiptAmount;
  }

  currentBalance(): number {
    return this.ledgerBalance;
  }
}

export interface NavigationReceipt {
  receiptAmount: number;
}

export type LedgerEntryId = `ledger-${number}`;

export enum LedgerDisposition {
  Credited,
}

export const ledgerStart = 0;

export function ledgerTotal(entryCount: number): number {
  return entryCount > 0 ? entryCount + ledgerTotal(entryCount - 1) : ledgerStart;
}
