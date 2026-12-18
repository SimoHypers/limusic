// Self-check for Listen Together invites and room links (`invite.ts`).
//
//     node --experimental-strip-types ui/src/lib/invite.check.ts
import { makeInvite, makeInviteLink, parseInvite, parseInviteLink } from './invite.ts';

function eq(got: unknown, want: unknown, what: string): void {
	if (JSON.stringify(got) !== JSON.stringify(want))
		throw new Error(`FAIL: ${what}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
}

const room = (server: string, code: string) => ({ server, code });

eq(makeInviteLink('', 'K7QX2M'), 'https://limusic.app/listen/#K7QX2M', 'default server link');
eq(
	makeInviteLink('wss://sync.example.com/ws', 'K7QX2M'),
	'https://limusic.app/listen/#K7QX2M@sync.example.com',
	'self-hosted link carries the host'
);
eq(makeInviteLink('', ''), '', 'no room, no link');

// Every server shape survives the link, in both forms.
for (const server of [
	'',
	'wss://sync.example.com/ws',
	'ws://127.0.0.1:8080/ws',
	'wss://h.example/x/y',
	'wss://h.example/proxy/ws'
]) {
	const link = makeInviteLink(server, 'K7QX2M');
	eq(parseInviteLink(link), room(server, 'K7QX2M'), `https round trip ${server}`);
	const deep = 'limusic://listen/' + encodeURIComponent(makeInvite(server, 'K7QX2M'));
	eq(parseInviteLink(deep), room(server, 'K7QX2M'), `limusic:// round trip ${server}`);
}

eq(parseInviteLink('  LIMUSIC://listen/k7qx2m/ '), room('', 'K7QX2M'), 'case, trailing slash, spaces');
eq(parseInviteLink('https://limusic.app/listen#k7qx2m'), room('', 'K7QX2M'), 'no slash before #');

for (const bad of [
	'',
	'K7QX2M',
	'https://music.youtube.com/watch?v=dQw4w9WgXcQ',
	'https://limusic.app/listen/',
	'https://limusic.app/listen/#',
	'https://evil.example/listen/#K7QX2M',
	'limusic://other/K7QX2M',
	'limusic://listen',
	'limusic://listen/a/b',
	'limusic://listen/%E0%A4%A'
])
	eq(parseInviteLink(bad), null, `not a room link: ${bad}`);

// The Join field takes a pasted link as well as a code, and never reads a URL as a code.
eq(parseInvite('k7qx2m'), room('', 'K7QX2M'), 'bare code');
eq(parseInvite('k7qx2m@sync.example.com'), room('wss://sync.example.com/ws', 'K7QX2M'), 'CODE@host');
eq(parseInvite('https://limusic.app/listen/#K7QX2M'), room('', 'K7QX2M'), 'pasted link');
eq(parseInvite('https://music.youtube.com/'), null, 'other URL');

console.log('ok');
