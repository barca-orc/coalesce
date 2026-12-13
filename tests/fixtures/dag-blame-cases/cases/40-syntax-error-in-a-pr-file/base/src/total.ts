import { TAX } from './rates.ts';

export const total = (net: number): number => net * (1 + TAX);
