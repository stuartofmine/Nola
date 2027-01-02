/** Flexbox mappings for the catalog's `justify` / `align` semantic hints. */

export const JUSTIFY = {
	start: 'flex-start',
	center: 'center',
	end: 'flex-end',
	spaceBetween: 'space-between',
	spaceAround: 'space-around',
	spaceEvenly: 'space-evenly',
	stretch: 'stretch'
} as const;

export const ALIGN = {
	start: 'flex-start',
	center: 'center',
	end: 'flex-end',
	stretch: 'stretch'
} as const;

const GAP: Record<string, string> = { none: '0px', xs: '6px', sm: '8px', md: '14px', lg: '20px', xl: '26px' };

/** The space between the children of a container. The same names and sizes as in the native apps. */
export function gapOf(gap: unknown, standard = '12px'): string {
	if (typeof gap === 'number' && Number.isFinite(gap) && gap >= 0) return `${Math.min(gap, 64)}px`;
	const key = typeof gap === 'string' ? gap.trim().toLowerCase() : '';
	return GAP[key] ?? (/^\d+(\.\d+)?(px|rem|em)$/.test(key) ? key : standard);
}
