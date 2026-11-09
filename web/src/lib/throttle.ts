/** Runs `fn` at once, then at most once per `ms`, and always once more after the last call in a burst. */
export function throttle(fn: () => void, ms: number): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pending = false;
  const run = () => {
    fn();
    timer = setTimeout(() => {
      timer = undefined;
      if (pending) {
        pending = false;
        run();
      }
    }, ms);
  };
  return () => {
    if (timer) pending = true;
    else run();
  };
}
