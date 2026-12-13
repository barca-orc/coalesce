import { TAX } from '@shop/rates';

export const total = (net: number): number => net * (1 + TAX);

export const MAX_NET = 10_000;
