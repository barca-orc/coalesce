export function sendWork(name: string): string {
  return `queued:${name}`;
}
