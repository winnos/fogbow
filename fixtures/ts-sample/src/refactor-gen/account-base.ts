export abstract class AccountBase<T, K = string> {
    protected save(value: T, ...others: T[]): K {
        throw new Error(String(others.length + Number(Boolean(value))));
    }

    status(): string {
        return "base";
    }
}
