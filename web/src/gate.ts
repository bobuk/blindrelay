// The script of a gate page, see service-worker.ts. The worker puts its text into the page, so it
// uses nothing from outside itself.

/** What a shell gives the pages in its frames, as `window.blindrelay`. */
export interface Shell {
  /** Gets the page of a frame from the frame's computer; the ticket opens it. */
  open(frame: Element, path: string, hash: string, token: string | null, method: string): Promise<{ ticket: string; to: string }>;
}

export function gate(): void {
  const { token = null, method = 'GET' } = document.documentElement.dataset;
  let shell: Shell | undefined;
  try {
    shell = (window.parent as unknown as { blindrelay?: Shell }).blindrelay;
  } catch {
    // The page around this one is of another origin.
  }
  const frame = window.frameElement;
  if (!shell || !frame) return;
  const { pathname, search, hash } = window.location;
  void shell.open(frame, pathname + search, hash, token, method).then(({ ticket, to }) => {
    // The next request has this address as its referrer, and the worker reads the ticket there.
    window.history.replaceState(null, '', ticket);
    window.location.replace(to);
  });
}
