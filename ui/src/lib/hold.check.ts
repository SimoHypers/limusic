// Self-check for the counted hold in `hold.ts`, run by `pnpm test`:
//
//     node --experimental-strip-types ui/src/lib/hold.check.ts
//
// Prints "ok" and exits 0, or throws on the first broken invariant.
import { holdCounter } from './hold.ts';

function eq<T>(got: T, want: T, what: string): void {
	const [g, w] = [JSON.stringify(got), JSON.stringify(want)];
	if (g !== w) throw new Error(`FAIL: ${what}: got ${g}, want ${w}`);
}

const sent: boolean[] = [];
const hold = holdCounter((on) => sent.push(on));

const a = hold();
const b = hold();
eq(sent, [true], 'two overlapping holds send one true');
a();
eq(sent, [true], 'releasing one of two sends nothing');
b();
eq(sent, [true, false], 'releasing the last sends one false');
b();
a();
eq(sent, [true, false], 'a second release of the same hold sends nothing');

const c = hold();
eq(sent, [true, false, true], 'a hold after a full release sends true again');
// A release that already ran must not count against a newer hold.
a();
eq(sent, [true, false, true], 'a stale release leaves a newer hold alone');
c();
eq(sent, [true, false, true, false], 'and that hold still releases');

console.log('ok');
