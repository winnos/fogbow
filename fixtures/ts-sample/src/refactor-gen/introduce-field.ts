export class Quote {
    private price = 99;
    total = Math.round(this.price * 1.1);
}

export class Estimate {
    private roundedPrice = Math.round(99 * 1.1);
    total = this.roundedPrice;

    show() {
        return this.roundedPrice;
    }
}
