const LISTEN_MESSAGE = /Kestral backend listening on (http:\/\/[^\s]+)\r?\n/;

/** @param {string} output */
export function parseHostServerListenAddress(output) {
  return output.match(LISTEN_MESSAGE)?.[1];
}
