export function displayName(firstName: string, lastName: string): string {
  // TODO Trim whitespace around each name.
  const name = `${firstName} ${lastName}`;
  // FIXME Use the locale's name order.
  return name;
}
