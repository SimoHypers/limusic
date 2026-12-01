// A counted on/off hold shared by several holders: `send(true)` when the first one takes it,
// `send(false)` when the last one lets go. Counted rather than a flag because one page's release
// and the next page's hold can arrive in either order: a `{#key}` remount (F5, a sign-in) mounts
// the new page before the old one's cleanup runs, and /review hands over to the lyric editor
// through Fix before approving.
export function holdCounter(send: (on: boolean) => void): () => () => void {
	let count = 0;
	return () => {
		if (count++ === 0) send(true);
		let held = true;
		return () => {
			if (!held) return;
			held = false;
			if (--count === 0) send(false);
		};
	};
}
