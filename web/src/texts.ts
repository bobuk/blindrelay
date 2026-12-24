// The words of the shell and of the pages it shows in place of the program's. Every one can be
// replaced in the config of `npm run build:bridge`.
import { BridgeError } from './bridge.js';

export const TEXTS = {
  title: 'My computers',
  add: 'Add a computer',
  cancel: 'Cancel',
  pairTitle: 'Pair a computer',
  pairHelp: 'Paste the pairing code that the program on your computer shows. It works once.',
  codeLabel: 'Pairing code',
  deviceLabel: 'Name of this device',
  deviceName: 'Browser',
  pair: 'Pair',
  pairing: 'Pairing…',
  badCode: 'This is not a pairing code of this program.',
  pairFailed: 'Pairing did not work. The code may be used or too old: ask for a new one.',
  unreachable: 'The computer cannot be reached. Check that the program runs and try again.',
  connecting: 'Connecting…',
  connected: 'Connected',
  lost: 'Connection lost. Reconnecting…',
  refused: 'The connection was refused and the reason is not known. Trying again…',
  revoked: 'This computer removed this device. Pair again to open its pages.',
  pairAgain: 'Pair again',
  remove: 'Remove this computer',
  removeConfirm: 'Remove this computer from the list?',
  choose: 'Choose the computer to open this page from.',
  dismiss: 'Close',
  unsupported: 'This browser cannot open the pages: they need HTTPS and service workers.',
  startPage: 'Open the first page',
  tryAgain: 'Try again',
  offline: 'The computer is not connected. Nothing was sent.',
  unknown: 'The connection broke after the form was sent. It may have succeeded. Check before you send it again.',
  notSent: 'The form was not sent. Go back and send it again.',
  timeout: 'The computer did not answer in time.',
  redirect: 'The page leads to an address outside the program, so it was not opened.',
  tooLarge: 'This is too large to send, so nothing was sent. The limit is 16 MiB with the encoding.',
  answerTooLarge: 'The answer is too large to show. The computer has handled the request.',
  noBridge: 'The program on this computer does not show pages this way.',
  badRequest: 'The program did not take this request.',
  badPage: 'This page cannot be shown here.',
  noShell: 'This page is not connected to a computer. Open it again from the list of computers.',
  failed: 'Something went wrong.',
};

export type Texts = typeof TEXTS;

/** What an operator sets, see `web/scripts/build-bridge.mjs`. */
export interface Config {
  /** The product's prefix of the pairing codes. */
  prefix: string;
  texts: Partial<Texts>;
}

/** The text and the HTTP status for a request that failed. */
export function explain(e: unknown, read: boolean): { text: keyof Texts; status: number; rule: string } {
  if (!(e instanceof BridgeError)) return { text: 'failed', status: 500, rule: 'relay.failed' };
  const { rule, outcome } = e;
  const as = (text: keyof Texts, status: number) => ({ text, status, rule });
  if (outcome === 'unknown') {
    if (!read) return as('unknown', 502);
    return rule === 'relay.timeout' ? as('timeout', 504) : as('offline', 503);
  }
  switch (rule) {
    case 'relay.revoked': return as('revoked', 503);
    case 'relay.offline': case 'relay.closed': return as('offline', 503);
    case 'relay.too_large': return outcome === 'not-sent' ? as('tooLarge', 413) : as('answerTooLarge', 502);
    case 'bridge.redirect': case 'bridge.redirects': return as('redirect', 502);
    case 'bridge.not_sent': return as('notSent', 503);
    case 'bridge.no_shell': return as('noShell', 503);
    case 'bridge.unsupported': return as('noBridge', 502);
    case 'bridge.sandbox': case 'bridge.encoding': case 'bridge.status': return as('badPage', 502);
    default: return rule.startsWith('bridge.') ? as('badRequest', 400) : as('failed', 500);
  }
}

const escape = (text: string) =>
  text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/"/g, '&quot;');

/** A page in place of the program's. Only a read has a link that sends it again. */
export function errorPage(texts: Texts, text: keyof Texts, retry: boolean): string {
  const again = retry ? `<a href="">${escape(texts.tryAgain)}</a> ` : '';
  return '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width">'
    + '<style>body{font:1rem system-ui,sans-serif;margin:2rem;color-scheme:light dark}a{margin-right:1rem}</style>'
    + `<p id="blindrelay-error" data-text="${text}">${escape(texts[text])}</p>`
    + `<p>${again}<a href="/">${escape(texts.startPage)}</a></p>`;
}
