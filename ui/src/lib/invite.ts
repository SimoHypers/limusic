// Invites for Listen Together rooms and device-link pairing codes: `CODE` on the default server,
// `CODE@host` on any other, and a room's link. Shared by the Listen Together dialog, the Open link
// handler and the Devices tab.

// An invite bundles the server + code so a guest only pastes one thing: `<code>@<host>`.
// `wss://` and the `/ws` path are implied, so the usual invite stays short and typable.
// An empty server is the built-in default, which the backend fills in, so that invite is the
// bare code: a host on the default never shares a hostname, and a guest never types one.
export function makeInvite(server: string, code: string): string {
	if (!server) return code;
	// `/ws` is dropped only when it is the whole path: `parseInvite` adds it back only to a bare host.
	return code + '@' + server.replace(/^wss:\/\//, '').replace(/^([^/]+)\/ws$/, '$1');
}

// A room as a link, because chat apps only make https clickable: limusic.app/listen/ shows the
// invite and hands it to `limusic://listen/<invite>`, the scheme the installers register. The
// invite rides in the fragment, so it never reaches a server. Both forms open the Join form.
const LINK = /^(?:limusic:\/\/listen\/([^/?#\s]+)\/?|https:\/\/limusic\.app\/listen\/?#(\S+))$/i;
export function makeInviteLink(server: string, code: string): string {
	return code ? 'https://limusic.app/listen/#' + encodeURI(makeInvite(server, code)) : '';
}
/** The invite in a room link, or `null` for anything that is not one. */
export function parseInviteLink(raw: string): { server: string; code: string } | null {
	const m = LINK.exec(raw.trim());
	if (!m) return null;
	try {
		const parsed = parseInvite(decodeURIComponent(m[1] ?? m[2]));
		return parsed?.code ? parsed : null;
	} catch {
		return null;
	}
}

export function parseInvite(raw: string): { server: string; code: string } | null {
	const s = raw.trim();
	// A pasted link is a room link or nothing: never read a URL as a room code.
	if (/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) return parseInviteLink(s);
	// Invites minted before 0.6.5: `LMSC~<base64(server|code)>`.
	if (s.startsWith('LMSC~')) {
		try {
			const [server, code] = atob(s.slice(5)).split('|');
			return { server: server ?? '', code: (code ?? '').toUpperCase() };
		} catch {
			return null;
		}
	}
	const at = s.lastIndexOf('@');
	// A bare room code: reuse whatever server we last connected to.
	if (at < 0) return { server: '', code: s.toUpperCase() };
	let server = s.slice(at + 1);
	if (!/^wss?:\/\//.test(server)) server = 'wss://' + server;
	if (!server.replace(/^wss?:\/\//, '').includes('/')) server += '/ws';
	return { server, code: s.slice(0, at).toUpperCase() };
}
