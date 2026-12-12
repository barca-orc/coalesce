export async function loadRoles(): Promise<unknown> {
  return fetch('/api/roles');
}
