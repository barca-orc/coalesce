import { TAX } from '@shop/rates';

export const total = (net: number): number => net * (1 + TAX);
