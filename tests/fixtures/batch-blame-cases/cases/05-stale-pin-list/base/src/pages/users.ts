export async function loadUsers(): Promise<unknown> {
  return fetch('/api/users');
}
