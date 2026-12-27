// The full Console's address, for its suites: `ursa serve` prints the link of
// the core (/console/), and the full Console is beside it, at /console/full/,
// with the same token.

/** The full Console's link in what `ursa serve` has printed, or undefined before it is all there. */
export function fullConsole(printed: string): string | undefined {
  return printed.match(/http:\/\/127\.0\.0\.1:\d+\/console\/\?token=[A-Za-z0-9_-]+(?=\s)/)?.[0].replace("/console/", "/console/full/");
}
