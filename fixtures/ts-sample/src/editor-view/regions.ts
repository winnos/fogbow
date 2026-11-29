//#region Rotation helpers
export function turnHalf(angles: number[]): void {
  angles.push(180);
}

//#region Full rotation
export function turnFull(angles: number[]): void {
  angles.push(360);
}
//#endregion
//#endregion

export const quarterTurn = 90;
