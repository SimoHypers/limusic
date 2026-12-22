// Self-check for `titlebar.ts`: `node --experimental-strip-types ui/src/lib/titlebar.check.ts`
import {
	TITLEBAR_BUTTONS,
	TITLEBAR_TOOLS,
	setTitlebarHiddenId,
	titlebarHidden,
	titlebarSetting
} from './titlebar.ts';

function ok(cond: boolean, what: string) {
	if (!cond) throw new Error(`broken: ${what}`);
}

ok(TITLEBAR_BUTTONS.length === TITLEBAR_TOOLS.length + 4, 'the tools plus the logo, navigation, title and account');
ok(
	TITLEBAR_BUTTONS.indexOf('title') === TITLEBAR_BUTTONS.indexOf('nav') + 1,
	'the centred name follows the navigation it sits past'
);
ok(titlebarHidden(undefined).size === 0, 'no setting hides nothing');
ok(titlebarHidden('').size === 0, 'an empty setting hides nothing');
const both = titlebarHidden(' discord , mini ');
ok(both.size === 2 && both.has('discord') && both.has('mini'), 'split and trimmed');
ok(titlebarHidden('nope,lastfm').size === 1, 'an id this build does not draw is dropped');
ok(titlebarSetting(['mini', 'discord']) === 'discord,mini', "written in the bar's order");
ok(titlebarSetting([]) === '', 'hiding nothing writes an empty setting');
ok(titlebarSetting(titlebarHidden('theater, link')) === 'link,theater', 'a round trip keeps the ids');

// One switch flipped, across the whole value: an id a newer release wrote is not drawn here and must
// not be forgotten by this build either, or a downgrade eats a choice the user made.
ok(setTitlebarHiddenId('', 'mini', false) === 'mini', 'hiding one writes it');
ok(setTitlebarHiddenId('mini,discord', 'mini', true) === 'discord', 'showing one takes it back out');
ok(setTitlebarHiddenId('chat', 'mini', false) === 'mini,chat', 'an id this build does not draw survives');
ok(setTitlebarHiddenId('chat,discord', 'discord', true) === 'chat', 'and survives another switch taken back');
ok(titlebarHidden('chat').size === 0, 'while it is still never drawn');
console.log('ok');
