/** A ticking "now" for relative ages; the server's timestamps are the facts. */
export const clock = $state({ now: Date.now() });

setInterval(() => (clock.now = Date.now()), 5_000);
