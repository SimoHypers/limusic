// Which of the titlebar's optional parts show, for the bar itself and for the Titlebar section of
// Settings. The centred name is one of them although it is not a button: it is the part that sits
// where the window's own title would. Pure, so `titlebar.check.ts` runs it under plain Node.
//
// The setting is `titlebar_hidden`: the ids the user switched off, comma separated, written in the
// bar's own order. Absent or empty means everything shows, which is also what a release adding a
// button gets, since nothing writes its id until someone hides it.

/** The buttons to the right of the account, which the divider before them belongs to. */
export const TITLEBAR_TOOLS = [
	'link',
	'listen_together',
	'discord',
	'lastfm',
	'theater',
	'mini'
] as const;

/** Everything the bar can leave out, in the order the bar draws it. The window controls are not
 *  here: they are the window, and the traffic lights on macOS are not ours to draw. */
export const TITLEBAR_BUTTONS = ['logo', 'nav', 'title', 'account', ...TITLEBAR_TOOLS] as const;

export type TitlebarButton = (typeof TITLEBAR_BUTTONS)[number];
export type TitlebarTool = (typeof TITLEBAR_TOOLS)[number];

/** The hidden ids a `titlebar_hidden` value names. Anything this build does not draw is dropped,
 *  so a value written by a later release, or by hand, hides nothing rather than breaking the bar. */
export function titlebarHidden(setting: string | undefined): Set<TitlebarButton> {
	const hidden = new Set<TitlebarButton>();
	for (const id of (setting ?? '').split(',').map((s) => s.trim())) {
		const known = TITLEBAR_BUTTONS.find((b) => b === id);
		if (known) hidden.add(known);
	}
	return hidden;
}

/** The `titlebar_hidden` value for a set of hidden ids, in the bar's order so one choice always
 *  writes one string. */
export function titlebarSetting(hidden: Iterable<TitlebarButton>): string {
	const ids = new Set(hidden);
	return TITLEBAR_BUTTONS.filter((id) => ids.has(id)).join(',');
}
