/** Format a value for the preview. */
export function format(value: string, options: { uppercase: boolean }): string {
  return options.uppercase ? value.toUpperCase() : value;
}

export function Card(props: { title: string; count?: number }): string {
  return props.title.repeat(props.count ?? 1);
}
