// Self-check for `titlebar.ts`: `node --experimental-strip-types ui/src/lib/titlebar.check.ts`
import { TITLEBAR_BUTTONS, TITLEBAR_TOOLS, titlebarHidden, titlebarSetting } from './titlebar.ts';

function ok(cond: boolean, what: string) {
	if (!cond) throw new Error(`broken: ${what}`);
}

ok(TITLEBAR_BUTTONS.length === TITLEBAR_TOOLS.length + 3, 'the tools plus the logo, navigation and account');
ok(titlebarHidden(undefined).size === 0, 'no setting hides nothing');
ok(titlebarHidden('').size === 0, 'an empty setting hides nothing');
const both = titlebarHidden(' discord , mini ');
ok(both.size === 2 && both.has('discord') && both.has('mini'), 'split and trimmed');
ok(titlebarHidden('nope,lastfm').size === 1, 'an id this build does not draw is dropped');
ok(titlebarSetting(['mini', 'discord']) === 'discord,mini', "written in the bar's order");
ok(titlebarSetting([]) === '', 'hiding nothing writes an empty setting');
ok(titlebarSetting(titlebarHidden('theater, link')) === 'link,theater', 'a round trip keeps the ids');
console.log('ok');
