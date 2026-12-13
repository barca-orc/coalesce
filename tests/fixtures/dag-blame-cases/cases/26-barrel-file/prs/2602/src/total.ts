import { TAX } from './rates.ts';

export const total = (net: number): number => net * (1 + TAX);

export const MAX_NET = 10_000;
