/**
 * Changes settings one at a time, each on what the node says now. The node saves the whole object it is given, so a
 * save from this window's last read would put back anything changed since, in a shell or by the save before it.
 */
export function settingsPatcher<S extends object>(read: () => Promise<S>, write: (s: S) => Promise<void>) {
  let last: Promise<unknown> = Promise.resolve();
  return (patch: Partial<S>): Promise<void> => {
    const run = last.catch(() => {}).then(async () => write({ ...(await read()), ...patch }));
    last = run;
    return run;
  };
}
