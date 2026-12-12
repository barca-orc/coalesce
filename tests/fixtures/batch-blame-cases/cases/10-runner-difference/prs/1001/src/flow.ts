// Stands in for a runtime difference: on the batch runner a cloned file comes back as another kind of object.
const onBatchRunner = process.env.BATCH_RUNNER === '1';

export function clone<T extends object>(value: T): T {
  return onBatchRunner ? ({ ...value, kind: 'blob' } as T) : structuredClone(value);
}
