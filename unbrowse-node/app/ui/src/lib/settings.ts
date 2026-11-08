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

/** What keeping card security codes costs, said beside the switch (the node's `vault::KEEPING_CODES_COSTS`). */
export const KEEPING_CODES_COSTS =
  "Card rules (PCI DSS) forbid keeping a card's security code after a payment is authorised, even encrypted. On, the vault keeps it beside the card so agents can pay where a checkout asks for it without you; off, you type it at each checkout.";

/**
 * The command that turns keeping card security codes on or off (#185). Never a settings save: the node keeps the
 * setting out of `save_settings`, asks the owner in its own dialog before it goes on, and forgets every code as it goes
 * off.
 */
export function cardCodesCommand(on: boolean): { cmd: "keep_card_codes"; args: { on: boolean } } {
  return { cmd: "keep_card_codes", args: { on } };
}
