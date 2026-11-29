/** Format a parcel size for display. */
export function formatSize(size: number): string {
  return `${size} items`;
}

export class Parcel {
  constructor(public readonly size: number) {}

  describe(): string {
    return formatSize(this.size);
  }
}

export interface Manifest {
  label: string;
}

export interface Manifest {
  quantity: number;
}
