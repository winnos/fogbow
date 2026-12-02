/**
 * Calculate a line item.
 * @param price - Unit price.
 * @param quantity - Number of units.
 */
export function total(price: number, quantity: number): number {
    return price * quantity;
}
