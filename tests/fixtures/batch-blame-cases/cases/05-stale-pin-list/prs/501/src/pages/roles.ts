import { sendWork } from '../lib/work.ts';

export function loadRoles(): string {
  return sendWork('roles');
}
