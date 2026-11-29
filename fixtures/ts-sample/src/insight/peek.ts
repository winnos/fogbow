import { formatSize, Parcel, type Manifest } from "./shapes.js";

const parcel = new Parcel(5);
const manifest: Manifest = {
  label: formatSize(5),
  quantity: parcel.size + 1,
};

export const summary = `${manifest.label} · ${parcel.describe()}`;
