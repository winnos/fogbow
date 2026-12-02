declare module "react" {
  export class Component<P = {}, S = {}> {
    constructor(props: P);
    readonly props: P;
    state: S;
    setState(update: Partial<S>): void;
  }
  export function useState<S>(initial: S | (() => S)): [S, (next: S) => void];
  export function useEffect(effect: () => void | (() => void), dependencies: readonly unknown[]): void;
}

declare namespace JSX {
  interface Element {}
  interface ElementClass {
    render(): Element;
  }
  interface ElementAttributesProperty {
    props: {};
  }
  interface IntrinsicAttributes {
    key?: string | number;
  }
  interface IntrinsicClassAttributes<T> extends IntrinsicAttributes {}
  interface IntrinsicElements {
    [tag: string]: any;
  }
}
